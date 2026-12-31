//! Keep content verification and persistence off the recording gate and async runtime.
use floorpov_storage::{
    save_warnings::{AttemptDetails, EntryWarnings, SaveWarningStore, SaveWarnings, VideoVersion},
    PublishedRecording,
};
use serde::Serialize;
use std::{
    path::Path,
    sync::{mpsc, Arc},
    time::Duration,
};
use tauri::{AppHandle, Emitter, Manager};
use tokio::sync::{oneshot, watch};

#[derive(Clone)]
pub(crate) struct Warnings {
    sender: mpsc::Sender<Job>,
    confirmed: watch::Receiver<Option<Arc<SaveWarnings>>>,
}

enum Job {
    Missing(AttemptDetails),
    Entry(PublishedRecording, EntryWarnings),
    Read(Vec<u64>, oneshot::Sender<Result<Arc<SaveWarnings>, String>>),
}

#[derive(Serialize)]
pub(crate) struct NoticeSnapshot {
    revision: u64,
    attempts: Vec<Attempt>,
}

#[derive(Serialize)]
struct Attempt {
    id: u64,
    details: AttemptDetails,
}

impl From<Arc<SaveWarnings>> for NoticeSnapshot {
    fn from(state: Arc<SaveWarnings>) -> Self {
        Self {
            revision: state.revision(),
            attempts: state
                .attempts()
                .map(|attempt| Attempt {
                    id: attempt.id,
                    details: attempt.details.clone(),
                })
                .collect(),
        }
    }
}

impl Warnings {
    pub(super) fn new(directory: &Path, notify: impl Fn(Option<u64>) + Send + 'static) -> Self {
        Self::with_verifier(directory, notify, PublishedRecording::into_warning_version)
    }

    pub(super) fn with_verifier(
        directory: &Path,
        notify: impl Fn(Option<u64>) + Send + 'static,
        verify: impl Fn(PublishedRecording) -> std::io::Result<VideoVersion> + Send + 'static,
    ) -> Self {
        let (sender, jobs) = mpsc::channel();
        let mut store = SaveWarningStore::new(directory);
        let (cache, confirmed) = watch::channel(None);
        std::thread::spawn(move || {
            // Seed readers before accepting a publication whose verification may take minutes.
            let initial = store.snapshot().map_err(|error| {
                tracing::error!(%error, "Could not load save warnings");
            });
            let mut revision = initial.as_ref().ok().map(SaveWarnings::revision);
            let mut retry = initial.is_err();
            if retry {
                notify(None);
            }
            cache.send_replace(Some(Arc::new(initial.unwrap_or_default())));
            loop {
                let job = if retry {
                    match jobs.recv_timeout(Duration::from_secs(5)) {
                        Ok(job) => Some(job),
                        Err(mpsc::RecvTimeoutError::Timeout) => None,
                        Err(mpsc::RecvTimeoutError::Disconnected) => return,
                    }
                } else {
                    let Ok(job) = jobs.recv() else { return };
                    Some(job)
                };
                let mut reply = None;
                let result = match job {
                    Some(Job::Missing(details)) => store.record_missing(details),
                    Some(Job::Entry(video, flags)) => match verify(video) {
                        Ok(version) => store.record_entry(version, flags),
                        Err(error) => {
                            tracing::warn!(%error, "Cannot verify the saved video for a warning");
                            continue;
                        }
                    },
                    Some(Job::Read(ids, response)) => {
                        reply = Some(response);
                        store.dismiss(&ids)
                    }
                    None => store.snapshot(),
                };
                let result = match result {
                    Ok(snapshot) => {
                        let next = snapshot.revision();
                        let snapshot = Arc::new(snapshot);
                        cache.send_replace(Some(snapshot.clone()));
                        if retry || revision != Some(next) || reply.is_none() {
                            notify(Some(next));
                        }
                        revision = Some(next);
                        retry = false;
                        Ok(snapshot)
                    }
                    Err(error) => {
                        tracing::error!(%error, "Could not update save warnings");
                        if reply.is_none() && !retry {
                            notify(None);
                            retry = true;
                        }
                        Err("Could not update save notices.".into())
                    }
                };
                if let Some(reply) = reply {
                    if reply.send(result).is_err() {
                        tracing::debug!("Save notice reader disconnected");
                    }
                }
            }
        });
        Self { sender, confirmed }
    }

    pub(super) fn entry(&self, video: PublishedRecording, flags: EntryWarnings) {
        if self.sender.send(Job::Entry(video, flags)).is_err() {
            tracing::error!("Save warning worker disconnected");
        }
    }

    pub(super) fn missing(&self, details: AttemptDetails) {
        if self.sender.send(Job::Missing(details)).is_err() {
            tracing::error!("Save warning worker disconnected");
        }
    }

    pub(super) async fn read(&self, ids: Vec<u64>) -> Result<Arc<SaveWarnings>, String> {
        let (reply, result) = oneshot::channel();
        self.sender
            .send(Job::Read(ids, reply))
            .map_err(|_| "Save notice worker unavailable.")?;
        result
            .await
            .map_err(|_| "Save notice worker unavailable.")?
    }

    // A long publication hash or failed warning read must not hide the rest of the library.
    pub(crate) async fn for_library(&self) -> Arc<SaveWarnings> {
        let mut confirmed = self.confirmed.clone();
        let initial = confirmed.wait_for(Option::is_some).await;
        initial
            .ok()
            .and_then(|known| known.clone())
            .unwrap_or_default()
    }

    pub(crate) async fn snapshot(&self) -> Result<Arc<SaveWarnings>, String> {
        self.read(Vec::new()).await
    }
}

pub(super) fn install(app: &AppHandle) -> Result<Warnings, tauri::Error> {
    let emitter = app.clone();
    let warnings = Warnings::new(&app.path().app_data_dir()?, move |revision| {
        if let Err(error) = emitter.emit("save-warnings-changed", revision) {
            tracing::warn!(%error, "Could not report updated save warnings");
        }
    });
    app.manage(warnings.clone());
    Ok(warnings)
}

#[tauri::command]
pub(crate) async fn get_save_notices(
    warnings: tauri::State<'_, Warnings>,
) -> Result<NoticeSnapshot, String> {
    warnings.snapshot().await.map(Into::into)
}

#[tauri::command]
pub(crate) async fn dismiss_save_notices(
    warnings: tauri::State<'_, Warnings>,
    ids: Vec<u64>,
) -> Result<NoticeSnapshot, String> {
    warnings.read(ids).await.map(Into::into)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::recording::tests::RecordingTestFolder;

    #[test]
    fn retry_reuses_the_queued_loss_and_failed_dismissal_cannot_clear_a_new_arrival() {
        let folder = RecordingTestFolder::new();
        let directory = folder.path().join("private");
        std::fs::write(&directory, b"unavailable").unwrap();
        let (tx, rx) = mpsc::channel();
        let warnings = Warnings::new(&directory, move |revision| tx.send(revision).unwrap());
        warnings.missing(AttemptDetails::default());
        assert_eq!(rx.recv_timeout(Duration::from_secs(3)).unwrap(), None);
        assert!(tauri::async_runtime::block_on(warnings.snapshot()).is_err());
        std::fs::remove_file(&directory).unwrap();
        let first = tauri::async_runtime::block_on(warnings.snapshot()).unwrap();
        assert_eq!(first.attempts().len(), 1);
        assert_eq!(rx.recv_timeout(Duration::from_secs(3)).unwrap(), Some(1));
        let previous = directory.join("save-warnings-v1.json");
        let bytes = std::fs::read(&previous).unwrap();
        std::fs::write(&previous, b"invalid").unwrap();
        assert!(tauri::async_runtime::block_on(warnings.read(vec![1])).is_err());
        assert_eq!(
            tauri::async_runtime::block_on(warnings.for_library()).revision(),
            1
        );
        std::fs::write(&previous, bytes).unwrap();
        warnings.missing(AttemptDetails::default());
        let result = tauri::async_runtime::block_on(warnings.read(vec![1])).unwrap();
        let payload = serde_json::to_value(NoticeSnapshot::from(result)).unwrap();
        assert_eq!(payload["revision"], 3);
        assert_eq!(payload["attempts"].as_array().unwrap().len(), 1);
        assert_eq!(payload["attempts"][0]["id"], 2);
    }
}
