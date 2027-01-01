use std::fs::File;
#[cfg(windows)]
use std::io::Write;
use std::io::{self, Read, Seek, SeekFrom};

const MAX_TOP_LEVEL_BOXES: usize = 10_000;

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
