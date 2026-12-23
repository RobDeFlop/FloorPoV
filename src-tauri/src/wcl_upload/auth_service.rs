//! Owns the WarcraftLogs authentication lifecycle and in-memory HTTP session.

use std::sync::{Arc, Mutex, MutexGuard};

use tauri::AppHandle;

use crate::wcl_upload::auth::{
    clear_saved_login, has_any_saved_login_credentials, read_saved_login_email,
    resolve_login_credentials, resolve_saved_login_for_email, save_login_credentials,
};
use crate::wcl_upload::core::WclSession;
use crate::wcl_upload::error::UploadError;
use crate::wcl_upload::types::{
    ResolvedLoginCredentials, WclAuthState, WclAuthStatus, WclLoginRequest,
};

#[derive(Clone)]
pub(crate) struct AuthenticatedWclSession {
    pub session: WclSession,
    pub email: String,
    pub user_name: Option<String>,
}

#[derive(Default)]
struct AuthState {
    session: Option<AuthenticatedWclSession>,
    generation: u64,
    login_pending: bool,
}

impl AuthState {
    fn invalidate_pending_auth(&mut self) {
        self.generation += 1;
        self.login_pending = false;
    }

    fn begin_login(&mut self) -> u64 {
        self.invalidate_pending_auth();
        self.login_pending = true;
        self.generation
    }

    fn finish_login(
        &mut self,
        generation: u64,
        commit: impl FnOnce() -> Result<AuthenticatedWclSession, UploadError>,
    ) -> Result<(), UploadError> {
        if self.generation != generation || !self.login_pending {
            return Err(UploadError::Message(
                "A newer WarcraftLogs account action replaced this sign-in".to_string(),
            ));
        }
        self.login_pending = false;
        self.session = Some(commit()?);
        Ok(())
    }

    fn restore_generation(&self) -> Option<u64> {
        (self.session.is_none() && !self.login_pending).then_some(self.generation)
    }

    fn finish_restore(
        &mut self,
        generation: u64,
        result: Result<AuthenticatedWclSession, UploadError>,
    ) -> Result<(), UploadError> {
        if self.restore_generation() == Some(generation) {
            let session = result?;
            self.invalidate_pending_auth();
            self.session = Some(session);
        }
        Ok(())
    }
}

#[derive(Clone, Default)]
pub struct WclAuthService {
    // Serializes session changes with keychain access (including legacy migration).
    // Never hold the guard across a network login.
    state: Arc<Mutex<AuthState>>,
}

impl WclAuthService {
    pub fn new() -> Self {
        Self::default()
    }

    pub(crate) fn status(
        &self,
        app_handle: &AppHandle,
        email_to_check: Option<&str>,
    ) -> Result<WclAuthStatus, UploadError> {
        let state = self.lock_state()?;
        Self::read_status(app_handle, &state, email_to_check)
    }

    fn read_status(
        app_handle: &AppHandle,
        state: &AuthState,
        email_to_check: Option<&str>,
    ) -> Result<WclAuthStatus, UploadError> {
        let current_session = state.session.as_ref();
        let saved_email = read_saved_login_email(app_handle)?;
        let has_any_saved_credentials = has_any_saved_login_credentials(app_handle)?;
        let checked_email = email_to_check
            .map(str::trim)
            .filter(|email| !email.is_empty())
            .or_else(|| current_session.map(|session| session.email.as_str()))
            .or(saved_email.as_deref());
        let has_saved_credentials_for_email = match checked_email {
            Some(email) => resolve_saved_login_for_email(app_handle, email)?.is_some(),
            None => false,
        };

        Ok(WclAuthStatus {
            status: if current_session.is_some() {
                WclAuthState::Authenticated
            } else {
                WclAuthState::SignedOut
            },
            authenticated_email: current_session.map(|session| session.email.clone()),
            user_name: current_session.and_then(|session| session.user_name.clone()),
            saved_email,
            has_any_saved_credentials,
            has_saved_credentials_for_email,
        })
    }

    pub(crate) fn login(
        &self,
        app_handle: &AppHandle,
        request: WclLoginRequest,
    ) -> Result<WclAuthStatus, UploadError> {
        let (generation, resolved) = {
            let mut state = self.lock_state()?;
            let resolved = resolve_login_credentials(
                app_handle,
                request.email.trim(),
                request.password,
                request.use_saved_login.unwrap_or(false),
            )?;
            (state.begin_login(), resolved)
        };
        let authenticated = Self::authenticate(&resolved);

        let mut state = self.lock_state()?;
        state.finish_login(generation, || {
            let authenticated = authenticated?;
            if request.remember_login.unwrap_or(false) {
                save_login_credentials(app_handle, &resolved.email, &resolved.password)?;
            }
            Ok(authenticated)
        })?;
        Self::read_status(app_handle, &state, Some(&resolved.email))
    }

    pub(crate) fn restore(&self, app_handle: &AppHandle) -> Result<WclAuthStatus, UploadError> {
        let (generation, resolved) = {
            let state = self.lock_state()?;
            let Some(generation) = state.restore_generation() else {
                return Self::read_status(app_handle, &state, None);
            };
            let Some(email) = read_saved_login_email(app_handle)? else {
                return Self::read_status(app_handle, &state, None);
            };
            let resolved = resolve_login_credentials(app_handle, &email, None, true)?;
            (generation, resolved)
        };
        let authenticated = Self::authenticate(&resolved);

        let mut state = self.lock_state()?;
        state.finish_restore(generation, authenticated)?;
        Self::read_status(app_handle, &state, None)
    }

    pub(crate) fn session_or_restore(
        &self,
        app_handle: &AppHandle,
    ) -> Result<AuthenticatedWclSession, UploadError> {
        if let Some(session) = self.lock_state()?.session.clone() {
            return Ok(session);
        }

        self.restore(app_handle)?;
        self.lock_state()?.session.clone().ok_or_else(|| {
            UploadError::Message("Sign in to WarcraftLogs before continuing".to_string())
        })
    }

    pub(crate) fn sign_out(&self, app_handle: &AppHandle) -> Result<WclAuthStatus, UploadError> {
        let mut state = self.lock_state()?;
        state.invalidate_pending_auth();
        state.session = None;
        Self::read_status(app_handle, &state, None)
    }

    pub(crate) fn invalidate_if_authentication_failed(
        &self,
        error_message: &str,
    ) -> Result<(), UploadError> {
        if error_message.contains("status 401") || error_message.contains("status 403") {
            self.lock_state()?.session = None;
        }
        Ok(())
    }

    pub(crate) fn forget(&self, app_handle: &AppHandle) -> Result<WclAuthStatus, UploadError> {
        let mut state = self.lock_state()?;
        state.invalidate_pending_auth();
        clear_saved_login(app_handle)?;
        state.session = None;
        Self::read_status(app_handle, &state, None)
    }

    fn authenticate(
        resolved: &ResolvedLoginCredentials,
    ) -> Result<AuthenticatedWclSession, UploadError> {
        let session = WclSession::new(crate::wcl_upload::core::resolve_client_version())?;
        let user_name = session.login(&resolved.email, &resolved.password)?;
        Ok(AuthenticatedWclSession {
            session,
            email: resolved.email.clone(),
            user_name,
        })
    }

    fn lock_state(&self) -> Result<MutexGuard<'_, AuthState>, UploadError> {
        self.state.lock().map_err(|error| {
            UploadError::Message(format!("Failed to lock WarcraftLogs auth state: {error}"))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session(email: &str) -> AuthenticatedWclSession {
        AuthenticatedWclSession {
            session: WclSession::new("test".to_string()).unwrap(),
            email: email.to_string(),
            user_name: None,
        }
    }

    #[test]
    fn slow_restore_cannot_replace_explicit_login() {
        let mut state = AuthState::default();
        let restore = state.restore_generation().unwrap();
        let login = state.begin_login();
        assert_eq!(state.restore_generation(), None);
        state.finish_login(login, || Ok(session("new"))).unwrap();

        state.finish_restore(restore, Ok(session("saved"))).unwrap();
        assert_eq!(state.session.unwrap().email, "new");
    }

    #[test]
    fn slow_restore_does_not_restore_forgotten_session_or_report_its_error() {
        let mut state = AuthState::default();
        let restore = state.restore_generation().unwrap();
        state.invalidate_pending_auth();

        state.finish_restore(restore, Ok(session("saved"))).unwrap();
        state
            .finish_restore(
                restore,
                Err(UploadError::Message("restore failed".to_string())),
            )
            .unwrap();
        assert!(state.session.is_none());
    }

    #[test]
    fn forget_prevents_pending_login_from_saving_credentials() {
        let mut state = AuthState::default();
        let login = state.begin_login();
        state.invalidate_pending_auth();

        assert!(state
            .finish_login(login, || panic!("stale login tried to commit"))
            .is_err());
        assert!(state.session.is_none());
    }
}
