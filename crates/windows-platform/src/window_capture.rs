// SPDX-License-Identifier: GPL-3.0-only
//! Explicit single-window Windows Graphics Capture. No desktop fallback.
#[path = "capture_lifecycle.rs"]
mod capture_lifecycle;
#[path = "capture_pacing.rs"]
mod capture_pacing;
use windows::core::{Error,Interface,Result,factory};
use windows::Win32::Foundation::{E_FAIL,E_INVALIDARG,E_POINTER,HWND};
use windows::Graphics::Capture::{Direct3D11CaptureFrame,Direct3D11CaptureFramePool,GraphicsCaptureItem,GraphicsCaptureSession};
use windows::Graphics::DirectX::{DirectXPixelFormat,Direct3D11::IDirect3DDevice};
use windows::Win32::Graphics::{Direct3D11::{ID3D11DeviceContext,ID3D11Texture2D,D3D11_TEXTURE2D_DESC,D3D11_BOX},Dxgi::{IDXGIDevice,Common::DXGI_FORMAT_B8G8R8A8_UNORM}};
use windows::Win32::System::WinRT::{Direct3D11::{CreateDirect3D11DeviceFromDXGIDevice,IDirect3DDxgiInterfaceAccess},Graphics::Capture::IGraphicsCaptureItemInterop};
use crate::{audio::Apartment,graphics::{GraphicsDevice,BgraTexture,MAX_BGRA_DIMENSION},windows_list::{WindowInfo,windows}};

struct FrameGuard(Direct3D11CaptureFrame);
impl Drop for FrameGuard{
    fn drop(&mut self){let _=self.0.Close();}
}
pub struct WindowCapture{
    session:GraphicsCaptureSession,
    pool:Direct3D11CaptureFramePool,
    item:GraphicsCaptureItem,
    device:IDirect3DDevice,
    context:ID3D11DeviceContext,
    graphics:GraphicsDevice,
    size:(i32,i32),
    cached:Option<BgraTexture>,
    closed:std::sync::Arc<std::sync::atomic::AtomicBool>,
    close_token:i64,
    _apartment:Apartment,
}
impl WindowCapture{
    /// The selected window must still match its HWND and process. Windows
    /// enforces protected-content policy and the default capture indicator.
    pub fn open(selected:&WindowInfo,adapter_luid:u64)->Result<Self>{Self::open_inner(selected,adapter_luid,false,None)}
    /// Require a video-capable D3D11 device for native NV12 conversion.
    pub fn open_video(selected:&WindowInfo,adapter_luid:u64)->Result<Self>{Self::open_inner(selected,adapter_luid,true,None)}
    /// Requests best-effort pacing for this selected window before starting capture.
    /// Unsupported Windows versions keep the default; this does not guarantee FPS.
    pub fn open_video_with_fps_hint(selected: &WindowInfo, adapter_luid: u64, output_fps: u32) -> Result<Self> {
        Self::open_inner(selected, adapter_luid, true, Some(output_fps))
    }
    fn open_inner(selected:&WindowInfo,adapter_luid:u64,video:bool,output_fps:Option<u32>)->Result<Self>{
        let apartment=Apartment::enter()?;
        if !GraphicsCaptureSession::IsSupported()? ||
            !windows()?.iter().any(|w|w.handle==selected.handle&&w.process_id==selected.process_id&&w.title==selected.title){
            return Err(Error::from_hresult(E_INVALIDARG))
        }
        let graphics=if video{GraphicsDevice::open_video(adapter_luid)?}else{GraphicsDevice::open(adapter_luid)?};
        let interop=factory::<GraphicsCaptureItem,IGraphicsCaptureItemInterop>()?;
        // SAFETY: HWND was just revalidated; Windows returns an owned item.
        let item:GraphicsCaptureItem=unsafe{interop.CreateForWindow(HWND(selected.handle as *mut _))?};
        let size=item.Size()?;
        if !capture_lifecycle::bounded_capture_extent(size.Width, size.Height, MAX_BGRA_DIMENSION) {
            return Err(Error::from_hresult(E_INVALIDARG));
        }
        // SAFETY: live device returns its owned immediate context.
        let context=unsafe{graphics.device.GetImmediateContext()?};
        let multithread:windows::Win32::Graphics::Direct3D11::ID3D11Multithread=context.cast()?;
        // SAFETY: enable serialization for the WGC worker and our D3D context.
        unsafe{multithread.SetMultithreadProtected(true);}
        let dxgi:IDXGIDevice=graphics.device.cast()?;
        // SAFETY: live owned D3D/DXGI device, no raw borrowed pointer.
        let device:IDirect3DDevice=unsafe{CreateDirect3D11DeviceFromDXGIDevice(&dxgi)?}.cast()?;
        let pool=Direct3D11CaptureFramePool::CreateFreeThreaded(&device,DirectXPixelFormat::B8G8R8A8UIntNormalized,2,size)?;
        let session=pool.CreateCaptureSession(&item)?;
        if let Some(fps) = output_fps {
            // WinRT can lack this optional property on older Windows builds.
            let _ = capture_pacing::apply(&session, fps);
        }
        let closed=std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let flag=closed.clone();
        let close_token=item.Closed(&windows::Foundation::TypedEventHandler::<GraphicsCaptureItem,windows::core::IInspectable>::new(move|_,_|{
            flag.store(true,std::sync::atomic::Ordering::Release);Ok(())
        }))?;
        let capture=Self{session,pool,item,device,context,graphics,size:(size.Width,size.Height),cached:None,closed,close_token,_apartment:apartment};
        capture.session.StartCapture()?;
        Ok(capture)
    }
    fn discard_closed_frame(&mut self) -> Result<()> {
        if capture_lifecycle::purge_if_closed(&self.closed, &mut self.cached) {
            Err(Error::from_hresult(E_FAIL))
        } else {
            Ok(())
        }
    }
    pub fn latest_gpu_nv12(&mut self) -> Result<crate::gpu_video::Nv12Surface> {
        self.discard_closed_frame()?;
        let source = self.cached.as_ref().ok_or_else(|| Error::from_hresult(E_POINTER))?;
        let converted = crate::gpu_video::convert(&self.graphics.device, &self.context, source);
        // A close notification can arrive during GPU conversion.
        self.discard_closed_frame()?;
        converted
    }
    /// Nonblocking poll. On resize, recreate the frame pool and discard the
    /// transition frame. No underlying frame-pool texture escapes its guard.
    pub fn next_frame(&mut self) -> Result<Option<&BgraTexture>> {
        let polled = self.poll_frame();
        if capture_lifecycle::finish_poll(polled, &mut self.cached)? {
            Ok(self.cached.as_ref())
        } else {
            Ok(None)
        }
    }

    fn poll_frame(&mut self) -> Result<bool> {
        self.discard_closed_frame()?;
        // Inspired by the pending-frame fix in jonathanmanchego/midulive
        // (windows-port). In our polling model, consume a bounded burst and
        // keep the newest available frame rather than lagging behind the pool.
        // Never discard the final update merely because no later frame arrives.
        let mut latest=None;
        for _ in 0..4{
            match self.pool.TryGetNextFrame(){
                Ok(frame)=>latest=Some(FrameGuard(frame)),
                Err(e) if e.code()==E_POINTER=>break,
                Err(e)=>return Err(e),
            }
        }
        self.discard_closed_frame()?;
        let Some(frame)=latest else{return Ok(false)};
        let size=frame.0.ContentSize()?;
        // An empty delivered frame differs from an empty poll: cannot reuse
        // pixels from the previous size until valid content returns.
        if capture_lifecycle::purge_if_empty_content(size.Width, size.Height, &mut self.cached) {
            return Ok(false);
        }
        // Reject an unsupported positive resize before WGC reallocates.
        // finish_poll will clear the previously cached window on this error.
        if !capture_lifecycle::bounded_capture_extent(size.Width, size.Height, MAX_BGRA_DIMENSION) {
            return Err(Error::from_hresult(E_INVALIDARG));
        }
        if (size.Width,size.Height)!=self.size{
            drop(frame);
            self.cached=None;
            self.pool.Recreate(&self.device,DirectXPixelFormat::B8G8R8A8UIntNormalized,2,size)?;
            self.size=(size.Width,size.Height);
            return Ok(false)
        }
        let access:IDirect3DDxgiInterfaceAccess=frame.0.Surface()?.cast()?;
        // SAFETY: surface is alive until FrameGuard closes it.
        let source:ID3D11Texture2D=unsafe{access.GetInterface()?};
        let mut desc=D3D11_TEXTURE2D_DESC::default();
        // SAFETY: valid descriptor output and owned source.
        unsafe{source.GetDesc(&mut desc)};
        if desc.Format!=DXGI_FORMAT_B8G8R8A8_UNORM||desc.Width<size.Width as u32||desc.Height<size.Height as u32||desc.MipLevels!=1||desc.ArraySize!=1||desc.SampleDesc.Count!=1||desc.SampleDesc.Quality!=0{
            return Err(Error::from_hresult(E_INVALIDARG))
        }
        if self.cached.is_none(){self.cached=Some(self.graphics.create_bgra_texture(size.Width as u32,size.Height as u32)?)}
        let target=self.cached.as_ref().ok_or_else(||Error::from_hresult(E_POINTER))?;
        // Copy only the valid content rectangle. The underlying pool texture
        // may be larger and contain undefined pixels outside ContentSize.
        let region=D3D11_BOX{left:0,top:0,front:0,right:size.Width as u32,bottom:size.Height as u32,back:1};
        // SAFETY: validated same-device compatible textures; source rectangle
        // fits both resources and subresource zero is in bounds.
        unsafe{self.context.CopySubresourceRegion(&target.texture,0,0,0,0,&source,0,Some(&region));self.graphics.device.GetDeviceRemovedReason()?;}
        drop(frame);
        self.discard_closed_frame()?;
        Ok(true)
    }
}
impl Drop for WindowCapture{
    fn drop(&mut self){let _=self.item.RemoveClosed(self.close_token);let _=self.session.Close();let _=self.pool.Close();}
}
