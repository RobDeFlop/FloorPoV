//! Keep the native parent visible. Only suppress Wry's direct child, not the
//! WebView2 controller: a resumed renderer must still be able to process IPC.
use super::{send, AppExitState, NoticeEvent, PROBE_INTERVAL};
use std::ptr::{null, null_mut};
use tauri::{AppHandle, Manager};
use windows_sys::core::w;
use windows_sys::Win32::Foundation::{HWND, RECT};
use windows_sys::Win32::Graphics::Gdi::{
    FillRect, GetDC, GetSysColorBrush, ReleaseDC, COLOR_WINDOW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    FindWindowExW, GetClientRect, GetForegroundWindow, GetWindowLongW, IsWindow, SetWindowPos,
    GWL_STYLE, SWP_HIDEWINDOW, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER,
    SWP_SHOWWINDOW, WS_VISIBLE,
};

fn owner(app: &AppHandle) -> Option<HWND> {
    let hwnd = app.try_state::<tauri::Window>()?.hwnd().ok()?.0;
    // All HWND operations run on the owning UI thread, never across an await.
    (unsafe { IsWindow(hwnd) } != 0).then_some(hwnd)
}

fn child(owner: HWND) -> HWND {
    // Wry 0.55.1 creates this container in webview2::create_container_hwnd.
    // Resolve it again on recovery rather than caching a potentially reused HWND.
    unsafe { FindWindowExW(owner, null_mut(), w!("WRY_WEBVIEW"), null()) }
}

fn visible(child: HWND) -> bool {
    // IsWindowVisible also tests the parent, which may have since been minimized.
    unsafe { GetWindowLongW(child, GWL_STYLE) as u32 & WS_VISIBLE != 0 }
}

fn set_visible(child: HWND, show: bool) -> bool {
    let flags = SWP_NOACTIVATE
        | SWP_NOMOVE
        | SWP_NOSIZE
        | SWP_NOZORDER
        | if show { SWP_SHOWWINDOW } else { SWP_HIDEWINDOW };
    unsafe { SetWindowPos(child, null_mut(), 0, 0, 0, 0, flags) != 0 && visible(child) == show }
}

fn clear_client(owner: HWND) -> bool {
    // Tao's undecorated window has no class background brush. Erase any pixels
    // left by the last frozen frame before entering the native modal loop.
    unsafe {
        let mut rect = RECT::default();
        if GetClientRect(owner, &mut rect) == 0 {
            return false;
        }
        let dc = GetDC(owner);
        if dc.is_null() {
            return false;
        }
        let cleared = FillRect(dc, &rect, GetSysColorBrush(COLOR_WINDOW)) != 0;
        ReleaseDC(owner, dc);
        cleared
    }
}

fn suppress(app: &AppHandle, owner: HWND) -> bool {
    let child = child(owner);
    if child.is_null() {
        if app.get_webview_window("main").is_some() {
            tracing::error!("Could not identify the main WebView surface");
            return false;
        }
    } else if visible(child) {
        if !set_visible(child, false) {
            tracing::error!("Could not hide the main WebView for quit confirmation");
            return false;
        }
        app.state::<AppExitState>().notices().recovery.hidden = true;
    }
    if !clear_client(owner) {
        tracing::error!("Could not clear the main window for quit confirmation");
        return false;
    }
    true
}

pub(super) fn confirm(app: &AppHandle) -> bool {
    let state = app.state::<AppExitState>();
    // TaskDialogIndirect pumps messages. Neither a recovery timer nor a fresh
    // withdrawal acknowledgement may expose the child in this nested loop.
    state.notices().recovery.dialog_open = true;
    let accepted =
        owner(app).is_some_and(|owner| suppress(app, owner) && super::windows_dialog(owner));
    state.notices().recovery.dialog_open = false;
    accepted
}

fn restore(app: &AppHandle) -> bool {
    let Some(owner) = owner(app) else {
        return false;
    };
    let child = child(owner);
    if child.is_null() || !set_visible(child, true) {
        tracing::warn!("Could not restore the main WebView after quit confirmation");
        return false;
    }
    if unsafe { GetForegroundWindow() } == owner {
        if let Some(view) = app.get_webview_window("main") {
            if let Err(error) = view.as_ref().set_focus() {
                tracing::warn!(%error, "Could not return focus to the main WebView");
                return false;
            }
        }
    }
    true
}

pub(super) fn schedule_recovery(app: &AppHandle) {
    let handle = app.clone();
    if let Err(error) = app.run_on_main_thread(move || recover(&handle)) {
        tracing::error!(%error, "Could not schedule main WebView recovery");
        retry(app);
    }
}

fn recover(app: &AppHandle) {
    let state = app.state::<AppExitState>();
    let Some(step) = state.notices().recovery.next_step() else {
        return;
    };
    match step {
        super::RecoveryStep::Withdraw(attempt_id) => {
            // Native close can revoke a frozen dialog without opening Windows.
            if !state.notices().recovery.hidden {
                if let Some(owner) = owner(app) {
                    suppress(app, owner);
                }
            }
            send(app, NoticeEvent::Withdraw { attempt_id });
        }
        super::RecoveryStep::Restore if restore(app) => {
            state.notices().recovery.hidden = false;
            return;
        }
        super::RecoveryStep::Restore => (),
    }
    retry(app);
}

fn retry(app: &AppHandle) {
    // Share one timer across quit attempts. A matching acknowledgement can
    // still restore immediately, without waiting for the timer to fire.
    if !app
        .state::<AppExitState>()
        .notices()
        .recovery
        .schedule_retry()
    {
        return;
    }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(PROBE_INTERVAL).await;
        app.state::<AppExitState>()
            .notices()
            .recovery
            .retry_scheduled = false;
        super::recover(&app);
    });
}

#[cfg(test)]
#[test]
fn suppressing_a_child_does_not_hide_its_native_owner() {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, WS_CHILD, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_POPUP,
    };
    // Offscreen Win32 fixtures exercise the actual hide, clear and restore calls
    // without injecting input into a running app or needing a live renderer.
    unsafe {
        let owner = CreateWindowExW(
            WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
            w!("STATIC"),
            null(),
            WS_POPUP | WS_VISIBLE,
            -32000,
            -32000,
            100,
            100,
            null_mut(),
            null_mut(),
            null_mut(),
            null(),
        );
        assert!(!owner.is_null());
        let child = CreateWindowExW(
            0,
            w!("STATIC"),
            null(),
            WS_CHILD | WS_VISIBLE,
            0,
            0,
            100,
            100,
            owner,
            null_mut(),
            null_mut(),
            null(),
        );
        assert!(visible(owner) && visible(child));
        assert!(set_visible(child, false));
        assert!(visible(owner) && !visible(child));
        assert!(clear_client(owner));
        assert!(set_visible(child, true));
        assert!(visible(owner) && visible(child));
        assert_ne!(DestroyWindow(owner), 0);
    }
}
