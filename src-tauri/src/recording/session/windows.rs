//! Windows selection, encoder negotiation and transitions. Never substitute a desktop for a window.
mod clocked;
#[cfg(test)]
mod tests;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter};

use super::super::{
    audio_pipeline, ffmpeg,
    model::*,
    sanitize_for_filename, segments,
    window_capture::{self, availability, single_adapter, Adapter},
};
use super::probe::{self, Failure};
use super::{
    cancelled, events, start, Audio, Event, Ready, Recorder, Request, Session, Source, StartError,
    StartResult, Stop,
};
use crate::settings::RecordingSettings;
use floorpov_capture::segment_runner::{run_segment, SegmentControl, Transition, WindowDrain};

impl SegmentControl for Session {
    fn stopping(&self) -> bool {
        self.capture_cancelled()
    }

    fn stop_cutoff(&self) -> Option<Instant> {
        self.state.blocking_read().stop_requested_at()
    }

    fn media_started(&mut self, origin: Instant) -> Result<(), String> {
        self.media_started(origin)
    }

    fn update_warning(&self, mode: RuntimeCaptureMode, clocked: bool) {
        (self.emit)(media_status(mode, clocked, self.visible_warning));
    }
}

fn media_status(
    mode: RuntimeCaptureMode,
    clocked: bool,
    visible_warning: Option<&str>,
) -> Event<'_> {
    if mode == RuntimeCaptureMode::Black {
        Event::Warning(if clocked {
            CLOCKED_MINIMIZED_WARNING
        } else {
            WINDOW_CAPTURE_MINIMIZED_WARNING
        })
    } else {
        visible_warning.map_or(Event::ClearWarning, Event::Warning)
    }
}

struct Selection {
    hwnd: String,
    title: String,
    identity: Option<String>,
}
struct WindowsRecorder {
    binary: PathBuf,
    settings: RecordingSettings,
    requested: Transport,
    clocked: bool,
    sampling_override: Option<String>,
    enhanced_binary: Option<Result<PathBuf, String>>,
    #[cfg(test)]
    fault: clocked::Injection,
}

fn clocked_enabled(value: Option<&str>, source: &Source<Selection>) -> bool {
    value == Some("clocked") && matches!(source, Source::Window(_))
}

fn saved_enhancement(
    enabled: bool,
    source: &Source<Selection>,
    overrides: [Option<&OsStr>; 3],
) -> bool {
    enabled && matches!(source, Source::Window(_)) && overrides.iter().all(Option::is_none)
}

pub(in crate::recording) async fn start_windows_recording(
    app: AppHandle,
    state: SharedRecordingState,
    settings: RecordingSettings,
    folder: String,
    max_bytes: u64,
    session_id: Option<String>,
) -> StartResult {
    let source = match settings.capture_source.as_str() {
        "monitor" => Source::Display,
        "window" => Source::Window(
            settings
                .capture_window_hwnd
                .clone()
                .zip(settings.capture_window_title.clone())
                .map(|(hwnd, title)| Selection {
                    hwnd,
                    title,
                    identity: settings.capture_window_identity.clone(),
                }),
        ),
        _ => return Err("Choose a capture source in Settings.".into()),
    };
    let audio = match (
        settings.enable_system_audio,
        settings.audio_capture_mode.as_str(),
    ) {
        (false, _) => Audio::Off,
        (true, "desktop") => Audio::Desktop,
        (true, "wow") => Audio::Game,
        _ => return Err("Choose an audio source in Settings.".into()),
    };
    let writer = std::env::var_os("FLOORPOV_RECORDER");
    let transport = std::env::var_os("FLOORPOV_WGC");
    let sampling = std::env::var_os("FLOORPOV_WGC_4X");
    let clocked = clocked_enabled(writer.as_deref().and_then(OsStr::to_str), &source);
    let enhanced_binary = saved_enhancement(
        settings.enable_direct_gpu_capture,
        &source,
        [writer.as_deref(), transport.as_deref(), sampling.as_deref()],
    )
    .then(|| ffmpeg::clocked_binary_path(&app));
    let binary = if clocked {
        ffmpeg::clocked_binary_path(&app)?
    } else {
        ffmpeg::resolve_ffmpeg_binary_path(&app)?
    };
    let request = Request {
        session_id: session_id.clone(),
        source,
        audio,
        rate: settings.frame_rate,
        quality: settings.video_quality.clone(),
        folder: folder.clone().into(),
        max_bytes,
        unattended: settings.unattended,
    };
    let requested = Transport::requested(transport.as_deref(), settings.enable_direct_gpu_capture);
    let recorder = WindowsRecorder {
        binary: binary.clone(),
        settings,
        requested,
        clocked,
        sampling_override: sampling.and_then(|value| value.into_string().ok()),
        enhanced_binary,
        #[cfg(test)]
        fault: Default::default(),
    };
    let emitter = app.clone();
    let result = start(state, request, recorder, binary, move |event| {
        if let Some(id) = &session_id {
            events::emit_session_event(&emitter, id, &event);
        }
        match event {
            Event::Warning(message) | Event::SaveWarning(message) => {
                events::emit_recording_warning(&emitter, message)
            }
            Event::ClearWarning => events::emit_recording_warning_cleared(&emitter),
            Event::Finalized(path) => events::emit_recording_finalized(&emitter, path),
            Event::Stopped => events::emit_recording_stopped(&emitter),
            Event::Cleanup(cleanup) => {
                if let Err(error) = emitter.emit("storage-cleanup", cleanup) {
                    tracing::warn!(%error, "Could not report storage cleanup");
                }
            }
        }
    })
    .await?;
    if let Err(error) = crate::settings::register_recordings_folder_scope(&app, &folder) {
        tracing::warn!(%error, "Could not enable playback access");
    }
    Ok(result)
}

fn wgc_4x_enabled(
    value: Option<&str>,
    clocked: bool,
    requested: Transport,
    eligible_nvidia: bool,
) -> bool {
    value == Some("1") && clocked && requested != Transport::Direct2x && eligible_nvidia
}

const RECORDER_FALLBACK: &str = "Enhanced recording is unavailable. Using the previous recorder.";

// Source selection and preflight still count against startup. Only hashing the local
// executable is outside the budget, even if it fails and we keep the bundled writer.
fn verify_pin(
    deadline: &mut Instant,
    now: impl Fn() -> Instant,
    verify: impl FnOnce() -> Result<std::fs::File, String>,
) -> Result<std::fs::File, String> {
    let started = now();
    let result = verify();
    *deadline += now().duration_since(started);
    result
}

enum Writer {
    Previous,
    PinUnavailable,
    Clocked {
        binary: PathBuf,
        _lock: std::fs::File,
        enhanced: bool,
    },
}

impl Writer {
    fn select(
        recorder: &WindowsRecorder,
        transport: Transport,
        encoder: &str,
        rate: u32,
        verify: impl FnOnce(&Path) -> Result<std::fs::File, String>,
    ) -> Result<Self, String> {
        if recorder.clocked {
            return Ok(Self::Clocked {
                binary: recorder.binary.clone(),
                _lock: verify(&recorder.binary)?,
                enhanced: false,
            });
        }
        // Effective Direct already requires a visible window on one verified SDR adapter.
        let Some(pin) = &recorder.enhanced_binary else {
            return Ok(Self::Previous);
        };
        if transport != Transport::Direct || encoder != "h264_nvenc" || !matches!(rate, 30 | 60) {
            return Ok(Self::Previous);
        }
        match pin.clone().and_then(|binary| {
            Ok(Self::Clocked {
                _lock: verify(&binary)?,
                binary,
                enhanced: true,
            })
        }) {
            Ok(writer) => Ok(writer),
            Err(error) => {
                tracing::warn!(%error, "Enhanced recorder unavailable before media start");
                Ok(Self::PinUnavailable)
            }
        }
    }

    fn clocked_binary(&self) -> Option<&Path> {
        match self {
            Self::Clocked { binary, .. } => Some(binary),
            _ => None,
        }
    }

    fn enhanced(&self) -> bool {
        matches!(self, Self::Clocked { enhanced: true, .. })
    }

    fn visible_warning(&self) -> Option<&'static str> {
        matches!(self, Self::PinUnavailable).then_some(RECORDER_FALLBACK)
    }
}

struct Plan {
    writer: Writer,
    wgc_4x: bool,
    input: CaptureInput,
    mode: RuntimeCaptureMode,
    adapter: Option<Adapter>,
    transport: Transport,
    encoders: Vec<&'static str>,
    width: u32,
    height: u32,
    rate: u32,
    bitrate: u32,
    quality: String,
    audio: Option<&'static str>,
    deadline: Instant,
}

impl Plan {
    fn config<'a>(&'a self, recorder: &'a WindowsRecorder, path: &'a Path) -> SegmentConfig<'a> {
        SegmentConfig {
            ffmpeg_binary_path: self.writer.clocked_binary().unwrap_or(&recorder.binary),
            runtime_capture_mode: self.mode,
            clocked: self.writer.clocked_binary().is_some(),
            wgc_4x: self.wgc_4x,
            output_path: path,
            video_quality: &self.quality,
            transport: self.transport,
            output_frame_rate: self.rate,
            bitrate: self.bitrate,
            audio_capture_mode: self.audio,
            enable_diagnostics: recorder.settings.enable_recording_diagnostics,
            video_encoder: self.encoders[0],
            capture_width: self.width,
            capture_height: self.height,
        }
    }

    fn retry(&mut self, failure: Failure) -> Result<(), String> {
        probe::invalidate();
        if (failure == Failure::Device && self.transport != Transport::Baseline)
            || (failure == Failure::Encoder
                && self.transport == Transport::Direct
                && (self.writer.clocked_binary().is_none() || self.writer.enhanced()))
        {
            self.transport = Transport::Baseline;
        } else if matches!(failure, Failure::Encoder | Failure::Size | Failure::Device)
            && self.encoders.len() > 1
        {
            if self.writer.enhanced() {
                self.writer = Writer::Previous;
                self.wgc_4x = false;
            }
            self.encoders.remove(0);
            self.transport = Transport::Baseline;
        } else {
            return Err(failure.message(self.width, self.height));
        }
        tracing::warn!(?failure, encoder = self.encoders[0], effective = ?self.transport, "Retrying before media start");
        Ok(())
    }

    fn verify(
        &mut self,
        recorder: &WindowsRecorder,
        cancel: &dyn Fn() -> bool,
    ) -> Result<(), String> {
        self.verify_candidates(recorder, cancel, false)
    }

    fn verify_clocked_candidates(
        &mut self,
        recorder: &WindowsRecorder,
        cancel: &dyn Fn() -> bool,
    ) -> Result<(), String> {
        self.verify_candidates(recorder, cancel, true)
    }

    fn verify_candidates(
        &mut self,
        recorder: &WindowsRecorder,
        cancel: &dyn Fn() -> bool,
        clocked_only: bool,
    ) -> Result<(), String> {
        if cancel() {
            return Err(super::CANCELLED.into());
        }
        // A live preroll must be joined by record_clocked before even checking the
        // replacement cache. A probe retry can also cross this boundary below.
        if clocked_only && self.writer.clocked_binary().is_none() {
            return Ok(());
        }
        let auto = recorder.settings.video_encoder_preference == "auto";
        // A recent Auto winner avoids repeatedly probing absent hardware on consecutive pulls.
        for (index, encoder) in self.encoders.iter().enumerate() {
            if index > 0 && (self.transport != Transport::Baseline || self.writer.enhanced()) {
                break;
            }
            let mut candidate = self.config(recorder, Path::new(""));
            candidate.video_encoder = encoder;
            if probe::recent(&candidate, self.adapter.as_ref(), auto) {
                self.encoders.drain(..index);
                return Ok(());
            }
        }
        let scratch =
            segments::create_segment_workspace(std::env::temp_dir().join("floorpov_probe.mp4"))?;
        let result = (|| {
            for attempt in 0..=ffmpeg::ENCODERS.len() {
                if cancel() {
                    return Err(super::CANCELLED.into());
                }
                if Instant::now() >= self.deadline {
                    return Err(Failure::Timeout.message(self.width, self.height));
                }
                if availability(&self.input) == WindowCaptureAvailability::Closed {
                    return Err(Failure::Access.message(self.width, self.height));
                }
                let path = segments::build_segment_output_path(&scratch, attempt);
                let config = self.config(recorder, &path);
                match probe::verify(&config, self.adapter.as_ref(), auto, cancel, self.deadline) {
                    Ok(()) => return Ok(()),
                    Err(failure) => {
                        self.retry(failure)?;
                        if clocked_only && self.writer.clocked_binary().is_none() {
                            return Ok(());
                        }
                    }
                }
            }
            Err(Failure::Encoder.message(self.width, self.height))
        })();
        if let Err(error) = std::fs::remove_dir_all(scratch) {
            tracing::warn!(%error, "Could not remove generated probe files");
        }
        result
    }
}

impl Recorder for WindowsRecorder {
    type Selection = Selection;
    type Plan = Plan;

    fn prepare(
        &self,
        request: &Request<Selection>,
        stop: &Stop,
    ) -> Result<Ready<Plan>, StartError> {
        if cancelled(stop) {
            return Err(StartError::Cancelled);
        }
        let mut deadline = Instant::now() + Duration::from_secs(15);
        let input = match &request.source {
            Source::Display => CaptureInput::Monitor,
            Source::Window(None) => return Err(StartError::ActionRequired),
            Source::Window(Some(selection)) => window_capture::selected_window(
                &selection.hwnd,
                &selection.title,
                selection.identity.as_deref(),
            )
            .ok_or(StartError::ActionRequired)?,
        };
        let (mode, prefix) = match &input {
            CaptureInput::Monitor => (RuntimeCaptureMode::Monitor, "screen".into()),
            CaptureInput::Window { title, .. } => {
                let mode = match availability(&input) {
                    WindowCaptureAvailability::Available => RuntimeCaptureMode::Window,
                    WindowCaptureAvailability::Minimized => RuntimeCaptureMode::Black,
                    WindowCaptureAvailability::Closed => return Err(StartError::ActionRequired),
                };
                let title = sanitize_for_filename(title);
                (
                    mode,
                    if title.is_empty() {
                        "window".into()
                    } else {
                        format!("window_{title}")
                    },
                )
            }
        };
        let (width, height) = window_capture::dimensions(&input)?;
        let rate = request.rate;
        if rate == 0 {
            return Err(StartError::Unavailable(
                "Choose a valid recording frame rate.".into(),
            ));
        }
        let audio = match request.audio {
            Audio::Game => Some("wow"),
            Audio::Desktop => Some("desktop"),
            Audio::Off => None,
            #[cfg(test)]
            Audio::Pulses => Some("test-pulses"),
        };
        if let Some(scope) = audio {
            audio_pipeline::validate_system_audio_capture_available(scope)?;
        }
        let preference = self.settings.video_encoder_preference.as_str();
        let adapter = single_adapter();
        let eligible = mode == RuntimeCaptureMode::Window
            && adapter
                .as_ref()
                .is_some_and(|device| device.direct_eligible(&input));
        let direct = adapter
            .as_ref()
            .filter(|_| eligible && self.requested != Transport::Baseline)
            .and_then(|device| device.direct_encoder(rate, self.requested, self.clocked));
        let (encoders, use_direct) = ffmpeg::encoder_candidates(preference, direct);
        if encoders.is_empty() {
            return Err(StartError::Unavailable(
                "Choose a supported video encoder in Settings.".into(),
            ));
        }
        let (transport, reason) = if self.requested == Transport::Baseline {
            (Transport::Baseline, "disabled")
        } else if mode != RuntimeCaptureMode::Window {
            (Transport::Baseline, "display-or-black-first")
        } else if !eligible {
            (Transport::Baseline, "unverified-device-or-color")
        } else if !use_direct {
            (Transport::Baseline, "encoder-or-rate")
        } else {
            (self.requested, "eligible")
        };
        tracing::info!(requested = ?self.requested, ?transport, reason, adapter = adapter.as_ref().map_or("unknown-or-hybrid", Adapter::class), width, height, rate, "Window capture eligibility");
        let writer = Writer::select(self, transport, encoders[0], rate, |path| {
            verify_pin(&mut deadline, Instant::now, || {
                ffmpeg::verify_clocked_binary(path)
            })
        })?;
        if cancelled(stop) {
            return Err(StartError::Cancelled);
        }
        let mut plan = Plan {
            wgc_4x: writer.enhanced()
                || wgc_4x_enabled(
                    self.sampling_override.as_deref(),
                    self.clocked,
                    self.requested,
                    eligible
                        && adapter
                            .as_ref()
                            .is_some_and(|device| device.vendor == 0x10de),
                ),
            writer,
            input,
            mode,
            adapter,
            transport,
            encoders,
            width,
            height,
            rate,
            bitrate: self.settings.effective_bitrate(width, height),
            quality: request.quality.clone(),
            audio,
            deadline,
        };
        plan.verify(self, &|| cancelled(stop))?;
        if availability(&plan.input) == WindowCaptureAvailability::Closed {
            return Err(StartError::ActionRequired);
        }
        Ok(Ready {
            platform: plan,
            window_only: mode != RuntimeCaptureMode::Monitor,
            audio: request.audio,
            width,
            height,
            estimated_bytes: self.settings.estimate_size_bytes_for_capture(width, height),
            prefix,
        })
    }

    fn publication_tool(plan: &Plan) -> Option<&Path> {
        plan.writer.clocked_binary()
    }

    fn record(&self, plan: &mut Plan, session: &mut Session) -> Result<(), String> {
        if let Some(binary) = plan.writer.clocked_binary() {
            tracing::info!("Using the clocked window recorder");
            return self.record_clocked(binary.to_owned(), plan, session);
        }
        self.record_previous(plan, session, 0)
    }
}

impl WindowsRecorder {
    fn record_previous(
        &self,
        plan: &mut Plan,
        session: &mut Session,
        index: usize,
    ) -> Result<(), String> {
        session.visible_warning = plan.writer.visible_warning();
        let mut drain = None;
        let result = self.record_segments(plan, session, &mut drain, index);
        if drain.is_some_and(|window| window.finish().is_none()) {
            return Err("The window writer did not finish cleanly.".into());
        }
        result
    }

    /// The caller verifies a changed plan after accounting for any active preroll.
    fn recheck_device(&self, plan: &mut Plan, session: &Session) -> Result<bool, String> {
        let hardware = plan.encoders[0] != "libx264";
        let adapter = if hardware { single_adapter() } else { None };
        let changed = hardware && plan.adapter != adapter;
        let direct =
            plan.transport != Transport::Baseline && plan.mode == RuntimeCaptureMode::Window;
        let check_cap = plan.wgc_4x && plan.mode != RuntimeCaptureMode::Black;
        let eligible = !changed
            && (direct || check_cap)
            && plan
                .adapter
                .as_ref()
                .is_some_and(|adapter| adapter.direct_eligible(&plan.input));
        let ineligible = direct && !eligible;
        // A transport retry alone keeps the cap. A new or unverified device must
        // not inherit eligibility from the window selected at preparation.
        if plan.wgc_4x && !eligible {
            plan.wgc_4x = false;
            if plan.writer.enhanced() && session.started.is_some() {
                probe::invalidate();
                plan.writer = Writer::Previous;
                plan.transport = Transport::Baseline;
                plan.adapter = adapter;
                return Ok(true);
            }
        }
        if !changed && !ineligible {
            return Ok(false);
        }
        probe::invalidate();
        if session.started.is_none() {
            return Err(Failure::Device.message(plan.width, plan.height));
        }
        if plan.transport != Transport::Baseline {
            plan.retry(Failure::Device)?;
        }
        plan.adapter = adapter;
        Ok(true)
    }

    fn record_segments(
        &self,
        plan: &mut Plan,
        session: &mut Session,
        drain: &mut Option<WindowDrain>,
        mut index: usize,
    ) -> Result<(), String> {
        let mut interrupted = false;
        while !session.stopping() {
            let starting = session.started.is_some();
            if starting && Instant::now() >= plan.deadline {
                return Err(Failure::Timeout.message(plan.width, plan.height));
            }
            match availability(&plan.input) {
                WindowCaptureAvailability::Closed => {
                    return Err(Failure::Access.message(plan.width, plan.height))
                }
                WindowCaptureAvailability::Minimized => {
                    plan.mode = RuntimeCaptureMode::Black;
                    if starting && plan.transport != Transport::Baseline {
                        plan.transport = Transport::Baseline;
                        plan.verify(self, &|| session.stopping())?;
                    }
                }
                WindowCaptureAvailability::Available if plan.mode == RuntimeCaptureMode::Black => {
                    plan.mode = RuntimeCaptureMode::Window
                }
                _ => {}
            }
            if plan.mode == RuntimeCaptureMode::Window {
                interrupted |= drain.take().is_some_and(|window| window.finish().is_none());
            }
            if self.recheck_device(plan, session)? {
                plan.verify(self, &|| session.stopping())?;
                continue;
            }
            if session.stopping() {
                break;
            }
            let path = segments::build_segment_output_path(&session.workspace, index);
            index += 1;
            let config = plan.config(self, &path);
            let deadline = if starting {
                plan.deadline
            } else if let Some(window) = drain.as_ref() {
                window.black_deadline
            } else {
                Instant::now() + Duration::from_secs(10)
            };
            let outcome = run_segment(
                &config,
                &plan.input,
                session,
                deadline,
                drain,
                None,
                audio_pipeline::run_system_audio_capture_to_queue,
            );
            let nonempty = path.metadata().is_ok_and(|file| file.len() > 0);
            let media =
                outcome.frames > 0 || super::super::mp4::probe_mp4(&path).is_usable_segment();
            if media {
                session.finished_segment(path, outcome.duration);
                // A short-lived child can flush frames on exit before its first progress
                // report. Preserve them, but never mix another encoder or announce a start.
                if session.started.is_some() {
                    probe::invalidate();
                    return Err("The recorder exited before video and audio were ready.".into());
                }
            } else if nonempty {
                session.retain_parts = true;
            }
            match outcome.transition {
                Transition::Stop if !outcome.damaged => break,
                Transition::Switch(mode) => {
                    // A timed-out WGC shutdown must not discard the rest of the pull.
                    interrupted |= outcome.damaged;
                    plan.mode = mode;
                }
                Transition::Failure(failure) if starting && !media && !session.stopping() => {
                    plan.retry(failure)?;
                    plan.verify(self, &|| session.stopping())?;
                }
                other => {
                    probe::invalidate();
                    let failure = if let Transition::Failure(failure) = other {
                        failure
                    } else {
                        Failure::Unknown
                    };
                    return Err(failure.message(plan.width, plan.height));
                }
            }
        }
        if interrupted {
            return Err("A capture transition lost media.".into());
        }
        Ok(())
    }
}
