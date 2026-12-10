// SPDX-License-Identifier: GPL-3.0-only
//! Native DirectWrite/D2D text and WIC images for the reference scene compositor.
//! Architecture inspired by jonathanmanchego/midulive, windows-port (c2d4ad9),
//! crates/platform/src/windows/text.rs. Independent bounded source API.
use std::{os::windows::ffi::OsStrExt,path::Path};
use windows::core::{Error,Result,PCWSTR,w};
use windows::Win32::Foundation::{E_INVALIDARG,GENERIC_READ};
use windows::Win32::Graphics::{Direct2D::*,Direct2D::Common::*,DirectWrite::*,Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM,Imaging::*};
use windows::Win32::System::Com::{CoCreateInstance,CLSCTX_INPROC_SERVER};
use crate::audio::Apartment;
use aethercast_portable_core::scene_compose::Layer;

pub struct Overlay { width:u32,height:u32,pixels:Vec<u8> }
impl Overlay{
    pub fn dimensions(&self)->(u32,u32){(self.width,self.height)}
    pub fn pixels(&self)->&[u8]{&self.pixels}
    pub fn layer(&self,x:i32,y:i32,width:usize,height:usize,opacity:u8)->Layer<'_>{
        Layer{bgra:&self.pixels,width:self.width as usize,height:self.height as usize,stride:self.width as usize*4,x,y,target_width:width,target_height:height,opacity}
    }
}
fn size(w:u32,h:u32)->Result<usize>{
    if !(1..=7680).contains(&w)||!(1..=4320).contains(&h){return Err(Error::from_hresult(E_INVALIDARG))}
    Ok(w as usize*h as usize*4)
}
fn factory()->Result<IWICImagingFactory>{
    // SAFETY: caller holds a live COM apartment; no aggregation.
    unsafe{CoCreateInstance(&CLSID_WICImagingFactory,None,CLSCTX_INPROC_SERVER)}
}
fn color(rgb:u32,alpha:f32)->D2D1_COLOR_F{
    D2D1_COLOR_F{r:((rgb>>16)&255) as f32/255.0,g:((rgb>>8)&255) as f32/255.0,b:(rgb&255) as f32/255.0,a:alpha}
}
/// Rasterize text into bounded transparent straight-alpha BGRA, with wrapping.
/// Uses the installed Segoe UI font and Windows glyph shaping/fallback.
/// Explicit background color is optional; no subpixel ClearType on transparency.
pub fn text(text:&str,width:u32,height:u32,font_size:f32,bold:bool,rgb:u32,background:Option<u32>)->Result<Overlay>{
    let len=size(width,height)?;
    if text.is_empty()||text.len()>32768||!font_size.is_finite()||!(8.0..=256.0).contains(&font_size){
        return Err(Error::from_hresult(E_INVALIDARG))
    }
    let _apartment=Apartment::enter()?;
    let utf16:Vec<_>=text.encode_utf16().collect();
    // SAFETY: thread-local factories and owned bitmap, all text/descriptor
    // inputs remain valid; allocated destination exactly matches dimensions.
    let mut pixels=unsafe{
        let wic=factory()?;
        let d2d=D2D1CreateFactory::<ID2D1Factory>(D2D1_FACTORY_TYPE_SINGLE_THREADED,None)?;
        let dw=DWriteCreateFactory::<IDWriteFactory>(DWRITE_FACTORY_TYPE_SHARED)?;
        let bitmap=wic.CreateBitmap(width,height,&GUID_WICPixelFormat32bppPBGRA,WICBitmapCacheOnDemand)?;
        let props=D2D1_RENDER_TARGET_PROPERTIES{
            r#type:D2D1_RENDER_TARGET_TYPE_SOFTWARE,
            pixelFormat:D2D1_PIXEL_FORMAT{format:DXGI_FORMAT_B8G8R8A8_UNORM,alphaMode:D2D1_ALPHA_MODE_PREMULTIPLIED},
            dpiX:96.0,dpiY:96.0,..Default::default()
        };
        let target=d2d.CreateWicBitmapRenderTarget(&bitmap,&props)?;
        let format=dw.CreateTextFormat(w!("Segoe UI"),None,
            if bold{DWRITE_FONT_WEIGHT_BOLD}else{DWRITE_FONT_WEIGHT_NORMAL},DWRITE_FONT_STYLE_NORMAL,
            DWRITE_FONT_STRETCH_NORMAL,font_size,w!(""))?;
        let brush=target.CreateSolidColorBrush(&color(rgb,1.0),None)?;
        target.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
        target.BeginDraw();
        let bg=background.map_or_else(||color(0,0.0),|rgb|color(rgb,1.0));
        target.Clear(Some(&bg));
        let rect=D2D_RECT_F{left:0.0,top:0.0,right:width as f32,bottom:height as f32};
        target.DrawText(&utf16,&format,&rect,&brush,D2D1_DRAW_TEXT_OPTIONS_CLIP,DWRITE_MEASURING_MODE_NATURAL);
        target.EndDraw(None,None)?;
        drop(target);
        let mut pixels=vec![0;len];
        bitmap.CopyPixels(std::ptr::null(),width*4,&mut pixels)?;
        pixels
    };
    // D2D returns premultiplied alpha; the existing CPU compositor expects
    // straight alpha. Convert once, not once per composition.
    for p in pixels.chunks_exact_mut(4){
        let a=u32::from(p[3]);
        for c in &mut p[..3]{*c=if a==0{0}else{((u32::from(*c)*255+a/2)/a).min(255) as u8};}
    }
    Ok(Overlay{width,height,pixels})
}
/// Load the first frame of an explicitly selected existing image file.
pub fn image(path:&Path)->Result<Overlay>{
    let path=path.canonicalize().map_err(|_|Error::from_hresult(E_INVALIDARG))?;
    if !path.is_file(){return Err(Error::from_hresult(E_INVALIDARG))}
    let wide:Vec<_>=path.as_os_str().encode_wide().chain(Some(0)).collect();
    let _apartment=Apartment::enter()?;
    // SAFETY: NUL-terminated path and owned WIC objects. Image bounds are
    // checked before allocating pixels; BGRA output has straight alpha.
    unsafe{
        let wic=factory()?;
        let decoder=wic.CreateDecoderFromFilename(PCWSTR(wide.as_ptr()),None,GENERIC_READ,WICDecodeMetadataCacheOnDemand)?;
        let frame=decoder.GetFrame(0)?;
        let (mut width,mut height)=(0,0);
        frame.GetSize(&mut width,&mut height)?;
        let len=size(width,height)?;
        let converter=wic.CreateFormatConverter()?;
        converter.Initialize(&frame,&GUID_WICPixelFormat32bppBGRA,WICBitmapDitherTypeNone,None,0.0,WICBitmapPaletteTypeCustom)?;
        let mut pixels=vec![0;len];
        converter.CopyPixels(std::ptr::null(),width*4,&mut pixels)?;
        Ok(Overlay{width,height,pixels})
    }
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn transparent_text_can_be_composed_without_dark_edges(){
        let overlay=text("AetherCast",256,64,30.0,true,0xff0000,None).unwrap();
        assert_eq!(overlay.pixels().len(),256*64*4);
        assert!(overlay.pixels().chunks_exact(4).any(|p|p==[0,0,0,0]));
        assert!(overlay.pixels().chunks_exact(4).any(|p|p[3]>0&&p[3]<255&&p[2]>240));
        let mut out=Vec::new();
        aethercast_portable_core::scene_compose::compose(256,64,[0,0,0],&[overlay.layer(0,0,256,64,255)],&mut out).unwrap();
        assert!(out.chunks_exact(4).any(|p|p[2]>200&&p[3]==255));
        assert!(text("x",0,64,30.0,false,0,None).is_err());
    }

    #[test]
    fn wic_reads_exact_bgra_pixels_from_explicit_bmp(){
        let stamp=std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let dir=std::env::temp_dir().join(format!("aethercast-overlay-{}-{stamp}",std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        struct Cleanup(std::path::PathBuf);
        impl Drop for Cleanup{fn drop(&mut self){let _=std::fs::remove_dir_all(&self.0);}}
        let _cleanup=Cleanup(dir.clone());
        let path=dir.join("two-pixels.bmp");
        // A 24-bit bottom-up BMP, two pixels, two bytes of row padding.
        let mut bmp=vec![0u8;62];
        bmp[..2].copy_from_slice(b"BM");
        bmp[2..6].copy_from_slice(&62u32.to_le_bytes());
        bmp[10..14].copy_from_slice(&54u32.to_le_bytes());
        bmp[14..18].copy_from_slice(&40u32.to_le_bytes());
        bmp[18..22].copy_from_slice(&2i32.to_le_bytes());
        bmp[22..26].copy_from_slice(&1i32.to_le_bytes());
        bmp[26..28].copy_from_slice(&1u16.to_le_bytes());
        bmp[28..30].copy_from_slice(&24u16.to_le_bytes());
        bmp[34..38].copy_from_slice(&8u32.to_le_bytes());
        bmp[54..62].copy_from_slice(&[0,0,255,255,0,0,0,0]);
        std::fs::write(&path,bmp).unwrap();
        let overlay=image(&path).unwrap();
        assert_eq!(overlay.dimensions(),(2,1));
        assert_eq!(overlay.pixels(),&[0,0,255,255,255,0,0,255]);
        assert!(image(&dir.join("missing.bmp")).is_err());
    }
}
