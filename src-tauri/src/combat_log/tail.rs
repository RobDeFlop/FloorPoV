//! Reads complete lines from an actively written combat log.

use std::fs::File;
use std::io::{self, BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::Path;

pub(crate) fn complete_log_end_offset(file: &mut File) -> io::Result<u64> {
    complete_log_end_offset_at(file, u64::MAX)
}

pub(crate) fn complete_log_end_offset_at(file: &mut File, limit: u64) -> io::Result<u64> {
    let mut end = file.metadata()?.len().min(limit);
    let mut buffer = [0; 4096];
    while end > 0 {
        let start = end.saturating_sub(buffer.len() as u64);
        let chunk = &mut buffer[..(end - start) as usize];
        file.seek(SeekFrom::Start(start))?;
        if let Err(error) = file.read_exact(chunk) {
            if error.kind() == io::ErrorKind::UnexpectedEof {
                let shorter_end = file.metadata()?.len();
                if shorter_end < end {
                    end = shorter_end;
                    continue;
                }
            }
            return Err(error);
        }
        if let Some(newline) = chunk.iter().rposition(|&byte| byte == b'\n') {
            return Ok(start + newline as u64 + 1);
        }
        end = start;
    }
    Ok(0)
}

pub(crate) fn open_log_tail(path: &Path, offset: &mut u64) -> io::Result<BufReader<File>> {
    seek_log_tail(File::open(path)?, offset)
}

pub(crate) fn seek_log_tail(mut file: File, offset: &mut u64) -> io::Result<BufReader<File>> {
    if file.metadata()?.len() < *offset {
        *offset = 0;
    }
    file.seek(SeekFrom::Start(*offset))?;
    Ok(BufReader::new(file))
}

pub(crate) fn read_complete_log_line<'a>(
    reader: &mut impl BufRead,
    buffer: &'a mut Vec<u8>,
    offset: &mut u64,
) -> io::Result<Option<&'a str>> {
    buffer.clear();
    let bytes_read = reader.read_until(b'\n', buffer)?;
    if !buffer.ends_with(b"\n") {
        // Retry from the unchanged offset after the writer appends a newline.
        return Ok(None);
    }
    let line = std::str::from_utf8(buffer)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
    *offset = offset.saturating_add(bytes_read as u64);
    Ok(Some(line.trim_end_matches(['\r', '\n'])))
}

#[cfg(test)]
mod tests {
    use super::{complete_log_end_offset, open_log_tail, read_complete_log_line};
    use std::fs::{self, File, OpenOptions};
    use std::io::Write;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn tail_preserves_a_split_utf8_line_already_started_when_the_reader_opens() {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let log = std::env::temp_dir().join(format!("floorpov-live-tail-{unique}.txt"));
        fs::write(&log, b"existing\r\ncast by \xc3").unwrap();
        let mut offset = complete_log_end_offset(&mut File::open(&log).unwrap()).unwrap();
        let mut line = Vec::new();

        let mut reader = open_log_tail(&log, &mut offset).unwrap();
        assert_eq!(
            read_complete_log_line(&mut reader, &mut line, &mut offset).unwrap(),
            None
        );
        assert_eq!(offset, 10);

        OpenOptions::new()
            .append(true)
            .open(&log)
            .unwrap()
            .write_all(b"\xa9owyn\r\n")
            .unwrap();
        let mut reader = open_log_tail(&log, &mut offset).unwrap();
        assert_eq!(
            read_complete_log_line(&mut reader, &mut line, &mut offset).unwrap(),
            Some("cast by éowyn")
        );
        assert_eq!(
            read_complete_log_line(&mut reader, &mut line, &mut offset).unwrap(),
            None
        );
        let mut reader = open_log_tail(&log, &mut offset).unwrap();
        assert_eq!(
            read_complete_log_line(&mut reader, &mut line, &mut offset).unwrap(),
            None
        );
        fs::remove_file(log).unwrap();
    }
}
