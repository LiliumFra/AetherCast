// SPDX-License-Identifier: GPL-3.0-only
//! Bounded RTMP session restart. Recreate the encoders and queue on each
//! connection; never resend partially written packets or stale media.
use std::{error::Error,io,time::{Duration,Instant}};
use crate::{recording::{AudioSettings,VideoSettings},stream::VideoPublisher};
type Result<T> = std::result::Result<T,Box<dyn Error>>;

#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub enum ConnectionState{Waiting,NewSession,Ready,Exhausted}
#[derive(Debug,Clone,Copy)]
pub struct RetryPolicy{pub max_attempts:u8,pub initial_delay:Duration,pub max_delay:Duration}
impl Default for RetryPolicy{
    fn default()->Self{Self{max_attempts:5,initial_delay:Duration::from_millis(500),max_delay:Duration::from_secs(8)}}
}
impl RetryPolicy{
    fn valid(self)->bool{(1..=10).contains(&self.max_attempts)&&self.initial_delay>=Duration::from_millis(100)&&self.max_delay>=self.initial_delay&&self.max_delay<=Duration::from_secs(60)}
    fn delay(self,attempt:u8)->Duration{
        self.initial_delay.saturating_mul(1u32<<u32::from(attempt.saturating_sub(1).min(10))).min(self.max_delay)
    }
}
/// Only typed transient I/O errors are retried. Unknown protocol, credential,
/// invalid configuration and codec errors fail closed.
fn retryable(mut err:&(dyn Error+'static))->bool{
    loop{
        if let Some(io)=err.downcast_ref::<io::Error>(){
            if matches!(io.kind(),io::ErrorKind::ConnectionAborted|io::ErrorKind::ConnectionRefused|io::ErrorKind::ConnectionReset|io::ErrorKind::BrokenPipe|io::ErrorKind::TimedOut|io::ErrorKind::UnexpectedEof|io::ErrorKind::NotConnected|io::ErrorKind::WouldBlock){return true}
        }
        match err.source(){Some(source)=>err=source,None=>return false}
    }
}
pub struct ReconnectingPublisher{
    server:String,key:String,video:VideoSettings,audio:Option<AudioSettings>,
    session:Option<VideoPublisher>,policy:RetryPolicy,attempts:u8,
    due:Instant,healthy_since:Option<Instant>,terminal:bool,
}
impl ReconnectingPublisher{
    pub fn new(server:&str,key:&str,video:VideoSettings,audio:Option<AudioSettings>,policy:RetryPolicy)->Result<Self>{
        if !policy.valid()||server.is_empty()||key.is_empty(){return Err("invalid reconnect configuration".into())}
        video.frame_bytes()?;
        Ok(Self{server:server.into(),key:key.into(),video,audio,session:None,policy,attempts:0,due:Instant::now(),healthy_since:None,terminal:false})
    }
    fn failure(&mut self,error:Box<dyn Error>)->Result<ConnectionState>{
        self.session=None;self.healthy_since=None;
        if !retryable(error.as_ref()){
            self.terminal=true;
            return Err(error)
        }
        self.attempts=self.attempts.saturating_add(1);
        if self.attempts>=self.policy.max_attempts{
            self.terminal=true;return Ok(ConnectionState::Exhausted)
        }
        self.due=Instant::now()+self.policy.delay(self.attempts);
        Ok(ConnectionState::Waiting)
    }
    /// Call regularly from the owner thread. NewSession means the caller must
    /// reset its A/V origin before submitting any samples to the new encoders.
    pub fn poll(&mut self)->Result<ConnectionState>{
        if self.terminal{return Ok(ConnectionState::Exhausted)}
        if self.session.is_some(){return Ok(ConnectionState::Ready)}
        if Instant::now()<self.due{return Ok(ConnectionState::Waiting)}
        match VideoPublisher::connect_with_audio(&self.server,&self.key,self.video,self.audio){
            Ok(session)=>{
                self.session=Some(session);self.healthy_since=Some(Instant::now());
                Ok(ConnectionState::NewSession)
            }
            Err(error)=>self.failure(error),
        }
    }
    /// Publish one fresh video frame and optional aligned audio. If the
    /// connection fails, that tick is discarded, not queued for replay.
    pub fn publish(&mut self,nv12:&[u8],pcm:Option<&[u8]>)->Result<ConnectionState>{
        if self.terminal{return Ok(ConnectionState::Exhausted)}
        let Some(session)=self.session.as_mut() else{return Ok(ConnectionState::Waiting)};
        if self.audio.is_some()!=pcm.is_some(){return Err("audio input does not match session".into())}
        let result=(||{
            session.publish_nv12(nv12)?;
            match (self.audio,pcm){
                (Some(_),Some(data))=>session.publish_pcm16(data)?,
                (None,None)=>{},
                _=>return Err("audio input does not match session".into()),
            }
            Ok(())
        })();
        if let Err(error)=result{return self.failure(error)}
        if self.healthy_since.is_some_and(|t|t.elapsed()>=Duration::from_secs(30)){self.attempts=0;}
        Ok(ConnectionState::Ready)
    }
    pub fn finish(mut self)->Result<()>{
        let session=self.session.take().ok_or("cannot finalize disconnected RTMP session")?;
        session.finish()
    }
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn bounded_backoff_and_error_classification(){
        let p=RetryPolicy::default();assert!(p.valid());
        assert_eq!(p.delay(1),Duration::from_millis(500));
        assert_eq!(p.delay(4),Duration::from_secs(4));
        assert_eq!(p.delay(20),Duration::from_secs(8));
        assert!(retryable(&io::Error::from(io::ErrorKind::ConnectionReset)));
        assert!(!retryable(&io::Error::from(io::ErrorKind::PermissionDenied)));
        assert!(!retryable(&io::Error::from(io::ErrorKind::InvalidInput)));
    }
}
