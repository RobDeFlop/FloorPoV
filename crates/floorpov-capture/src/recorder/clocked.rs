//! Opt-in window recorder. One monotonic cutoff controls continuous audio and paced black video.
use super::*;
use crate::audio_pipeline::{
    AudioPipelineStats, SYSTEM_AUDIO_CHANNEL_COUNT, SYSTEM_AUDIO_QUEUE_CAPACITY,
    SYSTEM_AUDIO_SAMPLE_RATE_HZ,
};
use crate::ffmpeg::CREATE_NO_WINDOW;
use crate::segment_runner::{Restart, FFMPEG_STOP_TIMEOUT, WINDOW_CAPTURE_STATUS_POLL_INTERVAL};
use crate::{mp4, packets};
use std::io::Write;
use std::os::windows::process::CommandExt;
use std::process::{ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::thread::{self, sleep, JoinHandle};

#[cfg(feature = "qualification")]
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Fault {
    NoPcm,
    Disconnect,
    KillAac,
    KillBlack,
    ProcessCrash,
}

#[cfg(feature = "qualification")]
pub type Injection = Arc<std::sync::OnceLock<Fault>>;

pub fn frame_index(start: Instant, at: Instant, rate: u32) -> u64 {
    (at.saturating_duration_since(start).as_secs_f64() * rate as f64).round() as u64
}

pub fn sample_index(start: Instant, at: Instant) -> usize {
    (at.saturating_duration_since(start).as_secs_f64() * SYSTEM_AUDIO_SAMPLE_RATE_HZ as f64).round()
        as usize
}

pub fn join<T>(worker: JoinHandle<Result<T, String>>) -> Result<T, String> {
    worker
        .join()
        .map_err(|_| "A recording worker stopped unexpectedly.".to_owned())?
}

// Fail the attempt, not the session. A peer may still be polling or blocked on a pipe.
fn run_writer<T>(
    interrupted: &AtomicBool,
    run: impl FnOnce() -> Result<T, String>,
) -> Result<T, String> {
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(run))
        .unwrap_or_else(|_| Err("A recording worker stopped unexpectedly.".into()));
    if result.is_err() {
        interrupted.store(true, Ordering::Release);
    }
    result
}

pub fn spawn_writer<T: Send + 'static>(
    interrupted: Arc<AtomicBool>,
    run: impl FnOnce(&AtomicBool) -> Result<T, String> + Send + 'static,
) -> JoinHandle<Result<T, String>> {
    thread::spawn(move || run_writer(&interrupted, || run(&interrupted)))
}

// Keep ownership of the child outside the pipe writer. A blocked write must not prevent
// the recorder from terminating a stalled encoder after Stop or a sibling failure.
fn pipe_writer<T: Send>(
    mut command: Command,
    state: &ReadClock,
    interrupted: &AtomicBool,
    #[cfg(feature = "qualification")] crash: (&Injection, Fault),
    feed: impl FnOnce(ChildStdin) -> Result<T, String> + Send,
) -> Result<T, String> {
    let mut child = command
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::piped())
        .spawn()
        .map_err(|error| error.to_string())?;
    let Some(stdin) = child.stdin.take() else {
        child.kill().map_err(|error| error.to_string())?;
        child.wait().map_err(|error| error.to_string())?;
        return Err("The encoder input pipe is unavailable.".into());
    };
    thread::scope(|scope| {
        // Notify the other writer before waiting for this encoder to flush or time out.
        let writer = scope.spawn(move || run_writer(interrupted, || feed(stdin)));
        let mut draining = None;
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break Ok(status),
                Ok(None) => {}
                Err(error) => break Err(error.to_string()),
            }
            #[cfg(feature = "qualification")]
            if crash.0.get() == Some(&crash.1) {
                break Err("Test encoder crash".to_owned());
            }
            let finished = writer.is_finished();
            let (stopping, cutoff) = {
                let gate = state();
                (gate.stopping, gate.cutoff)
            };
            let failed = interrupted.load(Ordering::Acquire);
            if finished || stopping || failed {
                let since = draining.get_or_insert_with(|| cutoff.unwrap_or_else(Instant::now));
                let timeout = if finished && !failed {
                    FFMPEG_STOP_TIMEOUT
                } else {
                    Duration::from_millis(1800)
                };
                if since.elapsed() >= timeout {
                    break Err("The encoder did not drain before its deadline.".to_owned());
                }
            }
            sleep(Duration::from_millis(10));
        };
        if !matches!(&status, Ok(exit) if exit.success()) {
            interrupted.store(true, Ordering::Release);
        }
        if status.is_err() {
            if let Err(error) = child.kill() {
                tracing::warn!(%error, "Cannot terminate the stalled encoder");
            }
            if let Err(error) = child.wait() {
                tracing::warn!(%error, "Cannot reap the stalled encoder");
            }
        }
        let result = writer
            .join()
            .map_err(|_| "The encoder input worker stopped unexpectedly.")?;
        if !status?.success() {
            return Err("The encoder exited without flushing its recording.".into());
        }
        result
    })
}

pub fn write_pcm(
    mut writer: impl Write,
    blocks: impl IntoIterator<Item = Vec<u8>>,
    state: &ReadClock,
    start: Instant,
    mut ready: Option<(usize, mpsc::Sender<()>)>,
) -> Result<(), String> {
    let mut sent = 0;
    let mut end = None;
    let mut pending = Vec::new();
    for mut chunk in blocks {
        if end.is_none() {
            let gate = state();
            match gate.cutoff {
                Some(at) => {
                    let total = sample_index(start, at) * SYSTEM_AUDIO_CHANNEL_COUNT * 2;
                    if total < sent {
                        return Err("PCM already passed the cutoff".into());
                    }
                    end = Some(total);
                    pending.append(&mut chunk);
                    chunk = std::mem::take(&mut pending);
                }
                None if gate.stopping => return Err("Audio interrupted before Stop".into()),
                // Keep one block until a simultaneous Stop can be observed.
                None => std::mem::swap(&mut pending, &mut chunk),
            }
        }
        let bytes = end.map_or(chunk.len(), |total| chunk.len().min(total - sent));
        writer
            .write_all(&chunk[..bytes])
            .map_err(|error| error.to_string())?;
        sent += bytes;
        if let Some((_, signal)) = ready.take_if(|(preroll, _)| sent > *preroll) {
            signal.send(()).map_err(|_| "Audio start cancelled")?;
        }
        if end == Some(sent) {
            return Ok(());
        }
    }
    Err("PCM stopped before the cutoff".into())
}

pub fn pcm_blocks(first: Vec<u8>, rx: mpsc::Receiver<Vec<u8>>) -> impl Iterator<Item = Vec<u8>> {
    // A disconnected device can leave the queue open without supplying the next block.
    std::iter::once(first).chain(std::iter::from_fn(move || {
        rx.recv_timeout(Duration::from_millis(500)).ok()
    }))
}

fn continuous_audio(
    binary: PathBuf,
    path: PathBuf,
    control: &mut impl CaptureControl,
    source: &'static str,
    capture_audio: AudioCapture,
    #[cfg(feature = "qualification")] fault: Injection,
) -> Result<JoinHandle<Result<(), String>>, String> {
    let state = control.clock();
    let (ready, opened) = mpsc::channel();
    let (origin_tx, origin_rx) = mpsc::channel();
    let (written, confirmed) = mpsc::channel();
    let worker = spawn_writer(control.writer_interrupted().clone(), move |interrupted| {
        thread::scope(|scope| {
            let (tx, rx) = mpsc::sync_channel(SYSTEM_AUDIO_QUEUE_CAPACITY);
            let (stop_capture, stop) = mpsc::channel();
            let (clock_tx, clock_rx) = mpsc::channel();
            let stats = Arc::new(AudioPipelineStats::default());
            let capture_stats = stats.clone();
            #[cfg(feature = "qualification")]
            let absent = fault.get() == Some(&Fault::NoPcm);
            let capture = scope.spawn(move || {
                #[cfg(feature = "qualification")]
                if absent {
                    return Err("No generated PCM".into());
                }
                capture_audio(tx, stop, capture_stats, source.into(), Some(clock_tx))
            });
            let first = rx
                .recv_timeout(Duration::from_secs(2))
                .map_err(|_| "No PCM arrived before recording")?;
            let start = clock_rx.recv().map_err(|_| "Missing audio clock")?;
            ready.send(()).map_err(|_| "Recording cancelled")?;
            let origin = match origin_rx.recv_timeout(Duration::from_secs(5)) {
                Ok(origin) => origin,
                // A pre-media retry can release preroll without opening an AAC writer.
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    drop(stop_capture);
                    drop(rx);
                    return capture
                        .join()
                        .map_err(|_| "Audio capture stopped unexpectedly")?;
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    return Err("Video clock unavailable for audio preroll".into());
                }
            };
            if capture.is_finished() || origin < start {
                return Err("The audio source was unavailable at video startup.".into());
            }
            let skipped = sample_index(start, origin);
            let filter = format!(
                "atrim=start_sample={skipped},asetpts=PTS-STARTPTS,\
                 aresample=async=1:min_hard_comp=0.100:first_pts=0,volume=2.2,alimiter=limit=0.98"
            );
            let mut command = Command::new(binary);
            command
                .args([
                    "-nostdin",
                    "-v",
                    "error",
                    "-xerror",
                    "-f",
                    "s16le",
                    "-ar",
                    "48000",
                    "-ac",
                    "2",
                    "-i",
                    "pipe:0",
                    "-af",
                    &filter,
                    "-c:a",
                    "aac",
                    "-b:a",
                    "192k",
                    // Flush recoverable fragments but preserve the AAC priming edit on clean EOF.
                    "-movflags",
                    "+hybrid_fragmented+delay_moov",
                    "-frag_duration",
                    "500000",
                    "-flush_packets",
                    "1",
                ])
                .arg(path);
            let result = pipe_writer(
                command,
                &state,
                interrupted,
                #[cfg(feature = "qualification")]
                (&fault, Fault::KillAac),
                |stdin| {
                    let blocks = pcm_blocks(first, rx).take_while(|_| {
                        #[cfg(feature = "qualification")]
                        if fault.get() == Some(&Fault::Disconnect) {
                            return false;
                        }
                        !interrupted.load(Ordering::Acquire)
                            && stats.dropped_chunks.load(Ordering::Relaxed) == 0
                    });
                    let preroll = skipped * SYSTEM_AUDIO_CHANNEL_COUNT * 2;
                    write_pcm(stdin, blocks, &state, start, Some((preroll, written)))
                },
            );
            drop(stop_capture);
            capture
                .join()
                .map_err(|_| "Audio capture stopped unexpectedly")??;
            if stats.dropped_chunks.load(Ordering::Relaxed) != 0 {
                return Err("Audio samples were lost during capture.".into());
            }
            result
        })
    });
    if opened.recv().is_err() {
        join(worker)?;
        return Err("Audio ended before startup".into());
    }
    control.set_audio_start(Some(Box::new(move |origin| {
        origin_tx
            .send(origin)
            .map_err(|_| "Audio stopped before video opened")?;
        confirmed
            .recv_timeout(Duration::from_secs(2))
            .map_err(|_| "The audio writer did not start.".into())
    })));
    Ok(worker)
}

pub struct BlackWriter {
    pub path: PathBuf,
    pub writer: JoinHandle<Result<u64, String>>,
    pub next: mpsc::Receiver<mpsc::Sender<Restart>>,
}

impl BlackWriter {
    pub fn finish(self, paths: &mut Vec<PathBuf>) -> Result<u64, String> {
        let written = join(self.writer)?;
        if written > 0 {
            paths.push(self.path);
        }
        Ok(written)
    }
}

pub fn finish_window_drain(
    frames: Option<u64>,
    interrupted: &AtomicBool,
    finish_black: impl FnOnce() -> Result<u64, String>,
) -> Result<u64, String> {
    frames.ok_or_else(|| {
        // The provisional switch can look clean until the readers join. Start the
        // stalled-pipe deadline before waiting for a blocked black writer.
        interrupted.store(true, Ordering::Release);
        probe::invalidate();
        if let Err(error) = finish_black() {
            tracing::warn!(%error, "Black writer failed while draining the window");
        }
        "Window writer did not flush".into()
    })
}

pub enum ClockedVideo {
    Complete(u64),
    RetryPrevious { next_segment: usize },
}

pub fn finish_attempt<C: CaptureControl>(
    control: &mut C,
    worker: Option<JoinHandle<Result<(), String>>>,
    video: Result<ClockedVideo, String>,
    verify_previous: impl FnOnce(&C) -> Result<(), String>,
) -> Result<ClockedVideo, String> {
    // A window can exit because its peer failed. Without a real cutoff, PCM cannot finish.
    let video = match video {
        Ok(ClockedVideo::Complete(_)) if control.stop_cutoff().is_none() => {
            Err("Recording interrupted before Stop".into())
        }
        other => other,
    };
    if video.is_err() {
        control.writer_interrupted().store(true, Ordering::Release);
    }
    // Disconnect before joining: a pre-media retry has no video origin to send.
    control.set_audio_start(None);
    let sound = worker
        .map(join)
        .transpose()
        .inspect_err(|reason| tracing::error!(%reason, "Continuous audio failed"));
    let video = video?;
    sound?;
    if control.writer_interrupted().load(Ordering::Acquire) {
        return Err("A recording writer was interrupted.".into());
    }
    if matches!(video, ClockedVideo::RetryPrevious { .. }) {
        control.verify_replacement(verify_previous)?;
    }
    Ok(video)
}

impl CaptureOptions {
    pub(super) fn record_clocked(
        &self,
        binary: PathBuf,
        plan: &mut Plan,
        control: &mut impl CaptureControl,
    ) -> Result<(), String> {
        if control.stopping() {
            return Err(CANCELLED.into());
        }
        let audio_path = control.workspace().join("continuous.m4a");
        let source = plan.audio.take();
        let audio = source
            .map(|source| {
                continuous_audio(
                    binary.clone(),
                    audio_path.clone(),
                    control,
                    source,
                    self.capture_audio,
                    #[cfg(feature = "qualification")]
                    plan.fault.clone(),
                )
            })
            .transpose()?;
        let with_audio = audio.is_some();
        let mut parts = Vec::new();
        let result = self.clocked_video(plan, control, &mut parts);
        let attempt = finish_attempt(control, audio, result, |control| {
            plan.audio = source;
            plan.verify(self, &|| control.stopping())
        })
        .inspect_err(|reason| {
            tracing::error!(%reason, "Clocked capture interrupted");
            // Silent clips can use normal partial publication. Never publish silent
            // footage as recovery for a session that requested audio.
            if !with_audio && !control.starting() {
                for part in &parts {
                    control.finished_segment(part.clone(), Duration::ZERO);
                }
            }
        })?;
        let recorded = match attempt {
            ClockedVideo::Complete(frames) => frames,
            ClockedVideo::RetryPrevious { next_segment } => {
                return self.record_previous(plan, control, next_segment);
            }
        };
        let (elapsed, release) = {
            let read_clock = control.clock();
            let gate = read_clock();
            let cutoff = gate.cutoff.ok_or("Stop not requested")?;
            (
                cutoff.saturating_duration_since(gate.started_at.ok_or("Missing video origin")?),
                cutoff.elapsed(),
            )
        };
        let frames = (elapsed.as_secs_f64() * plan.rate as f64).round() as u64;
        tracing::info!(
            capture_release_ms = release.as_millis(),
            recorded_frames = recorded,
            requested_frames = frames,
            "Clocked capture released"
        );
        let joining = Instant::now();
        let video = control.workspace().join("video.mp4");
        control.join_video(&binary, &parts, &video)?;
        let muxing = Instant::now();
        let output = finish_tracks(
            &binary,
            video,
            with_audio.then_some(audio_path),
            recorded,
            frames,
        )?;
        let verifying = Instant::now();
        packets::verify_clocked(
            &binary,
            &output,
            frames,
            plan.rate,
            with_audio.then_some(elapsed),
        )?;
        tracing::info!(
            join_ms = (muxing - joining).as_millis(),
            mux_ms = (verifying - muxing).as_millis(),
            verify_ms = verifying.elapsed().as_millis(),
            "Clocked tracks ready for publication"
        );
        control.finished_segment(output, elapsed);
        Ok(())
    }

    pub(super) fn clocked_video(
        &self,
        plan: &mut Plan,
        control: &mut impl CaptureControl,
        paths: &mut Vec<PathBuf>,
    ) -> Result<ClockedVideo, String> {
        let mut count = 0;
        let mut index = 0;
        let mut closing: Option<BlackWriter> = None;
        loop {
            let starting = control.starting();
            if starting && plan.writer.clocked_binary().is_none() {
                return Ok(ClockedVideo::RetryPrevious {
                    next_segment: index,
                });
            }
            if starting {
                if Instant::now() >= plan.deadline || control.stopping() {
                    return Err("The recording did not start.".into());
                }
                plan.mode = match availability(&plan.input) {
                    WindowCaptureAvailability::Closed => {
                        return Err(Failure::Access.message(plan.width, plan.height))
                    }
                    WindowCaptureAvailability::Minimized => RuntimeCaptureMode::Black,
                    WindowCaptureAvailability::Available => RuntimeCaptureMode::Window,
                };
                if plan.mode == RuntimeCaptureMode::Black
                    && plan.transport != Transport::Baseline
                    && !plan.writer.enhanced()
                {
                    plan.transport = Transport::Baseline;
                    plan.verify_clocked_candidates(self, &|| control.stopping())?;
                }
            }
            let restart = if let Some(black) = closing.take() {
                let Ok(reply) = black.next.recv() else {
                    count += black.finish(paths)?;
                    break;
                };
                closing = Some(black);
                plan.mode = RuntimeCaptureMode::Window;
                plan.deadline = Instant::now() + Duration::from_secs(5);
                Some(reply)
            } else {
                None
            };
            let mut drain = None;
            let path = build_segment_output_path(control.workspace(), index);
            let result = self.recheck_device(plan, control).map(|retry| {
                if retry {
                    return None;
                }
                index += 1;
                Some(run_segment(
                    &plan.config(self, &path),
                    &plan.input,
                    control,
                    plan.deadline,
                    &mut drain,
                    restart,
                    self.capture_audio,
                ))
            });
            // Reap both writers even when one fails. Black ends at the next confirmed
            // window origin, not when the OS first reports the window as available.
            let restoring = closing.is_some();
            let mut finish_black = || closing.take().map_or(Ok(0), |writer| writer.finish(paths));
            let flushed = drain
                .map(|window| {
                    finish_window_drain(
                        window.finish(),
                        control.writer_interrupted(),
                        &mut finish_black,
                    )
                })
                .transpose()?;
            // A flush-only restore never cleared the minimized warning.
            let visible = !restoring || flushed.is_some();
            if restoring {
                match &result {
                    Ok(Some(window)) if window.bounced() => continue,
                    Ok(Some(window)) if window.clean() => {}
                    _ => {
                        probe::invalidate();
                        control.writer_interrupted().store(true, Ordering::Release);
                    }
                }
            }
            let black = finish_black();
            let Some(window) = result? else {
                plan.verify_clocked_candidates(self, &|| control.stopping())?;
                continue;
            };
            let frames = flushed.unwrap_or(window.frames);
            if frames > 0 {
                paths.push(path.clone());
                count += frames;
            }
            count += black?;
            if control.starting() {
                if frames == 0 && !mp4::probe_mp4(&path).is_usable_segment() && !control.stopping()
                {
                    if let Transition::Failure(failure) = window.transition {
                        plan.retry(failure)?;
                        plan.verify_clocked_candidates(self, &|| control.stopping())?;
                        continue;
                    }
                    if matches!(window.transition, Transition::Switch(_)) {
                        continue;
                    }
                }
                return Err("The recorder exited before video and audio were ready.".into());
            }
            if !window.clean() {
                probe::invalidate();
                return Err("The selected window did not finish cleanly.".into());
            }
            if control.writer_interrupted().load(Ordering::Acquire) {
                return Err("A recording writer was interrupted.".into());
            }
            if control.stopping() {
                let read_clock = control.clock();
                let gate = read_clock();
                let stop = gate.cutoff.ok_or("Recording interrupted before Stop")?;
                let origin = gate.started_at.ok_or("Missing video origin")?;
                if count >= frame_index(origin, stop, plan.rate) {
                    break;
                }

                // Fill only the missing minimized interval, never missing gameplay.
                if availability(&plan.input) != WindowCaptureAvailability::Minimized {
                    return Err("Missing frames before Stop".into());
                }
            }
            if visible && plan.mode != RuntimeCaptureMode::Black {
                control.update_warning(RuntimeCaptureMode::Black, true);
            }
            plan.mode = RuntimeCaptureMode::Black;
            let path = build_segment_output_path(control.workspace(), index);
            index += 1;
            let (resume, next) = mpsc::channel();
            let command = self.black_command(plan, &path);
            let state = control.clock();
            let input = plan.input.clone();
            let rate = plan.rate;
            #[cfg(feature = "qualification")]
            let fault = plan.fault.clone();
            let writer = spawn_writer(control.writer_interrupted().clone(), move |interrupted| {
                pipe_writer(
                    command,
                    &state,
                    interrupted,
                    #[cfg(feature = "qualification")]
                    (&fault, Fault::KillBlack),
                    |stdin| {
                        write_black(
                            stdin,
                            &state,
                            interrupted,
                            || availability(&input),
                            rate,
                            count,
                            resume,
                        )
                    },
                )
            });
            closing = Some(BlackWriter { writer, next, path });
        }
        Ok(ClockedVideo::Complete(count))
    }

    fn black_command(&self, plan: &Plan, path: &Path) -> Command {
        let config = plan.config(self, path);
        let color = match plan.transport {
            Transport::Baseline => "format=yuv420p,setparams=range=limited:colorspace=unknown:color_primaries=bt709:color_trc=iec61966-2-1".to_owned(),
            _ => format!("format=bgra,hwupload,{}", ffmpeg::DIRECT_COLOR),
        };
        let filter = format!(
            "scale={}:{}:flags=neighbor,setsar=1,{color}",
            plan.width, plan.height
        );
        let mut command = config.command(false);
        command.args([
            "-nostdin",
            "-v",
            "error",
            "-xerror",
            "-f",
            "rawvideo",
            "-pixel_format",
            "yuv420p",
            "-video_size",
            "2x2",
            "-framerate",
            &plan.rate.to_string(),
            "-i",
            "pipe:0",
            "-vf",
            &filter,
            "-an",
            "-frag_duration",
            "500000",
            "-flush_packets",
            "1",
        ]);
        config.append_output(&mut command);
        command
    }
}

pub fn write_black(
    mut stdin: impl Write,
    state: &ReadClock,
    interrupted: &AtomicBool,
    availability: impl Fn() -> WindowCaptureAvailability,
    rate: u32,
    first: u64,
    resume: mpsc::Sender<mpsc::Sender<Restart>>,
) -> Result<u64, String> {
    let origin = state().started_at.ok_or("Missing black video clock")?;
    let mut count = first;
    let mut check = Instant::now();
    loop {
        if interrupted.load(Ordering::Acquire) {
            return Err("Black video interrupted".into());
        }
        let now = Instant::now();
        let mut cutoff = {
            let gate = state();
            if gate.stopping && gate.cutoff.is_none() {
                return Err("Recording interrupted before Stop".into());
            }
            gate.cutoff
        };
        if cutoff.is_none() && now >= check {
            check = now + WINDOW_CAPTURE_STATUS_POLL_INTERVAL;
            match availability() {
                WindowCaptureAvailability::Closed => return Err("Selected window closed".into()),
                WindowCaptureAvailability::Available if count > first => {
                    let (reply, result) = mpsc::channel();
                    resume.send(reply).map_err(|_| "Missing window writer")?;
                    let restart = loop {
                        if interrupted.load(Ordering::Acquire) {
                            return Err("Window restart interrupted".into());
                        }
                        let remaining = Duration::from_secs(6).saturating_sub(now.elapsed());
                        match result.recv_timeout(remaining.min(Duration::from_millis(33))) {
                            Err(mpsc::RecvTimeoutError::Timeout) if !remaining.is_zero() => {
                                continue
                            }
                            reply => break reply,
                        }
                    };
                    match restart {
                        Err(mpsc::RecvTimeoutError::Timeout) => {
                            return Err("Window restart timed out".into())
                        }
                        Err(mpsc::RecvTimeoutError::Disconnected) => {
                            return Err("Window restart failed".into())
                        }
                        Ok(Restart::Window(at)) => {
                            cutoff = Some(state().cutoff.map_or(at, |stop| stop.min(at)));
                        }
                        Ok(Restart::KeepBlack) => continue,
                    }
                }
                _ => {}
            }
        }
        let total = frame_index(origin, cutoff.unwrap_or(now), rate);
        // One 2x2 limited-range frame per tick. No desktop pixels cross this pipe.
        for _ in count..total {
            stdin
                .write_all(&[16, 16, 16, 16, 128, 128])
                .map_err(|error| error.to_string())?;
        }
        count = count.max(total);
        if cutoff.is_some() {
            return Ok(count - first);
        }
        let next = Duration::from_secs_f64((count + 1) as f64 / rate as f64);
        sleep(
            next.saturating_sub(origin.elapsed())
                .min(Duration::from_millis(33)),
        );
    }
}

pub fn finish_tracks(
    binary: &Path,
    video: PathBuf,
    audio: Option<PathBuf>,
    recorded: u64,
    frames: u64,
) -> Result<PathBuf, String> {
    if frames == 0 || recorded < frames {
        return Err("Recording ended before Stop".into());
    }
    if audio.is_none() && recorded == frames {
        return Ok(video);
    }
    let muxed = video.with_extension("complete.mp4");
    let mut mux = Command::new(binary);
    mux.creation_flags(CREATE_NO_WINDOW)
        .args(["-nostdin", "-n", "-v", "error", "-xerror", "-i"])
        .arg(&video);
    if let Some(path) = &audio {
        mux.arg("-i")
            .arg(path)
            .args(["-map", "0:v:0", "-map", "1:a:0"]);
    }
    if recorded > frames {
        // -frames:v can end the entire mux before it copies the last AAC packet.
        mux.args([
            "-bsf:v",
            &format!("trim=end_type=pkt_index:end={frames}"),
            "-use_editlist",
            "1",
            "-movie_timescale",
            "6000",
        ]);
    }
    let status = mux
        .args(["-c", "copy", "-movflags", "+faststart"])
        .arg(&muxed)
        .status()
        .map_err(|error| error.to_string())?;
    if !status.success() {
        return Err("Clocked MP4 mux failed".into());
    }
    Ok(muxed)
}
