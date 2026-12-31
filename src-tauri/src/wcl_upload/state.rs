use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, Mutex};
use tokio::sync::watch;

use crate::wcl_upload::error::UploadError;
use crate::wcl_upload::types::{
    ActiveLiveUpload, ActiveUpload, WclLogScanResponse, WclScanSession,
};

pub(crate) static ACTIVE_UPLOAD: LazyLock<Mutex<Option<ActiveUpload>>> =
    LazyLock::new(|| Mutex::new(None));
pub(crate) static ACTIVE_LIVE_UPLOAD: LazyLock<Mutex<Option<ActiveLiveUpload>>> =
    LazyLock::new(|| Mutex::new(None));
// Begin, completion and cancellation hold ACTIVE_SCAN while updating PENDING_SCAN.
static ACTIVE_SCAN: LazyLock<Mutex<Option<Arc<AtomicBool>>>> = LazyLock::new(|| Mutex::new(None));
static PENDING_SCAN: LazyLock<Mutex<Option<WclScanSession>>> = LazyLock::new(|| Mutex::new(None));

pub(crate) fn begin_scan_session() -> Result<Arc<AtomicBool>, String> {
    let mut state = ACTIVE_SCAN
        .lock()
        .map_err(|error| format!("Failed to lock scan state: {error}"))?;
    if state.is_some() {
        return Err("A combat log scan is already in progress".to_string());
    }
    clear_scan()?;
    let cancel_flag = Arc::new(AtomicBool::new(false));
    *state = Some(cancel_flag.clone());
    Ok(cancel_flag)
}

pub(crate) fn end_scan_session(
    result: Result<WclScanSession, String>,
) -> Result<WclLogScanResponse, String> {
    let mut state = ACTIVE_SCAN
        .lock()
        .map_err(|error| format!("Failed to lock scan state: {error}"))?;
    let cancel_flag = state
        .take()
        .ok_or_else(|| "No combat log scan is in progress".to_string())?;
    let session = result?;
    check_cancelled(&cancel_flag).map_err(|error| error.to_string())?;
    let response = session.response.clone();
    let mut pending = PENDING_SCAN
        .lock()
        .map_err(|error| format!("Failed to lock pending scan state: {error}"))?;
    *pending = Some(session);
    Ok(response)
}

pub(crate) fn cancel_scan_session() -> Result<(), String> {
    let state = ACTIVE_SCAN
        .lock()
        .map_err(|error| format!("Failed to lock scan state: {error}"))?;
    if let Some(cancel_flag) = state.as_ref() {
        cancel_flag.store(true, Ordering::SeqCst);
    }
    clear_scan()
}

pub(crate) fn get_scan(scan_id: &str) -> Result<WclScanSession, String> {
    let pending = PENDING_SCAN
        .lock()
        .map_err(|error| format!("Failed to lock pending scan state: {error}"))?;
    let Some(session) = pending.as_ref() else {
        return Err("The combat-log scan has expired. Scan the file again.".to_string());
    };
    if session.response.scan_id != scan_id {
        return Err(
            "The combat-log scan does not match this upload. Scan the file again.".to_string(),
        );
    }
    Ok(session.clone())
}

pub(crate) fn clear_scan() -> Result<(), String> {
    let mut pending = PENDING_SCAN
        .lock()
        .map_err(|error| format!("Failed to lock pending scan state: {error}"))?;
    *pending = None;
    Ok(())
}

pub(crate) fn begin_upload_session() -> Result<Arc<AtomicBool>, String> {
    let mut state = ACTIVE_UPLOAD
        .lock()
        .map_err(|error| format!("Failed to lock upload state: {error}"))?;

    if state.is_some() {
        return Err("A WarcraftLogs upload is already in progress".to_string());
    }

    let cancel_flag = Arc::new(AtomicBool::new(false));
    *state = Some(ActiveUpload {
        cancel_flag: cancel_flag.clone(),
    });
    Ok(cancel_flag)
}

pub(crate) fn end_upload_session() {
    if let Ok(mut state) = ACTIVE_UPLOAD.lock() {
        *state = None;
    }
}

pub(crate) fn check_cancelled(cancel_flag: &AtomicBool) -> Result<(), UploadError> {
    if cancel_flag.load(Ordering::SeqCst) {
        Err(UploadError::Cancelled)
    } else {
        Ok(())
    }
}

const LIVE_START_STOPPED: &str = "WarcraftLogs live upload start was stopped";

pub(crate) struct PendingLiveUpload<'slot> {
    slot: &'slot Mutex<Option<ActiveLiveUpload>>,
    stop_requested: Arc<AtomicBool>,
}

impl<'slot> PendingLiveUpload<'slot> {
    pub(crate) fn reserve(slot: &'slot Mutex<Option<ActiveLiveUpload>>) -> Result<Self, String> {
        let mut state = slot
            .lock()
            .map_err(|error| format!("Failed to lock live upload state: {error}"))?;
        if state.is_some() {
            return Err("WarcraftLogs live upload is already running".to_string());
        }
        let stop_requested = Arc::new(AtomicBool::new(false));
        *state = Some(ActiveLiveUpload {
            stop_requested: Arc::clone(&stop_requested),
            completion: None,
            is_running: false,
            report_url: None,
            report_code: None,
        });
        Ok(Self {
            slot,
            stop_requested,
        })
    }

    pub(crate) fn check_stopped(&self) -> Result<(), String> {
        if self.stop_requested.load(Ordering::SeqCst) {
            return Err(LIVE_START_STOPPED.to_string());
        }
        Ok(())
    }

    pub(crate) fn activate(
        self,
        completion: watch::Receiver<bool>,
    ) -> Result<Arc<AtomicBool>, String> {
        let mut state = self
            .slot
            .lock()
            .map_err(|error| format!("Failed to lock live upload state: {error}"))?;
        let active = state
            .as_mut()
            .filter(|active| self.owns_reservation(active))
            .ok_or_else(|| LIVE_START_STOPPED.to_string())?;
        active.completion = Some(completion);
        active.is_running = true;
        Ok(Arc::clone(&self.stop_requested))
    }

    fn owns_reservation(&self, active: &ActiveLiveUpload) -> bool {
        active.completion.is_none() && Arc::ptr_eq(&active.stop_requested, &self.stop_requested)
    }
}

impl Drop for PendingLiveUpload<'_> {
    fn drop(&mut self) {
        if let Ok(mut state) = self.slot.lock() {
            if state
                .as_ref()
                .is_some_and(|active| self.owns_reservation(active))
            {
                *state = None;
            }
        }
    }
}

pub(crate) async fn stop_live_upload(slot: &Mutex<Option<ActiveLiveUpload>>) -> Result<(), String> {
    let (mut completion, stop_requested) = {
        let mut state = slot
            .lock()
            .map_err(|error| format!("Failed to lock live upload state: {error}"))?;
        let Some(active) = state.as_ref() else {
            return Ok(());
        };
        active.stop_requested.store(true, Ordering::SeqCst);
        let Some(completion) = active.completion.clone() else {
            *state = None;
            return Ok(());
        };
        (completion, Arc::clone(&active.stop_requested))
    };

    if completion.wait_for(|complete| *complete).await.is_ok() {
        return Ok(());
    }

    let mut state = slot
        .lock()
        .map_err(|error| format!("Failed to lock live upload state: {error}"))?;
    if state
        .as_ref()
        .is_some_and(|active| Arc::ptr_eq(&active.stop_requested, &stop_requested))
    {
        *state = None;
    }
    Err("WarcraftLogs live upload worker panicked".to_string())
}

pub(crate) fn set_live_report_info(report_url: String, report_code: String) {
    if let Ok(mut state) = ACTIVE_LIVE_UPLOAD.lock() {
        if let Some(active) = state.as_mut() {
            active.report_url = Some(report_url);
            active.report_code = Some(report_code);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{stop_live_upload, PendingLiveUpload, LIVE_START_STOPPED};
    use std::future::{poll_fn, Future};
    use std::pin::pin;
    use std::sync::atomic::Ordering;
    use std::sync::Mutex;
    use std::task::Poll;
    use std::time::Duration;
    use tokio::sync::watch;

    #[test]
    fn stopping_during_restoration_prevents_the_late_start_without_clearing_its_replacement() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap();
        runtime.block_on(async {
            let slot = Mutex::new(None);
            let restoring = PendingLiveUpload::reserve(&slot).unwrap();
            assert!(PendingLiveUpload::reserve(&slot).is_err());

            tokio::time::timeout(Duration::from_secs(5), stop_live_upload(&slot))
                .await
                .unwrap()
                .unwrap();
            assert_eq!(restoring.check_stopped().unwrap_err(), LIVE_START_STOPPED);
            let replacement = PendingLiveUpload::reserve(&slot).unwrap();
            let (_old_worker, old_completion) = watch::channel(false);
            assert_eq!(
                restoring.activate(old_completion).unwrap_err(),
                LIVE_START_STOPPED
            );

            let (_replacement_worker, replacement_completion) = watch::channel(false);
            let replacement_stop = replacement.activate(replacement_completion).unwrap();
            assert!(!replacement_stop.load(Ordering::SeqCst));
            assert!(slot.lock().unwrap().as_ref().unwrap().is_running);
        });
    }

    #[test]
    fn dropping_a_failed_start_releases_its_reservation() {
        let slot = Mutex::new(None);
        let restoring = PendingLiveUpload::reserve(&slot).unwrap();
        drop(restoring);
        assert!(PendingLiveUpload::reserve(&slot).is_ok());
    }

    #[test]
    fn concurrent_live_stop_requests_yield_until_the_worker_finishes() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap();
        runtime.block_on(async {
            let slot = Mutex::new(None);
            let (completion_sender, completion) = watch::channel(false);
            let stop_requested = PendingLiveUpload::reserve(&slot)
                .unwrap()
                .activate(completion)
                .unwrap();

            let mut first_stop = pin!(stop_live_upload(&slot));
            let mut second_stop = pin!(stop_live_upload(&slot));
            poll_fn(|context| {
                assert!(first_stop.as_mut().poll(context).is_pending());
                assert!(second_stop.as_mut().poll(context).is_pending());
                Poll::Ready(())
            })
            .await;
            assert!(stop_requested.load(Ordering::SeqCst));
            assert!(slot.lock().unwrap().is_some());

            *slot.lock().unwrap() = None;
            completion_sender.send_replace(true);
            tokio::time::timeout(Duration::from_secs(5), async {
                first_stop.await.unwrap();
                second_stop.await.unwrap();
            })
            .await
            .unwrap();
        });
    }
}
