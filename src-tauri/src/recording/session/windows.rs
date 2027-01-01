//! Translate desktop selections, session signals and media results for Windows capture.
#[cfg(test)]
mod clocked_tests;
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
    window_capture::{self, availability},
};
#[cfg(test)]
use super::start;
use super::{
    cancelled, events, launch, Admission, Audio, Event, Ready, Recorder, Request, Session, Source,
    StartError, StartResult, Stop,
};
use crate::settings::RecordingSettings;
#[cfg(test)]
use floorpov_capture::recorder::qualification as clocked;
use floorpov_capture::recorder::{
    AudioStart, CaptureControl, CaptureOptions, CaptureTarget, MediaClock, Plan, ReadClock,
};
use floorpov_capture::segment_runner::SegmentControl;

fn media_clock(state: &SharedRecordingState) -> ReadClock {
    let state = state.clone();
    std::sync::Arc::new(move || {
        let gate = state.blocking_read();
        MediaClock {
            started_at: gate.started_at,
            cutoff: gate.stop_requested_at(),
            stopping: gate.is_stopping,
        }
    })
}

impl CaptureControl for Session {
    type Error = VideoError;

    fn starting(&self) -> bool {
        self.started.is_some()
    }

    fn clock(&self) -> ReadClock {
        media_clock(&self.state)
    }

    fn writer_interrupted(&self) -> &std::sync::Arc<std::sync::atomic::AtomicBool> {
        &self.writer_interrupted
    }

    fn set_audio_start(&mut self, start: Option<AudioStart>) {
        self.audio_start = start;
    }

    fn set_visible_warning(&mut self, warning: Option<&'static str>) {
        self.visible_warning = warning;
    }

    fn workspace(&self) -> &Path {
        &self.workspace
    }

    fn retain_parts(&mut self) {
        self.retain_parts = true;
    }

    fn finished_segment(&mut self, path: PathBuf, duration: Duration) {
        self.finished_segment(path, duration);
    }

    fn join_video(&self, binary: &Path, parts: &[PathBuf], video: &Path) -> Result<(), VideoError> {
        if !segments::publish_segments(binary, &self.workspace, parts, &[], video, None, true)?
            .is_complete()
        {
            return Err("Partial video join".into());
        }
        Ok(())
    }
}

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
        let event = media_status(mode, clocked, self.visible_warning);
        self.state.blocking_write().player_status(match event {
            Event::Warning(message) => Some(message.to_owned()),
            _ => None,
        });
        (self.emit)(event);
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
    settings: RecordingSettings,
    options: CaptureOptions,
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
    admission: Admission,
) -> StartResult {
    let session_id = admission.session_id.clone();
    let prepare = || -> Result<_, String> {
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
            #[cfg(test)]
            session_id: session_id.clone(),
            source,
            audio,
            rate: settings.frame_rate,
            quality: settings.video_quality.clone(),
            folder: folder.clone().into(),
            max_bytes,
            unattended: settings.unattended,
        };
        let requested =
            Transport::requested(transport.as_deref(), settings.enable_direct_gpu_capture);
        let recorder = WindowsRecorder {
            options: CaptureOptions {
                binary: binary.clone(),
                encoder_preference: settings.video_encoder_preference.clone(),
                diagnostics: settings.enable_recording_diagnostics,
                capture_audio: audio_pipeline::run_system_audio_capture_to_queue,
                requested,
                clocked,
                sampling_override: sampling.and_then(|value| value.into_string().ok()),
                enhanced_binary,
            },
            settings,
            #[cfg(test)]
            fault: Default::default(),
        };
        Ok((request, recorder, binary))
    };
    let (request, recorder, binary) = match prepare() {
        Ok(prepared) => prepared,
        Err(error) => return admission.reject(&state, error).await,
    };
    let emitter = app.clone();
    let result = launch(state, admission, request, recorder, binary, move |event| {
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
        let deadline = Instant::now() + Duration::from_secs(15);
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
        let target = CaptureTarget {
            input,
            mode,
            width,
            height,
            rate,
            bitrate: self.settings.effective_bitrate(width, height),
            quality: request.quality.clone(),
            audio,
        };
        let plan = self.options.prepare(
            target,
            deadline,
            &|| cancelled(stop),
            ffmpeg::verify_clocked_binary,
        )?;
        if availability(plan.input()) == WindowCaptureAvailability::Closed {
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
        plan.clocked_binary()
    }

    fn record(&self, plan: &mut Plan, session: &mut Session) -> Result<(), VideoError> {
        #[cfg(test)]
        plan.inject(self.fault.clone());
        self.options.record(plan, session)
    }
}
