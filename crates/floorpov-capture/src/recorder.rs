//! Select and run Windows capture writers without owning the recording session or publication.
mod clocked;
#[cfg(feature = "qualification")]
pub mod qualification;
#[cfg(test)]
mod tests;
use crate::ffmpeg::{
    self, CaptureInput, RuntimeCaptureMode, SegmentConfig, Transport, WindowCaptureAvailability,
};
use crate::probe::{self, Failure, CANCELLED};
use crate::segment_runner::{run_segment, AudioCapture, SegmentControl, Transition, WindowDrain};
use crate::window_capture::{availability, single_adapter, Adapter};
use std::path::{Path, PathBuf};
use std::sync::{atomic::AtomicBool, Arc};
use std::time::{Duration, Instant};

pub struct CaptureOptions {
    pub binary: PathBuf,
    pub requested: Transport,
    pub clocked: bool,
    pub sampling_override: Option<String>,
    pub enhanced_binary: Option<Result<PathBuf, String>>,
    pub encoder_preference: String,
    pub diagnostics: bool,
    pub capture_audio: AudioCapture,
}

pub struct CaptureTarget {
    pub input: CaptureInput,
    pub mode: RuntimeCaptureMode,
    pub width: u32,
    pub height: u32,
    pub bitrate: u32,
    pub rate: u32,
    pub quality: String,
    pub audio: Option<&'static str>,
}

/// One read of the caller's gate. An interruption alone never creates a cutoff.
pub struct MediaClock {
    pub started_at: Option<Instant>,
    pub cutoff: Option<Instant>,
    pub stopping: bool,
}
pub type ReadClock = Arc<dyn Fn() -> MediaClock + Send + Sync>;
pub type AudioStart = Box<dyn FnOnce(Instant) -> Result<(), String>>;

/// The caller controls media admission and publication. `SegmentControl::stopping`
/// also observes peer failure; only the native Stop supplies a cutoff.
pub trait CaptureControl: SegmentControl {
    /// Keep publication failures typed while accepting recorder diagnostics.
    type Error: From<String> + From<&'static str> + From<crate::MediaError>;

    fn starting(&self) -> bool;
    fn clock(&self) -> ReadClock;
    fn writer_interrupted(&self) -> &Arc<AtomicBool>;
    fn set_audio_start(&mut self, start: Option<AudioStart>);
    fn set_visible_warning(&mut self, warning: Option<&'static str>);
    fn workspace(&self) -> &Path;
    fn retain_parts(&mut self);
    fn finished_segment(&mut self, path: PathBuf, duration: Duration);
    fn join_video(&self, binary: &Path, parts: &[PathBuf], video: &Path)
        -> Result<(), Self::Error>;

    // A replacement may take time to probe or hit the cache immediately. Stop wins in both cases.
    fn verify_replacement(
        &self,
        verify: impl FnOnce(&Self) -> Result<(), String>,
    ) -> Result<(), String> {
        if self.stopping() {
            return Err(CANCELLED.into());
        }
        let result = verify(self);
        if self.stopping() {
            return Err(CANCELLED.into());
        }
        result
    }
}

pub fn build_segment_output_path(segment_workspace: &Path, index: usize) -> PathBuf {
    segment_workspace.join(format!("segment_{index:04}.mp4"))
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
        recorder: &CaptureOptions,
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

pub struct Plan {
    #[cfg(feature = "qualification")]
    fault: clocked::Injection,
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
    pub fn clocked_binary(&self) -> Option<&Path> {
        self.writer.clocked_binary()
    }

    pub fn input(&self) -> &CaptureInput {
        &self.input
    }

    fn config<'a>(&'a self, recorder: &'a CaptureOptions, path: &'a Path) -> SegmentConfig<'a> {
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
            enable_diagnostics: recorder.diagnostics,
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
        recorder: &CaptureOptions,
        cancel: &dyn Fn() -> bool,
    ) -> Result<(), String> {
        self.verify_candidates(recorder, cancel, false)
    }

    fn verify_clocked_candidates(
        &mut self,
        recorder: &CaptureOptions,
        cancel: &dyn Fn() -> bool,
    ) -> Result<(), String> {
        self.verify_candidates(recorder, cancel, true)
    }

    fn verify_candidates(
        &mut self,
        recorder: &CaptureOptions,
        cancel: &dyn Fn() -> bool,
        clocked_only: bool,
    ) -> Result<(), String> {
        if cancel() {
            return Err(CANCELLED.into());
        }
        // A live preroll must be joined by record_clocked before even checking the
        // replacement cache. A probe retry can also cross this boundary below.
        if clocked_only && self.writer.clocked_binary().is_none() {
            return Ok(());
        }
        let auto = recorder.encoder_preference == "auto";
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
        let suffix = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let scratch = std::env::temp_dir().join(format!(".floorpov_probe_segments_{suffix}"));
        std::fs::create_dir(&scratch)
            .map_err(|error| format!("Failed to create recording segment workspace: {error}"))?;
        let result = (|| {
            for attempt in 0..=ffmpeg::ENCODERS.len() {
                if cancel() {
                    return Err(CANCELLED.into());
                }
                if Instant::now() >= self.deadline {
                    return Err(Failure::Timeout.message(self.width, self.height));
                }
                if availability(&self.input) == WindowCaptureAvailability::Closed {
                    return Err(Failure::Access.message(self.width, self.height));
                }
                let path = build_segment_output_path(&scratch, attempt);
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

impl CaptureOptions {
    pub fn prepare(
        &self,
        target: CaptureTarget,
        mut deadline: Instant,
        cancel: &dyn Fn() -> bool,
        verify: impl FnOnce(&Path) -> Result<std::fs::File, String>,
    ) -> Result<Plan, String> {
        let CaptureTarget {
            input,
            mode,
            width,
            height,
            bitrate,
            rate,
            quality,
            audio,
        } = target;
        let preference = self.encoder_preference.as_str();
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
            return Err("Choose a supported video encoder in Settings.".into());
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
            verify_pin(&mut deadline, Instant::now, || verify(path))
        })?;
        if cancel() {
            return Err(CANCELLED.into());
        }
        let mut plan = Plan {
            #[cfg(feature = "qualification")]
            fault: Default::default(),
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
            bitrate,
            quality,
            audio,
            deadline,
        };
        plan.verify(self, cancel)?;
        Ok(plan)
    }

    pub fn record<C: CaptureControl>(
        &self,
        plan: &mut Plan,
        control: &mut C,
    ) -> Result<(), C::Error> {
        if let Some(binary) = plan.writer.clocked_binary() {
            tracing::info!("Using the clocked window recorder");
            return self.record_clocked(binary.to_owned(), plan, control);
        }
        self.record_previous(plan, control, 0).map_err(Into::into)
    }

    fn record_previous(
        &self,
        plan: &mut Plan,
        control: &mut impl CaptureControl,
        index: usize,
    ) -> Result<(), String> {
        control.set_visible_warning(plan.writer.visible_warning());
        let mut drain = None;
        let result = self.record_segments(plan, control, &mut drain, index);
        if drain.is_some_and(|window| window.finish().is_none()) {
            return Err("The window writer did not finish cleanly.".into());
        }
        result
    }

    /// The caller verifies a changed plan after accounting for any active preroll.
    fn recheck_device(
        &self,
        plan: &mut Plan,
        control: &impl CaptureControl,
    ) -> Result<bool, String> {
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
            if plan.writer.enhanced() && control.starting() {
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
        if !control.starting() {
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
        control: &mut impl CaptureControl,
        drain: &mut Option<WindowDrain>,
        mut index: usize,
    ) -> Result<(), String> {
        let mut interrupted = false;
        while !control.stopping() {
            let starting = control.starting();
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
                        plan.verify(self, &|| control.stopping())?;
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
            if self.recheck_device(plan, control)? {
                plan.verify(self, &|| control.stopping())?;
                continue;
            }
            if control.stopping() {
                break;
            }
            let path = build_segment_output_path(control.workspace(), index);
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
                control,
                deadline,
                drain,
                None,
                self.capture_audio,
            );
            let nonempty = path.metadata().is_ok_and(|file| file.len() > 0);
            let media = outcome.frames > 0 || crate::mp4::probe_mp4(&path).is_usable_segment();
            if media {
                control.finished_segment(path, outcome.duration);
                // A short-lived child can flush frames on exit before its first progress
                // report. Preserve them, but never mix another encoder or announce a start.
                if control.starting() {
                    probe::invalidate();
                    return Err("The recorder exited before video and audio were ready.".into());
                }
            } else if nonempty {
                control.retain_parts();
            }
            match outcome.transition {
                Transition::Stop if !outcome.damaged => break,
                Transition::Switch(mode) => {
                    // A timed-out WGC shutdown must not discard the rest of the pull.
                    interrupted |= outcome.damaged;
                    plan.mode = mode;
                }
                Transition::Failure(failure) if starting && !media && !control.stopping() => {
                    plan.retry(failure)?;
                    plan.verify(self, &|| control.stopping())?;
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

#[cfg(any(test, feature = "qualification"))]
fn direct_plan(
    writer: Writer,
    encoders: Vec<&'static str>,
    rate: u32,
    audio: Option<&'static str>,
) -> Plan {
    Plan {
        #[cfg(feature = "qualification")]
        fault: Default::default(),
        wgc_4x: writer.enhanced(),
        writer,
        input: CaptureInput::Window {
            hwnd: 1,
            title: "fixture".into(),
            identity: "owned".into(),
        },
        mode: RuntimeCaptureMode::Window,
        adapter: None,
        transport: Transport::Direct,
        encoders,
        width: 640,
        height: 360,
        rate,
        bitrate: 8_000_000,
        quality: "high".into(),
        audio,
        deadline: Instant::now(),
    }
}
