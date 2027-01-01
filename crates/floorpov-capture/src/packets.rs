//! Inspect packet timing without decoding frames. The caller supplies the trusted FFmpeg path.
use crate::MediaError;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

#[derive(Default)]
struct Track {
    scale: f64,
    count: u64,
    first_dts: i64,
    last_dts: i64,
    first_pts: i64,
    end_dts: i64,
    end_pts: i64,
}

impl Track {
    fn add(&mut self, dts: i64, pts: i64, duration: i64) -> Result<(), String> {
        if self.scale <= 0.0 || duration <= 0 || (self.count > 0 && dts <= self.last_dts) {
            return Err("Invalid packet timing in recording".into());
        }
        if self.count == 0 {
            self.first_dts = dts;
            self.first_pts = pts;
        }
        self.first_pts = self.first_pts.min(pts);
        self.last_dts = dts;
        self.end_dts = dts.saturating_add(duration);
        self.end_pts = self.end_pts.max(pts.saturating_add(duration));
        self.count += 1;
        Ok(())
    }

    fn boundary(&self, next: &Self) -> f64 {
        let dts = self.end_dts as f64 * self.scale - next.first_dts as f64 * next.scale;
        let pts = self.end_pts as f64 * self.scale - next.first_pts as f64 * next.scale;
        dts.max(pts)
    }
}

#[derive(Default)]
struct Media {
    headers: Vec<String>,
    tracks: [Track; 2],
}

fn inspect(binary: &Path, path: &Path) -> Result<Media, MediaError> {
    inspect_video_packets(binary, path, |_, _| {})
}

fn inspect_video_packets(
    binary: &Path,
    path: &Path,
    observe: impl FnMut(&Track, i64),
) -> Result<Media, MediaError> {
    let mut child = crate::ffmpeg::command(binary)
        .args([
            "-nostdin",
            "-v",
            "error",
            "-xerror",
            "-copyts",
            "-start_at_zero",
            "-i",
        ])
        .arg(path)
        .args([
            "-map", "0:v:0", "-map", "0:a:0?", "-c", "copy", "-f", "framecrc", "-",
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let result = child
        .stdout
        .take()
        .ok_or_else(|| "No packet report".into())
        .and_then(|stream| parse_packets(BufReader::new(stream), observe));
    if result.is_err() {
        // FFmpeg may already have exited. Always reap it and check its status below.
        let _ = child.kill();
    }
    let status = child.wait()?;
    if !status.success() {
        return Err("Could not read all recording packets".into());
    }
    result
}

fn parse_packets(
    stream: impl BufRead,
    mut observe: impl FnMut(&Track, i64),
) -> Result<Media, MediaError> {
    let mut media = Media::default();
    for line in stream.lines() {
        let line = line?;
        if line.starts_with('#') {
            if let Some(timebase) = line.strip_prefix("#tb ") {
                let (index, fraction) = timebase.split_once(": ").ok_or("Invalid stream number")?;
                let (numerator, denominator) =
                    fraction.split_once('/').ok_or("Invalid time base")?;
                let track = media
                    .tracks
                    .get_mut(index.parse::<usize>().map_err(|_| "Invalid track")?)
                    .ok_or("Unexpected track")?;
                track.scale = numerator.parse::<u32>().map_err(|_| "Invalid time base")? as f64
                    / denominator
                        .parse::<u32>()
                        .map_err(|_| "Invalid time base")? as f64;
                if !track.scale.is_finite() {
                    return Err("Invalid time base".into());
                }
            }
            // Includes the AVC configuration (SPS/PPS), dimensions, SAR and AAC config.
            media.headers.push(line);
            continue;
        }
        let mut fields = line.split(',').map(str::trim);
        let stream = fields.next();
        let track = match stream {
            Some("0") => &mut media.tracks[0],
            Some("1") => &mut media.tracks[1],
            _ => return Err("Unexpected stream".into()),
        };
        let mut number = || {
            fields
                .next()
                .and_then(|field| field.parse::<i64>().ok())
                .ok_or("Invalid packet timestamp")
        };
        let dts = number()?;
        let pts = number()?;
        track.add(dts, pts, number()?)?;
        if stream == Some("0") {
            observe(track, pts);
        }
    }
    if media.tracks[0].count == 0 || (media.tracks[1].scale > 0.0 && media.tracks[1].count == 0) {
        return Err("Missing recording packets".into());
    }
    Ok(media)
}

pub fn boundaries(
    binary: &Path,
    paths: &[PathBuf],
    wall: &[Duration],
) -> Result<(Vec<Duration>, [u64; 2]), MediaError> {
    let segments = paths
        .iter()
        .map(|path| Ok((inspect(binary, path)?, super::mp4::color_tag(path)?)));
    segment_boundaries(segments, wall)
}

fn segment_boundaries(
    segments: impl Iterator<Item = Result<(Media, Option<Vec<u8>>), MediaError>>,
    wall: &[Duration],
) -> Result<(Vec<Duration>, [u64; 2]), MediaError> {
    let mut previous: Option<Media> = None;
    let mut color = None;
    let mut durations = Vec::new();
    let mut counts = [0; 2];
    for segment in segments {
        let (media, tag) = segment?;
        if let Some(last) = previous {
            if color != tag || last.headers != media.headers {
                return Err("Recording stream headers changed at a cut".into());
            }
            let mut seconds = wall
                .get(durations.len())
                .copied()
                .unwrap_or_default()
                .as_secs_f64();
            for (track, next) in last.tracks.iter().zip(&media.tracks) {
                seconds = seconds.max(track.boundary(next));
            }
            // Concat directives are integer microseconds. Never round a measured end down.
            durations.push(Duration::from_micros((seconds * 1_000_000.0).ceil() as u64));
        }
        for (total, track) in counts.iter_mut().zip(&media.tracks) {
            *total += track.count;
        }
        color = tag;
        previous = Some(media);
    }
    Ok((durations, counts))
}

/// A packet-index cut is safe only when decode order matches the output frame clock.
pub fn verify_clocked(
    binary: &Path,
    path: &Path,
    frames: u64,
    rate: u32,
    audio_end: Option<Duration>,
) -> Result<(), MediaError> {
    let mut ordered = true;
    let media = inspect_video_packets(binary, path, check_order(rate, &mut ordered))?;
    verify_interval(media, ordered, frames, rate, audio_end).map_err(Into::into)
}

fn check_order(rate: u32, ordered: &mut bool) -> impl FnMut(&Track, i64) + '_ {
    move |track, pts| {
        let position = pts as f64 * track.scale * rate as f64;
        *ordered &= (position - (track.count - 1) as f64).abs() < 0.5;
    }
}

fn verify_interval(
    media: Media,
    ordered: bool,
    frames: u64,
    rate: u32,
    audio_end: Option<Duration>,
) -> Result<(), String> {
    let [video, audio] = media.tracks;
    if !ordered
        || video.count != frames
        || video.first_pts != 0
        || (video.end_pts as f64 * video.scale * rate as f64 - frames as f64).abs() >= 0.5
    {
        return Err("The video did not match the requested frame interval.".into());
    }
    if (audio.count > 0) != audio_end.is_some()
        || audio_end.is_some_and(|end| {
            (audio.end_pts as f64 * audio.scale - end.as_secs_f64()).abs() >= 0.05
        })
    {
        return Err("The audio did not end at Stop.".into());
    }
    Ok(())
}

pub fn verify_join(binary: &Path, path: &Path, expected: [u64; 2]) -> Result<(), MediaError> {
    verify_counts(inspect(binary, path)?, expected).map_err(Into::into)
}

fn verify_counts(media: Media, expected: [u64; 2]) -> Result<(), String> {
    if media.tracks.map(|track| track.count) != expected {
        return Err("Joined recording lost packets".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const REPORT: &str = "#tb 0: 1/60\n#tb 1: 1/48000\n0, 0, 0, 1, 42, 0x1234\n1,0,0,1024";

    fn media(report: &str) -> Media {
        parse_packets(report.as_bytes(), |_, _| {}).unwrap()
    }

    #[test]
    fn cuts_round_up_audio_and_respect_longer_wall_times() {
        let segments = (0..3).map(|_| Ok((media(REPORT), None)));
        let wall = [Duration::ZERO, Duration::from_millis(30)];
        let (cuts, counts) = segment_boundaries(segments, &wall).unwrap();
        assert_eq!(cuts, [Duration::from_micros(21_334), wall[1]]);
        assert_eq!(counts, [3, 3]);
    }

    #[test]
    fn cuts_account_for_negative_decode_and_reordered_presentation_times() {
        let segments = [
            "#tb 0: 1/60\n0,0,0,1",
            "#tb 0: 1/60\n0,-2,3,1\n0,-1,0,1",
            "#tb 0: 1/60\n0,0,1,1\n0,1,0,1",
        ]
        .into_iter()
        .map(|report| Ok((media(report), None)));
        let (cuts, counts) = segment_boundaries(segments, &[]).unwrap();
        assert_eq!(
            cuts,
            [Duration::from_micros(50_000), Duration::from_micros(66_667)]
        );
        assert_eq!(counts, [5, 0]);
    }

    #[test]
    fn either_a_changed_header_or_a_changed_color_tag_blocks_a_cut() {
        for (report, tag) in [
            (REPORT, None),
            ("#tb 0: 1/30\n0,0,0,1", Some(b"nclx".to_vec())),
        ] {
            let segments = [
                Ok((media(REPORT), Some(b"nclx".to_vec()))),
                Ok((media(report), tag)),
            ];
            assert_eq!(
                segment_boundaries(segments.into_iter(), &[])
                    .unwrap_err()
                    .to_string(),
                "Recording stream headers changed at a cut"
            );
        }
    }

    #[test]
    fn packet_read_failure_keeps_the_os_error() {
        struct FailedRead;
        impl std::io::Read for FailedRead {
            fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
                Err(std::io::Error::from_raw_os_error(1167))
            }
        }
        assert!(matches!(
            parse_packets(BufReader::new(FailedRead), |_, _| {}),
            Err(MediaError::Io(error)) if error.raw_os_error() == Some(1167)
        ));
    }

    #[test]
    fn invalid_reports_do_not_produce_partial_counts() {
        for (report, error) in [
            ("#tb 0: 1/0", "Invalid time base"),
            ("#tb 2: 1/30", "Unexpected track"),
            (
                "#tb 0: 1/30\n0,0,0,1\n0,0,1,1",
                "Invalid packet timing in recording",
            ),
            ("#tb 0: 1/30\n0,0,0,0", "Invalid packet timing in recording"),
            ("#tb 0: 1/30\n0,0,0", "Invalid packet timestamp"),
            (
                "#tb 0: 1/30\n#tb 1: 1/48000\n0,0,0,1",
                "Missing recording packets",
            ),
        ] {
            assert!(matches!(
                parse_packets(report.as_bytes(), |_, _| {}),
                Err(MediaError::Diagnostic(message)) if message == error
            ));
        }
    }

    #[test]
    fn clocked_video_rejects_reordering_even_with_the_expected_span() {
        let mut ordered = true;
        let report = b"#tb 0: 1/60\n0,0,1,1\n0,1,0,1";
        let video = parse_packets(&report[..], check_order(60, &mut ordered)).unwrap();
        assert_eq!(
            verify_interval(video, ordered, 2, 60, None).unwrap_err(),
            "The video did not match the requested frame interval."
        );
    }

    #[test]
    fn clocked_audio_must_end_less_than_fifty_milliseconds_from_stop() {
        let report = "#tb 0: 1/60\n#tb 1: 1/1000\n0,0,0,1\n1,0,0,50";
        verify_interval(media(report), true, 1, 60, Some(Duration::from_millis(1))).unwrap();
        assert_eq!(
            verify_interval(media(report), true, 1, 60, Some(Duration::ZERO)).unwrap_err(),
            "The audio did not end at Stop."
        );
    }

    #[test]
    fn join_requires_both_packet_counts() {
        verify_counts(media(REPORT), [1, 1]).unwrap();
        for expected in [[1, 2], [2, 1]] {
            assert_eq!(
                verify_counts(media(REPORT), expected).unwrap_err(),
                "Joined recording lost packets"
            );
        }
    }
}
