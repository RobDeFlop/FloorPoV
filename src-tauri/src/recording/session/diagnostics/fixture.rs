//! Only this thread can destroy the target. Reap FFmpeg before releasing its HWND.
use std::fs::File;
use std::io::Write;
use std::os::windows::io::{AsRawHandle, FromRawHandle};
use std::process::{Child, Stdio};
use std::ptr::{null, null_mut};
use std::thread;
use std::time::{Duration, Instant};

use windows_sys::core::w;
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::Storage::FileSystem::{
    FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_OUTBOUND,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Pipes::*;
use windows_sys::Win32::System::Threading::GetCurrentThreadId;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use super::{
    cancelled, unique_id, CapturePath, EncoderEvidence, Failure, Report, SegmentConfig, Stop,
    Transport, HEIGHT, WIDTH,
};
use crate::recording::mp4;

const CLASS: *const u16 = w!("FloorPoV.GpuTest");
const STYLES: u32 = WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT;
pub(super) const PATCHES: [u32; 3] = [0x228b22, 0xe06020, 0x2060e0];
pub(super) const CUES_MS: [u64; 2] = [1000, 3000];

unsafe extern "system" fn window_proc(hwnd: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match message {
        WM_CLOSE | WM_SYSCOMMAND => 0,
        WM_MOUSEACTIVATE => MA_NOACTIVATEANDEAT as _,
        WM_NCHITTEST => HTTRANSPARENT as _,
        _ => DefWindowProcW(hwnd, message, w, l),
    }
}

pub(super) struct Target(HWND);

impl Target {
    pub(super) fn open() -> Result<Self, Failure> {
        // SAFETY: the class, title and procedure live for the process lifetime. No
        // owner, child controls, user data or external handles enter this window.
        unsafe {
            let instance = GetModuleHandleW(null());
            let class = WNDCLASSW {
                hInstance: instance,
                lpszClassName: CLASS,
                lpfnWndProc: Some(window_proc),
                ..Default::default()
            };
            if RegisterClassW(&class) == 0 && GetLastError() != ERROR_CLASS_ALREADY_EXISTS {
                return Err(Failure::Access);
            }
            let hwnd = CreateWindowExW(
                STYLES,
                CLASS,
                w!("GPU capture test"),
                WS_POPUP | WS_DISABLED,
                0,
                0,
                WIDTH as i32,
                HEIGHT as i32,
                null_mut(),
                null_mut(),
                instance,
                null(),
            );
            if hwnd.is_null() {
                return Err(Failure::Access);
            }
            let target = Self(hwnd);
            target.show()?;
            target.draw(0, false)?;
            Ok(target)
        }
    }

    pub(super) fn hwnd(&self) -> usize {
        self.0 as usize
    }

    fn show(&self) -> Result<(), Failure> {
        // Place behind all normal windows, never above Settings or its dialogs.
        if unsafe {
            SetWindowPos(
                self.0,
                HWND_BOTTOM,
                0,
                0,
                WIDTH as i32,
                HEIGHT as i32,
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            )
        } == 0
        {
            return Err(Failure::Access);
        }
        self.check(false)
    }

    fn check(&self, minimized: bool) -> Result<(), Failure> {
        let mut pid = 0;
        // SAFETY: the worker owns the only HWND it accepts. Never look up a title
        // or fall back to another window if any part of that identity is lost.
        unsafe {
            let mut msg = MSG::default();
            for _ in 0..64 {
                if PeekMessageW(&mut msg, self.0, 0, 0, PM_REMOVE) == 0 {
                    break;
                }
                if msg.message == WM_QUIT {
                    return Err(Failure::Access);
                }
                DispatchMessageW(&msg);
            }
            if GetWindowThreadProcessId(self.0, &mut pid) != GetCurrentThreadId()
                || pid != std::process::id()
                || GetWindowLongW(self.0, GWL_EXSTYLE) as u32 & STYLES != STYLES
                || GetWindowLongW(self.0, GWL_STYLE) as u32 & WS_DISABLED == 0
                || IsWindowVisible(self.0) == 0
                || (IsIconic(self.0) != 0) != minimized
                || !GetWindow(self.0, GW_CHILD).is_null()
            {
                return Err(Failure::Access);
            }
        }
        Ok(())
    }

    fn draw(&self, ms: u64, restored: bool) -> Result<(), Failure> {
        let mut row = [0u32; 16];
        row[..3].copy_from_slice(&PATCHES);
        let white = 0xffffff;
        if CUES_MS.iter().any(|cue| (*cue..*cue + 150).contains(&ms)) {
            row[3] = white;
        }
        if restored {
            row[4] = white;
        }
        let id = (ms / 8 + 1).min(2047);
        for (bit, cell) in row[5..].iter_mut().enumerate() {
            if id & (1 << bit) != 0 {
                *cell = white;
            }
        }
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: 16,
                biHeight: 1,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                ..Default::default()
            },
            ..Default::default()
        };
        // SAFETY: one complete 32-bit DIB row, drawn in one operation so an ID and
        // its flash come from the same frame. The DC never leaves this thread.
        unsafe {
            let dc = GetDC(self.0);
            if dc.is_null() {
                return Err(Failure::Access);
            }
            let lines = StretchDIBits(
                dc,
                0,
                0,
                WIDTH as i32,
                HEIGHT as i32,
                0,
                0,
                16,
                1,
                row.as_ptr().cast(),
                &info,
                DIB_RGB_COLORS,
                SRCCOPY,
            );
            ReleaseDC(self.0, dc);
            if lines <= 0 {
                return Err(Failure::Access);
            }
        }
        Ok(())
    }
}

impl Drop for Target {
    fn drop(&mut self) {
        if unsafe { DestroyWindow(self.0) } == 0 {
            tracing::warn!("GPU test window was not available at cleanup");
        }
    }
}

// A private, outbound-only pipe. The opening FFmpeg process establishes the PCM
// origin after it opens video. No audio devices, sockets or microphone permissions.
fn audio_pipe() -> Result<(String, File), Failure> {
    let name = format!(
        r"\\.\pipe\floorpov-{}",
        unique_id().map_err(|_| Failure::Audio)?
    );
    let wide: Vec<_> = name.encode_utf16().chain([0]).collect();
    // SAFETY: the unique local pipe has one non-inheritable owner and one reader.
    let handle = unsafe {
        CreateNamedPipeW(
            wide.as_ptr(),
            PIPE_ACCESS_OUTBOUND | FILE_FLAG_FIRST_PIPE_INSTANCE,
            PIPE_NOWAIT | PIPE_REJECT_REMOTE_CLIENTS,
            1,
            262144,
            0,
            0,
            null(),
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        return Err(Failure::Audio);
    }
    Ok((name, unsafe { File::from_raw_handle(handle) }))
}

fn send_audio(pipe: &mut File, start_ms: u64) -> Result<(), Failure> {
    let mut pcm = [0u8; 960 * 4];
    if CUES_MS
        .iter()
        .any(|cue| (*cue..*cue + 80).contains(&start_ms))
    {
        for (frame, stereo) in pcm.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let sample: i16 = if frame % 48 < 24 { 6000 } else { -6000 };
            stereo[..2].copy_from_slice(&sample.to_le_bytes());
            stereo[2..].copy_from_slice(&sample.to_le_bytes());
        }
    }
    pipe.write_all(&pcm).map_err(|_| Failure::Audio)
}

struct Writer(Child);
impl Drop for Writer {
    fn drop(&mut self) {
        if !matches!(self.0.try_wait(), Ok(Some(_))) {
            if let Err(error) = self.0.kill() {
                tracing::debug!(step = "writer_kill", kind = ?error.kind(), "GPU test writer already exited");
            }
            if let Err(error) = self.0.wait() {
                tracing::error!(step = "writer_wait", kind = ?error.kind(), "Could not reap GPU test writer");
            }
        }
    }
}

fn drive(
    child: &mut Child,
    target: &Target,
    pipe: File,
    stop: &Stop,
    deadline: Instant,
    report: &mut Report,
) -> Result<bool, Failure> {
    let mut pipe = Some(pipe);
    let mut origin = None;
    let mut next_pcm = 0;
    let mut next_draw = Instant::now();
    let mut minimized = false;
    let mut restored = false;
    let mut stopping = false;
    loop {
        if cancelled(stop) {
            return Err(Failure::Cancelled);
        }
        if Instant::now() >= deadline {
            return Err(Failure::Timeout);
        }
        if let Some(status) = child.try_wait().map_err(|_| Failure::Unknown)? {
            return Ok(status.success() && restored && stopping);
        }
        target.check(minimized)?;
        if origin.is_none() {
            // SAFETY: PIPE_NOWAIT bounds each poll even when the encoder cannot open.
            let handle = pipe.as_ref().ok_or(Failure::Audio)?.as_raw_handle();
            if unsafe {
                ConnectNamedPipe(handle, null_mut()) != 0 || GetLastError() == ERROR_PIPE_CONNECTED
            } {
                let mut pid = 0;
                if unsafe { GetNamedPipeClientProcessId(handle, &mut pid) } == 0
                    || pid != child.id()
                {
                    return Err(Failure::Audio);
                }
                origin = Some(Instant::now());
            }
        }
        let ms = origin.map_or(0, |time| time.elapsed().as_millis() as u64);
        if !stopping {
            while next_pcm + 20 <= ms {
                send_audio(pipe.as_mut().ok_or(Failure::Audio)?, next_pcm)?;
                next_pcm += 20;
            }
        }
        if ms >= 1700 && !minimized && !restored {
            unsafe {
                ShowWindow(target.0, SW_SHOWMINNOACTIVE);
            }
            target.check(true)?;
            minimized = true;
            report.checks.minimized_ms = Some(ms);
        } else if ms >= 2200 && minimized {
            unsafe {
                ShowWindow(target.0, SW_SHOWNOACTIVATE);
            }
            target.show()?;
            minimized = false;
            restored = true;
            report.checks.restored_ms = Some(ms);
        }
        if !minimized && Instant::now() >= next_draw {
            target.draw(ms, restored)?;
            next_draw = Instant::now() + Duration::from_millis(6);
        }
        if ms >= 3900 && !stopping {
            child
                .stdin
                .take()
                .ok_or(Failure::Unknown)?
                .write_all(b"q\n")
                .map_err(|_| Failure::Unknown)?;
            // EOF releases the PCM reader even when q arrives during a blocking read.
            drop(pipe.take());
            stopping = true;
        }
        thread::sleep(Duration::from_millis(2));
    }
}

pub(super) fn record(
    config: &SegmentConfig,
    output: File,
    target: &Target,
    stop: &Stop,
    deadline: Instant,
    report: &mut Report,
) -> Result<(), Failure> {
    target.check(false)?;
    let (name, pipe) = audio_pipe()?;
    let mut command = config.command(false);
    command.args(["-nostats", "-stats_period", "0.1", "-progress", "pipe:2"]);
    let filter = config.append_fixture(&mut command, target.hwnd());
    command.args([
        "-f",
        "s16le",
        "-ar",
        "48000",
        "-ac",
        "2",
        "-i",
        &name,
        "-vf",
        &filter,
        "-map",
        "0:v:0",
        "-map",
        "1:a:0",
        "-af",
        "aresample=async=1:min_hard_comp=0.100:first_pts=0,volume=2.2,alimiter=limit=0.98",
        "-c:a",
        "aac",
        "-b:a",
        "192k",
        "-frag_duration",
        "500000",
        "-flush_packets",
        "1",
    ]);
    config.append_mp4(&mut command, None, true);
    command
        .stdin(Stdio::piped())
        .stdout(output)
        .stderr(Stdio::piped());
    if cancelled(stop) {
        return Err(Failure::Cancelled);
    }
    if Instant::now() >= deadline {
        return Err(Failure::Timeout);
    }
    let mut writer = Writer(command.spawn().map_err(|_| Failure::Unknown)?);
    let diagnostics = super::probe::drain(writer.0.stderr.take());
    let result = drive(&mut writer.0, target, pipe, stop, deadline, report);
    drop(writer);
    // Never leave FFmpeg logs (which can include paths) in the workspace.
    let bytes = diagnostics.join().unwrap_or_else(|_| {
        tracing::warn!("GPU test writer diagnostics were lost");
        Vec::new()
    });
    writer_outcome(
        report,
        result,
        &String::from_utf8_lossy(&bytes),
        target.hwnd(),
        config.transport,
        config.video_encoder,
        || mp4::probe_mp4(config.output_path).is_usable_segment(),
    )?;
    target.check(false)
}

fn writer_outcome(
    report: &mut Report,
    result: Result<bool, Failure>,
    logs: &str,
    hwnd: usize,
    transport: Transport,
    encoder: &str,
    usable_segment: impl FnOnce() -> bool,
) -> Result<(), Failure> {
    let progress = logs
        .lines()
        .filter_map(|line| line.strip_prefix("frame=")?.trim().parse::<usize>().ok())
        .max();
    report.checks.encoded_frames = progress;
    let frames = progress.unwrap_or(0);
    // A classified startup error is only retryable before any media. A known
    // encoder-open failure cannot erase uncertainty from a previous attempt.
    if result == Ok(false) && frames == 0 && !usable_segment() {
        let failure = Failure::classify(logs);
        if !matches!(failure, Failure::Encoder | Failure::Size) {
            report.path = CapturePath::Unknown;
            report.encoder = EncoderEvidence::Unknown;
        }
        return Err(failure);
    }
    // Once launched, a lost log or interrupted writer cannot establish absence.
    (report.path, report.encoder) = evidence(logs, frames, hwnd, transport, encoder);
    if !result?
        || report.path == CapturePath::Unknown
        || !matches!(report.encoder, EncoderEvidence::Confirmed(_))
    {
        return Err(Failure::Unknown);
    }
    Ok(())
}

/// A stream mapping alone is only an intention. Require output progress as well,
/// and check the window input independently from the H.264 encoder.
fn evidence(
    logs: &str,
    frames: usize,
    hwnd: usize,
    transport: Transport,
    encoder: &str,
) -> (CapturePath, EncoderEvidence) {
    if frames == 0 {
        return (CapturePath::Unknown, EncoderEvidence::Unknown);
    }
    let source = format!("Input #0, lavfi, from 'gfxcapture=hwnd={hwnd}:");
    let graph = logs
        .lines()
        .find(|line| line.starts_with(&source) && line.contains(":capture_cursor=0:"));
    let path = match (graph, transport) {
        (Some(input), Transport::Direct)
            if !input.contains("hwdownload") && logs.contains("Video: wrapped_avframe, d3d11") =>
        {
            CapturePath::Direct
        }
        (Some(input), Transport::Baseline)
            if input.contains("hwdownload,format=bgra")
                && logs.contains("Video: wrapped_avframe, bgra") =>
        {
            CapturePath::Standard
        }
        _ => CapturePath::Unknown,
    };
    let actual = crate::recording::ffmpeg::ENCODERS
        .into_iter()
        .find(|name| *name == encoder && logs.contains(&format!("-> h264 ({name})")))
        .map_or(EncoderEvidence::Unknown, EncoderEvidence::Confirmed);
    (path, actual)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interrupted_writer_retains_only_positive_evidence() {
        let standard = "Input #0, lavfi, from 'gfxcapture=hwnd=42:capture_cursor=0:hwdownload,format=bgra'\nVideo: wrapped_avframe, bgra\nframe=1";
        for (logs, path, encoder, rate) in [
            ("", CapturePath::Unknown, EncoderEvidence::Unknown, None),
            (
                "-> h264 (h264_amf)\nframe=1",
                CapturePath::Unknown,
                EncoderEvidence::Confirmed("h264_amf"),
                Some(30),
            ),
            (
                standard,
                CapturePath::Standard,
                EncoderEvidence::Unknown,
                None,
            ),
        ] {
            let mut report = Report::new(super::super::Options::parse("auto", "high", 30).unwrap());
            assert_eq!(
                writer_outcome(
                    &mut report,
                    Err(Failure::Timeout),
                    logs,
                    42,
                    Transport::Baseline,
                    "h264_amf",
                    || false
                ),
                Err(Failure::Timeout)
            );
            assert_eq!((report.path, report.encoder), (path, encoder));
            let mut state = super::super::DiagnosticState::default();
            state.begin("run".into()).unwrap();
            assert!(matches!(state.finish("id".into(), report),
                super::super::Terminal::Report { frame_rate, .. } if frame_rate == rate));
        }
    }

    #[test]
    fn only_a_pre_media_writer_failure_can_retry_even_when_evidence_is_missing() {
        let mut report = Report::new(super::super::Options::parse("auto", "high", 30).unwrap());
        for (logs, usable, failure, encoder) in [
            (
                "Error while opening encoder",
                false,
                Failure::Encoder,
                EncoderEvidence::None,
            ),
            (
                "Device lost",
                false,
                Failure::Device,
                EncoderEvidence::Unknown,
            ),
            (
                "Error while opening encoder",
                false,
                Failure::Encoder,
                EncoderEvidence::Unknown,
            ),
            (
                "Device lost",
                true,
                Failure::Unknown,
                EncoderEvidence::Unknown,
            ),
            (
                "Device lost\nframe=1",
                false,
                Failure::Unknown,
                EncoderEvidence::Unknown,
            ),
            ("", false, Failure::Unknown, EncoderEvidence::Unknown),
        ] {
            assert_eq!(
                writer_outcome(
                    &mut report,
                    Ok(false),
                    logs,
                    42,
                    Transport::Direct,
                    "h264_amf",
                    || usable
                ),
                Err(failure)
            );
            assert_eq!(report.encoder, encoder);
        }
    }

    #[test]
    fn hardware_mapping_alone_never_proves_direct_or_successful_encoding() {
        let log = "Input #0, lavfi, from 'gfxcapture=hwnd=42:max_framerate=30:capture_cursor=0:capture_border=0,hwdownload,format=bgra'\nVideo: wrapped_avframe, bgra\n(native) -> h264 (h264_amf)";
        assert_eq!(
            evidence(log, 1, 42, Transport::Baseline, "h264_amf"),
            (
                CapturePath::Standard,
                EncoderEvidence::Confirmed("h264_amf")
            )
        );
        assert_eq!(
            evidence(log, 1, 42, Transport::Direct, "h264_amf").0,
            CapturePath::Unknown
        );
        assert_eq!(
            evidence(log, 1, 43, Transport::Baseline, "h264_amf").0,
            CapturePath::Unknown
        );
        assert_eq!(
            evidence(log, 0, 42, Transport::Baseline, "h264_amf"),
            (CapturePath::Unknown, EncoderEvidence::Unknown)
        );
        assert_eq!(
            evidence(log, 1, 42, Transport::Baseline, "libx264").1,
            EncoderEvidence::Unknown
        );
    }
}
