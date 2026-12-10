// SPDX-License-Identifier: GPL-3.0-only
//! Local visible top-level window discovery. No capture or activation occurs.
use windows::core::Result;
use windows::Win32::Foundation::{HWND,LPARAM,RECT};
use windows::core::BOOL;
use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute,DWMWA_CLOAKED};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows,GetWindowRect,GetWindowTextW,GetWindowThreadProcessId,IsWindowVisible,IsIconic,
};

#[derive(Debug,Clone,PartialEq,Eq)]
pub struct WindowInfo{
    /// Ephemeral HWND value; must be revalidated before any future capture.
    pub handle:usize,
    pub process_id:u32,
    pub title:String,
    pub bounds:(i32,i32,i32,i32),
}

/// Enumerate visible, non-minimized, non-cloaked, titled windows.
/// Titles are local/private metadata; consumers must not upload them.
pub fn windows()->Result<Vec<WindowInfo>>{
    let mut list=Vec::<WindowInfo>::new();
    // SAFETY: EnumWindows invokes the callback synchronously. The vector is
    // live and exclusively borrowed for the full enumeration.
    unsafe{EnumWindows(Some(collect),LPARAM((&mut list as *mut Vec<WindowInfo>) as isize))?};
    Ok(list)
}
unsafe extern "system" fn collect(hwnd:HWND,param:LPARAM)->BOOL{
    // Prevent Rust unwinding across the foreign callback boundary.
    let result=std::panic::catch_unwind(std::panic::AssertUnwindSafe(||{
        // SAFETY: valid HWND supplied by EnumWindows; writable stack outputs.
        unsafe{
            if !IsWindowVisible(hwnd).as_bool()||IsIconic(hwnd).as_bool(){return}
            let mut cloaked=0u32;
            if DwmGetWindowAttribute(hwnd,DWMWA_CLOAKED,(&mut cloaked as *mut u32).cast(),4).is_ok()&&cloaked!=0{return}
            let mut title=[0u16;1024];
            let n=GetWindowTextW(hwnd,&mut title);
            if n<=0{return}
            let mut rect=RECT::default();
            if GetWindowRect(hwnd,&mut rect).is_err()||rect.right<=rect.left||rect.bottom<=rect.top{return}
            let mut process_id=0;
            if GetWindowThreadProcessId(hwnd,Some(&mut process_id))==0{return}
            // Avoid recursive capture of the studio itself.
            if process_id==std::process::id(){return}
            let list=&mut *(param.0 as *mut Vec<WindowInfo>);
            list.push(WindowInfo{handle:hwnd.0 as usize,process_id,title:String::from_utf16_lossy(&title[..n as usize]),bounds:(rect.left,rect.top,rect.right,rect.bottom)});
        }
    }));
    BOOL::from(result.is_ok())
}
