//! Inspect packet timing without decoding frames or depending on a separate ffprobe binary.
use std::io::{BufRead, BufReader};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use super::model::CREATE_NO_WINDOW;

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

fn inspect(binary: &Path, path: &Path) -> Result<Media, String> {
    inspect_video_packets(binary, path, |_, _| {})
}

fn inspect_video_packets(
    binary: &Path,
    path: &Path,
    mut observe: impl FnMut(&Track, i64),
) -> Result<Media, String> {
    let mut child = Command::new(binary)
        .creation_flags(CREATE_NO_WINDOW)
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
        .spawn()
        .map_err(|error| error.to_string())?;
    let result = (|| {
        let mut media = Media::default();
        let stream = child.stdout.take().ok_or("No packet report")?;
        for line in BufReader::new(stream).lines() {
            let line = line.map_err(|error| error.to_string())?;
            if line.starts_with('#') {
                if let Some(timebase) = line.strip_prefix("#tb ") {
                    let (index, fraction) =
                        timebase.split_once(": ").ok_or("Invalid stream number")?;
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
        if media.tracks[0].count == 0 || (media.tracks[1].scale > 0.0 && media.tracks[1].count == 0)
        {
            return Err("Missing recording packets".into());
        }
        Ok(media)
    })();
    if result.is_err() {
        if let Err(error) = child.kill() {
            tracing::debug!(%error, "Packet reader exited");
        }
    }
    let status = child.wait().map_err(|error| error.to_string())?;
    if !status.success() {
        return Err("Could not read all recording packets".into());
    }
    result
}

pub(super) fn boundaries(
    binary: &Path,
    paths: &[PathBuf],
    wall: &[Duration],
) -> Result<(Vec<Duration>, [u64; 2]), String> {
    let mut previous: Option<Media> = None;
    let mut color = None;
    let mut durations = Vec::new();
    let mut counts = [0; 2];
    for path in paths {
        let media = inspect(binary, path)?;
        let tag = super::mp4::color_tag(path)?;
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
pub(super) fn verify_clocked(
    binary: &Path,
    path: &Path,
    frames: u64,
    rate: u32,
    audio_end: Option<Duration>,
) -> Result<(), String> {
    let mut ordered = true;
    let media = inspect_video_packets(binary, path, |track, pts| {
        let position = pts as f64 * track.scale * rate as f64;
        ordered &= (position - (track.count - 1) as f64).abs() < 0.5;
    })?;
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

pub(super) fn verify_join(binary: &Path, path: &Path, expected: [u64; 2]) -> Result<(), String> {
    let media = inspect(binary, path)?;
    if media.tracks.map(|track| track.count) != expected {
        return Err("Joined recording lost packets".into());
    }
    Ok(())
}
