// SPDX-License-Identifier: GPL-3.0-only
//! Annex B to AVC configuration and length-prefixed access units for FLV.
//! The encoder uses baseline H.264 (no B-frame reordering).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AvcError {
    Malformed,
    TooLarge,
    MissingParameterSets,
    UnsupportedProfile,
}

fn start_code(bytes: &[u8], from: usize) -> Option<(usize, usize)> {
    for i in from..bytes.len().saturating_sub(2) {
        if bytes[i..].starts_with(&[0, 0, 0, 1]) {
            return Some((i, 4));
        }
        if bytes[i..].starts_with(&[0, 0, 1]) {
            return Some((i, 3));
        }
    }
    None
}
fn nals(bytes: &[u8]) -> Result<Vec<&[u8]>, AvcError> {
    if bytes.len() > 32 * 1024 * 1024 {
        return Err(AvcError::TooLarge);
    }
    let (first, prefix) = start_code(bytes, 0).ok_or(AvcError::Malformed)?;
    if bytes[..first].iter().any(|&b| b != 0) {
        return Err(AvcError::Malformed);
    }
    let mut offset = first + prefix;
    let mut result = Vec::new();
    loop {
        let next = start_code(bytes, offset);
        let mut end = next.map_or(bytes.len(), |x| x.0);
        while end > offset && bytes[end - 1] == 0 {
            end -= 1;
        }
        let nal = bytes
            .get(offset..end)
            .filter(|s| !s.is_empty())
            .ok_or(AvcError::Malformed)?;
        if nal[0] & 0x80 != 0 || nal[0] & 31 == 0 {
            return Err(AvcError::Malformed);
        }
        result.push(nal);
        if result.len() > 4096 {
            return Err(AvcError::TooLarge);
        }
        match next {
            Some((i, p)) => offset = i + p,
            None => break,
        }
    }
    Ok(result)
}

#[derive(Default)]
pub struct AvcPacketizer {
    sps: Option<Vec<u8>>,
    pps: Option<Vec<u8>>,
    sent: Option<Vec<u8>>,
}

pub struct AccessUnit {
    /// AVCDecoderConfigurationRecord (avcC) when configuration changes.
    pub configuration: Option<Vec<u8>>,
    pub data: Vec<u8>,
    pub keyframe: bool,
}
impl AvcPacketizer {
    /// The Microsoft baseline encoder supplies one SPS and PPS in Annex B.
    /// Reject unsupported profiles rather than silently writing incomplete avcC.
    pub fn ingest_header(&mut self, bytes: &[u8]) -> Result<(), AvcError> {
        // An avcC with one SPS and one PPS cannot describe a unit containing
        // different sets of the same kind. Keep the last valid state intact.
        let mut sps = None;
        let mut pps = None;
        for nal in nals(bytes)? {
            let slot = match nal[0] & 31 {
                7 => {
                    if nal.len() < 4 || nal.len() > u16::MAX as usize {
                        return Err(AvcError::Malformed);
                    }
                    if nal[1] != 66 {
                        return Err(AvcError::UnsupportedProfile);
                    }
                    &mut sps
                }
                8 => {
                    if nal.len() < 2 || nal.len() > u16::MAX as usize {
                        return Err(AvcError::Malformed);
                    }
                    &mut pps
                }
                _ => continue,
            };
            if slot.is_some_and(|previous| previous != nal) {
                return Err(AvcError::Malformed);
            }
            *slot = Some(nal);
        }
        if let Some(nal) = sps {
            self.sps = Some(nal.to_vec());
        }
        if let Some(nal) = pps {
            self.pps = Some(nal.to_vec());
        }
        Ok(())
    }
    fn config(&self) -> Result<Vec<u8>, AvcError> {
        let sps = self.sps.as_ref().ok_or(AvcError::MissingParameterSets)?;
        let pps = self.pps.as_ref().ok_or(AvcError::MissingParameterSets)?;
        let mut out = vec![1, sps[1], sps[2], sps[3], 0xff, 0xe1];
        out.extend_from_slice(&(sps.len() as u16).to_be_bytes());
        out.extend_from_slice(sps);
        out.push(1);
        out.extend_from_slice(&(pps.len() as u16).to_be_bytes());
        out.extend_from_slice(pps);
        Ok(out)
    }
    /// Converts one complete encoded access unit. Parameter sets are moved
    /// into avcC; non-VCL-only packets are not published. Wait for an IDR
    /// before publishing after startup or parameter-set changes.
    pub fn packetize(&mut self, bytes: &[u8]) -> Result<Option<AccessUnit>, AvcError> {
        let units = nals(bytes)?;
        self.ingest_header(bytes)?;
        let keyframe = units.iter().any(|n| n[0] & 31 == 5);
        if !units.iter().any(|n| matches!(n[0] & 31, 1..=5)) {
            return Ok(None);
        }
        let config = self.config()?;
        let changed = self.sent.as_ref() != Some(&config);
        if changed && !keyframe {
            return Ok(None);
        }
        let mut data = Vec::new();
        for n in units {
            if matches!(n[0] & 31, 7 | 8 | 9) {
                continue;
            }
            data.extend_from_slice(&(n.len() as u32).to_be_bytes());
            data.extend_from_slice(n);
        }
        let configuration = changed.then(|| config.clone());
        self.sent = Some(config);
        Ok(Some(AccessUnit {
            configuration,
            data,
            keyframe,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn distinct_sets_in_one_unit_are_rejected_without_changing_active_config() {
        const HEADER: &[u8] = &[0, 0, 1, 0x67, 66, 0, 30, 0x80, 0, 0, 1, 0x68, 0x80];
        const IDR: &[u8] = &[0, 0, 1, 0x65, 0x80];
        let mut packetizer = AvcPacketizer::default();
        packetizer.ingest_header(HEADER).unwrap();
        assert!(
            packetizer
                .packetize(IDR)
                .unwrap()
                .unwrap()
                .configuration
                .is_some()
        );
        for different in [
            &[0, 0, 1, 0x68, 0x81][..],
            &[0, 0, 1, 0x67, 66, 0, 31, 0x80][..],
        ] {
            let conflicting = [HEADER, different, IDR].concat();
            assert!(matches!(
                packetizer.packetize(&conflicting),
                Err(AvcError::Malformed)
            ));
            assert!(
                packetizer
                    .packetize(IDR)
                    .unwrap()
                    .unwrap()
                    .configuration
                    .is_none()
            );
        }
        let repeated = [HEADER, HEADER, IDR].concat();
        let packet = packetizer.packetize(&repeated).unwrap().unwrap();
        assert!(packet.configuration.is_none());
        assert_eq!(packet.data, [0, 0, 0, 2, 0x65, 0x80]);
    }

    #[test]
    fn configuration_and_idr_gate() {
        let mut p = AvcPacketizer::default();
        p.ingest_header(&[0, 0, 0, 1, 0x67, 66, 0, 30, 0x80, 0, 0, 1, 0x68, 0x80])
            .unwrap();
        assert!(p.packetize(&[0, 0, 1, 0x41, 0x80]).unwrap().is_none());
        let idr = p.packetize(&[0, 0, 1, 0x65, 0x80]).unwrap().unwrap();
        assert!(idr.keyframe);
        assert_eq!(
            idr.configuration.unwrap(),
            [
                1, 66, 0, 30, 255, 225, 0, 5, 0x67, 66, 0, 30, 0x80, 1, 0, 2, 0x68, 0x80
            ]
        );
        assert_eq!(idr.data, [0, 0, 0, 2, 0x65, 0x80]);
        let frame = p.packetize(&[0, 0, 0, 1, 0x41, 0x80]).unwrap().unwrap();
        assert!(frame.configuration.is_none() && !frame.keyframe);
        p.ingest_header(&[0, 0, 1, 0x68, 0x81]).unwrap();
        assert!(p.packetize(&[0, 0, 1, 0x41, 0x80]).unwrap().is_none());
        assert!(
            p.packetize(&[0, 0, 1, 0x65, 0x80])
                .unwrap()
                .unwrap()
                .configuration
                .is_some()
        );
        assert_eq!(
            p.ingest_header(&[0, 0, 1, 0x67, 100, 0, 30, 0x80]),
            Err(AvcError::UnsupportedProfile)
        );
        assert!(p.packetize(&[0, 0, 1]).is_err());
    }
}
