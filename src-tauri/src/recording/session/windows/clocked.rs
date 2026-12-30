//! Opt-in window recorder. One monotonic cutoff controls continuous audio and paced black video.
use super::super::AudioStart;
use super::*;
use crate::recording::{mp4, packets};
use std::io::Write;
use std::os::windows::process::CommandExt;
use std::process::{ChildStdin, Command, Stdio};
use std::sync::atomic::Ordering;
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

// Keep ownership of the child outside the pipe writer. A blocked write must not prevent
// the recorder from terminating a stalled encoder after Stop or a sibling failure.
fn pipe_writer<T: Send>(
    mut command: Command,
    state: &SharedRecordingState,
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
        let writer = scope.spawn(move || feed(stdin));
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
            if finished || stopping {
                let since = draining.get_or_insert_with(|| cutoff.unwrap_or_else(Instant::now));
                let timeout = if finished {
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
    let worker = thread::spawn(move || {
        let result = thread::scope(|scope| {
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
                #[cfg(test)]
                (&fault, Fault::KillAac),
                |stdin| {
                    let blocks = pcm_blocks(first, rx).take_while(|_| {
                        #[cfg(test)]
                        if fault.get() == Some(&Fault::Disconnect) {
                            return false;
                        }
                        stats.dropped_chunks.load(Ordering::Relaxed) == 0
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
        });
        if result.is_err() {
            state.blocking_write().is_stopping = true;
        }
        result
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

enum ClockedVideo {
    Complete(u64),
    RetryPrevious { next_segment: usize },
}

fn finish_attempt(
    start: &mut Option<AudioStart>,
    worker: Option<JoinHandle<Result<(), String>>>,
    video: Result<ClockedVideo, String>,
    verify_previous: impl FnOnce() -> Result<(), String>,
) -> Result<ClockedVideo, String> {
    // Disconnect before joining: a pre-media retry has no video origin to send.
    drop(start.take());
    let sound = worker
        .map(join)
        .transpose()
        .inspect_err(|reason| tracing::error!(%reason, "Continuous audio failed"));
    let video = video?;
    sound?;
    if matches!(video, ClockedVideo::RetryPrevious { .. }) {
        verify_previous()?;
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
        if !matches!(result, Ok(ClockedVideo::RetryPrevious { .. })) {
            session.state.blocking_write().is_stopping = true;
        }
        let result = result.inspect_err(|reason| {
            tracing::error!(%reason, "Clocked video interrupted");
            // Silent clips can use normal partial publication. Never publish silent
            // footage as recovery for a session that requested audio.
            if !with_audio && session.started.is_none() {
                for part in &parts {
                    session.finished_segment(part.clone(), Duration::ZERO);
                }
            }
        });
        let attempt = finish_attempt(&mut session.audio_start, audio, result, || {
            plan.audio = source;
            plan.verify(self, &session.stop)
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
        )? {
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
        let mut closing = None;
        loop {
            let starting = session.started.is_some();
            if starting && plan.writer.clocked_binary().is_none() {
                return Ok(ClockedVideo::RetryPrevious {
                    next_segment: index,
                });
            }
            if starting {
                if Instant::now() >= plan.deadline || session.stopping() {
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
                    plan.verify_clocked_candidates(self, &session.stop)?;
                }
            }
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
                ))
            });
            // Reap both writers even when one fails. Black ends at the next confirmed
            // window origin, not when the OS first reports the window as available.
            let flushed = drain.map(|writer| (writer.finish)());
            if let Some(writer) = closing.take() {
                if result.is_err()
                    || matches!(&result, Ok(Some(outcome)) if matches!(outcome.transition, Transition::Failure(_)))
                {
                    session.state.blocking_write().is_stopping = true;
                }
                count += join(writer)?;
            }
            let Some(window) = result? else {
                plan.verify_clocked_candidates(self, &session.stop)?;
                continue;
            };
            let frames = flushed
                .unwrap_or(Some(window.frames))
                .ok_or("Window writer did not flush")?;
            if frames > 0 {
                paths.push(path.clone());
                count += frames;
            }
            if session.started.is_some() {
                if frames == 0 && !mp4::probe_mp4(&path).is_usable_segment() && !session.stopping()
                {
                    if let Transition::Failure(failure) = window.transition {
                        plan.retry(failure)?;
                        plan.verify_clocked_candidates(self, &session.stop)?;
                        continue;
                    }
                    if matches!(window.transition, Transition::Switch(_)) {
                        continue;
                    }
                }
                return Err("The recorder exited before video and audio were ready.".into());
            }
            let cancelled_restart = frames == 0
                && matches!(window.transition, Transition::Failure(Failure::Cancelled))
                && session.state.blocking_read().stop_requested_at().is_some();
            if window.damaged
                || (matches!(window.transition, Transition::Failure(_)) && !cancelled_restart)
            {
                probe::invalidate();
                return Err("The selected window did not finish cleanly.".into());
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
            if plan.mode != RuntimeCaptureMode::Black {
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
            let writer = thread::spawn(move || {
                let result = pipe_writer(
                    command,
                    &state,
                    #[cfg(test)]
                    (&fault, Fault::KillBlack),
                    |stdin| write_black(stdin, &state, &input, rate, count, resume),
                );
                if result.is_err() {
                    state.blocking_write().is_stopping = true;
                }
                result
            });
            if next.recv().is_err() {
                let written = join(writer)?;
                if written > 0 {
                    paths.push(path);
                    count += written;
                }
                break;
            }
            paths.push(path);
            closing = Some(writer);
            plan.mode = RuntimeCaptureMode::Window;
            plan.deadline = Instant::now() + Duration::from_secs(5);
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
    mut stdin: ChildStdin,
    state: &SharedRecordingState,
    input: &CaptureInput,
    rate: u32,
    first: u64,
    resume: mpsc::Sender<()>,
) -> Result<u64, String> {
    let (origin, previous) = {
        let gate = state.blocking_read();
        (
            gate.started_at.ok_or("Missing black video clock")?,
            gate.segment_started_at,
        )
    };
    let mut count = first;
    let mut restoring = None;
    let mut check = Instant::now();
    loop {
        let now = Instant::now();
        let cutoff = {
            let gate = state.blocking_read();
            if gate.is_stopping && gate.stop_requested_at().is_none() {
                return Err("Recording interrupted before Stop".into());
            }
            gate.segment_started_at
                .filter(|at| Some(*at) != previous)
                .or(gate.stop_requested_at())
        };
        if cutoff.is_none() {
            if let Some(deadline) = restoring {
                if now >= deadline {
                    return Err("Window restart timed out".into());
                }
                sleep(Duration::from_millis(5));
                continue;
            }
            if now >= check {
                check = now + WINDOW_CAPTURE_STATUS_POLL_INTERVAL;
                match availability(input) {
                    WindowCaptureAvailability::Closed => {
                        return Err("Selected window closed".into())
                    }
                    WindowCaptureAvailability::Available if count > first => {
                        resume.send(()).map_err(|_| "Missing window writer")?;
                        restoring = Some(now + Duration::from_secs(6));
                        continue;
                    }
                    _ => {}
                }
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
            let mut start: Option<AudioStart> = Some(Box::new(move |time| {
                origin.send(time).map_err(|error| error.to_string())
            }));
            let mut probed = false;
            let result = finish_attempt(
                &mut start,
                Some(worker),
                Ok(ClockedVideo::RetryPrevious { next_segment: 1 }),
                || {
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
            assert!(start.is_none());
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
