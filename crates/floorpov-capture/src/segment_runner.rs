//! Own one FFmpeg process, including every reader and audio worker, until it is reaped.
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::process::{Child, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use crate::audio_pipeline::{
    is_expected_audio_disconnect_error, run_audio_queue_to_writer, AudioPipelineStats,
    SYSTEM_AUDIO_CHANNEL_COUNT, SYSTEM_AUDIO_QUEUE_CAPACITY, SYSTEM_AUDIO_SAMPLE_RATE_HZ,
};
use crate::ffmpeg::{
    CaptureInput, RuntimeCaptureMode, SegmentConfig, Transport, WindowCaptureAvailability,
};
use crate::mp4;
use crate::probe::Failure;
use crate::window_capture::availability;

pub const FFMPEG_STOP_TIMEOUT: Duration = Duration::from_secs(30);
const FFMPEG_MODE_SWITCH_TO_BLACK_TIMEOUT: Duration = Duration::from_secs(4);
const FFMPEG_MODE_SWITCH_TO_WINDOW_TIMEOUT: Duration = Duration::from_secs(2);
// Bound PCM start jitter to less than one 20 ms chunk during the initial connection.
const AUDIO_TCP_ACCEPT_WAIT: Duration = Duration::from_millis(5);
pub const WINDOW_CAPTURE_STATUS_POLL_INTERVAL: Duration = Duration::from_millis(150);

/// The caller owns the stop cutoff and can reject media that arrived after Stop.
pub trait SegmentControl {
    fn stopping(&self) -> bool;
    fn stop_cutoff(&self) -> Option<Instant>;
    fn media_started(&mut self, origin: Instant) -> Result<(), String>;
    fn update_warning(&self, mode: RuntimeCaptureMode, clocked: bool);
}

/// The default writer uses the same PCM source as the continuous clocked writer.
pub type AudioCapture = fn(
    mpsc::SyncSender<Vec<u8>>,
    mpsc::Receiver<()>,
    Arc<AudioPipelineStats>,
    String,
    Option<mpsc::Sender<Instant>>,
) -> Result<(), String>;

#[derive(Clone, Copy, Debug)]
pub enum Transition {
    Stop,
    Switch(RuntimeCaptureMode),
    Failure(Failure),
}

/// Each restore attempt owns one reply. Dropping it interrupts the waiting black writer.
#[derive(Debug)]
pub enum Restart {
    Window(Instant),
    KeepBlack,
}

pub struct Outcome {
    pub transition: Transition,
    pub frames: u64,
    pub duration: Duration,
    pub damaged: bool,
}

impl Outcome {
    pub fn clean(&self) -> bool {
        !self.damaged && !matches!(self.transition, Transition::Failure(_))
    }

    pub fn bounced(&self) -> bool {
        !self.damaged
            && self.frames == 0
            && matches!(
                self.transition,
                Transition::Switch(RuntimeCaptureMode::Black)
            )
    }

    pub fn before_spawn(
        control: &impl SegmentControl,
        restart: &mut Option<mpsc::Sender<Restart>>,
        availability: impl FnOnce() -> WindowCaptureAvailability,
    ) -> Option<Self> {
        if !control.stopping() {
            return None;
        }
        Some(match restart.take() {
            Some(reply) => {
                Self::empty(Transition::Stop)
                    .finish_restart(reply, None, availability(), || control.stop_cutoff())
            }
            None => Self::failed(Failure::Cancelled),
        })
    }

    pub fn finish_restart(
        mut self,
        reply: mpsc::Sender<Restart>,
        sample: Option<Instant>,
        availability: WindowCaptureAvailability,
        stop_cutoff: impl FnOnce() -> Option<Instant>,
    ) -> Self {
        let stopped = matches!(self.transition, Transition::Stop);
        if stopped && stop_cutoff().is_none() {
            self.damaged = true;
        }
        if !self.clean() {
            return self;
        }
        let response = match (self.frames, sample, availability) {
            (_, _, WindowCaptureAvailability::Closed) => None,
            // A real Stop ends black at its cutoff even if the same window is visible
            // again. Without Stop only a confirmed minimize can keep black running.
            (0, None, _) if stopped => Some(Restart::KeepBlack),
            (0, None, WindowCaptureAvailability::Minimized) if self.bounced() => {
                Some(Restart::KeepBlack)
            }
            (0, _, _) => None,
            (_, Some(origin), _) => Some(Restart::Window(origin)),
            _ => None,
        };
        if response.is_none_or(|response| reply.send(response).is_err()) {
            self.damaged = true;
        }
        self
    }

    fn failed(reason: Failure) -> Self {
        Self::empty(Transition::Failure(reason))
    }

    fn empty(transition: Transition) -> Self {
        Self {
            transition,
            frames: 0,
            duration: Duration::ZERO,
            damaged: false,
        }
    }
}

fn signal_audio_threads_stop(
    audio_capture_stop_tx: &Option<&mpsc::Sender<()>>,
    audio_writer_stop_tx: &Option<&mpsc::Sender<()>>,
) {
    if let Some(capture_stop_tx) = audio_capture_stop_tx {
        if let Err(error) = capture_stop_tx.send(()) {
            tracing::debug!("Audio capture stop signal channel is closed: {error}");
        }
    }

    if let Some(writer_stop_tx) = audio_writer_stop_tx {
        if let Err(error) = writer_stop_tx.send(()) {
            tracing::debug!("Audio writer stop signal channel is closed: {error}");
        }
    }
}

fn request_ffmpeg_graceful_stop(
    stop_requested_at: &mut Option<Instant>,
    child: &mut std::process::Child,
    audio_capture_stop_tx: &Option<&mpsc::Sender<()>>,
    audio_writer_stop_tx: &Option<&mpsc::Sender<()>>,
) -> Option<Instant> {
    if stop_requested_at.is_some() {
        return None;
    }
    *stop_requested_at = Some(Instant::now());
    signal_audio_threads_stop(audio_capture_stop_tx, audio_writer_stop_tx);

    // FFmpeg may already have exited. A successful write is not an acknowledgement.
    let mut stdin = child.stdin.take()?;
    let written = stdin.write_all(b"q\n");
    let flushed = stdin.flush();
    (written.is_ok() && flushed.is_ok()).then(Instant::now)
}

struct AudioWorkers {
    capture_stop: mpsc::Sender<()>,
    writer_stop: mpsc::Sender<()>,
    capture: thread::JoinHandle<Result<(), String>>,
    writer: thread::JoinHandle<Result<(), String>>,
    stats: Arc<AudioPipelineStats>,
}

fn start_audio(listener: TcpListener, mode: String, capture_audio: AudioCapture) -> AudioWorkers {
    let (audio_tx, audio_rx) = mpsc::sync_channel(SYSTEM_AUDIO_QUEUE_CAPACITY);
    let (capture_stop, capture_rx) = mpsc::channel();
    let (writer_stop, writer_rx) = mpsc::channel();
    let stats = Arc::new(AudioPipelineStats::default());
    let writer_stats = stats.clone();
    let writer = thread::spawn(move || {
        let stream = loop {
            match listener.accept() {
                Ok((stream, _)) => break stream,
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    if !matches!(
                        writer_rx.recv_timeout(AUDIO_TCP_ACCEPT_WAIT),
                        Err(mpsc::RecvTimeoutError::Timeout)
                    ) {
                        return Ok(());
                    }
                }
                Err(error) => {
                    return Err(format!("Could not accept the audio connection: {error}"))
                }
            }
        };
        // FFmpeg opens video before connecting for PCM. Audio produced while WGC
        // initialized predates the first frame and must not start at timestamp zero.
        let mut preroll_chunks = 0;
        while audio_rx.try_recv().is_ok() {
            preroll_chunks += 1;
        }
        tracing::debug!(preroll_chunks, "Discarded audio from before video opened");
        stream
            .set_write_timeout(Some(Duration::from_millis(12)))
            .map_err(|error| error.to_string())?;
        if let Err(error) = stream.set_nodelay(true) {
            tracing::debug!(%error, "Audio socket uses default buffering");
        }
        run_audio_queue_to_writer(stream, audio_rx, writer_rx, writer_stats)
    });
    let capture_stats = stats.clone();
    let capture =
        thread::spawn(move || capture_audio(audio_tx, capture_rx, capture_stats, mode, None));
    AudioWorkers {
        capture_stop,
        writer_stop,
        capture,
        writer,
        stats,
    }
}

impl AudioWorkers {
    fn join(self) -> bool {
        signal_audio_threads_stop(&Some(&self.capture_stop), &Some(&self.writer_stop));
        let capture = self.capture.join();
        let writer = self.writer.join();
        tracing::info!(
            queued = self.stats.queued_chunks.load(Ordering::Relaxed),
            written = self.stats.written_chunks.load(Ordering::Relaxed),
            dropped = self.stats.dropped_chunks.load(Ordering::Relaxed),
            timeouts = self.stats.write_timeouts.load(Ordering::Relaxed),
            "Audio handoff"
        );
        matches!(capture, Ok(Ok(())))
            && (matches!(writer, Ok(Ok(())))
                || matches!(writer, Ok(Err(ref error)) if is_expected_audio_disconnect_error(error)))
    }
}

// FFmpeg can prefix a severity with several component names and addresses.
// Only inspect the prefix: filenames can contain both severity tags and error text.
fn informational(mut line: &str) -> bool {
    while let Some((tag, rest)) = line.strip_prefix('[').and_then(|s| s.split_once("] ")) {
        if !tag.contains(" @ ") {
            return matches!(tag, "info" | "verbose");
        }
        line = rest;
    }
    false
}

fn diagnostics(stderr: impl std::io::Read) -> (Failure, Option<Instant>) {
    let mut hints = String::new();
    let mut q_seen = None;
    for line in BufReader::new(stderr).lines().map_while(Result::ok) {
        // FFmpeg verbose logs contain paths and target handles. Only emit numeric counters.
        if line.trim() == "[q] command received. Exiting." {
            q_seen = Some(Instant::now());
        }
        if line.contains("frames in,") && line.contains("frames duplicated") {
            let counts: Vec<u64> = line
                .split_whitespace()
                .filter_map(|field| field.parse().ok())
                .collect();
            if let [delivered, selected, discarded, repeated] = counts.as_slice() {
                if *delivered > 0 {
                    tracing::info!(
                        delivered,
                        selected,
                        discarded,
                        repeated,
                        "Timestamp selection"
                    );
                }
            }
        }
        if informational(&line) {
            continue;
        }
        if hints.len() < 32768 || Failure::classify(&line) != Failure::Unknown {
            if hints.len() > 65536 {
                hints.clear();
            }
            hints.push_str(&line);
            hints.push('\n');
        }
    }
    (Failure::classify(&hints), q_seen)
}

// A stalled child may have reported its last progress before the user pressed Stop.
fn stop_offset_ms(stop: Instant, observed: Instant) -> i128 {
    if observed < stop {
        -(stop.duration_since(observed).as_millis() as i128)
    } else {
        observed.duration_since(stop).as_millis() as i128
    }
}

/// WGC may need one more frame after q before it can flush the encoder. Let black
/// start immediately, but always reap this writer before restoring or publishing.
pub struct WindowDrain {
    pub black_deadline: Instant,
    finish: Box<dyn FnOnce() -> Option<u64>>,
}

impl WindowDrain {
    pub fn finish(self) -> Option<u64> {
        (self.finish)()
    }
}

fn source_elapsed(value: &str, rate: f64) -> Option<Duration> {
    let (index, time) = value.split_once(':').unwrap_or((value, ""));
    let index = f64::from(index.parse::<u32>().ok()?);
    // The fps filter releases a frame on the next input. With round=down, use the
    // source's position in this interval, not its rounded-down output timestamp.
    // Repeats and unavailable input timestamps keep the original CFR estimate.
    let position = time
        .parse::<f64>()
        .ok()
        .map(|seconds| seconds * rate)
        .filter(|position| (index..index + 1.0).contains(position))
        .unwrap_or(index);
    Duration::try_from_secs_f64((position + 1.0) / rate).ok()
}

pub fn run_segment(
    config: &SegmentConfig,
    input: &CaptureInput,
    control: &mut impl SegmentControl,
    deadline: Instant,
    drain: &mut Option<WindowDrain>,
    mut restart: Option<mpsc::Sender<Restart>>,
    capture_audio: AudioCapture,
) -> Outcome {
    let mut command = config.command(false);
    let verbose = config.enable_diagnostics || config.transport != Transport::Baseline;
    command.args([
        "-loglevel",
        if verbose { "level+verbose" } else { "warning" },
        "-nostats",
        "-stats_period",
        "0.1",
        "-progress",
        "pipe:1",
    ]);
    let filter =
        match config.append_input(&mut command, input, availability) {
            Ok(filter) => filter,
            // Never reinterpret a failed identity check using a later window poll.
            Err(unavailable) => {
                let (WindowCaptureAvailability::Minimized, Some(reply)) = (unavailable, restart)
                else {
                    return Outcome::failed(Failure::Access);
                };
                return Outcome::empty(Transition::Switch(RuntimeCaptureMode::Black))
                    .finish_restart(reply, None, unavailable, || control.stop_cutoff());
            }
        };
    let listener = if let Some(scope) = config.audio_capture_mode {
        let Ok(listener) = TcpListener::bind(("127.0.0.1", 0)) else {
            return Outcome::failed(Failure::Audio);
        };
        let Ok(addr) = listener.local_addr() else {
            return Outcome::failed(Failure::Audio);
        };
        if listener.set_nonblocking(true).is_err() {
            return Outcome::failed(Failure::Audio);
        }
        command.args([
            "-f",
            "s16le",
            "-ar",
            &SYSTEM_AUDIO_SAMPLE_RATE_HZ.to_string(),
            "-ac",
            &SYSTEM_AUDIO_CHANNEL_COUNT.to_string(),
            "-i",
            &format!("tcp://{addr}"),
        ]);
        Some((listener, scope.to_owned()))
    } else {
        None
    };
    command.args(["-vf", &filter]);
    if listener.is_some() {
        command.args([
            "-map",
            "0:v:0",
            "-map",
            "1:a:0",
            "-af",
            "aresample=async=1:min_hard_comp=0.100:first_pts=0,volume=2.2,alimiter=limit=0.98",
            "-thread_queue_size",
            "512",
            "-c:a",
            "aac",
            "-b:a",
            "192k",
            "-ar",
            "48000",
            "-ac",
            "2",
        ]);
    } else {
        command.arg("-an");
    }
    if config.runtime_capture_mode == RuntimeCaptureMode::Window {
        // A minimized WGC source can block even after q. Flush short fragments so the
        // stop deadline doesn't cost a whole GOP. Leave keyframe cadence unchanged.
        command.args(["-frag_duration", "500000", "-flush_packets", "1"]);
    }
    // Encoder lookahead delays frame= progress, especially on libx264. Sample the
    // pre-encode CFR clock separately, but never declare success from input alone.
    command.args([
        "-stats_enc_pre:v",
        "pipe:1",
        "-stats_enc_pre_fmt:v",
        if config.uses_nvenc_window_timing(listener.is_some()) {
            "source={n}:{ti}"
        } else {
            "source={n}"
        },
    ]);
    config.append_output(&mut command);
    if let Some(cancelled) = Outcome::before_spawn(control, &mut restart, || availability(input)) {
        return cancelled;
    }
    let mode = config.runtime_capture_mode;
    tracing::info!(?mode, effective = ?config.transport, encoder = config.video_encoder, input_rate = config.input_rate(), output_rate = config.output_frame_rate, "Starting recording segment");
    let mut child = match command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
    {
        Ok(child) => child,
        Err(error) => {
            tracing::error!(%error, "Could not launch recorder");
            return Outcome::failed(Failure::Unknown);
        }
    };
    let frames = Arc::new(AtomicU64::new(0));
    let counter = frames.clone();
    let media_clock = Arc::new(Mutex::new(None));
    let sample = media_clock.clone();
    let rate = config.output_frame_rate as f64;
    let progress = child.stdout.take().map(|stream| {
        thread::spawn(move || {
            let mut last_progress = None;
            for line in BufReader::new(stream).lines().map_while(Result::ok) {
                let Some((field, value)) = line.split_once('=') else {
                    continue;
                };
                if field == "frame" {
                    if let Ok(count) = value.trim().parse::<u64>() {
                        counter.store(count, Ordering::Relaxed);
                    }
                } else if field == "progress" {
                    last_progress = Some((Instant::now(), value == "end"));
                } else if field == "source" && counter.load(Ordering::Relaxed) == 0 {
                    if let (Some(elapsed), Ok(mut clock)) =
                        (source_elapsed(value, rate), sample.lock())
                    {
                        *clock = Instant::now().checked_sub(elapsed);
                    }
                }
            }
            last_progress
        })
    });
    let stderr = child
        .stderr
        .take()
        .map(|stream| thread::spawn(move || diagnostics(stream)));
    let audio = listener.map(|(listener, mode)| start_audio(listener, mode, capture_audio));
    let mut transition = None;
    let mut stop_at = None;
    let mut q_written = None;
    let mut origin = None;
    let mut next_check = Instant::now();
    let mut drop_warned = false;
    let status = loop {
        if transition.is_none() {
            if control.stopping() {
                transition = Some(Transition::Stop);
            } else if Instant::now() >= next_check {
                next_check = Instant::now() + WINDOW_CAPTURE_STATUS_POLL_INTERVAL;
                transition = match (mode, availability(input)) {
                    (_, WindowCaptureAvailability::Closed) => {
                        Some(Transition::Failure(Failure::Access))
                    }
                    (RuntimeCaptureMode::Window, WindowCaptureAvailability::Minimized) => {
                        Some(Transition::Switch(RuntimeCaptureMode::Black))
                    }
                    (RuntimeCaptureMode::Black, WindowCaptureAvailability::Available) => {
                        Some(Transition::Switch(RuntimeCaptureMode::Window))
                    }
                    _ => None,
                };
            }
        }
        match child.try_wait() {
            Ok(Some(status)) => break Some(Ok(status)),
            Err(error) => break Some(Err(error)),
            Ok(None) => {}
        }
        if transition.is_none() {
            let count = frames.load(Ordering::Relaxed);
            if let Some(audio) = &audio {
                if audio.capture.is_finished() || audio.writer.is_finished() {
                    transition = Some(Transition::Failure(Failure::Audio));
                }
                if !drop_warned && audio.stats.dropped_chunks.load(Ordering::Relaxed) > 0 {
                    drop_warned = true;
                    tracing::warn!("Audio chunks dropped under backpressure");
                }
            }
            if origin.is_none() && transition.is_none() {
                let ready = audio
                    .as_ref()
                    .is_none_or(|audio| audio.stats.written_chunks.load(Ordering::Relaxed) > 0);
                let clock = media_clock.lock().ok().and_then(|sample| *sample);
                if let Some(start) = clock.filter(|_| count > 0 && ready) {
                    if let Err(reason) = control.media_started(start) {
                        transition = Some(if control.stopping() {
                            Transition::Stop
                        } else {
                            tracing::warn!(%reason, "Recording media was not ready");
                            Transition::Failure(Failure::Audio)
                        });
                    } else {
                        origin = Some(start);
                        if restart
                            .take()
                            .is_some_and(|reply| reply.send(Restart::Window(start)).is_err())
                        {
                            transition = Some(Transition::Failure(Failure::Unknown));
                        } else {
                            control.update_warning(mode, config.clocked);
                        }
                    }
                } else if Instant::now() >= deadline {
                    transition = Some(Transition::Failure(if ready {
                        Failure::Timeout
                    } else {
                        Failure::Audio
                    }));
                }
            }
        }
        if transition.is_some() {
            q_written = request_ffmpeg_graceful_stop(
                &mut stop_at,
                &mut child,
                &audio.as_ref().map(|a| &a.capture_stop),
                &audio.as_ref().map(|a| &a.writer_stop),
            );
            break None;
        }
        thread::sleep(Duration::from_millis(25));
    };
    let audio_ok = audio.is_none_or(AudioWorkers::join);
    let count = frames.load(Ordering::Relaxed);
    let clocked = config.clocked;
    let finish = move |stopped: Option<&dyn SegmentControl>| {
        let status = match status {
            Some(status) => status,
            None => wait_for_stop(&mut child, stop_at, transition, origin.is_some(), clocked),
        };
        let success = match status {
            Ok(status) => status.success(),
            Err(error) => {
                tracing::error!(%error, "Cannot wait for recorder");
                if let Err(error) = child.kill() {
                    tracing::warn!(%error, "Recorder kill failed");
                }
                if let Err(error) = child.wait() {
                    tracing::warn!(%error, "Recorder reap failed");
                }
                false
            }
        };
        let wait_done = Instant::now();
        let last_progress = progress.and_then(|reader| match reader.join() {
            Ok(sample) => sample,
            Err(_) => {
                tracing::warn!("Progress reader failed");
                None
            }
        });
        let (failure, q_seen) = stderr
            .and_then(|reader| reader.join().ok())
            .unwrap_or((Failure::Unknown, None));
        let drained = Instant::now();
        if let Some(stop) = stopped.and_then(SegmentControl::stop_cutoff) {
            let offset = |at| stop_offset_ms(stop, at);
            tracing::info!(
                stop_request_ms = stop_at.map(offset),
                q_written_ms = q_written.map(offset),
                q_seen_ms = q_seen.map(offset),
                last_progress_ms = last_progress.map(|(at, _)| offset(at)),
                progress_end = last_progress.map(|(_, end)| end),
                wait_done_ms = offset(wait_done),
                readers_done_ms = offset(drained),
                "Clocked window stop offsets"
            );
        }
        let count = frames.load(Ordering::Relaxed);
        tracing::info!(
            ?transition,
            frames = count,
            success,
            stop_ms = stop_at.map(|at| drained.duration_since(at).as_millis()),
            "Recording segment ended"
        );
        (
            success && audio_ok && (origin.is_none() || count > 0),
            count,
            failure,
        )
    };
    if let (Some(reason @ Transition::Switch(RuntimeCaptureMode::Black)), Some(requested)) =
        (transition, stop_at)
    {
        if origin.is_some() && count > 0 {
            debug_assert!(drain.is_none());
            // q has been sent and audio joined. Keep at most one closing writer
            // while black is live. A restore wakes WGC even after a long minimize.
            *drain = Some(WindowDrain {
                black_deadline: requested + FFMPEG_MODE_SWITCH_TO_BLACK_TIMEOUT,
                finish: Box::new(move || {
                    let (complete, frames, _) = finish(None);
                    complete.then_some(frames)
                }),
            });
            return Outcome {
                transition: reason,
                frames: count,
                duration: Duration::from_secs_f64(count as f64 / rate),
                damaged: false,
            };
        }
    }
    let stopped = (clocked && matches!(transition, Some(Transition::Stop)))
        .then_some(&*control as &dyn SegmentControl);
    let (complete, count, failure) = finish(stopped);
    let transition = transition.unwrap_or_else(|| {
        if control.stopping() {
            Transition::Stop
        } else if !audio_ok {
            Transition::Failure(Failure::Audio)
        } else if availability(input) == WindowCaptureAvailability::Minimized
            && mode == RuntimeCaptureMode::Window
        {
            Transition::Switch(RuntimeCaptureMode::Black)
        } else {
            Transition::Failure(failure)
        }
    });
    let mut outcome = Outcome {
        transition,
        frames: count,
        duration: Duration::from_secs_f64(count as f64 / rate),
        damaged: !complete,
    };
    if let Some(reply) = restart {
        // A short restore can first report encoded frames while flushing q. The
        // joined reader's sample, not the flush time, ends the preceding black span.
        outcome.damaged |= stop_at.is_none()
            || failure != Failure::Unknown
            || (count == 0 && mp4::probe_mp4(config.output_path).is_usable_segment());
        let sample = media_clock.lock().ok().and_then(|sample| *sample);
        return outcome
            .finish_restart(reply, sample, availability(input), || control.stop_cutoff());
    }
    outcome
}

fn wait_for_stop(
    child: &mut Child,
    stop_at: Option<Instant>,
    transition: Option<Transition>,
    started: bool,
    clocked: bool,
) -> std::io::Result<std::process::ExitStatus> {
    let timeout = match transition {
        _ if clocked && started => Duration::from_millis(1800),
        Some(Transition::Stop) if started => FFMPEG_STOP_TIMEOUT,
        Some(Transition::Switch(RuntimeCaptureMode::Black)) if started => {
            FFMPEG_MODE_SWITCH_TO_BLACK_TIMEOUT
        }
        Some(Transition::Switch(_)) if started => FFMPEG_MODE_SWITCH_TO_WINDOW_TIMEOUT,
        _ => Duration::from_millis(500),
    };
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(status);
        }
        if stop_at.is_none_or(|at| at.elapsed() >= timeout) {
            break;
        }
        thread::sleep(Duration::from_millis(25));
    }
    tracing::warn!(
        ?transition,
        stop_ms = stop_at.map(|at| at.elapsed().as_millis()),
        "Recorder missed its stop deadline"
    );
    child.kill()?;
    child.wait()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stopped_restore_needs_both_a_cutoff_and_a_waiting_black_writer() {
        for (cutoff, waiting) in [(None, true), (Some(Instant::now()), false)] {
            let (reply, result) = mpsc::channel();
            let result = waiting.then_some(result);
            let outcome = Outcome::empty(Transition::Stop).finish_restart(
                reply,
                None,
                WindowCaptureAvailability::Available,
                || cutoff,
            );
            assert!(outcome.damaged);
            if let Some(result) = result {
                assert_eq!(
                    result.try_recv().unwrap_err(),
                    mpsc::TryRecvError::Disconnected
                );
            }
        }
    }

    #[test]
    fn a_flushed_restore_uses_the_sample_without_consulting_a_later_stop() {
        let origin = Instant::now();
        let (reply, result) = mpsc::channel();
        let mut window = Outcome::empty(Transition::Switch(RuntimeCaptureMode::Black));
        window.frames = 1;
        let outcome = window.finish_restart(
            reply,
            Some(origin),
            WindowCaptureAvailability::Minimized,
            || panic!("A later Stop cannot move the restore boundary"),
        );
        assert!(outcome.clean() && !outcome.bounced());
        assert!(matches!(result.try_recv(), Ok(Restart::Window(at)) if at == origin));
    }

    #[test]
    fn stop_offsets_distinguish_old_progress_from_shutdown() {
        let progress = Instant::now();
        let stop = progress + Duration::from_millis(75);
        assert_eq!(stop_offset_ms(stop, progress), -75);
        assert_eq!(stop_offset_ms(stop, stop), 0);
        assert_eq!(stop_offset_ms(stop, stop + Duration::from_millis(25)), 25);
    }

    #[test]
    fn only_a_reported_quit_acknowledgement_has_a_timestamp() {
        assert!(diagnostics(&b"Press [q] to stop, [?] for help\n"[..])
            .1
            .is_none());
        let path = r"Opening an output file: C:\Recordings\[q] command received. Exiting.mp4.";
        assert!(diagnostics(path.as_bytes()).1.is_none());
        assert!(
            diagnostics(&b"\r\n\r\n[q] command received. Exiting.\r\n\r\n"[..])
                .1
                .is_some()
        );
    }

    #[test]
    fn output_paths_are_not_restart_failures() {
        let paths = concat!(
            "[info] Output #0, mp4, to 'C:\\Disk Full\\segment.mp4':\n",
            "[out#0/mp4 @ 123] [verbose] Output file #0 (C:\\Access Denied\\segment.mp4):\n",
        );
        assert_eq!(diagnostics(paths.as_bytes()).0, Failure::Unknown);
        for (error, expected) in [
            (
                "[out#0/mp4 @ 123] [error] Error writing trailer",
                Failure::Storage,
            ),
            ("[error] Access denied in C:\\[info] files", Failure::Access),
            ("Failed to map input resource", Failure::Device),
        ] {
            assert_eq!(
                diagnostics(format!("{paths}{error}\n").as_bytes()).0,
                expected
            );
        }
    }

    #[test]
    fn source_clock_uses_one_60_fps_tick_after_the_input_time() {
        assert_eq!(
            source_elapsed("8:0.13889", 60.0),
            Some(Duration::from_secs_f64(0.13889 + 1.0 / 60.0))
        );
        for value in ["8", "8:N/A", "8:0.125", "8:0.150"] {
            assert_eq!(
                source_elapsed(value, 60.0),
                Some(Duration::from_millis(150))
            );
        }
    }

    #[test]
    fn source_clock_keeps_input_time_within_the_output_interval() {
        let elapsed = source_elapsed("8:0.27778", 30.0).unwrap();
        assert_eq!(elapsed, Duration::from_secs_f64(0.27778 + 1.0 / 30.0));
        for value in [
            "8", "8:", "8:N/A", "8:NaN", "8:inf", "8:-1", "8:0.24", "8:0.3",
        ] {
            assert_eq!(
                source_elapsed(value, 30.0),
                Some(Duration::from_millis(300))
            );
        }
        assert_eq!(source_elapsed("bad:0.27778", 30.0), None);
    }
}
