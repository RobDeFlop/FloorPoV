use super::*;

#[test]
fn select_loopback_target_for_wow() {
    assert_eq!(
        select_loopback_target("wow"),
        Ok(LoopbackTarget::WowProcess)
    );
}

#[test]
fn select_loopback_target_for_desktop() {
    assert_eq!(
        select_loopback_target("desktop"),
        Ok(LoopbackTarget::Desktop)
    );
}

#[test]
fn select_loopback_target_rejects_unknown_mode() {
    assert!(select_loopback_target("unknown").is_err());
}

#[test]
fn recognizes_wow_process_names() {
    assert!(is_wow_process_name("Wow.exe"));
    assert!(is_wow_process_name("wowclassic.exe"));
    assert!(!is_wow_process_name("Discord.exe"));
}
#[test]
fn qualification_mode_is_not_a_loopback_source() {
    assert_eq!(
        select_loopback_target("test-pulses").unwrap_err(),
        "Unknown audio capture mode. Choose WoW only or Entire desktop in Settings."
    );
}

#[test]
fn full_queue_drops_incoming_pcm_and_keeps_partial_chunk() {
    let format = desired_wave_format();
    assert_eq!(format.get_samplespersec(), 48_000);
    assert_eq!(format.get_nchannels(), 2);
    assert_eq!(format.get_bitspersample(), 16);
    let size = format.get_blockalign() as usize * SYSTEM_AUDIO_CHUNK_FRAMES;
    assert_eq!(size, 3840);
    let mut samples = VecDeque::from([vec![1; size], vec![2; size], vec![3; 4]].concat());
    let (tx, rx) = std_mpsc::sync_channel(1);
    let stats = AudioPipelineStats::default();
    assert!(queue_full_chunks(&mut samples, size, &tx, &stats));
    assert_eq!(rx.try_recv().unwrap(), vec![1; size]);
    assert_eq!(samples, [3; 4]);
    drop(rx);
    samples.resize(size, 3);
    assert!(!queue_full_chunks(&mut samples, size, &tx, &stats));
    assert_eq!(stats.queued_chunks.load(Ordering::Relaxed), 1);
    assert_eq!(stats.dropped_chunks.load(Ordering::Relaxed), 1);
}

#[derive(Default)]
struct Writer {
    bytes: Vec<u8>,
    errors: VecDeque<std::io::ErrorKind>,
    flushed: bool,
}

impl Write for Writer {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        if let Some(error) = self.errors.pop_front() {
            return Err(std::io::Error::new(error, "fixture"));
        }
        self.bytes.write(buf)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.flushed = true;
        Ok(())
    }
}

fn chunks() -> std_mpsc::Receiver<Vec<u8>> {
    let (tx, rx) = std_mpsc::channel();
    for chunk in [vec![1], vec![2], vec![3, 4], vec![5]] {
        tx.send(chunk).unwrap();
    }
    rx
}

#[test]
fn writer_skips_blocked_chunks_and_flushes_on_audio_disconnect() {
    use std::io::ErrorKind::{TimedOut, WouldBlock};
    let (_stop, rx) = std_mpsc::channel();
    let stats = Arc::new(AudioPipelineStats::default());
    let mut writer = Writer {
        errors: [TimedOut, WouldBlock].into(),
        ..Writer::default()
    };
    run_audio_queue_to_writer(&mut writer, chunks(), rx, stats.clone()).unwrap();
    assert_eq!(writer.bytes, [3, 4, 5]);
    assert!(writer.flushed);
    assert_eq!(stats.write_timeouts.load(Ordering::Relaxed), 2);
    assert_eq!(stats.written_chunks.load(Ordering::Relaxed), 2);
}

#[test]
fn write_failure_stops_without_counting_a_handoff() {
    let (_stop, rx) = std_mpsc::channel();
    let stats = Arc::new(AudioPipelineStats::default());
    let mut writer = Writer {
        errors: [std::io::ErrorKind::BrokenPipe].into(),
        ..Writer::default()
    };
    let error = run_audio_queue_to_writer(&mut writer, chunks(), rx, stats.clone()).unwrap_err();
    assert_eq!(
        error,
        "Failed to write system audio buffer to FFmpeg: fixture"
    );
    assert!(!writer.flushed);
    assert_eq!(stats.write_timeouts.load(Ordering::Relaxed), 0);
    assert_eq!(stats.written_chunks.load(Ordering::Relaxed), 0);
}

#[test]
fn stop_or_lost_stop_sender_flushes_before_writing_pending_pcm() {
    for signal in [true, false] {
        let (stop, rx) = std_mpsc::channel();
        if signal {
            stop.send(()).unwrap();
        } else {
            drop(stop);
        }
        let mut writer = Writer::default();
        run_audio_queue_to_writer(&mut writer, chunks(), rx, Arc::default()).unwrap();
        assert!(writer.bytes.is_empty());
        assert!(writer.flushed);
    }
}
