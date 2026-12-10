// SPDX-License-Identifier: GPL-3.0-only
//! Experimental GPUI studio with opt-in audiovisual monitor recording.
#[cfg(windows)]
mod studio {
    use aethercast_windows_platform::{adapters,audio::{named_endpoints,NamedEndpoint},codec_probe::{hardware_encoders,Codec},graphics::{displays,DisplayInfo},video_source::cameras,studio_record::{RecordingJob,RecordingOptions,Outcome}};
    use gpui_kit::*;
    use std::{path::PathBuf,time::Duration};
    actions!(studio, [StopRecording]);
    struct Studio{
        focus:FocusHandle,
        rows:Vec<(String,String)>,
        monitors:Vec<DisplayInfo>,
        selected:Option<usize>,
        audio_devices:Vec<NamedEndpoint>,
        audio_gains:Vec<Option<u16>>,
        options:RecordingOptions,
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
            let mut studio=Self{focus:cx.focus_handle().tab_stop(true),rows:Vec::new(),monitors:Vec::new(),selected:None,audio_devices:Vec::new(),audio_gains:Vec::new(),options:RecordingOptions::default(),loading:false,job:None,stopping:false,frames:0,
                directory:std::env::current_dir().ok(),status:"Select a monitor to record.".into()};
            studio.refresh(cx);studio
        }
        fn inspect()->(Vec<(String,String)>,Vec<DisplayInfo>,Vec<NamedEndpoint>){
            let monitors=displays();
            let audio=named_endpoints();
            let audio_status=match &audio{Ok(items)=>format!("{} detected",items.len()),Err(e)=>format!("Unavailable: {e}")};
            let monitor_status=match &monitors{Ok(items)=>format!("{} detected",items.len()),Err(e)=>format!("Unavailable: {e}")};
            let rows=vec![
                ("Graphics adapters".into(),summarize(adapters())),
                ("Monitors".into(),monitor_status),
                ("Audio endpoints".into(),audio_status),
                ("Cameras".into(),summarize(cameras())),
                ("H.264 hardware registrations".into(),summarize(hardware_encoders(Codec::H264))),
                ("HEVC hardware registrations".into(),summarize(hardware_encoders(Codec::Hevc))),
                ("AV1 hardware registrations".into(),summarize(hardware_encoders(Codec::Av1))),
            ];
            (rows,monitors.unwrap_or_default(),audio.unwrap_or_default())
        }
        fn refresh(&mut self,cx:&mut Context<Self>){
            if self.loading||self.job.is_some(){return}
            self.loading=true;self.selected=None;cx.notify();
            cx.spawn(async move |this,cx|{
                let (rows,monitors,audio)=cx.background_executor().spawn(async{Self::inspect()}).await;
                let _=this.update(cx,|studio,cx|{studio.rows=rows;studio.monitors=monitors;studio.audio_gains=vec![None;audio.len()];studio.audio_devices=audio;studio.loading=false;cx.notify();});
            }).detach();
        }
        fn start(&mut self,cx:&mut Context<Self>){
            if self.loading||self.job.is_some(){return}
            let Some(monitor)=self.selected.and_then(|i|self.monitors.get(i)).cloned()else{return};
            let Some(directory)=self.directory.clone()else{self.status="Output directory unavailable.".into();cx.notify();return};
            let mut options=self.options.clone();
            options.audio=self.audio_devices.iter().zip(&self.audio_gains).filter_map(|(device,gain)|gain.map(|g|(device.endpoint.clone(),g))).collect();
            if options.audio.len()>8{self.status="Select at most eight audio sources.".into();cx.notify();return}
            let audio_count=options.audio.len();
            match RecordingJob::start_with_options(monitor,directory,options){
                Ok(job)=>{self.job=Some(job);self.stopping=false;self.frames=0;self.status=format!("Recording selected monitor with {audio_count} audio source(s)…");}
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
                                Ok(Outcome::Saved{path,frames,stopped,audio_frames,mix_stats})=>format!("{}: {frames} video frames, {audio_frames} audio frames → {}{}",if stopped{"Stopped and saved"}else{"Saved"},path.display(),mix_stats.map(|s|format!("; missing timestamps: {}, discontinuities: {}, missing source frames: {}",s.missing_timestamps,s.discontinuities,s.missing_source_frames)).unwrap_or_default()),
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
            let enabled=!self.loading&&!running&&self.selected.and_then(|i|self.monitors.get(i)).is_some_and(|m|m.rotation==1)&&self.directory.is_some()&&self.audio_gains.iter().filter(|g|g.is_some()).count()<=8;
            let folder=self.directory.as_ref().map(|p|p.display().to_string()).unwrap_or_else(||"Unavailable".into());
            div().size_full().track_focus(&self.focus).key_context("AetherCastStudio")
                .on_action(cx.listener(|this,_:&StopRecording,_,cx|this.stop(cx)))
                .bg(rgb(0x111827)).text_color(rgb(0xf8fafc)).p_6().flex().flex_col().gap_3()
                .child(div().text_xl().child("AetherCast · Windows studio preview"))
                .child(div().text_sm().text_color(rgb(0x9ca3af)).child("Local recording. Audio off by default. Full-monitor capture may include private notifications; enable Windows Do not disturb before recording. No networking."))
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
                .child(div().text_sm().child("Audio sources · optional · 48 kHz mono/stereo"))
                .child(div().id("audio-list").max_h(px(128.)).overflow_y_scroll().flex().flex_col().gap_1()
                    .children(self.audio_devices.iter().enumerate().map(|(i,device)|{
                        let gain=self.audio_gains[i];
                        div().flex().items_center().gap_2()
                            .child(div().id(("audio-toggle",i)).flex_1().rounded_md().p_2()
                                .bg(rgb(if gain.is_some(){0x2563eb}else{0x1f2937}))
                                .child(format!("{} · {:?} · {}",device.name,device.endpoint.kind,if gain.is_some(){"On"}else{"Off"}))
                                .on_click(cx.listener(move|this,_,_,cx|{
                                    if this.job.is_none()&&!this.loading{
                                        let selected=this.audio_gains.iter().filter(|g|g.is_some()).count();
                                        if let Some(g)=this.audio_gains.get_mut(i){
                                            if g.is_some(){*g=None}else if selected<8{*g=Some(1000)}
                                        }
                                        cx.notify()
                                    }
                                })))
                            .child(div().id(("audio-gain",i)).rounded_md().p_2().bg(rgb(0x374151))
                                .child(gain.map_or("—".into(),|g|format!("{}%",g/10)))
                                .on_click(cx.listener(move|this,_,_,cx|{
                                    if this.job.is_none()&&!this.loading{
                                        if let Some(Some(g))=this.audio_gains.get_mut(i){
                                            *g=match *g{0=>500,500=>1000,1000=>1500,1500=>2000,_=>0};
                                            cx.notify()
                                        }
                                    }
                                })))
                    })))
                .child(div().flex().gap_2()
                    .child(div().id("duration").rounded_md().p_2().bg(rgb(0x374151)).child(format!("Duration: {} s",self.options.seconds))
                        .on_click(cx.listener(|this,_,_,cx|{if this.job.is_none(){this.options.seconds=match this.options.seconds{10=>30,30=>60,_=>10};cx.notify()}})))
                    .child(div().id("fps").rounded_md().p_2().bg(rgb(0x374151)).child(format!("{} FPS",self.options.fps))
                        .on_click(cx.listener(|this,_,_,cx|{if this.job.is_none(){this.options.fps=match this.options.fps{24=>30,30=>60,_=>24};cx.notify()}})))
                    .child(div().id("bitrate").rounded_md().p_2().bg(rgb(0x374151)).child(format!("{} Mb/s",self.options.bitrate/1_000_000))
                        .on_click(cx.listener(|this,_,_,cx|{if this.job.is_none(){this.options.bitrate=match this.options.bitrate{3_000_000=>6_000_000,6_000_000=>12_000_000,_=>3_000_000};cx.notify()}}))))
                .child(div().text_sm().child(format!("Output folder: {folder}")))
                .child(div().flex().gap_2()
                    .child(div().id("start-record").rounded_md().px_3().py_2().bg(rgb(if enabled{0x2563eb}else{0x374151}))
                        .child(format!("Record {} seconds",self.options.seconds)).on_click(cx.listener(|this,_,_,cx|this.start(cx))))
                    .child(div().id("stop-record").rounded_md().px_3().py_2().bg(rgb(if running&&!self.stopping{0xb91c1c}else{0x374151}))
                        .child("Stop and save (Ctrl+Shift+R)").on_click(cx.listener(|this,_,_,cx|this.stop(cx)))))
                .child(div().text_sm().child(format!("{} / {} frames · {}",self.frames,u64::from(self.options.seconds)*u64::from(self.options.fps),self.status)))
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
            cx.bind_keys([KeyBinding::new("ctrl-shift-r",StopRecording,Some("AetherCastStudio"))]);
            let bounds=Bounds::centered(None,size(px(960.),px(860.)),cx);
            let result=gpui_kit::open_window(WindowOptions{
                window_bounds:Some(WindowBounds::Windowed(bounds)),
                window_min_size:Some(size(px(720.),px(740.))),
                ..Default::default()
            },cx,|window,cx|cx.new(|cx|{
                let weak=cx.weak_entity();
                window.on_window_should_close(cx,move|_,cx|{
                    weak.update(cx,|studio,cx|{
                        if studio.job.is_some(){studio.stop(cx);false}else{true}
                    }).unwrap_or(true)
                });
                let studio=Studio::new(cx);
                studio.focus.focus(window,cx);
                studio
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
