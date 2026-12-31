mod auth;
mod constants;
mod core;
mod events;
mod filesystem;
mod parser;
mod state;
mod types;
mod upload_pipeline;
mod validation;

use auth::KeyringStore;
pub use floorpov_wcl::WclAuthService;
use floorpov_wcl::{WclAuthStatus, WclLoginRequest};

async fn run_wcl_auth_task<T, E>(
    app_handle: &tauri::AppHandle,
    auth_service: &WclAuthService,
    task: impl FnOnce(&tauri::AppHandle, &WclAuthService) -> Result<T, E> + Send + 'static,
) -> Result<T, String>
where
    T: Send + 'static,
    E: std::fmt::Display,
{
    let app_handle = app_handle.clone();
    let auth_service = auth_service.clone();
    tauri::async_runtime::spawn_blocking(move || {
        task(&app_handle, &auth_service).map_err(|error| error.to_string())
    })
    .await
    .map_err(|error| format!("WarcraftLogs background task failed: {error}"))?
}

#[tauri::command]
pub async fn start_wcl_upload(
    app_handle: tauri::AppHandle,
    auth_service: tauri::State<'_, WclAuthService>,
    request: types::StartWclUploadRequest,
) -> Result<types::StartWclUploadResponse, String> {
    let authenticated =
        run_wcl_auth_task(&app_handle, &auth_service, |app_handle, auth_service| {
            auth_service.session_or_restore(&KeyringStore(app_handle))
        })
        .await?;
    let result = core::start_wcl_upload(
        app_handle.clone(),
        request,
        authenticated.session,
        authenticated.user_name,
    )
    .await;
    if let Err(error) = &result {
        let error = error.clone();
        run_wcl_auth_task(&app_handle, &auth_service, move |_, auth_service| {
            auth_service.invalidate_if_authentication_failed(&error)
        })
        .await?;
    }
    result
}

#[tauri::command]
pub async fn scan_wcl_log(
    app_handle: tauri::AppHandle,
    auth_service: tauri::State<'_, WclAuthService>,
    log_file_path: String,
    region: u8,
) -> Result<types::WclLogScanResponse, String> {
    let authenticated =
        run_wcl_auth_task(&app_handle, &auth_service, |app_handle, auth_service| {
            auth_service.session_or_restore(&KeyringStore(app_handle))
        })
        .await?;
    let result = core::scan_wcl_log(
        app_handle.clone(),
        log_file_path,
        region,
        authenticated.session,
    )
    .await;
    if let Err(error) = &result {
        let error = error.clone();
        run_wcl_auth_task(&app_handle, &auth_service, move |_, auth_service| {
            auth_service.invalidate_if_authentication_failed(&error)
        })
        .await?;
    }
    result
}

#[tauri::command]
pub fn cancel_wcl_log_scan() -> Result<(), String> {
    core::cancel_wcl_log_scan()
}

#[tauri::command]
pub fn validate_wcl_upload_scan(request: types::StartWclUploadRequest) -> Result<(), String> {
    core::validate_wcl_upload_scan(&request)
}

#[tauri::command]
pub fn cancel_wcl_upload() -> Result<(), String> {
    core::cancel_wcl_upload()
}

#[tauri::command]
pub fn get_latest_combat_log_path(wow_folder: Option<String>) -> Result<Option<String>, String> {
    core::get_latest_combat_log_path(wow_folder)
}

#[tauri::command]
pub async fn get_wcl_auth_status(
    app_handle: tauri::AppHandle,
    auth_service: tauri::State<'_, WclAuthService>,
    request: Option<types::WclAuthStatusRequest>,
) -> Result<WclAuthStatus, String> {
    let email = request.and_then(|request| request.email);
    run_wcl_auth_task(
        &app_handle,
        &auth_service,
        move |app_handle, auth_service| {
            auth_service.status(&KeyringStore(app_handle), email.as_deref())
        },
    )
    .await
}

#[tauri::command]
pub async fn restore_wcl_session(
    app_handle: tauri::AppHandle,
    auth_service: tauri::State<'_, WclAuthService>,
) -> Result<WclAuthStatus, String> {
    run_wcl_auth_task(
        &app_handle,
        &auth_service,
        move |app_handle, auth_service| auth_service.restore(&KeyringStore(app_handle)),
    )
    .await
}

#[tauri::command]
pub async fn login_wcl(
    app_handle: tauri::AppHandle,
    auth_service: tauri::State<'_, WclAuthService>,
    request: WclLoginRequest,
) -> Result<WclAuthStatus, String> {
    run_wcl_auth_task(
        &app_handle,
        &auth_service,
        move |app_handle, auth_service| auth_service.login(&KeyringStore(app_handle), request),
    )
    .await
}

#[tauri::command]
pub async fn sign_out_wcl(
    app_handle: tauri::AppHandle,
    auth_service: tauri::State<'_, WclAuthService>,
) -> Result<WclAuthStatus, String> {
    run_wcl_auth_task(
        &app_handle,
        &auth_service,
        move |app_handle, auth_service| auth_service.sign_out(&KeyringStore(app_handle)),
    )
    .await
}

#[tauri::command]
pub async fn clear_wcl_saved_login(
    app_handle: tauri::AppHandle,
    auth_service: tauri::State<'_, WclAuthService>,
) -> Result<WclAuthStatus, String> {
    run_wcl_auth_task(
        &app_handle,
        &auth_service,
        move |app_handle, auth_service| auth_service.forget(&KeyringStore(app_handle)),
    )
    .await
}

#[tauri::command]
pub async fn fetch_wcl_guilds(
    app_handle: tauri::AppHandle,
    auth_service: tauri::State<'_, WclAuthService>,
) -> Result<types::FetchWclGuildsResponse, String> {
    run_wcl_auth_task(&app_handle, &auth_service, |app_handle, auth_service| {
        let authenticated = auth_service.session_or_restore(&KeyringStore(app_handle))?;
        match core::fetch_wcl_guilds(&authenticated.session, authenticated.email) {
            Err(error) if error.is_authentication_failure() => {
                auth_service.invalidate_if_authentication_failed(&error.to_string())?;
                let restored = auth_service.session_or_restore(&KeyringStore(app_handle))?;
                core::fetch_wcl_guilds(&restored.session, restored.email)
            }
            result => result,
        }
    })
    .await
}

#[tauri::command]
pub fn get_wcl_live_upload_state() -> Result<types::WclLiveUploadState, String> {
    core::get_wcl_live_upload_state()
}

#[tauri::command]
pub async fn start_wcl_live_upload(
    app_handle: tauri::AppHandle,
    auth_service: tauri::State<'_, WclAuthService>,
    request: types::StartWclLiveUploadRequest,
) -> Result<types::StartWclLiveUploadResponse, String> {
    validation::validate_live_request(&request)?;
    let pending = state::PendingLiveUpload::reserve(&state::ACTIVE_LIVE_UPLOAD)?;
    run_wcl_auth_task(
        &app_handle,
        &auth_service,
        move |app_handle, auth_service| {
            pending.check_stopped()?;
            let authenticated = auth_service.session_or_restore(&KeyringStore(app_handle));
            pending.check_stopped()?;
            let authenticated = authenticated.map_err(|error| error.to_string())?;
            core::start_wcl_live_upload(
                app_handle.clone(),
                request,
                authenticated.session,
                authenticated.user_name,
                auth_service.clone(),
                pending,
            )
        },
    )
    .await
}

#[tauri::command]
pub async fn stop_wcl_live_upload() -> Result<(), String> {
    state::stop_live_upload(&state::ACTIVE_LIVE_UPLOAD).await
}
