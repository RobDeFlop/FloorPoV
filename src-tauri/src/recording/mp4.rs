//! ISO-BMFF helpers for crash-safe live recordings.
//!
//! Live fragmented MP4 allows recovery after the first complete media fragment.
//! A header alone is not playable. `+faststart` is avoided on the live encode because it
//! rewrites the whole file at stop and can lose the trailer on a timeout. After a
//! clean stop we remux to a regular MP4 with `+faststart` so the WebView player
//! can read duration without range requests.

use std::fs::File;
#[cfg(windows)]
use std::io::Write;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;

/// Walk at most this many top-level boxes. Live fMP4 finds `moov`/`moof` immediately;
/// a remuxed library file is `ftyp` + `moov` + `mdat` after `+faststart`.
const MAX_TOP_LEVEL_BOXES: usize = 10_000;

pub(crate) const RECORDING_MOVFLAGS: &str = "+frag_keyframe+empty_moov+default_base_moof";
pub(crate) const LIBRARY_MOVFLAGS: &str = "+faststart";

// Automatic cleanup recognizes FloorPoV recordings by this MP4 metadata marker:
// a 4-byte length, the `uuid` type, and FloorPoV's 16-byte ownership identifier.
const STORAGE_OWNERSHIP_MARKER: &[u8; 24] =
    b"\x00\x00\x00\x18uuid\xec\x96\x0c\x0a\xad\x98\x44\xc3\xbc\xbc\xf8\x56\x28\x71\x1c\x17";

#[cfg(windows)]
pub(super) fn write_storage_ownership(file: &mut File, end: u64) -> io::Result<()> {
    if has_storage_ownership(file, end)? {
        return Ok(());
    }
    if !has_complete_library_boxes(file, end)? {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Cannot add an ownership marker to an incomplete MP4 file",
        ));
    }

    file.seek(SeekFrom::Start(end))?;
    if let Err(error) = file.write_all(STORAGE_OWNERSHIP_MARKER) {
        // A short write must not leave a partial marker on a playable recording.
        if let Err(truncate_error) = file.set_len(end) {
            return Err(io::Error::new(
                error.kind(),
                format!("{error}; failed to remove partial ownership marker: {truncate_error}"),
            ));
        }
        return Err(error);
    }
    Ok(())
}

pub(super) fn has_storage_ownership(file: &mut File, file_len: u64) -> io::Result<bool> {
    let Some(marker_start) = file_len.checked_sub(STORAGE_OWNERSHIP_MARKER.len() as u64) else {
        return Ok(false);
    };
    file.seek(SeekFrom::Start(marker_start))?;
    let mut trailer = [0; STORAGE_OWNERSHIP_MARKER.len()];
    file.read_exact(&mut trailer)?;
    if trailer != *STORAGE_OWNERSHIP_MARKER {
        return Ok(false);
    }

    // Matching bytes inside a media payload do not establish ownership.
    has_complete_library_boxes(file, marker_start)
}

fn has_complete_library_boxes(file: &mut File, end: u64) -> io::Result<bool> {
    let mut offset = 0;
    let mut has_movie = false;
    let mut has_media = false;
    for _ in 0..MAX_TOP_LEVEL_BOXES {
        if end - offset < 8 {
            return Ok(false);
        }
        file.seek(SeekFrom::Start(offset))?;
        let mut header = [0; 8];
        file.read_exact(&mut header)?;
        let box_type = &header[4..];
        if offset == 0 && box_type != b"ftyp" {
            return Ok(false);
        }
        let (size, header_len) =
            match u32::from_be_bytes([header[0], header[1], header[2], header[3]]) {
                // A box extending to EOF would swallow the ownership marker as payload.
                0 => return Ok(false),
                1 if end - offset >= 16 => {
                    let mut extended_size = [0; 8];
                    file.read_exact(&mut extended_size)?;
                    (u64::from_be_bytes(extended_size), 16)
                }
                1 => return Ok(false),
                size => (u64::from(size), 8),
            };
        if size < header_len || size > end - offset {
            return Ok(false);
        }
        has_movie |= box_type == b"moov";
        has_media |= box_type == b"mdat";
        offset += size;
        if offset == end {
            return Ok(has_movie && has_media);
        }
    }
    Ok(false)
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Mp4Probe {
    pub(crate) has_moov: bool,
    pub(crate) has_moof: bool,
    pub(crate) has_movie_extends: bool,
}

impl Mp4Probe {
    /// Live fragment with media. An empty init `moov` alone is not enough.
    pub(crate) fn has_media_fragment(self) -> bool {
        self.has_moof
    }

    /// Regular MP4 with a duration-bearing `moov` (no live fragments or `mvex`).
    pub(crate) fn is_library_ready(self) -> bool {
        self.has_moov && !self.has_moof && !self.has_movie_extends
    }

    pub(crate) fn is_usable_segment(self) -> bool {
        self.has_media_fragment() || self.is_library_ready()
    }
}

pub(crate) fn probe_mp4(path: &Path) -> Mp4Probe {
    let Ok(file) = File::open(path) else {
        return Mp4Probe::default();
    };
    probe_mp4_reader(file)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SegmentMedia {
    Complete,
    Truncated { complete_prefix_len: u64 },
    Missing,
}

pub(super) fn has_complete_segment_media(path: &Path) -> bool {
    probe_segment_media(path) == SegmentMedia::Complete
}

/// A forced stop can leave a torn fragment after earlier complete fragments.
pub(super) fn probe_segment_media(path: &Path) -> SegmentMedia {
    File::open(path).map_or(SegmentMedia::Missing, probe_segment_media_reader)
}

fn probe_segment_media_reader<R: Read + Seek>(mut reader: R) -> SegmentMedia {
    let Ok(file_len) = reader.seek(SeekFrom::End(0)) else {
        return SegmentMedia::Missing;
    };
    let mut offset = 0;
    let mut pending_fragment = false;
    let mut has_media_data = false;
    let mut complete_prefix_len = None;

    while offset < file_len {
        let Some(header) = read_box_header(&mut reader, offset, file_len) else {
            break;
        };
        if header.size > file_len - offset {
            break;
        }
        let box_end = offset + header.size;
        match &header.box_type {
            b"moof" if pending_fragment => break,
            b"moof" => pending_fragment = true,
            b"mdat" if header.size > header.header_len => {
                if pending_fragment {
                    complete_prefix_len = Some(box_end);
                    pending_fragment = false;
                }
                has_media_data = true;
            }
            _ => {}
        }
        offset = box_end;
    }

    if offset == file_len && has_media_data && !pending_fragment {
        SegmentMedia::Complete
    } else if let Some(complete_prefix_len) = complete_prefix_len {
        SegmentMedia::Truncated {
            complete_prefix_len,
        }
    } else {
        SegmentMedia::Missing
    }
}

struct Mp4BoxHeader {
    box_type: [u8; 4],
    size: u64,
    header_len: u64,
}

fn read_box_header<R: Read + Seek>(
    reader: &mut R,
    offset: u64,
    file_end: u64,
) -> Option<Mp4BoxHeader> {
    let remaining = file_end.checked_sub(offset)?;
    if remaining < 8 {
        return None;
    }
    reader.seek(SeekFrom::Start(offset)).ok()?;
    let mut header = [0; 8];
    reader.read_exact(&mut header).ok()?;
    let (size, header_len) = match u32::from_be_bytes(header[..4].try_into().ok()?) {
        0 => (remaining, 8),
        1 => {
            let mut size = [0; 8];
            reader.read_exact(&mut size).ok()?;
            (u64::from_be_bytes(size), 16)
        }
        size => (u64::from(size), 8),
    };
    (size >= header_len).then_some(Mp4BoxHeader {
        box_type: header[4..].try_into().ok()?,
        size,
        header_len,
    })
}

/// The MP4 sample entry can disagree with the H.264 VUI. Compare both before concatenation.
pub(super) fn color_tag(path: &Path) -> Result<Option<Vec<u8>>, String> {
    let mut file = File::open(path).map_err(|error| error.to_string())?;
    let mut end = file.metadata().map_err(|error| error.to_string())?.len();
    let mut offset = 0;
    // Our writers map video first. stsd has a full-box header and entry count;
    // VisualSampleEntry has 78 bytes before its child boxes.
    for (name, skip) in [
        (b"moov", 0),
        (b"trak", 0),
        (b"mdia", 0),
        (b"minf", 0),
        (b"stbl", 0),
        (b"stsd", 8),
        (b"avc1", 78),
        (b"colr", 0),
    ] {
        loop {
            if offset == end && (name == b"colr" || name == b"avc1") {
                return Ok(None);
            }
            let header =
                read_box_header(&mut file, offset, end).ok_or("Missing video sample entry")?;
            if header.size > end - offset {
                return Err("Incomplete video sample entry".into());
            }
            if &header.box_type == name {
                end = offset + header.size;
                offset += header.header_len + skip;
                if offset > end {
                    return Err("Invalid video sample entry".into());
                }
                break;
            }
            offset += header.size;
        }
    }
    if !(4..=64).contains(&(end - offset)) {
        return Err("Unsupported MP4 color profile".into());
    }
    let mut tag = vec![0; (end - offset) as usize];
    file.read_exact(&mut tag)
        .map_err(|error| error.to_string())?;
    Ok(Some(tag))
}

fn probe_mp4_reader<R: Read + Seek>(mut reader: R) -> Mp4Probe {
    let Ok(file_len) = reader.seek(SeekFrom::End(0)) else {
        return Mp4Probe::default();
    };
    if file_len < 8 {
        return Mp4Probe::default();
    }

    let mut probe = Mp4Probe::default();
    let mut offset = 0_u64;

    for _ in 0..MAX_TOP_LEVEL_BOXES {
        let Some(header) = read_box_header(&mut reader, offset, file_len) else {
            break;
        };

        if &header.box_type == b"moov" {
            probe.has_moov = true;
            probe.has_movie_extends =
                box_contains_child(&mut reader, offset, header.size, header.header_len, b"mvex");
        } else if &header.box_type == b"moof" {
            probe.has_moof = true;
        }

        if probe.is_library_ready() || (probe.has_moov && probe.has_moof) {
            break;
        }

        let next_offset = offset.saturating_add(header.size);
        if next_offset <= offset {
            break;
        }
        offset = next_offset;
    }

    probe
}

fn box_contains_child<R: Read + Seek>(
    reader: &mut R,
    box_offset: u64,
    box_size: u64,
    header_len: u64,
    child_type: &[u8; 4],
) -> bool {
    let end = box_offset.saturating_add(box_size);
    let mut offset = box_offset.saturating_add(header_len);

    while offset + 8 <= end {
        if reader.seek(SeekFrom::Start(offset)).is_err() {
            return false;
        }

        let mut header = [0_u8; 8];
        if reader.read_exact(&mut header).is_err() {
            return false;
        }

        let mut child_size =
            u32::from_be_bytes([header[0], header[1], header[2], header[3]]) as u64;
        if child_size == 1 {
            let mut large_size = [0_u8; 8];
            if reader.read_exact(&mut large_size).is_err() {
                return false;
            }
            child_size = u64::from_be_bytes(large_size);
            if child_size < 16 {
                return false;
            }
        } else if child_size == 0 {
            child_size = end.saturating_sub(offset);
        } else if child_size < 8 {
            return false;
        }

        if &header[4..8] == child_type {
            return true;
        }

        let next_offset = offset.saturating_add(child_size);
        if next_offset <= offset {
            return false;
        }
        offset = next_offset;
    }

    false
}

#[cfg(test)]
mod tests {
    use super::{
        probe_mp4_reader, probe_segment_media_reader, Mp4Probe, SegmentMedia, LIBRARY_MOVFLAGS,
        RECORDING_MOVFLAGS,
    };
    use std::io::Cursor;

    fn box_bytes(box_type: &[u8; 4], payload: &[u8]) -> Vec<u8> {
        let size = 8 + payload.len();
        let mut bytes = Vec::with_capacity(size);
        bytes.extend_from_slice(&(size as u32).to_be_bytes());
        bytes.extend_from_slice(box_type);
        bytes.extend_from_slice(payload);
        bytes
    }

    #[test]
    fn recording_movflags_are_fragmented_and_crash_safe() {
        assert!(RECORDING_MOVFLAGS.contains("empty_moov"));
        assert!(RECORDING_MOVFLAGS.contains("frag_keyframe"));
        assert!(!RECORDING_MOVFLAGS.contains("faststart"));
    }

    #[test]
    fn library_movflags_put_the_movie_header_first() {
        assert!(LIBRARY_MOVFLAGS.contains("faststart"));
    }

    #[test]
    fn empty_moov_without_moof_is_not_library_ready() {
        let mut moov_payload = box_bytes(b"mvhd", &[]);
        moov_payload.extend_from_slice(&box_bytes(b"mvex", &[]));
        let mut bytes = box_bytes(b"ftyp", b"isom");
        bytes.extend_from_slice(&box_bytes(b"moov", &moov_payload));
        let probe = probe_mp4_reader(Cursor::new(bytes));
        assert!(probe.has_moov);
        assert!(probe.has_movie_extends);
        assert!(!probe.has_media_fragment());
        assert!(!probe.is_library_ready());
        assert!(!probe.is_usable_segment());
    }

    #[test]
    fn live_fragments_are_usable_segments() {
        let mut bytes = box_bytes(b"ftyp", b"isom");
        bytes.extend_from_slice(&box_bytes(b"moov", &box_bytes(b"mvex", &[])));
        bytes.extend_from_slice(&box_bytes(b"moof", b""));
        bytes.extend_from_slice(&box_bytes(b"mdat", &[0, 1, 2, 3]));
        let probe = probe_mp4_reader(Cursor::new(bytes));
        assert!(probe.has_media_fragment());
        assert!(probe.is_usable_segment());
        assert!(!probe.is_library_ready());
    }

    #[test]
    fn segment_media_requires_payload_after_every_movie_fragment() {
        let mut bytes = box_bytes(b"moov", &box_bytes(b"mvex", &[]));
        bytes.extend_from_slice(&box_bytes(b"moof", &[]));
        assert_eq!(
            probe_segment_media_reader(Cursor::new(&bytes)),
            SegmentMedia::Missing
        );
        bytes.extend_from_slice(&box_bytes(b"mdat", &[0, 1, 2, 3]));
        assert_eq!(
            probe_segment_media_reader(Cursor::new(&bytes)),
            SegmentMedia::Complete
        );
        let complete_prefix_len = bytes.len() as u64;
        bytes.extend_from_slice(&box_bytes(b"moof", &[]));
        bytes.extend_from_slice(&box_bytes(b"mdat", &[0, 1, 2, 3]));
        bytes.pop();
        assert_eq!(
            probe_segment_media_reader(Cursor::new(&bytes)),
            SegmentMedia::Truncated {
                complete_prefix_len
            }
        );
    }

    #[test]
    fn segment_media_rejects_empty_or_out_of_file_mdat_boxes() {
        let mut bytes = box_bytes(b"moov", &box_bytes(b"mvex", &[]));
        bytes.extend_from_slice(&box_bytes(b"moof", &[]));
        let mut empty = bytes.clone();
        empty.extend_from_slice(&box_bytes(b"mdat", &[]));
        assert_eq!(
            probe_segment_media_reader(Cursor::new(empty)),
            SegmentMedia::Missing
        );

        bytes.extend_from_slice(&box_bytes(b"mdat", &[0, 1, 2, 3]));
        bytes.pop();
        assert_eq!(
            probe_segment_media_reader(Cursor::new(bytes)),
            SegmentMedia::Missing
        );
    }

    #[test]
    fn trailing_moov_after_mdat_is_library_ready() {
        let mut bytes = box_bytes(b"ftyp", b"isom");
        bytes.extend_from_slice(&box_bytes(b"mdat", &[0; 64]));
        bytes.extend_from_slice(&box_bytes(b"moov", b"mvhd"));
        let probe = probe_mp4_reader(Cursor::new(bytes));
        assert_eq!(
            probe,
            Mp4Probe {
                has_moov: true,
                has_moof: false,
                has_movie_extends: false,
            }
        );
        assert!(probe.is_library_ready());
    }

    #[test]
    fn rejects_mdat_only_recording() {
        let mut bytes = box_bytes(b"ftyp", b"isomiso2avc1mp41");
        bytes.extend_from_slice(&box_bytes(b"mdat", &[0; 64]));
        let probe = probe_mp4_reader(Cursor::new(bytes));
        assert_eq!(probe, Mp4Probe::default());
    }
}
