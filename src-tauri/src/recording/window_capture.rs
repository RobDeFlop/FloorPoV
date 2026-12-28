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

use super::model::{
    CaptureInput, CaptureWindowInfo, WindowCaptureAvailability, DEFAULT_CAPTURE_HEIGHT,
    DEFAULT_CAPTURE_WIDTH,
};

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

pub(crate) fn list_capture_windows_internal() -> Result<Vec<CaptureWindowInfo>, String> {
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

pub(super) fn selected_window(
    hwnd: &str,
    title: &str,
    identity: Option<&str>,
) -> Option<CaptureInput> {
    let selected = list_capture_windows_internal()
        .ok()?
        .into_iter()
        .find(|window| {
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

pub(super) fn availability(input: &CaptureInput) -> WindowCaptureAvailability {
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

pub(super) fn dimensions(input: &CaptureInput) -> Result<(u32, u32), String> {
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
pub(super) struct Adapter {
    pub vendor: u32,
    luid: (i32, u32),
    driver: Option<i64>,
    outputs: Vec<(usize, i32)>,
}

impl Adapter {
    pub fn class(&self) -> &'static str {
        match self.vendor {
            0x10de => "nvidia",
            0x8086 => "intel",
            0x1002 => "amd",
            _ => "other",
        }
    }
    pub fn direct_eligible(&self, input: &CaptureInput) -> bool {
        let CaptureInput::Window { hwnd, .. } = input else {
            return false;
        };
        let monitor = unsafe { MonitorFromWindow(*hwnd as HWND, MONITOR_DEFAULTTONULL) } as usize;
        self.vendor == 0x10de
            && self.known_driver()
            && monitor != 0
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
pub(super) fn single_adapter() -> Option<Adapter> {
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
            if result.is_some() || index != 0 || desc.Flags != 0 {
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
        result
    }
}
