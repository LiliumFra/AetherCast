// SPDX-License-Identifier: GPL-3.0-only
//! Cancellable monitor recording worker. No COM interfaces cross threads.
use crate::{audio::{AudioEndpoint,endpoints},graphics::{DesktopCapture,DisplayInfo,displays},live_mix::{LiveMixer,MixStats},recording::{AudioSettings,Mp4Recorder,VideoSettings}};
use std::{path::PathBuf,sync::{Arc,atomic::{AtomicBool,AtomicU64,Ordering}},thread::{self,JoinHandle},time::{Duration,Instant,SystemTime,UNIX_EPOCH}};

#[derive(Debug)]
pub enum Outcome{Saved{path:PathBuf,frames:u64,stopped:bool,audio_frames:u64,mix_stats:Option<MixStats>},CancelledBeforeStart}
#[derive(Debug)]
pub struct Failure{pub message:String,pub partial:Option<PathBuf>}
type Result<T>=std::result::Result<T,Failure>;
fn failure(e:impl std::fmt::Display)->Failure{Failure{message:e.to_string(),partial:None}}
#[derive(Clone,Debug)]
pub struct RecordingOptions{
    pub seconds:u32,
    pub fps:u32,
    pub bitrate:u32,
    pub audio:Vec<(AudioEndpoint,u16)>,
}
impl Default for RecordingOptions{
    fn default()->Self{Self{seconds:10,fps:30,bitrate:6_000_000,audio:Vec::new()}}
}
impl RecordingOptions{
    fn validate(&self)->Result<()>{
        if !(1..=60).contains(&self.seconds)||![24,30,60].contains(&self.fps)||
            !(1_000_000..=20_000_000).contains(&self.bitrate)||self.audio.len()>8{
            return Err(failure("invalid recording parameters"))
        }
        for (i,(endpoint,gain)) in self.audio.iter().enumerate(){
            if endpoint.id.is_empty()||endpoint.id.contains('\0')||*gain>4000||self.audio[..i].iter().any(|(e,_)|e.id==endpoint.id){
                return Err(failure("invalid or duplicate audio endpoint"))
            }
        }
        Ok(())
    }
    fn frame_limit(&self)->u64{u64::from(self.seconds)*u64::from(self.fps)}
}
/// Number of PCM frames corresponding to the submitted video duration.
fn audio_limit(video_frames:u64,fps:u32)->u64{
    video_frames*48_000/u64::from(fps)
}
pub struct RecordingJob{
    cancel:Arc<AtomicBool>,
    frames:Arc<AtomicU64>,
    worker:Option<JoinHandle<Result<Outcome>>>,
}
impl RecordingJob{
    /// Caller must select a monitor and an existing output directory.
    /// Video-only compatibility constructor; no networking.
    pub fn start(selected:DisplayInfo,directory:PathBuf,seconds:u32)->Result<Self>{
        Self::start_with_options(selected,directory,RecordingOptions{seconds,..Default::default()})
    }
    pub fn start_with_options(selected:DisplayInfo,directory:PathBuf,options:RecordingOptions)->Result<Self>{
        options.validate()?;
        if selected.rotation!=1{return Err(failure("requires nonrotated SDR display"))}
        let cancel=Arc::new(AtomicBool::new(false));
        let frames=Arc::new(AtomicU64::new(0));
        let stop=cancel.clone();let progress=frames.clone();
        let worker=thread::Builder::new().name("aethercast-record".into()).spawn(move||
            record(selected,directory,options,&stop,&progress)).map_err(failure)?;
        Ok(Self{cancel,frames,worker:Some(worker)})
    }
    pub fn stop(&self){self.cancel.store(true,Ordering::Release);}
    pub fn frames(&self)->u64{self.frames.load(Ordering::Acquire)}
    /// Only join an already finished worker, so the UI never waits on a driver.
    pub fn poll(&mut self)->Option<Result<Outcome>>{
        if !self.worker.as_ref().is_some_and(|w|w.is_finished()){return None}
        let worker=self.worker.take()?;
        Some(worker.join().unwrap_or_else(|_|Err(failure("recording worker panicked; inspect output folder"))))
    }
}
impl Drop for RecordingJob{
    fn drop(&mut self){self.stop();}
}
fn record(selected:DisplayInfo,directory:PathBuf,options:RecordingOptions,stop:&AtomicBool,progress:&AtomicU64)->Result<Outcome>{
    let directory=directory.canonicalize().map_err(failure)?;
    if !directory.is_dir(){return Err(failure("output directory is not a directory"))}
    if stop.load(Ordering::Acquire){return Ok(Outcome::CancelledBeforeStart)}
    // Revalidate the whole descriptor, not just a potentially reused index.
    if !displays().map_err(failure)?.contains(&selected){return Err(failure("monitor configuration changed; refresh devices"))}
    let mut capture=DesktopCapture::open(&selected).map_err(failure)?;
    let until=Instant::now()+Duration::from_secs(5);
    loop{
        if stop.load(Ordering::Acquire){return Ok(Outcome::CancelledBeforeStart)}
        if capture.next_frame(100).map_err(failure)?.is_some(){break}
        if Instant::now()>=until{return Err(failure("no initial desktop frame"))}
    }
    let mut frame=Vec::new();
    let (width,height)=capture.read_latest_nv12(&mut frame).map_err(failure)?;
    let settings=VideoSettings{width,height,fps:options.fps,bitrate:options.bitrate,allow_hardware:false};
    settings.frame_bytes().map_err(failure)?;
    let mut mixer=if options.audio.is_empty(){None}else{
        let current=endpoints().map_err(failure)?;
        if options.audio.iter().any(|(e,_)|!current.contains(e)){return Err(failure("audio device changed; refresh devices"))}
        Some(LiveMixer::open(&options.audio,100).map_err(failure)?)
    };
    if stop.load(Ordering::Acquire){return Ok(Outcome::CancelledBeforeStart)}
    // Atomic directory creation separates each session and never replaces
    // an existing recording. No deletion of arbitrary caller files.
    let stamp=SystemTime::now().duration_since(UNIX_EPOCH).map_err(failure)?.as_nanos();
    let session=directory.join(format!("AetherCast-{}-{stamp}",std::process::id()));
    std::fs::create_dir(&session).map_err(failure)?;
    let path=session.join("recording.mp4");
    let result=(||->std::result::Result<Outcome,Box<dyn std::error::Error>>{
        let audio=mixer.as_ref().map(|_|AudioSettings{sample_rate:48_000,channels:2,bytes_per_second:16_000});
        let mut writer=Mp4Recorder::create_with_audio(&path,settings,audio)?;
        if let Some(mixer)=mixer.as_mut(){mixer.restart_timeline()?;}
        let start=Instant::now();
        let mut written=0;
        let mut pcm=Vec::new();
        let mut lagged=false;
        for index in 0..options.frame_limit(){
            if index>0&&stop.load(Ordering::Acquire){break}
            let tick=start+Duration::from_nanos(index*1_000_000_000/u64::from(options.fps));
            if let Some(wait)=tick.checked_duration_since(Instant::now()){thread::sleep(wait)}
            if index>0&&stop.load(Ordering::Acquire){break}
            if index>0&&capture.next_frame(0)?.is_some()&&capture.read_latest_nv12(&mut frame)?!=(width,height){
                return Err("monitor size changed; incomplete file may remain".into())
            }
            writer.write_nv12(&frame)?;
            written+=1;progress.store(written,Ordering::Release);
            if let Some(mixer)=mixer.as_mut(){
                if mixer.poll(audio_limit(written,options.fps),&mut pcm)?>0{writer.write_pcm16(&pcm)?;}
            }
            if Instant::now().saturating_duration_since(tick)>Duration::from_secs(2){
                lagged=true;break
            }
        }
        // Drain the delayed mixer to exactly the duration of submitted video,
        // including an early stop. Wait at most 500 ms for the tail; do not
        // silently finalize a shorter audio timeline as a successful result.
        let mut mix_stats=None;
        if let Some(mixer)=mixer.as_mut(){
            let target=audio_limit(written,options.fps);
            let deadline=Instant::now()+Duration::from_millis(500);
            while writer.audio_frames_written()<target{
                if Instant::now()>=deadline{
                    // Try to salvage the already-written tracks without
                    // reporting successful completion of the requested job.
                    writer.finish()?;
                    return Err("audio tail deadline exceeded; partial recording finalized".into())
                }
                if mixer.poll(target,&mut pcm)?>0{writer.write_pcm16(&pcm)?;}
                else{thread::sleep(Duration::from_millis(5))}
            }
            mix_stats=Some(mixer.stats());
        }
        let audio_frames=writer.audio_frames_written();
        writer.finish()?;
        if lagged{return Err("encoder fell behind; partial recording finalized".into())}
        Ok(Outcome::Saved{path:path.clone(),frames:written,stopped:written<options.frame_limit(),audio_frames,mix_stats})
    })();
    result.map_err(|e|Failure{message:e.to_string(),partial:Some(path)})
}

#[cfg(test)]
mod tests{
    use super::*;
    fn display(rotation:i32)->DisplayInfo{
        DisplayInfo{adapter_luid:0,output_index:0,name:"test".into(),desktop_bounds:(0,0,320,240),rotation}
    }
    #[test]
    fn rejects_invalid_duration_and_rotation_before_spawning(){
        assert!(RecordingJob::start(display(1),PathBuf::new(),0).is_err());
        assert!(RecordingJob::start(display(1),PathBuf::new(),61).is_err());
        assert!(RecordingJob::start(display(2),PathBuf::new(),10).is_err());
        let endpoint=AudioEndpoint{id:"test".into(),kind:crate::audio::CaptureKind::Microphone};
        for options in [
            RecordingOptions{fps:0,..Default::default()},
            RecordingOptions{bitrate:0,..Default::default()},
            RecordingOptions{audio:vec![(endpoint.clone(),1000),(endpoint.clone(),500)],..Default::default()},
            RecordingOptions{audio:vec![(endpoint,4001)],..Default::default()},
        ]{assert!(RecordingJob::start_with_options(display(1),PathBuf::new(),options).is_err());}
        for fps in [24,30,60]{assert_eq!(audio_limit(u64::from(fps)*10,fps),480_000);assert_eq!(audio_limit(1,fps),48_000/u64::from(fps));}
    }
    #[test]
    fn pre_cancelled_job_never_opens_capture_or_creates_output(){
        let stamp=SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let dir=std::env::temp_dir().join(format!("aethercast-cancel-{}-{stamp}",std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        struct Cleanup(PathBuf);
        impl Drop for Cleanup{fn drop(&mut self){let _=std::fs::remove_dir_all(&self.0);}}
        let _cleanup=Cleanup(dir.clone());
        let cancel=AtomicBool::new(true);let progress=AtomicU64::new(0);
        assert!(matches!(record(display(1),dir.clone(),RecordingOptions::default(),&cancel,&progress),Ok(Outcome::CancelledBeforeStart)));
        assert_eq!(progress.load(Ordering::Acquire),0);
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(),0);
    }
}
