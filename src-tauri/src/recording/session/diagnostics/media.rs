//! Decode the saved streams on a common zero-based clock, as in qualification_sync.
use std::process::Command;
use std::time::Instant;

use serde::Serialize;

use super::fixture::{CUES_MS, PATCHES};
use super::{probe, Reason, Report, SegmentConfig, Stop, Transport};
use crate::recording::mp4;

const SAMPLE_FPS: usize = 60;
const AUDIO_HZ: usize = 8000;
const MAX_OFFSET_MS: f64 = 50.0;
const RESTORE_TOLERANCE_MS: u64 = 100;
const MAX_RGB_ERROR: u8 = 12;
const MIN_PLAYBACK_MS: u64 = 3500;

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Checks {
    pub(super) probe_ms: u64,
    pub(super) capture_ms: u64,
    pub(super) decode_ms: Option<u64>,
    pub(super) encoded_frames: Option<usize>,
    pub(super) minimized_ms: Option<u64>,
    pub(super) restored_ms: Option<u64>,
    playback: Option<bool>,
    min_playback_ms: Option<u64>,
    color_signaling: Option<bool>,
    max_rgb_error: Option<u8>,
    rgb_error_limit: Option<u8>,
    distinct_frames: Option<[usize; 2]>,
    distinct_min_per_phase: Option<usize>,
    restored_output: Option<bool>,
    first_restored_frame_ms: Option<u64>,
    restore_tolerance_ms: Option<u64>,
    marker_ms: Option<[u64; 2]>,
    flash_ms: Vec<f64>,
    click_ms: Vec<f64>,
    pub(super) sync_offset_ms: Option<[f64; 2]>,
    pub(super) flash_marker_offset_ms: Option<[f64; 2]>,
    pub(super) click_marker_offset_ms: Option<[f64; 2]>,
    sync_limit_ms_exclusive: Option<f64>,
    decoded_video_ms: Option<u64>,
    decoded_audio_ms: Option<u64>,
}

pub(super) fn verify(
    config: &SegmentConfig,
    stop: &Stop,
    deadline: Instant,
    report: &mut Report,
) -> Reason {
    let decode = |step: &'static str, options: &[&str]| {
        let mut command = Command::new(config.ffmpeg_binary_path);
        command
            .args(["-nostdin", "-v", "error", "-xerror", "-i"])
            .arg(config.output_path)
            .args(["-abort_on", "empty_output+empty_output_stream"])
            .args(options)
            .arg("-");
        probe::run(&mut command, &|| super::cancelled(stop), deadline)
            .inspect_err(|cause| tracing::warn!(step, ?cause, "GPU test decode failed"))
            .map(|(bytes, _)| bytes)
    };
    let checks = &mut report.checks;
    checks.playback = Some(false);
    if !mp4::has_complete_segment_media(config.output_path) {
        return Reason::Playback;
    }
    let Ok(video) = decode(
        "decode_video",
        &[
            "-an",
            "-vf",
            "fps=60:start_time=0,format=rgb24,scale=16:1:flags=neighbor",
            "-pix_fmt",
            "rgb24",
            "-f",
            "rawvideo",
        ],
    ) else {
        return Reason::Playback;
    };
    let Ok(audio) = decode(
        "decode_audio",
        &[
            "-vn",
            "-af",
            "aresample=8000:async=1:first_pts=0",
            "-ac",
            "1",
            "-f",
            "s16le",
        ],
    ) else {
        return Reason::Playback;
    };
    if config.transport == Transport::Direct {
        checks.color_signaling = Some(
            mp4::color_tag(config.output_path).ok().flatten().as_deref()
                == Some(&b"nclx\x00\x01\x00\x0d\x00\x05\x00"[..]),
        );
    }
    measure(&video, &audio, config.output_frame_rate, checks)
}

fn edges(samples: impl Iterator<Item = bool>, rate: usize) -> Vec<f64> {
    let mut rising = Vec::new();
    let mut previous = false;
    for (index, on) in samples.enumerate() {
        let ms = index as f64 * 1000.0 / rate as f64;
        if on && !previous && rising.last().is_none_or(|last| ms - last > 500.0) {
            rising.push(ms);
        }
        previous = on;
    }
    rising
}

fn measure(video: &[u8], audio: &[u8], rate: u32, checks: &mut Checks) -> Reason {
    checks.min_playback_ms = Some(MIN_PLAYBACK_MS);
    let (rows, extra) = video.as_chunks::<48>();
    let (samples, tail) = audio.as_chunks::<2>();
    let video_ms = (rows.len() * 1000 / SAMPLE_FPS) as u64;
    let audio_ms = (samples.len() * 1000 / AUDIO_HZ) as u64;
    checks.decoded_video_ms = Some(video_ms);
    checks.decoded_audio_ms = Some(audio_ms);
    if !extra.is_empty()
        || !tail.is_empty()
        || video_ms < MIN_PLAYBACK_MS
        || audio_ms < MIN_PLAYBACK_MS
    {
        return Reason::Playback;
    }
    checks.playback = Some(true);
    let mut distinct = [0; 2];
    let mut previous = 0;
    let mut max_error = 0;
    let mut restored = false;
    let mut first_restored_ms = None;
    let mut valid = true;
    for (index, row) in rows.iter().enumerate() {
        let ms = (index * 1000 / SAMPLE_FPS) as u64;
        // WGC may hold the last frame or supply black while iconic. Allow only
        // black in the measured transition, never in either visible sample.
        if matches!((checks.minimized_ms, checks.restored_ms), (Some(start), Some(end)) if ms >= start && ms <= end + RESTORE_TOLERANCE_MS)
            && row.iter().all(|value| *value < 5)
        {
            continue;
        }
        for (pixel, expected) in row.as_chunks::<3>().0.iter().zip(PATCHES) {
            for (&channel, &reference) in pixel.iter().zip(&expected.to_be_bytes()[1..]) {
                max_error = max_error.max(channel.abs_diff(reference));
            }
        }
        let after = row[12] > 128;
        if after && !restored {
            first_restored_ms = Some(ms);
        }
        let mut id = 0;
        for (bit, pixel) in row[15..].as_chunks::<3>().0.iter().enumerate() {
            if pixel[0] > 128 {
                id |= 1 << bit;
            }
        }
        valid &= id > 0 && id >= previous && (!restored || after);
        if id > previous {
            distinct[usize::from(after)] += 1;
        }
        previous = id;
        restored |= after;
    }
    let minimum = rate as usize / 2;
    checks.max_rgb_error = Some(max_error);
    checks.rgb_error_limit = Some(MAX_RGB_ERROR);
    checks.distinct_frames = Some(distinct);
    checks.distinct_min_per_phase = Some(minimum);
    checks.first_restored_frame_ms = first_restored_ms;
    checks.restore_tolerance_ms = Some(RESTORE_TOLERANCE_MS);
    checks.marker_ms = Some(CUES_MS);
    checks.restored_output = Some(
        restored
            && matches!((checks.minimized_ms, checks.restored_ms, first_restored_ms), (Some(start), Some(end), Some(decoded))
                if CUES_MS[0] < start && start < end && decoded.abs_diff(end) < RESTORE_TOLERANCE_MS
                    && end < CUES_MS[1] && decoded < CUES_MS[1]),
    );
    checks.flash_ms = edges(rows.iter().map(|row| row[9] > 210), SAMPLE_FPS);
    checks.click_ms = edges(
        samples
            .iter()
            .map(|sample| i16::from_le_bytes(*sample).unsigned_abs() > 3000),
        AUDIO_HZ,
    );
    checks.sync_limit_ms_exclusive = Some(MAX_OFFSET_MS);
    if checks.flash_ms.len() == 2 && checks.click_ms.len() == 2 {
        checks.sync_offset_ms = Some(std::array::from_fn(|i| {
            checks.flash_ms[i] - checks.click_ms[i]
        }));
        checks.flash_marker_offset_ms = Some(std::array::from_fn(|i| {
            checks.flash_ms[i] - CUES_MS[i] as f64
        }));
        checks.click_marker_offset_ms = Some(std::array::from_fn(|i| {
            checks.click_ms[i] - CUES_MS[i] as f64
        }));
    }
    if max_error > MAX_RGB_ERROR || checks.color_signaling == Some(false) {
        return Reason::Color;
    }
    if checks.restored_output != Some(true) {
        return Reason::Restore;
    }
    if !valid || distinct.into_iter().any(|count| count < minimum) {
        return Reason::Motion;
    }
    let (Some(offsets), Some(flashes), Some(clicks), Some(start), Some(end), Some(decoded)) = (
        checks.sync_offset_ms,
        checks.flash_marker_offset_ms,
        checks.click_marker_offset_ms,
        checks.minimized_ms,
        checks.restored_ms,
        first_restored_ms,
    ) else {
        return Reason::Sync;
    };
    // Compare presentation times without compensating for priming or B-frames.
    for (i, offset) in offsets.into_iter().enumerate() {
        let in_phase = if i == 0 {
            checks.flash_ms[i].max(checks.click_ms[i]) < start as f64
        } else {
            checks.flash_ms[i].min(checks.click_ms[i]) > decoded.max(end) as f64
        };
        if !in_phase {
            return Reason::Sync;
        }
        if offset.abs() >= MAX_OFFSET_MS {
            return if i == 1 {
                Reason::SyncAfterRestore
            } else {
                Reason::Sync
            };
        }
        if flashes[i].abs() >= MAX_OFFSET_MS || clicks[i].abs() >= MAX_OFFSET_MS {
            return Reason::Sync;
        }
    }
    Reason::Passed
}

#[cfg(test)]
mod tests {
    use super::*;

    fn synthetic() -> (Vec<u8>, Vec<u8>) {
        let mut video = vec![0; 48 * 240];
        let mut audio = vec![0; 2 * AUDIO_HZ * 4];
        for (index, row) in video.as_chunks_mut::<48>().0.iter_mut().enumerate() {
            for (pixel, expected) in row.as_chunks_mut::<3>().0.iter_mut().zip(PATCHES) {
                pixel.copy_from_slice(&expected.to_be_bytes()[1..]);
            }
            if index == 60 || index == 180 {
                row[9..12].fill(255);
                let offset = index / 60 * AUDIO_HZ * 2;
                audio[offset..offset + 2].copy_from_slice(&6000i16.to_le_bytes());
            }
            if index >= 132 {
                row[12..15].fill(255);
            }
            for (bit, pixel) in row[15..].as_chunks_mut::<3>().0.iter_mut().enumerate() {
                if (index + 1) & (1 << bit) != 0 {
                    pixel.fill(255);
                }
            }
        }
        (video, audio)
    }

    fn measured(video: &[u8], audio: &[u8]) -> Reason {
        measure(
            video,
            audio,
            60,
            &mut Checks {
                minimized_ms: Some(1700),
                restored_ms: Some(2200),
                ..Default::default()
            },
        )
    }

    #[test]
    fn requires_both_tracks_colors_distinct_ids_and_actual_restore() {
        let (video, audio) = synthetic();
        assert_eq!(measured(&video, &audio), Reason::Passed);
        assert_eq!(measured(&[], &audio), Reason::Playback);
        assert_eq!(measured(&video, &[]), Reason::Playback);
        assert_eq!(
            measure(&video, &audio, 30, &mut Checks::default()),
            Reason::Restore
        );
        let mut broken = video.clone();
        broken[0] = 255;
        assert_eq!(measured(&broken, &audio), Reason::Color);
        let mut broken = video.clone();
        for row in broken.as_chunks_mut::<48>().0.iter_mut().skip(132) {
            row[12..15].fill(0);
        }
        assert_eq!(measured(&broken, &audio), Reason::Restore);
        for range in [0..132, 132..240] {
            let mut frozen = video.clone();
            let first = range.start * 48;
            for index in range {
                frozen[index * 48 + 15..index * 48 + 48]
                    .copy_from_slice(&video[first + 15..first + 48]);
            }
            assert_eq!(measured(&frozen, &audio), Reason::Motion);
        }
    }

    #[test]
    fn restore_tolerance_is_strict_in_both_directions_even_with_valid_cues() {
        for (frame, expected) in [
            (125, Reason::Restore),
            (126, Reason::Restore), // 100 ms early.
            (127, Reason::Passed),
            (137, Reason::Passed),
            (138, Reason::Restore), // 100 ms late.
            (139, Reason::Restore),
            (174, Reason::Restore), // 700 ms late, still before the second cue.
        ] {
            let (mut video, audio) = synthetic();
            for (index, row) in video.as_chunks_mut::<48>().0.iter_mut().enumerate() {
                row[12..15].fill(if index >= frame { 255 } else { 0 });
            }
            assert_eq!(measured(&video, &audio), expected, "restore frame {frame}");
        }
    }

    #[test]
    fn retaining_the_last_visible_frame_until_late_recovery_fails_restore() {
        let (mut video, audio) = synthetic();
        for index in 102..174 {
            video.copy_within(101 * 48..102 * 48, index * 48);
        }
        let mut checks = Checks {
            minimized_ms: Some(1700),
            restored_ms: Some(2200),
            ..Default::default()
        };
        assert_eq!(measure(&video, &audio, 60, &mut checks), Reason::Restore);
        assert_eq!(checks.first_restored_frame_ms, Some(2900));
        assert_eq!(checks.restored_output, Some(false));
        assert_eq!(checks.distinct_frames, Some([102, 66]));
        assert_eq!(checks.sync_offset_ms, Some([0.0, 0.0]));
    }

    #[test]
    fn all_three_offsets_are_strict_and_only_post_restore_mismatch_is_specific() {
        for (frame, click_ms, expected) in [
            (63, 1010, Reason::Sync), // Only flash to marker reaches 50 ms.
            (61, 1050, Reason::Sync), // Only click to marker reaches 50 ms.
            (60, 1049, Reason::Passed),
            (183, 3010, Reason::Sync),
            (181, 3050, Reason::Sync),
            (180, 3050, Reason::SyncAfterRestore),
            (96, 3000, Reason::Sync),  // Second flash before minimize.
            (180, 1600, Reason::Sync), // Second click before minimize.
        ] {
            let (mut video, mut audio) = synthetic();
            let marker = if frame < 90 { 1 } else { 3 };
            video[marker * SAMPLE_FPS * 48 + 9] = 0;
            video[frame * 48 + 9] = 255;
            let old = marker * AUDIO_HZ * 2;
            audio[old..old + 2].fill(0);
            let new = click_ms * AUDIO_HZ * 2 / 1000;
            audio[new..new + 2].copy_from_slice(&6000i16.to_le_bytes());
            assert_eq!(measured(&video, &audio), expected, "{frame} / {click_ms}");
        }
    }

    #[test]
    fn report_includes_the_decoded_restore_time_and_qualification_limits() {
        let (video, audio) = synthetic();
        let mut checks = Checks {
            minimized_ms: Some(1700),
            restored_ms: Some(2210),
            ..Default::default()
        };
        assert_eq!(measure(&video, &audio, 60, &mut checks), Reason::Passed);
        let json = serde_json::to_value(checks).unwrap();
        assert_eq!(json["firstRestoredFrameMs"], 2200);
        assert_eq!(json["restoreToleranceMs"], 100);
        assert_eq!(json["markerMs"], serde_json::json!([1000, 3000]));
        assert_eq!(json["syncLimitMsExclusive"], 50.0);
        for name in ["syncOffsetMs", "flashMarkerOffsetMs", "clickMarkerOffsetMs"] {
            assert_eq!(json[name], serde_json::json!([0.0, 0.0]));
        }
    }

    #[test]
    fn missing_click_and_offset_at_the_limit_never_pass() {
        let (video, audio) = synthetic();
        assert_eq!(measured(&video, &vec![0; audio.len()]), Reason::Sync);
        for (seconds, expected) in [(1, Reason::Sync), (3, Reason::SyncAfterRestore)] {
            let mut delayed = audio.clone();
            let start = seconds * AUDIO_HZ * 2;
            delayed[start..].rotate_right(2 * AUDIO_HZ / 20);
            assert_eq!(measured(&video, &delayed), expected);
        }
    }
}
