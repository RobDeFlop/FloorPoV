//! Generated video only. Never open a capture source while checking an encoder.
use std::io::Read;
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use crate::ffmpeg::{SegmentConfig, Transport, CREATE_NO_WINDOW, DIRECT_COLOR};
use crate::window_capture::Adapter;

pub const CANCELLED: &str = "Recording start cancelled.";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Failure {
    Cancelled,
    Timeout,
    Storage,
    Access,
    Audio,
    Size,
    Device,
    Encoder,
    Unknown,
}

impl Failure {
    pub fn classify(text: &str) -> Self {
        let text = text.to_ascii_lowercase();
        let contains = |patterns: &[&str]| patterns.iter().any(|pattern| text.contains(pattern));
        if contains(&[
            "no space left",
            "disk full",
            "error opening output",
            "error writing",
            "i/o error",
            "error muxing",
        ]) {
            Self::Storage
        } else if contains(&[
            "access denied",
            "access is denied",
            "permission denied",
            "0x80070005",
            "access was revoked",
        ]) {
            Self::Access
        } else if contains(&[
            "error initializing audio",
            "error encoding audio",
            "error opening audio",
            "failed to initialize aac",
            "error opening input file tcp",
            "connection refused",
        ]) || text.lines().any(|line| {
            (line.contains("[aost#") || line.contains("[enc:aac")) && line.contains("error")
        }) {
            Self::Audio
        } else if (contains(&["width ", "height "]) && text.contains("exceeds"))
            || contains(&["unsupported resolution", "invalid frame size"])
        {
            Self::Size
        } else if contains(&[
            "device removed",
            "device lost",
            "device creation failed",
            "failed to create d3d11",
            "unsupported input format",
            "impossible to convert",
            "failed to map input resource",
            "failed to register resource",
            "failed to upload frame",
            "0x887a0005",
        ]) {
            Self::Device
        } else if contains(&[
            "error while opening encoder",
            "cannot load nvcuda",
            "no capable devices",
            "unknown encoder",
            "openencodesessionex failed",
            "error initializing an internal mfx session",
            "no nvenc capable",
            "amf_not_supported",
            "amf failed to initialise",
            "amf failed to initialize",
            "unable to load amfrt",
        ]) {
            Self::Encoder
        } else {
            Self::Unknown
        }
    }

    pub fn message(self, width: u32, height: u32) -> String {
        match self {
            Self::Size => format!("The encoder cannot record {width}×{height}. Reduce the window size or choose another encoder."),
            Self::Encoder | Self::Device => format!("The selected encoder could not record {width}×{height}. Close other recorders or choose another encoder in Settings."),
            Self::Timeout => "Recording did not start in time. Check the source and encoder.".into(),
            Self::Cancelled => CANCELLED.into(),
            Self::Storage => "Cannot write the recording. Check the folder and free disk space.".into(),
            Self::Access => "Capture access was lost. Choose the recording source again in Settings.".into(),
            Self::Audio => "Could not capture the selected audio. Check the audio source in Settings.".into(),
            Self::Unknown => "Recording stopped unexpectedly. Check the selected source and encoder.".into(),
        }
    }
}

#[derive(PartialEq)]
struct Hint {
    binary: PathBuf,
    modified: SystemTime,
    size: u64,
    adapter: Adapter,
    encoder: String,
    quality: String,
    canvas: (u32, u32),
    rate: u32,
    bitrate: u32,
    direct: bool,
    auto: bool,
}

// Retry tests invalidate the same process-wide hint that the probe test seeds.
#[cfg(test)]
pub(crate) static HINT_TEST: Mutex<()> = Mutex::new(());

static LAST_SUCCESS: Mutex<Option<(Instant, Hint)>> = Mutex::new(None);

pub fn invalidate() {
    if let Ok(mut hint) = LAST_SUCCESS.lock() {
        *hint = None;
    }
}

pub fn drain(pipe: Option<impl Read + Send + 'static>) -> thread::JoinHandle<Vec<u8>> {
    thread::spawn(move || {
        let mut data = Vec::new();
        if let Some(mut pipe) = pipe {
            if pipe.by_ref().take(262144).read_to_end(&mut data).is_err() {
                data.clear();
            }
            if let Err(error) = std::io::copy(&mut pipe, &mut std::io::sink()) {
                tracing::debug!(step = "probe_drain", kind = ?error.kind(), "Probe pipe closed");
            }
        }
        data
    })
}

pub fn run(
    command: &mut Command,
    cancelled: &dyn Fn() -> bool,
    deadline: Instant,
) -> Result<(Vec<u8>, Vec<u8>), Failure> {
    run_with_output(command, cancelled, deadline, Stdio::piped())
}

fn run_with_output(
    command: &mut Command,
    cancelled: &dyn Fn() -> bool,
    deadline: Instant,
    output: Stdio,
) -> Result<(Vec<u8>, Vec<u8>), Failure> {
    if cancelled() {
        return Err(Failure::Cancelled);
    }
    if Instant::now() >= deadline {
        return Err(Failure::Timeout);
    }
    let mut child = command
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(output)
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|_| Failure::Unknown)?;
    let stdout = drain(child.stdout.take());
    let stderr = drain(child.stderr.take());
    let status = loop {
        if cancelled() {
            break Err(Failure::Cancelled);
        }
        if Instant::now() >= deadline {
            break Err(Failure::Timeout);
        }
        match child.try_wait() {
            Ok(Some(status)) => break Ok(status),
            Ok(None) => thread::sleep(Duration::from_millis(15)),
            Err(_) => break Err(Failure::Unknown),
        }
    };
    if status.is_err() {
        if let Err(error) = child.kill() {
            tracing::debug!(step = "probe_kill", kind = ?error.kind(), "Probe already exited");
        }
        if let Err(error) = child.wait() {
            tracing::error!(step = "probe_wait", kind = ?error.kind(), "Could not collect probe exit");
        }
    }
    let data = stdout.join().map_err(|_| Failure::Unknown)?;
    let errors = stderr.join().map_err(|_| Failure::Unknown)?;
    if status?.success() {
        return Ok((data, errors));
    }
    let failure = Failure::classify(&String::from_utf8_lossy(&errors));
    // With only a synthetic input, a failed codec test cannot indicate window loss.
    Err(if failure == Failure::Unknown {
        Failure::Encoder
    } else {
        failure
    })
}

fn hint(config: &SegmentConfig, adapter: Option<&Adapter>, auto: bool) -> Option<Hint> {
    adapter
        .filter(|device| device.known_driver())
        .and_then(|device| {
            let file = config.ffmpeg_binary_path.metadata().ok()?;
            Some(Hint {
                binary: config.ffmpeg_binary_path.to_owned(),
                modified: file.modified().ok()?,
                size: file.len(),
                adapter: device.clone(),
                encoder: config.video_encoder.into(),
                quality: config.video_quality.into(),
                canvas: (config.capture_width, config.capture_height),
                rate: config.output_frame_rate,
                bitrate: config.bitrate,
                direct: config.transport != Transport::Baseline,
                auto,
            })
        })
}

pub fn recent(config: &SegmentConfig, adapter: Option<&Adapter>, auto: bool) -> bool {
    let Some(key) = hint(config, adapter, auto) else {
        return false;
    };
    LAST_SUCCESS.lock().is_ok_and(|last| {
        last.as_ref().is_some_and(|(at, previous)| {
            at.elapsed() < Duration::from_secs(30) && previous == &key
        })
    })
}

pub fn verify(
    config: &SegmentConfig,
    adapter: Option<&Adapter>,
    auto: bool,
    cancelled: &dyn Fn() -> bool,
    deadline: Instant,
) -> Result<(), Failure> {
    let key = hint(config, adapter, auto);
    invalidate();
    let deadline = deadline.min(Instant::now() + Duration::from_secs(5));
    verify_generated(config, cancelled, deadline, None)?;
    if let Ok(mut last) = LAST_SUCCESS.lock() {
        *last = key.map(|key| (Instant::now(), key));
    }
    Ok(())
}

/// Diagnostics must neither consume nor populate a real recording's startup hint.
pub fn verify_generated(
    config: &SegmentConfig,
    cancelled: &dyn Fn() -> bool,
    deadline: Instant,
    fixture_output: Option<std::fs::File>,
) -> Result<(), Failure> {
    let direct = config.transport != Transport::Baseline;
    let (width, height) = (config.capture_width, config.capture_height);
    let rate = config.output_frame_rate;
    let mut encode = config.command(true);
    let format = if direct {
        "bgra,drawbox=color=0x228B22:t=fill"
    } else {
        "yuv420p"
    };
    encode.args([
        "-v",
        "error",
        "-f",
        "lavfi",
        "-i",
        &format!("testsrc2=s={width}x{height}:r={rate},format={format}"),
        "-frames:v",
        "12",
        "-an",
    ]);
    if direct {
        encode.args(["-vf", &format!("hwupload,{DIRECT_COLOR}")]);
    }
    let path = fixture_output.is_none().then_some(config.output_path);
    config.append_mp4(&mut encode, path, false);
    if let Some(output) = fixture_output {
        run_with_output(&mut encode, cancelled, deadline, output.into())?;
    } else {
        run(&mut encode, cancelled, deadline)?;
    }
    let mut decode = Command::new(config.ffmpeg_binary_path);
    decode
        .args(["-v", if direct { "info" } else { "error" }, "-xerror", "-i"])
        .arg(config.output_path);
    if direct {
        decode.args(["-vf", "showinfo"]);
    }
    decode.args([
        "-map",
        "0:v:0",
        "-fps_mode",
        "passthrough",
        "-f",
        "framecrc",
        "-",
    ]);
    let invalid_video = if direct {
        Failure::Device
    } else {
        Failure::Encoder
    };
    let (bytes, report) = run(&mut decode, cancelled, deadline).map_err(|error| {
        if error == Failure::Encoder {
            invalid_video
        } else {
            error
        }
    })?;
    let report = String::from_utf8_lossy(&report);
    if direct
        && (!report.contains("mean:[98 97 89]")
            || !report.contains("fmt:yuv420p ")
            || !report.contains(
                "color_range:tv color_space:bt470bg color_primaries:bt709 color_trc:iec61966-2-1",
            )
            || !report.contains("yuv420p(tv, bt470bg/bt709/iec61966-2-1"))
    {
        return Err(Failure::Device);
    }
    let frames = String::from_utf8_lossy(&bytes);
    let mut count = 0;
    for line in frames.lines().filter(|line| line.starts_with("0,")) {
        let mut fields = line
            .split(',')
            .skip(1)
            .map(|field| field.trim().parse::<u64>().ok());
        if fields.next() != Some(Some(count))
            || fields.next() != Some(Some(count))
            || fields.next() != Some(Some(1))
        {
            return Err(invalid_video);
        }
        count += 1;
    }
    if count != 12
        || !frames
            .lines()
            .any(|line| line == format!("#dimensions 0: {width}x{height}"))
        || !frames
            .lines()
            .any(|line| line == format!("#tb 0: 1/{rate}"))
    {
        return Err(invalid_video);
    }
    Ok(())
}

#[cfg(test)]
mod tests;
