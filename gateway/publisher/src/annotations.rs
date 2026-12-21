use super::{Failure, Result};
use detection_service::wire::{VideoFrame, MAX_VIDEO_BYTES};
use std::collections::VecDeque;
use std::io::Read;

const MAX_PENDING: usize = 32;

#[derive(Default)]
pub struct Pending {
    pictures: VecDeque<(i64, VideoFrame)>,
    previous: Option<(i64, u64, u64, String)>,
}

impl Pending {
    pub fn push(&mut self, pts_ms: i64, json: &[u8], shared_clock: bool) -> Result<()> {
        let pts_ms = pts_ms
            .checked_add(1)
            .filter(|pts| *pts > 0)
            .ok_or(Failure::Media)?;
        let frame = VideoFrame::decode(json).map_err(|_| Failure::Media)?;
        if self.pictures.len() == MAX_PENDING {
            return Err(Failure::Media);
        }
        if let Some((pts, sequence, capture_ms, epoch)) = &self.previous {
            let capture_step = frame.frame_capture_ms.checked_sub(*capture_ms);
            if pts_ms <= *pts
                || frame.frame_sequence <= *sequence
                || &frame.epoch != epoch
                || capture_step.is_none()
                || (shared_clock && capture_step != Some((pts_ms - pts) as u64))
            {
                return Err(Failure::Media);
            }
        }
        self.previous = Some((
            pts_ms,
            frame.frame_sequence,
            frame.frame_capture_ms,
            frame.epoch.clone(),
        ));
        self.pictures.push_back((pts_ms, frame));
        Ok(())
    }

    pub fn take(&mut self, pts_ms: i64) -> Result<Vec<u8>> {
        if self.pictures.front().is_none_or(|(pts, _)| *pts != pts_ms) {
            return Err(Failure::Media);
        }
        let (_, frame) = self.pictures.pop_front().expect("matched picture");
        frame.sei().map_err(|_| Failure::Media)
    }

    pub fn finish(&self) -> Result<()> {
        self.pictures.is_empty().then_some(()).ok_or(Failure::Media)
    }
}

/// Read one bounded record from the full-duplex progress socket. The encoder's
/// packet timestamp must match the independently supplied picture identifier.
pub fn read_picture(input: &mut impl Read, pts_ms: i64, pending: &mut Pending) -> Result<Vec<u8>> {
    let mut header = [0; 12];
    input.read_exact(&mut header).map_err(|_| Failure::Media)?;
    let pts = u64::from_be_bytes(header[..8].try_into().expect("eight bytes"));
    let len = u32::from_be_bytes(header[8..].try_into().expect("four bytes")) as usize;
    if i64::try_from(pts).ok() != Some(pts_ms) || !(1..=MAX_VIDEO_BYTES).contains(&len) {
        return Err(Failure::Media);
    }
    let mut json = [0; MAX_VIDEO_BYTES];
    input
        .read_exact(&mut json[..len])
        .map_err(|_| Failure::Media)?;
    pending.push(
        pts_ms.checked_sub(1).ok_or(Failure::Media)?,
        &json[..len],
        false,
    )?;
    pending.take(pts_ms)
}

/// Offset of the first picture NAL in an explicitly framed Annex-B packet.
pub fn annexb_insertion_point(packet: &[u8]) -> Result<usize> {
    fn start(packet: &[u8], from: usize) -> Option<(usize, usize)> {
        (from..packet.len().saturating_sub(2)).find_map(|at| {
            if packet.get(at..at + 4) == Some(&[0, 0, 0, 1]) {
                Some((at, 4))
            } else if packet.get(at..at + 3) == Some(&[0, 0, 1]) {
                Some((at, 3))
            } else {
                None
            }
        })
    }
    let (mut at, mut prefix) = start(packet, 0)
        .filter(|(at, _)| *at == 0)
        .ok_or(Failure::Media)?;
    loop {
        let kind = packet.get(at + prefix).ok_or(Failure::Media)? & 31;
        if matches!(kind, 1 | 5) {
            return Ok(at);
        }
        if kind == 0 {
            return Err(Failure::Media);
        }
        (at, prefix) = start(packet, at + prefix + 1).ok_or(Failure::Media)?;
    }
}

/// Offset of the first VCL NAL in a four-byte length-prefixed AVC access unit.
pub fn insertion_point(packet: &[u8]) -> Result<usize> {
    let mut offset = 0;
    let mut first_slice = None;
    while offset < packet.len() {
        let header = packet.get(offset..offset + 4).ok_or(Failure::Media)?;
        let length = u32::from_be_bytes(header.try_into().expect("four bytes")) as usize;
        let start = offset + 4;
        let end = start.checked_add(length).ok_or(Failure::Media)?;
        let nal = packet.get(start..end).ok_or(Failure::Media)?;
        let kind = nal.first().ok_or(Failure::Media)? & 31;
        if matches!(kind, 1 | 5) {
            first_slice.get_or_insert(offset);
        }
        offset = end;
    }
    first_slice.ok_or(Failure::Media)
}

#[cfg(test)]
mod tests {
    use super::*;
    use detection_service::wire::Version;

    #[test]
    fn only_the_exact_queued_picture_can_consume_an_annotation() {
        let mut pending = Pending::default();
        let mut frame = VideoFrame {
            api_version: Version::V1,
            epoch: "0".repeat(32),
            frame_sequence: 4,
            frame_capture_ms: 100,
            source: None,
        };
        let first = frame.encode().unwrap();
        pending.push(399, &first, true).unwrap();
        assert_eq!(pending.push(399, &first, true), Err(Failure::Media));
        frame.frame_sequence += 2;
        frame.frame_capture_ms += 61;
        let second = frame.encode().unwrap();
        assert_eq!(pending.push(459, &second, true), Err(Failure::Media));
        pending.push(460, &second, true).unwrap();
        assert_eq!(pending.take(461), Err(Failure::Media));
        assert_eq!(
            pending.take(400),
            Ok(VideoFrame::decode(&first).unwrap().sei().unwrap())
        );
        assert_eq!(pending.take(400), Err(Failure::Media));
        assert_eq!(pending.finish(), Err(Failure::Media));
        assert_eq!(pending.take(461), Ok(frame.sei().unwrap()));
        assert_eq!(pending.finish(), Ok(()));
    }

    #[test]
    fn side_record_requires_exact_packet_timestamp() {
        let mut pending = Pending::default();
        let frame = VideoFrame {
            api_version: Version::V1,
            epoch: "0".repeat(32),
            frame_sequence: 1,
            frame_capture_ms: 100,
            source: None,
        };
        let json = frame.encode().unwrap();
        let mut record = 15u64.to_be_bytes().to_vec();
        record.extend((json.len() as u32).to_be_bytes());
        record.extend(&json);
        assert_eq!(
            read_picture(&mut record.as_slice(), 16, &mut pending),
            Err(Failure::Media)
        );
        assert_eq!(
            read_picture(&mut record.as_slice(), 15, &mut pending),
            frame.sei().map_err(|_| Failure::Media)
        );
        assert!(pending.finish().is_ok());
    }

    #[test]
    fn annexb_annotation_precedes_first_slice() {
        let packet = [0, 0, 1, 6, 0x55, 0, 0, 0, 1, 0x65, 0xaa];
        assert_eq!(annexb_insertion_point(&packet), Ok(5));
        assert_eq!(annexb_insertion_point(&packet[..5]), Err(Failure::Media));
    }

    #[test]
    fn video_only_matches_unique_pts_when_capture_times_repeat() {
        let mut pending = Pending::default();
        let mut frame = VideoFrame {
            api_version: Version::V1,
            epoch: "0".repeat(32),
            frame_sequence: 1,
            frame_capture_ms: 100,
            source: None,
        };
        pending.push(0, &frame.encode().unwrap(), false).unwrap();
        frame.frame_sequence += 1;
        pending.push(1, &frame.encode().unwrap(), false).unwrap();
        assert_eq!(pending.take(2), Err(Failure::Media));
        assert!(pending.take(1).is_ok());
        assert!(pending.take(2).is_ok());
        assert!(pending.finish().is_ok());
    }
}
