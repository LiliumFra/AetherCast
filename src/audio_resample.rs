// SPDX-License-Identifier: GPL-3.0-only
//! Stateful linear reference upsampler; not a production bandlimited DSP path.
//! Downsampling is explicitly rejected to avoid introducing aliasing.
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub enum ResampleError { Rate, Limit, Finished }
pub struct Upsampler{
    input_rate:u32,
    output_rate:u32,
    phase:u64,
    previous:Option<[i16;2]>,
    finished:bool,
}
impl Upsampler{
    pub fn new(input_rate:u32,output_rate:u32)->Result<Self,ResampleError>{
        if !(8_000..=48_000).contains(&input_rate)||!(input_rate..=48_000).contains(&output_rate){
            return Err(ResampleError::Rate)
        }
        Ok(Self{input_rate,output_rate,phase:0,previous:None,finished:false})
    }
    /// Appends stereo frames. Fractional phase survives packet boundaries.
    pub fn push(&mut self,input:&[[i16;2]],out:&mut Vec<[i16;2]>)->Result<(),ResampleError>{
        if self.finished{return Err(ResampleError::Finished)}
        if input.len()>48_000{return Err(ResampleError::Limit)}
        for &sample in input{
            if let Some(previous)=self.previous{
                self.interval(previous,sample,out);
            }
            self.previous=Some(sample);
        }
        Ok(())
    }
    fn interval(&mut self,a:[i16;2],b:[i16;2],out:&mut Vec<[i16;2]>){
        let denominator=u64::from(self.output_rate);
        while self.phase<denominator{
            let mut frame=[0;2];
            for c in 0..2{
                let n=i64::from(a[c])*(denominator-self.phase) as i64+i64::from(b[c])*self.phase as i64;
                frame[c]=((n+denominator as i64/2*n.signum())/denominator as i64) as i16;
            }
            out.push(frame);
            self.phase+=u64::from(self.input_rate);
        }
        self.phase-=denominator;
    }
    /// Extend the last sample for its remaining interval, then seal the stream.
    /// Output count is ceil(input_frames * output_rate / input_rate).
    pub fn finish(&mut self,out:&mut Vec<[i16;2]>)->Result<(),ResampleError>{
        if self.finished{return Err(ResampleError::Finished)}
        if let Some(last)=self.previous.take(){self.interval(last,last,out);}
        self.finished=true;
        Ok(())
    }
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn fractional_phase_is_independent_of_packet_boundaries(){
        let input:Vec<_>=(0..441).map(|i|[i as i16,-(i as i16)]).collect();
        let mut a=Upsampler::new(44_100,48_000).unwrap();
        let mut whole=Vec::new();a.push(&input,&mut whole).unwrap();a.finish(&mut whole).unwrap();
        let mut b=Upsampler::new(44_100,48_000).unwrap();
        let mut split=Vec::new();for part in input.chunks(17){b.push(part,&mut split).unwrap()}b.finish(&mut split).unwrap();
        assert_eq!(whole,split);assert_eq!(whole.len(),480);assert_eq!(whole[0],[0,0]);assert_eq!(whole[479],[440,-440]);
        assert!(b.push(&input,&mut split).is_err());
        assert!(Upsampler::new(48_000,44_100).is_err());
    }
}
