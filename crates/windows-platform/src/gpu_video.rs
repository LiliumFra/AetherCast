// SPDX-License-Identifier: GPL-3.0-only
//! D3D11 video-processor composition and NV12 conversion. No CPU pixel readback.
use std::mem::ManuallyDrop;
use windows::core::{Error,Interface,Result,BOOL};
use windows::Win32::Foundation::{E_INVALIDARG,E_POINTER,E_NOTIMPL,RECT};
use windows::Win32::Graphics::{Direct3D11::*,Dxgi::Common::*};
use crate::graphics::{BgraTexture,GraphicsDevice};

pub struct Nv12Surface{pub(crate) texture:ID3D11Texture2D,width:u32,height:u32}
impl Nv12Surface{pub fn dimensions(&self)->(u32,u32){(self.width,self.height)}}
pub struct GpuLayer<'a>{pub texture:&'a BgraTexture,pub destination:(i32,i32,i32,i32),pub opacity:f32}

/// Owns a separate native device/context. All layers must come from this
/// instance; no shared or cross-adapter texture import is performed.
pub struct GpuCompositor{
    context:ID3D11DeviceContext,graphics:GraphicsDevice,
    _thread:std::marker::PhantomData<std::rc::Rc<()>>,
}
impl GpuCompositor{
    pub fn open(luid:u64)->Result<Self>{
        let graphics=GraphicsDevice::open_video(luid)?;
        // SAFETY: owned device and private context.
        let context=unsafe{graphics.device.GetImmediateContext()?};
        Ok(Self{context,graphics,_thread:Default::default()})
    }
    pub fn upload_bgra(&mut self,width:u32,height:u32,data:&[u8])->Result<BgraTexture>{
        let row_pitch = packed_bgra_pitch(width, height, data.len())
            .ok_or_else(|| Error::from_hresult(E_INVALIDARG))?;
        let texture=self.graphics.create_bgra_texture(width,height)?;
        // SAFETY: validated packed input, matching resource, context exclusive.
        unsafe{self.context.UpdateSubresource(&texture.texture,0,None,data.as_ptr().cast(),row_pitch,0);self.graphics.device.GetDeviceRemovedReason()?;}
        Ok(texture)
    }
    pub fn compose_bgra(&mut self,width:u32,height:u32,layers:&[GpuLayer<'_>])->Result<BgraTexture>{
        Ok(BgraTexture{texture:blit(&self.graphics.device,&self.context,width,height,layers,BlitOutput { format: DXGI_FORMAT_B8G8R8A8_UNORM, rotation: None })?})
    }
    pub fn convert_nv12(&mut self,source:&BgraTexture)->Result<Nv12Surface>{
        convert(&self.graphics.device,&self.context,source)
    }
}
pub(crate) fn convert(device:&ID3D11Device,context:&ID3D11DeviceContext,source:&BgraTexture)->Result<Nv12Surface>{
    let (width,height)=source.dimensions();
    convert_rotated(device, context, source, width, height, None)
}

pub(crate) fn convert_rotated(
    device: &ID3D11Device, context: &ID3D11DeviceContext, source: &BgraTexture,
    width: u32, height: u32, rotation: Option<D3D11_VIDEO_PROCESSOR_ROTATION>,
) -> Result<Nv12Surface> {
    let layers = [GpuLayer { texture: source, destination: (0, 0, width as i32, height as i32), opacity: 1.0 }];
    let output = BlitOutput { format: DXGI_FORMAT_NV12, rotation };
    Ok(Nv12Surface { texture: blit(device, context, width, height, &layers, output)?, width, height })
}
struct Streams(Vec<D3D11_VIDEO_PROCESSOR_STREAM>);
impl Drop for Streams{
    fn drop(&mut self){
        for stream in &mut self.0{
            // SAFETY: these two ManuallyDrop fields each hold one owned option.
            unsafe{ManuallyDrop::drop(&mut stream.pInputSurface);ManuallyDrop::drop(&mut stream.pInputSurfaceRight);}
        }
    }
}
struct BlitOutput {
    format: DXGI_FORMAT,
    rotation: Option<D3D11_VIDEO_PROCESSOR_ROTATION>,
}

fn blit(device:&ID3D11Device,context:&ID3D11DeviceContext,width:u32,height:u32,layers:&[GpuLayer<'_>],output:BlitOutput)->Result<ID3D11Texture2D>{
    let BlitOutput { format, rotation } = output;
    let valid_extent = if rotation.is_some() {
        width.max(height) <= 7680 && width.min(height) <= 4320
    } else {
        width <= 7680 && height <= 4320
    };
    if width==0||height==0||!valid_extent||layers.is_empty()||layers.len()>32||
        (format==DXGI_FORMAT_NV12&&(width%2!=0||height%2!=0)){return Err(Error::from_hresult(E_INVALIDARG))}
    let (iw,ih)=layers[0].texture.dimensions();
    for layer in layers{
        let (l,t,r,b)=layer.destination;
        if layer.texture.dimensions()!=(iw,ih)||l<0||t<0||r<=l||b<=t||r>width as i32||b>height as i32||
            !layer.opacity.is_finite()||!(0.0..=1.0).contains(&layer.opacity){return Err(Error::from_hresult(E_INVALIDARG))}
        // SAFETY: live device child returns its owned device.
        if unsafe{layer.texture.texture.GetDevice()?}!=device.clone(){return Err(Error::from_hresult(E_INVALIDARG))}
    }
    let vd:ID3D11VideoDevice=device.cast()?;
    let vc:ID3D11VideoContext1=context.cast()?;
    let rate=DXGI_RATIONAL{Numerator:30,Denominator:1};
    let desc=D3D11_VIDEO_PROCESSOR_CONTENT_DESC{InputFrameFormat:D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,InputFrameRate:rate,InputWidth:iw,InputHeight:ih,OutputFrameRate:rate,OutputWidth:width,OutputHeight:height,Usage:D3D11_VIDEO_USAGE_PLAYBACK_NORMAL};
    // SAFETY: native descriptors and interfaces are live, validated same-device
    // inputs and output. All temporary view references are owned by Streams.
    unsafe{
        let en=vd.CreateVideoProcessorEnumerator(&desc)?;
        let mut caps=D3D11_VIDEO_PROCESSOR_CAPS::default();
        en.GetVideoProcessorCaps(&mut caps)?;
        if rotation.is_some() && caps.FeatureCaps & D3D11_VIDEO_PROCESSOR_FEATURE_CAPS_ROTATION.0 as u32 == 0 {
            return Err(Error::new(E_NOTIMPL, "The D3D11 video processor does not support desktop rotation"));
        }
        if layers.len()>caps.MaxInputStreams as usize||layers.len()>caps.MaxStreamStates as usize||caps.RateConversionCapsCount==0||
            en.CheckVideoProcessorFormat(DXGI_FORMAT_B8G8R8A8_UNORM)? & D3D11_VIDEO_PROCESSOR_FORMAT_SUPPORT_INPUT.0 as u32==0||
            en.CheckVideoProcessorFormat(format)? & D3D11_VIDEO_PROCESSOR_FORMAT_SUPPORT_OUTPUT.0 as u32==0||
            (layers.iter().any(|l|l.opacity<1.0)&&caps.FeatureCaps&D3D11_VIDEO_PROCESSOR_FEATURE_CAPS_ALPHA_STREAM.0 as u32==0){return Err(Error::from_hresult(E_NOTIMPL))}
        let output_space=if format==DXGI_FORMAT_NV12{DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P709}else{DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709};
        let conversion:ID3D11VideoProcessorEnumerator1=en.cast()?;
        if !conversion.CheckVideoProcessorFormatConversion(DXGI_FORMAT_B8G8R8A8_UNORM,DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709,format,output_space)?.as_bool(){return Err(Error::from_hresult(E_NOTIMPL))}
        let processor=vd.CreateVideoProcessor(&en,0)?;
        let desc=D3D11_TEXTURE2D_DESC{Width:width,Height:height,MipLevels:1,ArraySize:1,Format:format,SampleDesc:DXGI_SAMPLE_DESC{Count:1,Quality:0},Usage:D3D11_USAGE_DEFAULT,BindFlags:D3D11_BIND_RENDER_TARGET.0 as u32,CPUAccessFlags:0,MiscFlags:0};
        let mut output=None;device.CreateTexture2D(&desc,None,Some(&mut output))?;
        let output=output.ok_or_else(||Error::from_hresult(E_POINTER))?;
        let mut ov=D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC::default();ov.ViewDimension=D3D11_VPOV_DIMENSION_TEXTURE2D;
        let mut view=None;vd.CreateVideoProcessorOutputView(&output,&en,&ov,Some(&mut view))?;
        let view=view.ok_or_else(||Error::from_hresult(E_POINTER))?;
        vc.VideoProcessorSetOutputColorSpace1(&processor,output_space);
        let mut streams=Streams(Vec::with_capacity(layers.len()));
        for (i,layer) in layers.iter().enumerate(){
            let mut iv=D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC::default();iv.ViewDimension=D3D11_VPIV_DIMENSION_TEXTURE2D;
            let mut input=None;vd.CreateVideoProcessorInputView(&layer.texture.texture,&en,&iv,Some(&mut input))?;
            let input=input.ok_or_else(||Error::from_hresult(E_POINTER))?;
            let (l,t,r,b)=layer.destination;let rect=RECT{left:l,top:t,right:r,bottom:b};
            if let Some(rotation) = rotation {
                // D3D11 expects source coordinates before rotation and destination coordinates after it.
                let source_rect = RECT { left: 0, top: 0, right: iw as i32, bottom: ih as i32 };
                vc.VideoProcessorSetStreamSourceRect(&processor, i as u32, true, Some(&source_rect));
                vc.VideoProcessorSetStreamRotation(&processor, i as u32, true, rotation);
            }
            vc.VideoProcessorSetStreamDestRect(&processor,i as u32,true,Some(&rect));
            vc.VideoProcessorSetStreamColorSpace1(&processor,i as u32,DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709);
            vc.VideoProcessorSetStreamAutoProcessingMode(&processor,i as u32,false);
            vc.VideoProcessorSetStreamAlpha(&processor,i as u32,layer.opacity<1.0,layer.opacity);
            let mut stream=D3D11_VIDEO_PROCESSOR_STREAM::default();
            stream.Enable=BOOL(1);stream.pInputSurface=ManuallyDrop::new(Some(input));
            streams.0.push(stream);
        }
        vc.VideoProcessorBlt(&processor,&view,0,&streams.0)?;
        device.GetDeviceRemovedReason()?;
        Ok(output)
    }
}

fn packed_bgra_pitch(width: u32, height: u32, byte_len: usize) -> Option<u32> {
    if !(1..=7680).contains(&width) || !(1..=4320).contains(&height) {
        return None;
    }
    let pitch = width * 4;
    let bytes = u64::from(pitch) * u64::from(height);
    (bytes == byte_len as u64).then_some(pitch)
}

#[cfg(test)]
mod upload_layout_tests {
    use super::packed_bgra_pitch;

    #[test]
    fn rejects_unbounded_dimensions_before_sizing() {
        for (width, height) in [(u32::MAX, u32::MAX), (0, 1), (1, 0), (7681, 1), (1, 4321)] {
            assert_eq!(packed_bgra_pitch(width, height, 0), None);
        }
    }

    #[test]
    fn requires_exact_packed_bytes_and_produces_row_pitch() {
        assert_eq!(packed_bgra_pitch(7, 3, 84), Some(28));
        assert_eq!(packed_bgra_pitch(7, 3, 83), None);
        assert_eq!(packed_bgra_pitch(7, 3, 85), None);
        assert_eq!(packed_bgra_pitch(7680, 4320, 132_710_400), Some(30_720));
    }
}
