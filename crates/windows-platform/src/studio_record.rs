// SPDX-License-Identifier: GPL-3.0-only
//! Cancellable monitor recording worker. No COM interfaces cross threads.
use crate::{graphics::{DesktopCapture,DisplayInfo,displays},recording::{Mp4Recorder,VideoSettings}};
use std::{path::PathBuf,sync::{Arc,atomic::{AtomicBool,AtomicU64,Ordering}},thread::{self,JoinHandle},time::{Duration,Instant,SystemTime,UNIX_EPOCH}};

#[derive(Debug)]
pub enum Outcome{Saved{path:PathBuf,frames:u64,stopped:bool},CancelledBeforeStart}
#[derive(Debug)]
pub struct Failure{pub message:String,pub partial:Option<PathBuf>}
type Result<T>=std::result::Result<T,Failure>;
fn failure(e:impl std::fmt::Display)->Failure{Failure{message:e.to_string(),partial:None}}
pub struct RecordingJob{
    cancel:Arc<AtomicBool>,
    frames:Arc<AtomicU64>,
    worker:Option<JoinHandle<Result<Outcome>>>,
}
impl RecordingJob{
    /// Caller must select a monitor and an existing output directory.
    /// Recording is video-only, capped at 60 seconds, with no networking.
    pub fn start(selected:DisplayInfo,directory:PathBuf,seconds:u32)->Result<Self>{
        if !(1..=60).contains(&seconds)||selected.rotation!=1{
            return Err(failure("requires nonrotated SDR display and 1–60 seconds"))
        }
        let cancel=Arc::new(AtomicBool::new(false));
        let frames=Arc::new(AtomicU64::new(0));
        let stop=cancel.clone();let progress=frames.clone();
        let worker=thread::Builder::new().name("aethercast-record".into()).spawn(move||
            record(selected,directory,seconds,&stop,&progress)).map_err(failure)?;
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
fn record(selected:DisplayInfo,directory:PathBuf,seconds:u32,stop:&AtomicBool,progress:&AtomicU64)->Result<Outcome>{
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
    let settings=VideoSettings{width,height,fps:30,bitrate:6_000_000,allow_hardware:false};
    if stop.load(Ordering::Acquire){return Ok(Outcome::CancelledBeforeStart)}
    // Atomic directory creation separates each session and never replaces
    // an existing recording. No deletion of arbitrary caller files.
    let stamp=SystemTime::now().duration_since(UNIX_EPOCH).map_err(failure)?.as_nanos();
    let session=directory.join(format!("AetherCast-{}-{stamp}",std::process::id()));
    std::fs::create_dir(&session).map_err(failure)?;
    let path=session.join("recording.mp4");
    let result=(||->std::result::Result<Outcome,Box<dyn std::error::Error>>{
        let mut writer=Mp4Recorder::create(&path,settings)?;
        let start=Instant::now();
        let mut written=0;
        for index in 0..u64::from(seconds)*30{
            if index>0&&stop.load(Ordering::Acquire){break}
            let tick=start+Duration::from_nanos(index*1_000_000_000/30);
            if let Some(wait)=tick.checked_duration_since(Instant::now()){thread::sleep(wait)}
            if index>0&&stop.load(Ordering::Acquire){break}
            if index>0&&capture.next_frame(0)?.is_some()&&capture.read_latest_nv12(&mut frame)?!=(width,height){
                return Err("monitor size changed; incomplete file may remain".into())
            }
            writer.write_nv12(&frame)?;
            written+=1;progress.store(written,Ordering::Release);
            if Instant::now().saturating_duration_since(tick)>Duration::from_secs(2){
                writer.finish()?;
                return Err("encoder fell behind; partial recording finalized".into())
            }
        }
        writer.finish()?;
        Ok(Outcome::Saved{path:path.clone(),frames:written,stopped:written<u64::from(seconds)*30})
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
        assert!(matches!(record(display(1),dir.clone(),10,&cancel,&progress),Ok(Outcome::CancelledBeforeStart)));
        assert_eq!(progress.load(Ordering::Acquire),0);
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(),0);
    }
}
