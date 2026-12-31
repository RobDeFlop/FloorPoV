//! Opt-in window recorder. One monotonic cutoff controls continuous audio and paced black video.
use super::*;
use crate::recording::{mp4, packets};
use floorpov_capture::segment_runner::{
    Restart, FFMPEG_STOP_TIMEOUT, WINDOW_CAPTURE_STATUS_POLL_INTERVAL,
};
use std::io::Write;
use std::os::windows::process::CommandExt;
use std::process::{ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::thread::{self, sleep, JoinHandle};

#[cfg(test)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Fault {
    NoPcm,
    Disconnect,
    KillAac,
    KillBlack,
    ProcessCrash,
}

#[cfg(test)]
pub(super) type Injection = Arc<std::sync::OnceLock<Fault>>;

fn frame_index(start: Instant, at: Instant, rate: u32) -> u64 {
    (at.saturating_duration_since(start).as_secs_f64() * rate as f64).round() as u64
}

fn sample_index(start: Instant, at: Instant) -> usize {
    (at.saturating_duration_since(start).as_secs_f64() * SYSTEM_AUDIO_SAMPLE_RATE_HZ as f64).round()
        as usize
}

fn join<T>(worker: JoinHandle<Result<T, String>>) -> Result<T, String> {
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

fn spawn_writer<T: Send + 'static>(
    interrupted: Arc<AtomicBool>,
    run: impl FnOnce(&AtomicBool) -> Result<T, String> + Send + 'static,
) -> JoinHandle<Result<T, String>> {
    thread::spawn(move || run_writer(&interrupted, || run(&interrupted)))
}

// Keep ownership of the child outside the pipe writer. A blocked write must not prevent
// the recorder from terminating a stalled encoder after Stop or a sibling failure.
fn pipe_writer<T: Send>(
    mut command: Command,
    state: &SharedRecordingState,
    interrupted: &AtomicBool,
    #[cfg(test)] crash: (&Injection, Fault),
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
            #[cfg(test)]
            if crash.0.get() == Some(&crash.1) {
                break Err("Test encoder crash".to_owned());
            }
            let finished = writer.is_finished();
            let (stopping, cutoff) = {
                let gate = state.blocking_read();
                (gate.is_stopping, gate.stop_requested_at())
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

pub(super) fn write_pcm(
    mut writer: impl Write,
    blocks: impl IntoIterator<Item = Vec<u8>>,
    state: &SharedRecordingState,
    start: Instant,
    mut ready: Option<(usize, mpsc::Sender<()>)>,
) -> Result<(), String> {
    let mut sent = 0;
    let mut end = None;
    let mut pending = Vec::new();
    for mut chunk in blocks {
        if end.is_none() {
            let gate = state.blocking_read();
            match gate.stop_requested_at() {
                Some(at) => {
                    let total = sample_index(start, at) * SYSTEM_AUDIO_CHANNEL_COUNT * 2;
                    if total < sent {
                        return Err("PCM already passed the cutoff".into());
                    }
                    end = Some(total);
                    pending.append(&mut chunk);
                    chunk = std::mem::take(&mut pending);
                }
                None if gate.is_stopping => return Err("Audio interrupted before Stop".into()),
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

pub(super) fn pcm_blocks(
    first: Vec<u8>,
    rx: mpsc::Receiver<Vec<u8>>,
) -> impl Iterator<Item = Vec<u8>> {
    // A disconnected device can leave the queue open without supplying the next block.
    std::iter::once(first).chain(std::iter::from_fn(move || {
        rx.recv_timeout(Duration::from_millis(500)).ok()
    }))
}

fn continuous_audio(
    binary: PathBuf,
    path: PathBuf,
    session: &mut Session,
    source: &'static str,
    #[cfg(test)] fault: Injection,
) -> Result<JoinHandle<Result<(), String>>, String> {
    let state = session.state.clone();
    let (ready, opened) = mpsc::channel();
    let (origin_tx, origin_rx) = mpsc::channel();
    let (written, confirmed) = mpsc::channel();
    let worker = spawn_writer(session.writer_interrupted.clone(), move |interrupted| {
        thread::scope(|scope| {
            let (tx, rx) = mpsc::sync_channel(SYSTEM_AUDIO_QUEUE_CAPACITY);
            let (stop_capture, stop) = mpsc::channel();
            let (clock_tx, clock_rx) = mpsc::channel();
            let stats = Arc::new(AudioPipelineStats::default());
            let capture_stats = stats.clone();
            #[cfg(test)]
            let absent = fault.get() == Some(&Fault::NoPcm);
            let capture = scope.spawn(move || {
                #[cfg(test)]
                if absent {
                    return Err("No generated PCM".into());
                }
                audio_pipeline::run_system_audio_capture_to_queue(
                    tx,
                    stop,
                    capture_stats,
                    source.into(),
                    Some(clock_tx),
                )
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
                #[cfg(test)]
                (&fault, Fault::KillAac),
                |stdin| {
                    let blocks = pcm_blocks(first, rx).take_while(|_| {
                        #[cfg(test)]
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
    session.audio_start = Some(Box::new(move |origin| {
        origin_tx
            .send(origin)
            .map_err(|_| "Audio stopped before video opened")?;
        confirmed
            .recv_timeout(Duration::from_secs(2))
            .map_err(|_| "The audio writer did not start.".into())
    }));
    Ok(worker)
}

struct BlackWriter {
    path: PathBuf,
    writer: JoinHandle<Result<u64, String>>,
    next: mpsc::Receiver<mpsc::Sender<Restart>>,
}

impl BlackWriter {
    fn finish(self, paths: &mut Vec<PathBuf>) -> Result<u64, String> {
        let written = join(self.writer)?;
        if written > 0 {
            paths.push(self.path);
        }
        Ok(written)
    }
}

fn finish_window_drain(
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

enum ClockedVideo {
    Complete(u64),
    RetryPrevious { next_segment: usize },
}

fn finish_attempt(
    session: &mut Session,
    worker: Option<JoinHandle<Result<(), String>>>,
    video: Result<ClockedVideo, String>,
    verify_previous: impl FnOnce(&Session) -> Result<(), String>,
) -> Result<ClockedVideo, String> {
    // A window can exit because its peer failed. Without a real cutoff, PCM cannot finish.
    let video = match video {
        Ok(ClockedVideo::Complete(_)) if session.stop_cutoff().is_none() => {
            Err("Recording interrupted before Stop".into())
        }
        other => other,
    };
    if video.is_err() {
        session.writer_interrupted.store(true, Ordering::Release);
    }
    // Disconnect before joining: a pre-media retry has no video origin to send.
    drop(session.audio_start.take());
    let sound = worker
        .map(join)
        .transpose()
        .inspect_err(|reason| tracing::error!(%reason, "Continuous audio failed"));
    let video = video?;
    sound?;
    if session.writer_interrupted.load(Ordering::Acquire) {
        return Err("A recording writer was interrupted.".into());
    }
    if matches!(video, ClockedVideo::RetryPrevious { .. }) {
        session.verify_replacement(verify_previous)?;
    }
    Ok(video)
}

impl WindowsRecorder {
    pub(super) fn record_clocked(
        &self,
        binary: PathBuf,
        plan: &mut Plan,
        session: &mut Session,
    ) -> Result<(), String> {
        if session.stopping() {
            return Err(super::super::CANCELLED.into());
        }
        let audio_path = session.workspace.join("continuous.m4a");
        let source = plan.audio.take();
        let audio = source
            .map(|source| {
                continuous_audio(
                    binary.clone(),
                    audio_path.clone(),
                    session,
                    source,
                    #[cfg(test)]
                    self.fault.clone(),
                )
            })
            .transpose()?;
        let with_audio = audio.is_some();
        let mut parts = Vec::new();
        let result = self.clocked_video(plan, session, &mut parts);
        let attempt = finish_attempt(session, audio, result, |session| {
            plan.audio = source;
            plan.verify(self, &|| session.capture_cancelled())
        })
        .inspect_err(|reason| {
            tracing::error!(%reason, "Clocked capture interrupted");
            // Silent clips can use normal partial publication. Never publish silent
            // footage as recovery for a session that requested audio.
            if !with_audio && session.started.is_none() {
                for part in &parts {
                    session.finished_segment(part.clone(), Duration::ZERO);
                }
            }
        })?;
        let recorded = match attempt {
            ClockedVideo::Complete(frames) => frames,
            ClockedVideo::RetryPrevious { next_segment } => {
                return self.record_previous(plan, session, next_segment);
            }
        };
        let (elapsed, release) = {
            let gate = session.state.blocking_read();
            let cutoff = gate.stop_requested_at().ok_or("Stop not requested")?;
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
        let video = session.workspace.join("video.mp4");
        if !segments::publish_segments(
            &binary,
            &session.workspace,
            &parts,
            &[],
            &video,
            None,
            true,
        )?
        .is_complete()
        {
            return Err("Partial video join".into());
        }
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
        session.finished_segment(output, elapsed);
        Ok(())
    }

    fn clocked_video(
        &self,
        plan: &mut Plan,
        session: &mut Session,
        paths: &mut Vec<PathBuf>,
    ) -> Result<ClockedVideo, String> {
        let mut count = 0;
        let mut index = 0;
        let mut closing: Option<BlackWriter> = None;
        loop {
            let starting = session.started.is_some();
            if starting && plan.writer.clocked_binary().is_none() {
                return Ok(ClockedVideo::RetryPrevious {
                    next_segment: index,
                });
            }
            if starting {
                if Instant::now() >= plan.deadline || session.capture_cancelled() {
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
                    plan.verify_clocked_candidates(self, &|| session.capture_cancelled())?;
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
            let path = segments::build_segment_output_path(&session.workspace, index);
            let result = self.recheck_device(plan, session).map(|retry| {
                if retry {
                    return None;
                }
                index += 1;
                Some(run_segment(
                    &plan.config(self, &path),
                    &plan.input,
                    session,
                    plan.deadline,
                    &mut drain,
                    restart,
                    audio_pipeline::run_system_audio_capture_to_queue,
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
                        &session.writer_interrupted,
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
                        session.writer_interrupted.store(true, Ordering::Release);
                    }
                }
            }
            let black = finish_black();
            let Some(window) = result? else {
                plan.verify_clocked_candidates(self, &|| session.capture_cancelled())?;
                continue;
            };
            let frames = flushed.unwrap_or(window.frames);
            if frames > 0 {
                paths.push(path.clone());
                count += frames;
            }
            count += black?;
            if session.started.is_some() {
                if frames == 0
                    && !mp4::probe_mp4(&path).is_usable_segment()
                    && !session.capture_cancelled()
                {
                    if let Transition::Failure(failure) = window.transition {
                        plan.retry(failure)?;
                        plan.verify_clocked_candidates(self, &|| session.capture_cancelled())?;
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
            if session.writer_interrupted.load(Ordering::Acquire) {
                return Err("A recording writer was interrupted.".into());
            }
            if session.stopping() {
                let gate = session.state.blocking_read();
                let stop = gate
                    .stop_requested_at()
                    .ok_or("Recording interrupted before Stop")?;
                let origin = gate.started_at.ok_or("Missing video origin")?;
                if count >= frame_index(origin, stop, plan.rate) {
                    break;
                }
                drop(gate);
                // Fill only the missing minimized interval, never missing gameplay.
                if availability(&plan.input) != WindowCaptureAvailability::Minimized {
                    return Err("Missing frames before Stop".into());
                }
            }
            if visible && plan.mode != RuntimeCaptureMode::Black {
                (session.emit)(Event::Warning(CLOCKED_MINIMIZED_WARNING));
            }
            plan.mode = RuntimeCaptureMode::Black;
            let path = segments::build_segment_output_path(&session.workspace, index);
            index += 1;
            let (resume, next) = mpsc::channel();
            let command = self.black_command(plan, &path);
            let state = session.state.clone();
            let input = plan.input.clone();
            let rate = plan.rate;
            #[cfg(test)]
            let fault = self.fault.clone();
            let writer = spawn_writer(session.writer_interrupted.clone(), move |interrupted| {
                pipe_writer(
                    command,
                    &state,
                    interrupted,
                    #[cfg(test)]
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

fn write_black(
    mut stdin: impl Write,
    state: &SharedRecordingState,
    interrupted: &AtomicBool,
    availability: impl Fn() -> WindowCaptureAvailability,
    rate: u32,
    first: u64,
    resume: mpsc::Sender<mpsc::Sender<Restart>>,
) -> Result<u64, String> {
    let origin = state
        .blocking_read()
        .started_at
        .ok_or("Missing black video clock")?;
    let mut count = first;
    let mut check = Instant::now();
    loop {
        if interrupted.load(Ordering::Acquire) {
            return Err("Black video interrupted".into());
        }
        let now = Instant::now();
        let mut cutoff = {
            let gate = state.blocking_read();
            if gate.is_stopping && gate.stop_requested_at().is_none() {
                return Err("Recording interrupted before Stop".into());
            }
            gate.stop_requested_at()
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
                            cutoff = Some(
                                state
                                    .blocking_read()
                                    .stop_requested_at()
                                    .map_or(at, |stop| stop.min(at)),
                            );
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

pub(super) fn finish_tracks(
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

#[cfg(test)]
mod tests {
    use super::*;
    use floorpov_capture::segment_runner::Outcome;
    use WindowCaptureAvailability::{Available, Closed, Minimized};

    fn switched(frames: u64) -> Outcome {
        Outcome {
            transition: Transition::Switch(RuntimeCaptureMode::Black),
            frames,
            duration: Duration::from_secs_f64(frames as f64 / 60.0),
            damaged: false,
        }
    }

    fn stopped(frames: u64) -> Outcome {
        Outcome {
            transition: Transition::Stop,
            ..switched(frames)
        }
    }

    fn black_writer(state: &SharedRecordingState) -> BlackWriter {
        let state = state.clone();
        let (resume, next) = mpsc::channel();
        let writer = thread::spawn(move || {
            write_black(
                std::io::sink(),
                &state,
                &AtomicBool::new(false),
                || Available,
                60,
                60,
                resume,
            )
        });
        BlackWriter {
            writer,
            next,
            path: "black.mp4".into(),
        }
    }

    fn restoring_session(start: Instant) -> Session {
        let state = SharedRecordingState::default();
        let (stop_tx, stop) = tokio::sync::mpsc::channel(1);
        {
            let mut gate = state.blocking_write();
            gate.started_at = Some(start);
            gate.stop_tx = Some(stop_tx);
        }
        Session {
            state,
            stop,
            started: None,
            emit: Box::new(|_| panic!("No visible media was confirmed")),
            requested_at: start,
            output: RecordingStartedPayload {
                output_path: String::new(),
                width: 640,
                height: 360,
                elapsed_ms: 0,
            },
            workspace: PathBuf::new(),
            paths: Vec::new(),
            durations: Vec::new(),
            retain_parts: false,
            audio_start: None,
            writer_interrupted: Default::default(),
            visible_warning: None,
        }
    }

    fn starting_session() -> (Session, tokio::sync::oneshot::Receiver<StartResult>) {
        let mut session = restoring_session(Instant::now());
        session.state.blocking_write().started_at = None;
        let (started, result) = tokio::sync::oneshot::channel();
        session.started = Some(started);
        (session, result)
    }

    fn request_stop(state: &SharedRecordingState) -> Instant {
        let mut gate = state.blocking_write();
        gate.take_stop_signal().unwrap().try_send(()).unwrap();
        gate.stop_requested_at().unwrap()
    }

    #[test]
    fn stop_cancels_an_initial_segment_and_rejects_late_media() {
        let mut session = restoring_session(Instant::now());
        let cutoff = request_stop(&session.state);
        let outcome =
            Outcome::before_spawn(&session, &mut None, || panic!("No restore pending")).unwrap();
        assert!(matches!(
            outcome.transition,
            Transition::Failure(Failure::Cancelled)
        ));
        assert!(
            SegmentControl::media_started(&mut session, cutoff + Duration::from_secs(1)).is_err()
        );
        assert_eq!(session.stop_cutoff(), Some(cutoff));
        assert!(session.state.blocking_read().segment_started_at.is_none());
    }

    #[test]
    fn stop_before_spawn_fixes_one_cutoff_for_black_pcm_and_combat() {
        let start = Instant::now() - Duration::from_secs(2);
        let session = restoring_session(start);
        let mut combat = crate::combat_log::metadata::RecordingMetadataAccumulator::default();
        combat.begin_media_session(0.0, session.state.blocking_read().cutoff.clone());
        combat.consume_combat_log_line("2/22 20:15:00.000  ENCOUNTER_START,1,Fixture,16,20", 0.1);
        let black = black_writer(&session.state);
        let mut reply = Some(black.next.recv_timeout(Duration::from_secs(1)).unwrap());
        assert!(Outcome::before_spawn(&session, &mut reply, || Available).is_none());
        let cutoff = request_stop(&session.state);
        assert!(session.state.blocking_write().take_stop_signal().is_none());
        let window = Outcome::before_spawn(&session, &mut reply, || Available).unwrap();
        let mut paths = Vec::new();
        let written = black.finish(&mut paths).unwrap();
        assert!(window.clean() && !window.bounced());
        assert!(matches!(window.transition, Transition::Stop));
        assert_eq!(window.frames, 0);
        assert_eq!(paths, [PathBuf::from("black.mp4")]);
        assert_eq!(
            session.state.blocking_read().stop_requested_at(),
            Some(cutoff)
        );
        assert_eq!(60 + written, frame_index(start, cutoff, 60));

        let mut pcm = Vec::new();
        let expected = sample_index(start, cutoff) * SYSTEM_AUDIO_CHANNEL_COUNT * 2;
        write_pcm(
            &mut pcm,
            [vec![1; expected + 3840]],
            &session.state,
            start,
            None,
        )
        .unwrap();
        assert_eq!(pcm.len(), expected);
        combat.consume_combat_log_line("2/22 20:15:03.000  ENCOUNTER_END,1,Fixture,16,20,1", 3.0);
        let saved = combat.snapshot();
        assert_eq!(saved.important_events.len(), 1);
        assert_eq!(saved.important_events[0].event_type, "ENCOUNTER_START");
    }

    #[test]
    fn interrupted_or_closed_restore_before_spawn_fails_the_waiting_writer() {
        for availability in [Available, Minimized, Closed] {
            let session = restoring_session(Instant::now() - Duration::from_secs(2));
            let black = black_writer(&session.state);
            let mut reply = Some(black.next.recv_timeout(Duration::from_secs(1)).unwrap());
            if availability == Closed {
                request_stop(&session.state);
            } else {
                session.writer_interrupted.store(true, Ordering::Release);
                assert!(!session.stopping());
            }
            let window = Outcome::before_spawn(&session, &mut reply, || availability).unwrap();
            assert!(!window.clean() && !window.bounced());
            assert!(black.finish(&mut Vec::new()).is_err());
        }
    }

    #[test]
    fn clean_stop_after_launch_without_window_media_finishes_black() {
        let start = Instant::now() - Duration::from_secs(2);
        let session = restoring_session(start);
        let state = &session.state;
        let black = black_writer(state);
        let reply = black.next.recv_timeout(Duration::from_secs(1)).unwrap();
        let cutoff = request_stop(state);
        let window = stopped(0).finish_restart(reply, None, Available, || {
            state.blocking_read().stop_requested_at()
        });
        assert!(window.clean() && !window.bounced());
        let written = black.finish(&mut Vec::new()).unwrap();
        assert_eq!(60 + written, frame_index(start, cutoff, 60));
    }

    #[test]
    fn reminimize_before_progress_keeps_the_flushed_window_frames() {
        let state = SharedRecordingState::default();
        let start = Instant::now() - Duration::from_secs(2);
        state.blocking_write().started_at = Some(start);
        let black = black_writer(&state);
        let reply = black.next.recv_timeout(Duration::from_secs(1)).unwrap();
        // Switch(Black) won the race with media_started. Only the joined reader
        // has the six encoded frames and the pre-encode origin for this restart.
        let sampled = Instant::now();
        sleep(Duration::from_millis(100));
        // Stop arrives while q drains. It must not extend black over those frames.
        {
            let mut gate = state.blocking_write();
            gate.cutoff
                .set(sampled + Duration::from_millis(100))
                .unwrap();
            gate.is_stopping = true;
        }
        let window = switched(6).finish_restart(reply, Some(sampled), Minimized, || {
            state.blocking_read().stop_requested_at()
        });
        assert!(!window.damaged && !window.bounced());
        let written = black.finish(&mut Vec::new()).unwrap();
        assert_eq!(
            60 + written + window.frames,
            frame_index(start, sampled, 60) + 6
        );
    }

    #[test]
    fn empty_restarts_keep_one_black_span_until_resume_or_stop() {
        for stop in [false, true] {
            let state = SharedRecordingState::default();
            let start = Instant::now() - Duration::from_secs(2);
            state.blocking_write().started_at = Some(start);
            let black = black_writer(&state);
            let retry = || black.next.recv_timeout(Duration::from_secs(1)).unwrap();
            for _ in 0..2 {
                assert!(switched(0)
                    .finish_restart(retry(), None, Minimized, || state
                        .blocking_read()
                        .stop_requested_at())
                    .bounced());
            }
            let reply = retry();
            let at = Instant::now();
            if stop {
                let mut gate = state.blocking_write();
                gate.cutoff.set(at).unwrap();
                gate.is_stopping = true;
                drop(gate);
                assert!(switched(0)
                    .finish_restart(reply, None, Minimized, || state
                        .blocking_read()
                        .stop_requested_at())
                    .bounced());
                assert!(black.next.recv_timeout(Duration::from_secs(1)).is_err());
            } else {
                reply.send(Restart::Window(at)).unwrap();
            }
            let mut paths = Vec::new();
            let written = black.finish(&mut paths).unwrap();
            assert_eq!(paths, [PathBuf::from("black.mp4")]);
            assert_eq!(60 + written, frame_index(start, at, 60));
        }
    }

    #[test]
    fn a_failed_or_ambiguous_restart_cannot_resume_black() {
        let mut damaged = switched(0);
        damaged.damaged = true;
        let mut device = switched(0);
        device.transition = Transition::Failure(Failure::Device);
        for (window, availability) in [
            (damaged, Minimized),
            (device, Minimized),
            (switched(0), Closed),
            (switched(0), Available),
            (switched(6), Minimized),
        ] {
            let (reply, result) = mpsc::channel();
            let window = window.finish_restart(reply, None, availability, || None);
            assert!(!window.clean() && !window.bounced());
            assert!(result.recv().is_err());
        }
    }

    #[test]
    fn a_cutoff_cannot_override_a_failed_or_ambiguous_restart() {
        let session = restoring_session(Instant::now());
        let state = &session.state;
        let cutoff = request_stop(state);
        let mut damaged = stopped(0);
        damaged.damaged = true;
        let mut storage = stopped(0);
        storage.transition = Transition::Failure(Failure::Storage);
        for (window, sample, availability) in [
            (switched(0), None, Available),
            (storage, None, Available),
            (damaged, None, Available),
            (stopped(0), None, Closed),
            (stopped(0), Some(cutoff), Available),
            (stopped(6), None, Available),
        ] {
            let (reply, result) = mpsc::channel();
            let window = window.finish_restart(reply, sample, availability, || Some(cutoff));
            assert!(!window.clean() && !window.bounced());
            assert!(result.recv().is_err());
        }
    }

    #[test]
    fn stop_during_preroll_join_or_probe_cancels_the_handoff_before_signal_delivery() {
        for during_join in [true, false] {
            let (mut session, mut accepted) = starting_session();
            let state = session.state.clone();
            let (origin, waiting) = mpsc::channel::<Instant>();
            session.audio_start = Some(Box::new(move |time| {
                origin.send(time).map_err(|e| e.to_string())
            }));
            let (signal, pending) = mpsc::channel();
            let stop = move || {
                let sender = state.blocking_write().take_stop_signal().unwrap();
                signal.send(sender).unwrap();
            };
            let stop_during_join = stop.clone();
            let worker = thread::spawn(move || {
                assert!(waiting.recv().is_err());
                if during_join {
                    stop_during_join();
                }
                Ok(())
            });
            let mut probed = false;
            let result = finish_attempt(
                &mut session,
                Some(worker),
                Ok(ClockedVideo::RetryPrevious { next_segment: 1 }),
                |session| {
                    probed = true;
                    stop();
                    assert!(session.capture_cancelled());
                    Ok(())
                },
            );
            assert_eq!(probed, !during_join);
            assert_eq!(
                result.err().as_deref(),
                Some(crate::recording::session::CANCELLED)
            );
            let _sender = pending.try_recv().unwrap();
            assert!(!cancelled(&session.stop));
            let cutoff = session.stop_cutoff().unwrap();
            session.audio_start = Some(Box::new(|_| panic!("late audio handoff")));
            assert!(SegmentControl::media_started(&mut session, cutoff).is_err());
            assert!(matches!(
                accepted.try_recv(),
                Err(tokio::sync::oneshot::error::TryRecvError::Empty)
            ));
            assert!(session.state.blocking_write().take_stop_signal().is_none());
            assert_eq!(session.stop_cutoff(), Some(cutoff));
        }
    }

    #[test]
    fn fallback_without_stop_keeps_the_pending_start_and_cutoff() {
        let folder = crate::recording::tests::RecordingTestFolder::new();
        let (mut session, mut accepted) = starting_session();
        session.output.output_path = folder
            .path()
            .join("fallback.mp4")
            .to_string_lossy()
            .into_owned();
        let cutoff = session.state.blocking_read().cutoff.clone();
        let recorder = super::super::tests::enhanced_recorder(Path::new("unused"));
        let mut plan =
            super::super::tests::direct_plan(Writer::Previous, vec!["libx264"], 60, None);
        let video = recorder.clocked_video(&mut plan, &mut session, &mut Vec::new());
        let attempt = finish_attempt(&mut session, None, video, |session| {
            assert!(!session.capture_cancelled());
            Ok(())
        });
        assert!(matches!(
            attempt,
            Ok(ClockedVideo::RetryPrevious { next_segment: 0 })
        ));
        let origin = Instant::now();
        SegmentControl::media_started(&mut session, origin).unwrap();
        assert_eq!(
            accepted.try_recv().unwrap().unwrap().output_path,
            session.output.output_path
        );
        assert_eq!(session.state.blocking_read().started_at, Some(origin));
        assert!(cutoff.get().is_none());
        let stop = request_stop(&session.state);
        assert_eq!(cutoff.get(), Some(&stop));
        assert!(SegmentControl::media_started(&mut session, origin).is_err());
    }

    #[test]
    fn stop_while_audio_opens_rejects_the_replacement_before_start_acceptance() {
        for audio in [Ok(()), Err("late audio failure".to_owned())] {
            let (mut session, mut accepted) = starting_session();
            let state = session.state.clone();
            session.audio_start = Some(Box::new(move |_| {
                request_stop(&state);
                audio
            }));
            let error = SegmentControl::media_started(&mut session, Instant::now()).unwrap_err();
            assert_eq!(error, crate::recording::session::CANCELLED);
            assert!(matches!(
                accepted.try_recv(),
                Err(tokio::sync::oneshot::error::TryRecvError::Empty)
            ));
            let gate = session.state.blocking_read();
            assert!(gate.is_stopping && !gate.is_recording);
            assert!(gate.started_at.is_none() && gate.segment_started_at.is_none());
        }
    }

    #[test]
    fn interrupted_video_cannot_finish_cleanly_even_if_stop_also_arrives() {
        for stop in [false, true] {
            let mut session = restoring_session(Instant::now());
            let failure = spawn_writer(
                session.writer_interrupted.clone(),
                |_| -> Result<(), String> { Err("writer failed".into()) },
            );
            assert_eq!(join(failure).unwrap_err(), "writer failed");
            assert!(!session.stopping());
            let cutoff = stop.then(|| request_stop(&session.state));
            let result = finish_attempt(&mut session, None, Ok(ClockedVideo::Complete(1)), |_| {
                panic!("no retry")
            });
            assert!(result.is_err());
            assert_eq!(session.stop_cutoff(), cutoff);
        }
    }

    #[test]
    fn failed_window_drain_interrupts_peers_before_joining_black() {
        let session = restoring_session(Instant::now());
        let interrupted = &session.writer_interrupted;
        let mut joined = false;
        let result = finish_window_drain(None, interrupted, || {
            assert!(interrupted.load(Ordering::Acquire));
            assert!(!session.stopping());
            assert_eq!(session.stop_cutoff(), None);
            joined = true;
            Err("black pipe interrupted".into())
        });
        assert!(joined);
        assert_eq!(result.unwrap_err(), "Window writer did not flush");
        request_stop(&session.state);
    }

    #[test]
    fn video_failure_interrupts_black_without_consuming_stop() {
        let mut session = restoring_session(Instant::now() - Duration::from_secs(2));
        let state = session.state.clone();
        let (resume, next) = mpsc::channel();
        let (done, finished) = mpsc::channel();
        let worker = spawn_writer(session.writer_interrupted.clone(), move |interrupted| {
            let result = write_black(
                std::io::sink(),
                &state,
                interrupted,
                || Available,
                60,
                60,
                resume,
            );
            done.send(result.clone()).unwrap();
            result.map(|_| ())
        });
        let _pending_reply = next.recv_timeout(Duration::from_secs(1)).unwrap();
        let result = finish_attempt(
            &mut session,
            Some(worker),
            Err("video failed".into()),
            |_| panic!("no retry"),
        );
        assert_eq!(result.err().as_deref(), Some("video failed"));
        assert_eq!(
            finished.try_recv().unwrap().unwrap_err(),
            "Window restart interrupted"
        );
        assert!(SegmentControl::stopping(&session));
        assert!(!session.stopping());
        assert_eq!(session.stop_cutoff(), None);
        request_stop(&session.state);
    }

    #[test]
    fn failed_audio_start_does_not_stop_the_session_or_open_video() {
        let mut recorder = super::super::tests::enhanced_recorder(Path::new("unused"));
        recorder.fault = Arc::new(Fault::NoPcm.into());
        let mut plan = super::super::tests::direct_plan(
            Writer::Previous,
            vec!["libx264"],
            60,
            Some("test-pulses"),
        );
        let (mut session, _accepted) = starting_session();
        let error = recorder
            .record_clocked(PathBuf::new(), &mut plan, &mut session)
            .unwrap_err();
        assert_eq!(error, "No PCM arrived before recording");
        assert!(SegmentControl::stopping(&session));
        assert!(!session.stopping());
        assert!(session.stop_cutoff().is_none());
        assert!(SegmentControl::media_started(&mut session, Instant::now()).is_err());
        request_stop(&session.state);
    }

    #[test]
    fn replacement_probe_waits_for_preroll_shutdown_and_propagates_failures() {
        for capture_failed in [false, true] {
            let (origin, waiting) = mpsc::channel::<Instant>();
            let (released, check_release) = mpsc::channel();
            let worker = thread::spawn(move || {
                assert!(waiting.recv().is_err());
                released.send(()).unwrap();
                if capture_failed {
                    Err("capture failed".into())
                } else {
                    Ok(())
                }
            });
            let (mut session, _accepted) = starting_session();
            session.audio_start = Some(Box::new(move |time| {
                origin.send(time).map_err(|error| error.to_string())
            }));
            let mut probed = false;
            let result = finish_attempt(
                &mut session,
                Some(worker),
                Ok(ClockedVideo::RetryPrevious { next_segment: 1 }),
                |_| {
                    // A slow probe is safe only once no worker can time out waiting for video.
                    assert_eq!(check_release.try_recv(), Ok(()));
                    assert_eq!(
                        check_release.try_recv(),
                        Err(mpsc::TryRecvError::Disconnected)
                    );
                    probed = true;
                    Err("probe failed".into())
                },
            );
            assert!(session.audio_start.is_none());
            assert_eq!(probed, !capture_failed);
            let expected = if capture_failed {
                "capture failed"
            } else {
                "probe failed"
            };
            assert_eq!(result.err().as_deref(), Some(expected));
        }
    }
}
