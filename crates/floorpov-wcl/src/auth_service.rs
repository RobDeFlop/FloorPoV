//! Owns the WarcraftLogs authentication lifecycle and in-memory HTTP session.

use std::sync::{Arc, Mutex, MutexGuard};

use serde::{Deserialize, Serialize};

use crate::{resolve_client_version, UploadError, WclSession};

/// The desktop handles keyring account matching and legacy login migration.
pub trait SavedLoginStore {
    fn saved_email(&self) -> Result<Option<String>, UploadError>;
    fn has_any_credentials(&self) -> Result<bool, UploadError>;
    fn password_for(&self, email: &str) -> Result<Option<String>, UploadError>;
    fn save(&self, email: &str, password: &str) -> Result<(), UploadError>;
    fn clear(&self) -> Result<(), UploadError>;
}

struct ResolvedLoginCredentials {
    email: String,
    password: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum WclAuthState {
    SignedOut,
    Authenticated,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WclAuthStatus {
    pub status: WclAuthState,
    pub authenticated_email: Option<String>,
    pub user_name: Option<String>,
    pub saved_email: Option<String>,
    pub has_any_saved_credentials: bool,
    pub has_saved_credentials_for_email: bool,
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WclLoginRequest {
    pub email: String,
    pub password: Option<String>,
    pub use_saved_login: Option<bool>,
    pub remember_login: Option<bool>,
}

#[derive(Clone)]
pub struct AuthenticatedWclSession {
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

    pub fn status(
        &self,
        store: &dyn SavedLoginStore,
        email_to_check: Option<&str>,
    ) -> Result<WclAuthStatus, UploadError> {
        let state = self.lock_state()?;
        Self::read_status(store, &state, email_to_check)
    }

    fn read_status(
        store: &dyn SavedLoginStore,
        state: &AuthState,
        email_to_check: Option<&str>,
    ) -> Result<WclAuthStatus, UploadError> {
        let current_session = state.session.as_ref();
        let saved_email = store.saved_email()?;
        let has_any_saved_credentials = store.has_any_credentials()?;
        let checked_email = email_to_check
            .map(str::trim)
            .filter(|email| !email.is_empty())
            .or_else(|| current_session.map(|session| session.email.as_str()))
            .or(saved_email.as_deref());
        let has_saved_credentials_for_email = match checked_email {
            Some(email) => store.password_for(email)?.is_some(),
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

    pub fn login(
        &self,
        store: &dyn SavedLoginStore,
        request: WclLoginRequest,
    ) -> Result<WclAuthStatus, UploadError> {
        self.login_with(store, request, Self::authenticate)
    }

    fn login_with(
        &self,
        store: &dyn SavedLoginStore,
        request: WclLoginRequest,
        authenticate: impl FnOnce(
            &ResolvedLoginCredentials,
        ) -> Result<AuthenticatedWclSession, UploadError>,
    ) -> Result<WclAuthStatus, UploadError> {
        let (generation, resolved) = {
            let mut state = self.lock_state()?;
            let resolved = resolve_login_credentials(
                store,
                request.email.trim(),
                request.password,
                request.use_saved_login.unwrap_or(false),
            )?;
            (state.begin_login(), resolved)
        };
        let authenticated = authenticate(&resolved);

        let mut state = self.lock_state()?;
        state.finish_login(generation, || {
            let authenticated = authenticated?;
            if request.remember_login.unwrap_or(false) {
                store.save(&resolved.email, &resolved.password)?;
            }
            Ok(authenticated)
        })?;
        Self::read_status(store, &state, Some(&resolved.email))
    }

    pub fn restore(&self, store: &dyn SavedLoginStore) -> Result<WclAuthStatus, UploadError> {
        self.restore_with(store, Self::authenticate)
    }

    fn restore_with(
        &self,
        store: &dyn SavedLoginStore,
        authenticate: impl FnOnce(
            &ResolvedLoginCredentials,
        ) -> Result<AuthenticatedWclSession, UploadError>,
    ) -> Result<WclAuthStatus, UploadError> {
        let (generation, resolved) = {
            let state = self.lock_state()?;
            let Some(generation) = state.restore_generation() else {
                return Self::read_status(store, &state, None);
            };
            let Some(email) = store.saved_email()? else {
                return Self::read_status(store, &state, None);
            };
            let resolved = resolve_login_credentials(store, &email, None, true)?;
            (generation, resolved)
        };
        let authenticated = authenticate(&resolved);

        let mut state = self.lock_state()?;
        state.finish_restore(generation, authenticated)?;
        Self::read_status(store, &state, None)
    }

    pub fn session_or_restore(
        &self,
        store: &dyn SavedLoginStore,
    ) -> Result<AuthenticatedWclSession, UploadError> {
        if let Some(session) = self.lock_state()?.session.clone() {
            return Ok(session);
        }

        self.restore(store)?;
        self.lock_state()?.session.clone().ok_or_else(|| {
            UploadError::Message("Sign in to WarcraftLogs before continuing".to_string())
        })
    }

    pub fn sign_out(&self, store: &dyn SavedLoginStore) -> Result<WclAuthStatus, UploadError> {
        let mut state = self.lock_state()?;
        state.invalidate_pending_auth();
        state.session = None;
        Self::read_status(store, &state, None)
    }

    pub fn invalidate_if_authentication_failed(
        &self,
        error_message: &str,
    ) -> Result<(), UploadError> {
        if error_message.contains("status 401") || error_message.contains("status 403") {
            self.lock_state()?.session = None;
        }
        Ok(())
    }

    pub fn forget(&self, store: &dyn SavedLoginStore) -> Result<WclAuthStatus, UploadError> {
        let mut state = self.lock_state()?;
        state.invalidate_pending_auth();
        store.clear()?;
        state.session = None;
        Self::read_status(store, &state, None)
    }

    fn authenticate(
        resolved: &ResolvedLoginCredentials,
    ) -> Result<AuthenticatedWclSession, UploadError> {
        let session = WclSession::new(resolve_client_version())?;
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

fn resolve_login_credentials(
    store: &dyn SavedLoginStore,
    email: &str,
    password: Option<String>,
    use_saved_login: bool,
) -> Result<ResolvedLoginCredentials, UploadError> {
    let trimmed_email = email.trim();
    if trimmed_email.is_empty() {
        return Err(UploadError::Message(
            "WarcraftLogs email is required".to_string(),
        ));
    }

    if let Some(password_value) = password {
        let trimmed_password = password_value.trim();
        if trimmed_password.is_empty() {
            return Err(UploadError::Message(
                "WarcraftLogs password is required".to_string(),
            ));
        }

        return Ok(ResolvedLoginCredentials {
            email: trimmed_email.to_string(),
            password: trimmed_password.to_string(),
        });
    }

    if !use_saved_login {
        return Err(UploadError::Message(
            "WarcraftLogs password is required".to_string(),
        ));
    }

    let saved_password = store.password_for(trimmed_email)?;
    let Some(saved_password) = saved_password else {
        return Err(UploadError::Message(format!(
            "No saved credentials found for {trimmed_email}"
        )));
    };

    Ok(ResolvedLoginCredentials {
        email: trimmed_email.to_string(),
        password: saved_password,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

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
    #[derive(Default)]
    struct TestStore(RefCell<Option<ResolvedLoginCredentials>>);

    impl SavedLoginStore for TestStore {
        fn saved_email(&self) -> Result<Option<String>, UploadError> {
            Ok(self.0.borrow().as_ref().map(|saved| saved.email.clone()))
        }

        fn has_any_credentials(&self) -> Result<bool, UploadError> {
            Ok(self.0.borrow().is_some())
        }

        fn password_for(&self, email: &str) -> Result<Option<String>, UploadError> {
            Ok(self
                .0
                .borrow()
                .as_ref()
                .filter(|saved| saved.email.eq_ignore_ascii_case(email))
                .map(|saved| saved.password.clone()))
        }

        fn save(&self, email: &str, password: &str) -> Result<(), UploadError> {
            self.0.replace(Some(ResolvedLoginCredentials {
                email: email.into(),
                password: password.into(),
            }));
            Ok(())
        }

        fn clear(&self) -> Result<(), UploadError> {
            self.0.take();
            Ok(())
        }
    }

    fn request(email: &str) -> WclLoginRequest {
        WclLoginRequest {
            email: email.into(),
            password: Some(" test ".into()),
            use_saved_login: None,
            remember_login: Some(true),
        }
    }

    fn success(login: &ResolvedLoginCredentials) -> Result<AuthenticatedWclSession, UploadError> {
        Ok(session(&login.email))
    }

    #[test]
    fn sign_out_keeps_saved_login_but_forget_clears_it_and_both_reject_late_restore() {
        let service = WclAuthService::new();
        let store = TestStore::default();
        service
            .login_with(&store, request(" saved "), success)
            .unwrap();
        let status = service.sign_out(&store).unwrap();
        assert!(matches!(status.status, WclAuthState::SignedOut));
        assert!(status.has_saved_credentials_for_email);
        assert!(
            !service
                .status(&store, Some("other"))
                .unwrap()
                .has_saved_credentials_for_email
        );

        let status = service
            .restore_with(&store, |login| {
                assert!(login.password == "test");
                service.clone().sign_out(&store)?;
                success(login)
            })
            .unwrap();
        assert!(status.authenticated_email.is_none());
        assert_eq!(status.saved_email.as_deref(), Some("saved"));

        let status = service
            .restore_with(&store, |login| {
                service.forget(&store)?;
                success(login)
            })
            .unwrap();
        assert!(status.authenticated_email.is_none());
        assert!(status.saved_email.is_none());
        assert!(!status.has_any_saved_credentials);
    }

    #[test]
    fn newer_login_wins_over_pending_restore_and_remembered_login() {
        let service = WclAuthService::new();
        let store = TestStore::default();
        store.save("saved", "test").unwrap();
        let status = service
            .restore_with(&store, |login| {
                let stale = service.login_with(&store, request("stale"), |pending| {
                    service.login_with(&store, request("new"), success)?;
                    success(pending)
                });
                assert_eq!(
                    stale.unwrap_err().to_string(),
                    "A newer WarcraftLogs account action replaced this sign-in"
                );
                success(login)
            })
            .unwrap();
        assert_eq!(status.authenticated_email.as_deref(), Some("new"));
        assert_eq!(status.saved_email.as_deref(), Some("new"));
    }

    #[test]
    fn failed_login_and_restore_allow_retry_without_replacing_saved_credentials() {
        let service = WclAuthService::new();
        let store = TestStore::default();
        store.save("saved", "test").unwrap();
        let fail = |_: &ResolvedLoginCredentials| Err(UploadError::Message("failed".into()));
        assert!(service.login_with(&store, request("other"), fail).is_err());
        assert!(service.restore_with(&store, fail).is_err());
        let status = service.restore_with(&store, success).unwrap();
        assert_eq!(status.authenticated_email.as_deref(), Some("saved"));
    }

    #[test]
    fn unremembered_session_is_reused_until_an_authentication_error() {
        let service = WclAuthService::new();
        let store = TestStore::default();
        let request =
            serde_json::from_str(r#"{"email":"user","password":"test","rememberLogin":false}"#)
                .unwrap();
        let status = service.login_with(&store, request, success).unwrap();
        assert_eq!(
            serde_json::to_value(status).unwrap(),
            serde_json::json!({
                "status":"authenticated", "authenticatedEmail":"user", "userName":null,
                "savedEmail":null, "hasAnySavedCredentials":false,"hasSavedCredentialsForEmail":false
            })
        );
        service
            .invalidate_if_authentication_failed("status 500")
            .unwrap();
        assert_eq!(service.session_or_restore(&store).unwrap().email, "user");
        service
            .invalidate_if_authentication_failed("status 401")
            .unwrap();
        assert!(service.session_or_restore(&store).is_err());
    }
}
