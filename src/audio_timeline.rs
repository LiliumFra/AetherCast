// SPDX-License-Identifier: GPL-3.0-only
//! Shared, bounded QPC-to-PCM timeline arithmetic for recording and publishing.

#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub struct PacketSpan {
    /// First frame on the output timeline (pad up to this frame).
    pub begin:u64,
    /// Number of frames to skip from the original packet.
    pub skip:u32,
    /// Number of frames to copy from the original packet.
    pub frames:u32,
}

/// Trim samples before the session origin, after the configured limit, or
/// already emitted. Invalid rates/timelines yield no span.
pub fn packet_span(
    origin_100ns:u64, timestamp_100ns:u64, rate:u32,
    packet_frames:u32, written:u64, limit:u64,
)->Option<PacketSpan>{
    if rate==0||written>=limit||packet_frames==0{return None}
    let position=((i128::from(timestamp_100ns)-i128::from(origin_100ns))*i128::from(rate))
        .div_euclid(10_000_000);
    let begin=position.max(i128::from(written)).max(0);
    let end=(position+i128::from(packet_frames)).min(i128::from(limit));
    if end<=begin{return None}
    Some(PacketSpan{
        begin:u64::try_from(begin).ok()?,
        skip:u32::try_from(begin-position).ok()?,
        frames:u32::try_from(end-begin).ok()?,
    })
}

#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn trim_preroll_overlap_and_tail_without_wrapping(){
        let origin=10_000_000;
        assert_eq!(packet_span(origin,origin-100_000,48_000,960,0,48_000),
            Some(PacketSpan{begin:0,skip:480,frames:480}));
        assert_eq!(packet_span(origin,origin+100_000,48_000,960,720,48_000),
            Some(PacketSpan{begin:720,skip:240,frames:720}));
        assert_eq!(packet_span(origin,origin+9_900_000,48_000,960,0,48_000),
            Some(PacketSpan{begin:47_520,skip:0,frames:480}));
        assert_eq!(packet_span(origin,origin-100_000,48_000,480,0,48_000),None);
        assert_eq!(packet_span(origin,origin,48_000,100,100,48_000),None);
        assert_eq!(packet_span(origin,u64::MAX,48_000,100,0,48_000),None);
        assert_eq!(packet_span(origin,origin,0,100,0,48_000),None);
    }
}
