// SPDX-License-Identifier: GPL-3.0-only
//! Experimental GPUI studio with opt-in video-only monitor recording.
#[cfg(windows)]
mod studio {
    use aethercast_windows_platform::{adapters,audio::endpoints,codec_probe::{hardware_encoders,Codec},graphics::{displays,DisplayInfo},video_source::cameras,studio_record::{RecordingJob,Outcome}};
    use gpui_kit::*;
    use std::{path::PathBuf,time::Duration};
    struct Studio{
        rows:Vec<(String,String)>,
        monitors:Vec<DisplayInfo>,
        selected:Option<usize>,
        loading:bool,
        job:Option<RecordingJob>,
        stopping:bool,
        frames:u64,
        directory:Option<PathBuf>,
        status:String,
    }
    fn summarize<T,E:std::fmt::Display>(result:std::result::Result<Vec<T>,E>)->String{
        match result{Ok(items)=>format!("{} detected",items.len()),Err(e)=>format!("Unavailable: {e}")}
    }
    impl Studio{
        fn new(cx:&mut Context<Self>)->Self{
            let mut studio=Self{rows:Vec::new(),monitors:Vec::new(),selected:None,loading:false,job:None,stopping:false,frames:0,
                directory:std::env::current_dir().ok(),status:"Select a monitor to record.".into()};
            studio.refresh(cx);studio
        }
        fn inspect()->(Vec<(String,String)>,Vec<DisplayInfo>){
            let monitors=displays();
            let monitor_status=match &monitors{Ok(items)=>format!("{} detected",items.len()),Err(e)=>format!("Unavailable: {e}")};
            let rows=vec![
                ("Graphics adapters".into(),summarize(adapters())),
                ("Monitors".into(),monitor_status),
                ("Audio endpoints".into(),summarize(endpoints())),
                ("Cameras".into(),summarize(cameras())),
                ("H.264 hardware registrations".into(),summarize(hardware_encoders(Codec::H264))),
                ("HEVC hardware registrations".into(),summarize(hardware_encoders(Codec::Hevc))),
                ("AV1 hardware registrations".into(),summarize(hardware_encoders(Codec::Av1))),
            ];
            (rows,monitors.unwrap_or_default())
        }
        fn refresh(&mut self,cx:&mut Context<Self>){
            if self.loading||self.job.is_some(){return}
            self.loading=true;self.selected=None;cx.notify();
            cx.spawn(async move |this,cx|{
                let (rows,monitors)=cx.background_executor().spawn(async{Self::inspect()}).await;
                let _=this.update(cx,|studio,cx|{studio.rows=rows;studio.monitors=monitors;studio.loading=false;cx.notify();});
            }).detach();
        }
        fn start(&mut self,cx:&mut Context<Self>){
            if self.loading||self.job.is_some(){return}
            let Some(monitor)=self.selected.and_then(|i|self.monitors.get(i)).cloned()else{return};
            let Some(directory)=self.directory.clone()else{self.status="Output directory unavailable.".into();cx.notify();return};
            match RecordingJob::start(monitor,directory,10){
                Ok(job)=>{self.job=Some(job);self.stopping=false;self.frames=0;self.status="Recording selected monitor (video only)…".into();}
                Err(e)=>{self.status=format!("Could not start: {}",e.message);cx.notify();return}
            }
            cx.notify();
            cx.spawn(async move |this,cx|{
                loop{
                    cx.background_executor().timer(Duration::from_millis(100)).await;
                    match this.update(cx,|studio,cx|{
                        let Some(job)=studio.job.as_mut()else{return false};
                        studio.frames=job.frames();
                        if let Some(result)=job.poll(){
                            studio.job=None;studio.stopping=false;
                            studio.status=match result{
                                Ok(Outcome::Saved{path,frames,stopped})=>format!("{}: {frames} frames → {}",if stopped{"Stopped and saved"}else{"Saved"},path.display()),
                                Ok(Outcome::CancelledBeforeStart)=>"Cancelled before creating a recording.".into(),
                                Err(e)=>format!("Failed: {}{}",e.message,e.partial.map(|p|format!("; inspect {}",p.display())).unwrap_or_default()),
                            };
                        }
                        cx.notify();studio.job.is_some()
                    }){Ok(true)=>{},_=>break}
                }
            }).detach();
        }
        fn stop(&mut self,cx:&mut Context<Self>){
            if let Some(job)=&self.job{job.stop();self.stopping=true;self.status="Stopping; finalizing MP4…".into();cx.notify();}
        }
    }
    impl Render for Studio{
        fn render(&mut self,_window:&mut Window,cx:&mut Context<Self>)->impl IntoElement{
            let running=self.job.is_some();
            let enabled=!self.loading&&!running&&self.selected.and_then(|i|self.monitors.get(i)).is_some_and(|m|m.rotation==1)&&self.directory.is_some();
            let folder=self.directory.as_ref().map(|p|p.display().to_string()).unwrap_or_else(||"Unavailable".into());
            div().size_full().bg(rgb(0x111827)).text_color(rgb(0xf8fafc)).p_6().flex().flex_col().gap_3()
                .child(div().text_xl().child("AetherCast · Windows studio preview"))
                .child(div().text_sm().text_color(rgb(0x9ca3af)).child("Local video-only recording. Select an SDR monitor and explicitly start. No network or microphone."))
                .child(div().id("refresh-devices").cursor_pointer().bg(rgb(0x1f2937)).rounded_md().px_3().py_2()
                    .child(if self.loading{"Inspecting devices…"}else{"Refresh device list"})
                    .on_click(cx.listener(|this,_,_,cx|this.refresh(cx))))
                .child(div().id("monitor-list").max_h(px(140.)).overflow_y_scroll().flex().flex_col().gap_1()
                    .children(self.monitors.iter().enumerate().map(|(i,m)|{
                        let label=format!("{} · {}×{}{}",m.name,
                            i64::from(m.desktop_bounds.2)-i64::from(m.desktop_bounds.0),
                            i64::from(m.desktop_bounds.3)-i64::from(m.desktop_bounds.1),
                            if m.rotation!=1{" · unsupported rotation"}else{""});
                        div().id(("monitor",i)).cursor_pointer().rounded_md().p_2()
                            .bg(rgb(if self.selected==Some(i){0x2563eb}else{0x1f2937})).child(label)
                            .on_click(cx.listener(move|this,_,_,cx|{
                                if this.job.is_none()&&!this.loading{this.selected=Some(i);cx.notify()}
                            }))
                    })))
                .child(div().text_sm().child(format!("Output folder: {folder}")))
                .child(div().flex().gap_2()
                    .child(div().id("start-record").rounded_md().px_3().py_2().bg(rgb(if enabled{0x2563eb}else{0x374151}))
                        .child("Record 10 seconds").on_click(cx.listener(|this,_,_,cx|this.start(cx))))
                    .child(div().id("stop-record").rounded_md().px_3().py_2().bg(rgb(if running&&!self.stopping{0xb91c1c}else{0x374151}))
                        .child("Stop and save").on_click(cx.listener(|this,_,_,cx|this.stop(cx)))))
                .child(div().text_sm().child(format!("{} / 300 frames · {}",self.frames,self.status)))
                .child(div().text_sm().text_color(rgb(0x9ca3af)).child("Closing during capture requests Stop and save; close again after finalization. Forced process termination can leave an incomplete file."))
                .child(div().id("capabilities").flex_1().overflow_y_scroll().flex().flex_col().gap_1()
                    .children(self.rows.iter().map(|(label,value)|div().w_full().flex().justify_between().gap_4().bg(rgb(0x1f2937)).rounded_md().p_2()
                        .child(label.clone()).child(div().text_color(rgb(0x93c5fd)).child(value.clone())))))
                .child(div().text_sm().text_color(rgb(0x9ca3af)).child("Registration is not proof of hardware encoding. Based on Midulive by midudev."))
        }
    }
    pub fn run(){
        gpui_kit::application().with_quit_mode(QuitMode::LastWindowClosed).run(|cx:&mut App|{
            gpui_kit::init(cx);
            let bounds=Bounds::centered(None,size(px(900.),px(750.)),cx);
            let result=gpui_kit::open_window(WindowOptions{
                window_bounds:Some(WindowBounds::Windowed(bounds)),
                window_min_size:Some(size(px(680.),px(620.))),
                ..Default::default()
            },cx,|window,cx|cx.new(|cx|{
                let weak=cx.weak_entity();
                window.on_window_should_close(cx,move|_,cx|{
                    weak.update(cx,|studio,cx|{
                        if studio.job.is_some(){studio.stop(cx);false}else{true}
                    }).unwrap_or(true)
                });
                Studio::new(cx)
            }));
            if let Err(error)=result{eprintln!("Could not open studio preview: {error}");cx.quit();return}
            cx.activate(true);
        });
    }
}
#[cfg(windows)]
fn main(){studio::run();}
#[cfg(not(windows))]
fn main(){eprintln!("Windows required");std::process::exit(1);}
