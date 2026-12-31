//! Desktop qualification uses synthetic pulses instead of opening a loopback device.
use std::sync::atomic::Ordering;
use std::sync::mpsc as std_mpsc;
use std::sync::Arc;
use std::time::Duration;

use floorpov_capture::audio_pipeline::{self, AudioPipelineStats, SYSTEM_AUDIO_CHUNK_FRAMES};
pub(super) use floorpov_capture::audio_pipeline::{
    is_expected_audio_disconnect_error, is_wow_process_running, run_audio_queue_to_writer,
};

pub(crate) fn validate_system_audio_capture_available(
    audio_capture_mode: &str,
) -> Result<(), String> {
    if audio_capture_mode == "test-pulses" {
        return Ok(());
    }
    audio_pipeline::validate_system_audio_capture_available(audio_capture_mode)
}

pub(crate) fn run_system_audio_capture_to_queue(
    audio_tx: std_mpsc::SyncSender<Vec<u8>>,
    stop_rx: std_mpsc::Receiver<()>,
    stats: Arc<AudioPipelineStats>,
    audio_capture_mode: String,
    clock: Option<std_mpsc::Sender<std::time::Instant>>,
) -> Result<(), String> {
    if audio_capture_mode == "test-pulses" {
        return send_pulses(audio_tx, stop_rx, stats, clock);
    }
    audio_pipeline::run_system_audio_capture_to_queue(
        audio_tx,
        stop_rx,
        stats,
        audio_capture_mode,
        clock,
    )
}

// Hardware qualification runs one session per process. Keep the actual generator
// clock independent of any clicks that survive encoding and publication.
pub(super) static PULSE_CLOCK: std::sync::OnceLock<(std::time::Instant, usize)> =
    std::sync::OnceLock::new();

// Match the white patch in tests/fixtures/window.ps1 on each even UTC second.
// Neither loopback nor a playback device is opened for this fixture.
fn send_pulses(
    audio_tx: std_mpsc::SyncSender<Vec<u8>>,
    stop_rx: std_mpsc::Receiver<()>,
    stats: Arc<AudioPipelineStats>,
    clock: Option<std_mpsc::Sender<std::time::Instant>>,
) -> Result<(), String> {
    use std::time::{Instant, SystemTime, UNIX_EPOCH};
    let origin = Instant::now();
    if let Some(clock) = clock {
        clock.send(origin).map_err(|_| "Audio start cancelled")?;
    }
    let phase = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as usize
        % 2000;
    let mut frame = phase * 48;
    PULSE_CLOCK.get_or_init(|| (origin, frame));
    for chunk in 1.. {
        let deadline = origin + Duration::from_millis(chunk * 20);
        if !matches!(
            stop_rx.recv_timeout(deadline.saturating_duration_since(Instant::now())),
            Err(std_mpsc::RecvTimeoutError::Timeout)
        ) {
            return Ok(());
        }
        let mut pcm = vec![0; SYSTEM_AUDIO_CHUNK_FRAMES * 4];
        for stereo in pcm.as_chunks_mut::<4>().0 {
            if frame % 96000 < 3840 {
                let sample: i16 = if frame % 48 < 24 { 6000 } else { -6000 };
                stereo[..2].copy_from_slice(&sample.to_le_bytes());
                stereo[2..].copy_from_slice(&sample.to_le_bytes());
            }
            frame += 1;
        }
        if audio_tx.send(pcm).is_err() {
            break;
        }
        stats.queued_chunks.fetch_add(1, Ordering::Relaxed);
    }
    Ok(())
}
