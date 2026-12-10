// SPDX-License-Identifier: GPL-3.0-only
//! A first GPUI window over the independent Windows backend.
//! Explicitly read-only: no device activation, capture, recording or networking.
#[cfg(windows)]
mod studio {
    use aethercast_windows_platform::{adapters,audio::endpoints,codec_probe::{hardware_encoders,Codec},graphics::displays,video_source::cameras};
    use gpui_kit::*;

    struct Studio {
        rows:Vec<(String,String)>,
    }
    fn summarize<T,E:std::fmt::Display>(result:Result<Vec<T>,E>)->String{
        match result{Ok(items)=>format!("{} detected",items.len()),Err(e)=>format!("Unavailable: {e}")}
    }
    impl Studio {
        fn inspect()->Self{
            let rows=vec![
                ("Graphics adapters".into(),summarize(adapters())),
                ("Monitors".into(),summarize(displays())),
                ("Audio endpoints".into(),summarize(endpoints())),
                ("Cameras".into(),summarize(cameras())),
                ("H.264 hardware registrations".into(),summarize(hardware_encoders(Codec::H264))),
                ("HEVC hardware registrations".into(),summarize(hardware_encoders(Codec::Hevc))),
                ("AV1 hardware registrations".into(),summarize(hardware_encoders(Codec::Av1))),
            ];
            Self{rows}
        }
    }
    impl Render for Studio {
        fn render(&mut self,_window:&mut Window,cx:&mut Context<Self>)->impl IntoElement{
            div().size_full().bg(rgb(0x111827)).text_color(rgb(0xf8fafc)).p_6().flex().flex_col().gap_3()
                .child(div().text_xl().child("AetherCast · Windows studio preview"))
                .child(div().text_sm().text_color(rgb(0x9ca3af)).child("Read-only backend inspection. No capture or stream is started."))
                .child(div().id("refresh-devices").cursor_pointer().bg(rgb(0x2563eb)).rounded_md().px_3().py_2()
                    .child("Refresh device list")
                    .on_click(cx.listener(|this,_,_,cx|{*this=Self::inspect();cx.notify();})))
                .children(self.rows.iter().map(|(label,value)|{
                    div().w_full().flex().flex_row().justify_between().gap_4().bg(rgb(0x1f2937)).rounded_md().p_3()
                        .child(label.clone()).child(div().text_color(rgb(0x93c5fd)).child(value.clone()))
                }))
                .child(div().text_sm().text_color(rgb(0x9ca3af)).child("Registration is not proof of hardware encoding. Based on Midulive by midudev (https://github.com/midudev/midulive)."))
        }
    }
    pub fn run(){
        gpui_kit::application().with_quit_mode(QuitMode::LastWindowClosed).run(|cx:&mut App|{
            gpui_kit::init(cx);
            let bounds=Bounds::centered(None,size(px(800.),px(650.)),cx);
            let result=gpui_kit::open_window(WindowOptions{
                window_bounds:Some(WindowBounds::Windowed(bounds)),
                window_min_size:Some(size(px(640.),px(560.))),
                ..Default::default()
            },cx,|_,cx|cx.new(|_|Studio::inspect()));
            if let Err(error)=result{eprintln!("Could not open studio preview: {error}");cx.quit();return}
            cx.activate(true);
        });
    }
}
#[cfg(windows)]
fn main(){studio::run();}
#[cfg(not(windows))]
fn main(){eprintln!("Windows required");std::process::exit(1);}
