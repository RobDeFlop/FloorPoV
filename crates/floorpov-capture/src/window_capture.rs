//! Resolve a saved selection once. A title alone never authorizes another window.
use std::path::Path;

use windows::core::Interface;
use windows::Win32::Graphics::Dxgi::{
    Common::DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709, CreateDXGIFactory1, IDXGIDevice,
    IDXGIFactory1, IDXGIOutput6, DXGI_ADAPTER_FLAG_SOFTWARE, DXGI_ERROR_NOT_FOUND,
};
use windows_sys::core::BOOL;
use windows_sys::Win32::Foundation::{CloseHandle, FILETIME, HWND, LPARAM, RECT};
use windows_sys::Win32::Graphics::Gdi::{MonitorFromWindow, MONITOR_DEFAULTTONULL};
use windows_sys::Win32::System::Threading::{
    GetProcessTimes, OpenProcess, QueryFullProcessImageNameW, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetClientRect, GetSystemMetrics, GetWindow, GetWindowLongW, GetWindowTextLengthW,
    GetWindowTextW, GetWindowThreadProcessId, IsIconic, IsWindowVisible, GWL_EXSTYLE, GW_OWNER,
    SM_CXSCREEN, SM_CYSCREEN, WS_EX_TOOLWINDOW,
};

use crate::ffmpeg::{CaptureInput, Transport, WindowCaptureAvailability};

pub const DEFAULT_CAPTURE_WIDTH: u32 = 1920;
pub const DEFAULT_CAPTURE_HEIGHT: u32 = 1080;

#[derive(Clone, serde::Serialize)]
pub struct CaptureWindowInfo {
    pub hwnd: String,
    pub title: String,
    pub process_name: Option<String>,
    pub identity: Option<String>,
}

fn window_process(hwnd: HWND) -> Option<(String, String)> {
    let mut pid = 0;
    // SAFETY: Windows validates the foreign HWND. The process handle is closed after both queries.
    unsafe {
        let thread = GetWindowThreadProcessId(hwnd, &mut pid);
        if thread == 0 || pid == std::process::id() {
            return None;
        }
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if process.is_null() {
            return None;
        }
        let mut path = [0u16; 1024];
        let mut length = path.len() as u32;
        let mut created = FILETIME::default();
        let ok = QueryFullProcessImageNameW(process, 0, path.as_mut_ptr(), &mut length) != 0
            && GetProcessTimes(
                process,
                &mut created,
                &mut FILETIME::default(),
                &mut FILETIME::default(),
                &mut FILETIME::default(),
            ) != 0;
        CloseHandle(process);
        if !ok {
            return None;
        }
        let name = String::from_utf16_lossy(&path[..length as usize]);
        let name = Path::new(&name).file_name()?.to_str()?.to_owned();
        let identity = format!(
            "{pid}:{thread}:{}:{}",
            created.dwHighDateTime, created.dwLowDateTime
        );
        Some((identity, name))
    }
}

fn window_title(hwnd: HWND) -> Option<String> {
    unsafe {
        let length = GetWindowTextLengthW(hwnd);
        if length <= 0 {
            return None;
        }
        let mut buffer = vec![0u16; (length + 1) as usize];
        let copied = GetWindowTextW(hwnd, buffer.as_mut_ptr(), length + 1);
        if copied <= 0 {
            return None;
        }
        let title = String::from_utf16_lossy(&buffer[..copied as usize])
            .trim()
            .to_owned();
        (!title.is_empty()).then_some(title)
    }
}

unsafe extern "system" fn collect_window(hwnd: HWND, data: LPARAM) -> BOOL {
    if IsWindowVisible(hwnd) == 0
        || !GetWindow(hwnd, GW_OWNER).is_null()
        || GetWindowLongW(hwnd, GWL_EXSTYLE) as u32 & WS_EX_TOOLWINDOW != 0
    {
        return 1;
    }
    if let (Some(title), Some((identity, name))) = (window_title(hwnd), window_process(hwnd)) {
        let windows = &mut *(data as *mut Vec<CaptureWindowInfo>);
        windows.push(CaptureWindowInfo {
            hwnd: (hwnd as usize).to_string(),
            title,
            process_name: Some(name),
            identity: Some(identity),
        });
    }
    1
}

pub fn list_capture_windows() -> Result<Vec<CaptureWindowInfo>, String> {
    let mut windows: Vec<CaptureWindowInfo> = Vec::new();
    // EnumWindows calls collect_window synchronously with this vector as its context.
    if unsafe {
        EnumWindows(
            Some(collect_window),
            (&mut windows as *mut Vec<_>) as LPARAM,
        )
    } == 0
    {
        return Err("Could not list open windows.".into());
    }
    windows.sort_by_cached_key(|window| (window.title.to_lowercase(), window.hwnd.clone()));
    Ok(windows)
}

pub fn selected_window(hwnd: &str, title: &str, identity: Option<&str>) -> Option<CaptureInput> {
    resolve_selection(list_capture_windows().ok()?, hwnd, title, identity)
}

fn resolve_selection(
    windows: Vec<CaptureWindowInfo>,
    hwnd: &str,
    title: &str,
    identity: Option<&str>,
) -> Option<CaptureInput> {
    let selected = windows.into_iter().find(|window| {
        window.hwnd == hwnd
            && window.title == title
            && identity.is_none_or(|id| window.identity.as_deref() == Some(id))
    })?;
    Some(CaptureInput::Window {
        hwnd: hwnd.parse().ok()?,
        identity: selected.identity?,
        title: selected.title,
    })
}

pub fn availability(input: &CaptureInput) -> WindowCaptureAvailability {
    let CaptureInput::Window {
        hwnd,
        identity,
        title,
    } = input
    else {
        return WindowCaptureAvailability::Available;
    };
    let handle = *hwnd as HWND;
    if !window_process(handle).is_some_and(|(current, _)| current == *identity)
        || window_title(handle).as_ref() != Some(title)
    {
        return WindowCaptureAvailability::Closed;
    }
    if unsafe { IsIconic(handle) != 0 || IsWindowVisible(handle) == 0 } {
        return WindowCaptureAvailability::Minimized;
    }
    WindowCaptureAvailability::Available
}

pub fn dimensions(input: &CaptureInput) -> Result<(u32, u32), String> {
    let (width, height) = match input {
        CaptureInput::Monitor => unsafe {
            (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN))
        },
        CaptureInput::Window { hwnd, .. } => {
            let mut rect = RECT::default();
            if unsafe { GetClientRect(*hwnd as HWND, &mut rect) } == 0 {
                return Err("Choose the recording window again in Settings.".into());
            }
            if (rect.right < 2 || rect.bottom < 2)
                && availability(input) == WindowCaptureAvailability::Minimized
            {
                return Ok((DEFAULT_CAPTURE_WIDTH, DEFAULT_CAPTURE_HEIGHT));
            }
            (rect.right, rect.bottom)
        }
    };
    if width < 2 || height < 2 {
        return Err("The selected source has no visible area.".into());
    }
    Ok((width as u32 & !1, height as u32 & !1))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Adapter {
    pub vendor: u32,
    luid: (i32, u32),
    driver: Option<i64>,
    outputs: Vec<(usize, i32)>,
}

impl Adapter {
    #[cfg(test)]
    pub(crate) fn synthetic(driver: Option<i64>) -> Self {
        Self {
            vendor: 0x10de,
            luid: (0, 0),
            driver,
            outputs: Vec::new(),
        }
    }

    pub fn class(&self) -> &'static str {
        match self.vendor {
            0x10de => "nvidia",
            0x8086 => "intel",
            0x1002 => "amd",
            _ => "other",
        }
    }
    pub fn direct_encoder(
        &self,
        rate: u32,
        transport: Transport,
        clocked: bool,
    ) -> Option<&'static str> {
        if transport == Transport::Baseline || !self.known_driver() {
            return None;
        }
        match self.vendor {
            0x10de if matches!(rate, 30 | 60) || clocked || transport == Transport::Direct2x => {
                Some("h264_nvenc")
            }
            0x1002 if !clocked && transport == Transport::Direct && matches!(rate, 30 | 60) => {
                Some("h264_amf")
            }
            _ => None,
        }
    }

    pub fn direct_eligible(&self, input: &CaptureInput) -> bool {
        let CaptureInput::Window { hwnd, .. } = input else {
            return false;
        };
        matches!(self.vendor, 0x10de | 0x1002) && self.known_driver() && self.sdr_window(*hwnd)
    }

    pub fn sdr_window(&self, hwnd: usize) -> bool {
        let monitor = unsafe { MonitorFromWindow(hwnd as HWND, MONITOR_DEFAULTTONULL) } as usize;
        self.sdr_monitor(monitor)
    }

    fn sdr_monitor(&self, monitor: usize) -> bool {
        monitor != 0
            && self.outputs.iter().any(|&(handle, _)| handle == monitor)
            && self
                .outputs
                .iter()
                .all(|&(_, space)| space == DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709.0)
    }
    pub fn known_driver(&self) -> bool {
        self.driver.is_some()
    }
}

/// Ignore the software rasterizer, but never guess the active device on hybrid systems.
pub fn single_adapter() -> Option<Adapter> {
    match adapters()? {
        Adapters::Single(adapter) => Some(adapter),
        Adapters::Multiple => None,
    }
}

pub enum Adapters {
    Single(Adapter),
    Multiple,
}

pub fn adapters() -> Option<Adapters> {
    // SAFETY: DXGI returns owned COM interfaces; no ordinal survives this enumeration.
    unsafe {
        let factory: IDXGIFactory1 = CreateDXGIFactory1().ok()?;
        let mut result = None;
        for index in 0.. {
            let adapter = match factory.EnumAdapters1(index) {
                Ok(adapter) => adapter,
                Err(error) if error.code() == DXGI_ERROR_NOT_FOUND => break,
                Err(_) => return None,
            };
            let desc = adapter.GetDesc1().ok()?;
            if desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0 {
                continue;
            }
            if result.is_some() {
                return Some(Adapters::Multiple);
            }
            if index != 0 || desc.Flags != 0 {
                return None;
            }
            let mut outputs = Vec::new();
            for output_index in 0.. {
                let output = match adapter.EnumOutputs(output_index) {
                    Ok(output) => output.cast::<IDXGIOutput6>().ok()?.GetDesc1().ok()?,
                    Err(error) if error.code() == DXGI_ERROR_NOT_FOUND => break,
                    Err(_) => return None,
                };
                if output.AttachedToDesktop.as_bool() {
                    outputs.push((output.Monitor.0 as usize, output.ColorSpace.0));
                }
            }
            result = Some(Adapter {
                vendor: desc.VendorId,
                luid: (desc.AdapterLuid.HighPart, desc.AdapterLuid.LowPart),
                driver: adapter.CheckInterfaceSupport(&IDXGIDevice::IID).ok(),
                outputs,
            });
        }
        result.map(Adapters::Single)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ffmpeg::encoder_candidates;

    #[test]
    fn same_title_cannot_replace_the_saved_handle_or_process() {
        let windows = vec![CaptureWindowInfo {
            hwnd: "42".into(),
            title: "Game".into(),
            process_name: Some("game.exe".into()),
            identity: Some("1:2:3:4".into()),
        }];
        assert!(resolve_selection(windows.clone(), "43", "Game", None).is_none());
        assert!(resolve_selection(windows.clone(), "42", "Game", Some("1:2:3:5")).is_none());
        assert!(resolve_selection(windows.clone(), "42", "Other", Some("1:2:3:4")).is_none());
        for saved in [None, Some("1:2:3:4")] {
            assert!(matches!(
                resolve_selection(windows.clone(), "42", "Game", saved),
                Some(CaptureInput::Window { hwnd: 42, identity, title })
                    if identity == "1:2:3:4" && title == "Game"
            ));
        }
    }

    fn adapter(vendor: u32) -> Adapter {
        Adapter {
            vendor,
            luid: (0, 0),
            driver: Some(1),
            outputs: vec![(1, DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709.0)],
        }
    }

    #[test]
    fn direct_requires_the_matching_encoder_and_a_verified_sdr_output() {
        for (vendor, expected) in [(0x1002, "h264_amf"), (0x10de, "h264_nvenc")] {
            let mut device = adapter(vendor);
            for rate in [30, 60] {
                let direct = device.direct_encoder(rate, Transport::Direct, false);
                assert_eq!(direct, Some(expected));
                let (auto, enabled) = encoder_candidates("auto", direct);
                assert!(enabled);
                assert_eq!(auto[0], expected);
                for name in crate::ffmpeg::ENCODERS {
                    assert_eq!(
                        encoder_candidates(name, direct),
                        (vec![name], name == expected)
                    );
                }
            }
            assert_eq!(device.direct_encoder(120, Transport::Direct, false), None);
            assert!(!device.direct_eligible(&CaptureInput::Monitor));
            assert!(!device.sdr_monitor(0));
            assert!(!device.sdr_monitor(2));
            assert!(device.sdr_monitor(1));
            device.outputs.push((2, 12));
            assert!(!device.sdr_monitor(1));
            device.driver = None;
            assert_eq!(device.direct_encoder(30, Transport::Direct, false), None);
        }
        assert_eq!(
            adapter(0x8086).direct_encoder(60, Transport::Direct, false),
            None
        );
        assert_eq!(
            adapter(0x1002).direct_encoder(60, Transport::Direct2x, false),
            None
        );
        assert_eq!(
            adapter(0x1002).direct_encoder(60, Transport::Direct, true),
            None
        );
        assert_eq!(
            adapter(0x10de).direct_encoder(60, Transport::Direct2x, true),
            Some("h264_nvenc")
        );
    }
}
