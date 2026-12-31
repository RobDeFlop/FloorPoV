use super::*;
use crate::recording::{
    finish_library_recording,
    tests::{write_library_mp4_fixture, RecordingTestFolder},
};
use std::fs;
use std::io::{Seek, SeekFrom, Write};

fn run_cleanup(
    folder: &RecordingTestFolder,
    max_bytes: u64,
    required_space: u64,
) -> Result<CleanupResult, String> {
    tauri::async_runtime::block_on(cleanup_old_recordings(
        folder.path_arg(),
        max_bytes,
        required_space,
    ))
}

fn measure_folder_size(folder: &RecordingTestFolder) -> u64 {
    tauri::async_runtime::block_on(get_folder_size(folder.path_arg())).unwrap()
}

#[test]
fn storage_ignores_unrelated_and_legacy_videos_even_with_sidecars() {
    let folder = RecordingTestFolder::new();
    let unrelated = folder.path().join("holiday.mp4");
    let legacy = folder.path().join("screen_recording_20260908_151832.mp4");
    let renamed_legacy = folder.path().join("voidscar-arena-14-20260908-1518.mp4");
    for path in [&unrelated, &legacy, &renamed_legacy] {
        write_library_mp4_fixture(path, 64);
        recording_metadata::upsert_recording_note(path, None, 1.0, "Watch this").unwrap();
    }

    let cleanup = run_cleanup(&folder, 1, 1).unwrap();
    assert_eq!(cleanup.deleted_count, 0);
    assert_eq!(measure_folder_size(&folder), 0);
    assert!(unrelated.is_file() && legacy.is_file() && renamed_legacy.is_file());
    let listed = library_recordings(folder.path(), &Default::default()).unwrap();
    assert_eq!(listed.len(), 3);
}

#[test]
fn startup_cleanup_allows_one_100_mb_recording_below_a_5_gb_limit() {
    const MIB: u64 = 1024 * 1024;
    let folder = RecordingTestFolder::new();
    let path = folder.path().join("screen_recording_20260908_151832.mp4");
    write_library_mp4_fixture(&path, 100 * MIB as u32);
    finish_library_recording(path.to_str().unwrap());
    let size = fs::metadata(&path).unwrap().len();
    assert_eq!(measure_folder_size(&folder), size);

    let cleanup = run_cleanup(&folder, 5 * 1024 * MIB, 6 * 1024 * MIB)
        .expect("an estimated hour over budget must not block a recording start");
    assert_eq!(cleanup.deleted_count, 0);
    assert!(path.is_file());

    assert!(run_cleanup(&folder, size, 1).is_err());
    assert!(path.is_file());
}

#[cfg(windows)]
#[test]
fn cleanup_deletes_renamed_mythic_plus_recording_but_keeps_newest_and_unrelated_videos() {
    let folder = RecordingTestFolder::new();
    let original = folder.path().join("screen_recording_20260908_151832.mp4");
    write_library_mp4_fixture(&original, 64);
    let mut metadata = recording_metadata::RecordingMetadata::new(&original);
    metadata.zone_name = Some("Voidscar Arena".to_string());
    metadata.key_level = Some(14);
    recording_metadata::lock_recording_metadata_update()
        .unwrap()
        .write(&original, &metadata)
        .unwrap();
    let renamed = folder.path().join("voidscar-arena-14-20260908-1518.mp4");
    assert_eq!(
        finish_library_recording(original.to_str().unwrap()),
        renamed.to_str().unwrap()
    );
    assert!(!original.exists());
    let renamed_size = fs::metadata(&renamed).unwrap().len();
    let renamed_sidecar = renamed.with_extension("meta.json");
    assert!(renamed_sidecar.is_file());

    let newest = folder.path().join("window_recording_20260908_153500.mp4");
    write_library_mp4_fixture(&newest, 128);
    finish_library_recording(newest.to_str().unwrap());
    let newest_size = fs::metadata(&newest).unwrap().len();
    let unrelated = folder.path().join("holiday.mp4");
    write_library_mp4_fixture(&unrelated, 256);
    recording_metadata::upsert_recording_note(&unrelated, None, 1.0, "Watch this").unwrap();
    assert_eq!(measure_folder_size(&folder), renamed_size + newest_size);

    let cleanup = run_cleanup(&folder, newest_size, 0).unwrap();
    assert_eq!(cleanup.deleted_count, 1);
    assert_eq!(
        cleanup.deleted_files,
        ["voidscar-arena-14-20260908-1518.mp4"]
    );
    assert_eq!(cleanup.freed_bytes, renamed_size);
    assert!(!renamed.exists());
    assert!(!renamed_sidecar.exists());
    assert!(newest.is_file());
    assert!(unrelated.is_file() && unrelated.with_extension("meta.json").is_file());
    assert_eq!(measure_folder_size(&folder), newest_size);
}

#[test]
fn storage_ignores_truncated_ownership_and_marker_bytes_inside_media() {
    let folder = RecordingTestFolder::new();
    let truncated = folder.path().join("truncated.mp4");
    let embedded = folder.path().join("embedded.mp4");
    for path in [&truncated, &embedded] {
        write_library_mp4_fixture(path, 64);
        finish_library_recording(path.to_str().unwrap());
    }
    assert!(measure_folder_size(&folder) > 0);

    let file = fs::OpenOptions::new().write(true).open(&truncated).unwrap();
    file.set_len(file.metadata().unwrap().len() - 1).unwrap();
    drop(file);

    // Extend the mdat box to include the marker bytes in its payload.
    let mut file = fs::OpenOptions::new().write(true).open(&embedded).unwrap();
    let mdat_size = (file.metadata().unwrap().len() - 24) as u32;
    file.seek(SeekFrom::Start(24)).unwrap();
    file.write_all(&mdat_size.to_be_bytes()).unwrap();
    drop(file);

    assert_eq!(measure_folder_size(&folder), 0);
}

#[test]
fn failed_ownership_stamp_leaves_the_finished_video_intact_and_unowned() {
    let folder = RecordingTestFolder::new();
    let path = folder.path().join("ends-with-open-mdat.mp4");
    write_library_mp4_fixture(&path, 64);
    // A zero-size mdat extends to EOF. It is valid video, but unsafe to append a box to.
    let mut file = fs::OpenOptions::new().write(true).open(&path).unwrap();
    file.seek(SeekFrom::Start(24)).unwrap();
    file.write_all(&[0; 4]).unwrap();
    drop(file);
    let contents = fs::read(&path).unwrap();

    assert_eq!(
        finish_library_recording(path.to_str().unwrap()),
        path.to_str().unwrap()
    );
    assert_eq!(fs::read(path).unwrap(), contents);
    assert_eq!(measure_folder_size(&folder), 0);
}

#[test]
fn direct_gpu_capture_is_off_for_legacy_recording_commands() {
    let mut command = serde_json::json!({
        "video_quality": "high",
        "frame_rate": 30,
        "bitrate": 12_000_000,
        "enable_system_audio": false,
        "enable_recording_diagnostics": false,
    });
    let legacy: RecordingSettings = serde_json::from_value(command.clone()).unwrap();
    assert!(!legacy.enable_direct_gpu_capture);

    command["enable_direct_gpu_capture"] = true.into();
    let enabled: RecordingSettings = serde_json::from_value(command).unwrap();
    assert!(enabled.enable_direct_gpu_capture);
}

#[test]
fn close_to_tray_requires_a_saved_true_preference() {
    use serde_json::json;

    assert!(!close_to_tray_from_settings(&json!({})));
    for value in [
        json!({}),
        json!({ "closeToTray": false }),
        json!({ "closeToTray": "true" }),
    ] {
        assert!(!close_to_tray_from_settings(
            &json!({ "recording-settings": value })
        ));
    }
    assert!(close_to_tray_from_settings(
        &json!({ "recording-settings": { "closeToTray": true } })
    ));
}

#[test]
fn reads_custom_output_folder_from_stored_settings() {
    let value = serde_json::json!({
        "recording-settings": {
            "outputFolder": "D:\\videos"
        }
    });

    assert_eq!(
        output_folder_from_settings_value(&value).as_deref(),
        Some("D:\\videos")
    );
}

#[test]
fn ignores_blank_output_folder_in_stored_settings() {
    let value = serde_json::json!({
        "recording-settings": {
            "outputFolder": "   "
        }
    });

    assert_eq!(output_folder_from_settings_value(&value), None);
}

#[test]
fn ignores_settings_without_output_folder() {
    let value = serde_json::json!({
        "recording-settings": {
            "startMinimized": true
        }
    });

    assert_eq!(output_folder_from_settings_value(&value), None);
}

#[test]
fn library_reopens_both_warning_flags_and_does_not_transfer_them_to_a_replacement() {
    use floorpov_storage::{
        publish_recording,
        quota::prepare_recording_storage,
        save_warnings::{EntryWarnings, SaveWarningStore},
    };
    let folder = RecordingTestFolder::new();
    let (path, identity, _) =
        prepare_recording_storage(folder.path(), "test", "now", u64::MAX, 0).unwrap();
    let path = Path::new(&path);
    let staged = folder.path().join("staged.mp4");
    write_library_mp4_fixture(&staged, 1024);
    let version = publish_recording(&staged, path, identity)
        .unwrap()
        .into_warning_version()
        .unwrap();
    let directory = folder.path().join("private");
    SaveWarningStore::new(&directory)
        .record_entry(
            version,
            EntryWarnings {
                incomplete_video: true,
                missing_combat_metadata: true,
            },
        )
        .unwrap();
    let warnings = SaveWarningStore::new(&directory).snapshot().unwrap();
    let row = || {
        serde_json::to_value(
            library_recordings(folder.path(), &warnings)
                .unwrap()
                .remove(0),
        )
        .unwrap()
    };
    let original = row();
    assert_eq!(original["incomplete_video"], true);
    assert_eq!(original["missing_combat_metadata"], true);
    fs::rename(path, folder.path().join("kept")).unwrap();
    write_library_mp4_fixture(path, 1024);
    let replacement = row();
    assert_eq!(replacement["file_path"], original["file_path"]);
    assert_eq!(replacement["incomplete_video"], false);
    assert_eq!(replacement["missing_combat_metadata"], false);
    tauri::async_runtime::block_on(delete_recording(path.to_string_lossy().to_string())).unwrap();
    assert!(!path.exists());
}
