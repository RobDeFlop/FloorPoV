use super::*;
use serde_json::json;
use std::fs;
use std::time::UNIX_EPOCH;

fn with_library(test: impl FnOnce(&Path)) {
    let folder = std::env::temp_dir().join(format!(
        "floorpov-library-{}-{}",
        std::process::id(),
        std::thread::current().name().unwrap().replace(':', "-")
    ));
    fs::create_dir(&folder).unwrap();
    test(&folder);
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn lists_only_top_level_lowercase_videos_even_without_readable_metadata() {
    with_library(|folder| {
        let nested = folder.join("nested");
        assert!(read_recordings_list(&nested).unwrap().is_empty());
        fs::create_dir(&nested).unwrap();
        fs::write(nested.join("hidden.mp4"), b"video").unwrap();
        fs::write(folder.join("upper.MP4"), b"video").unwrap();
        fs::write(folder.join("broken.meta.json"), b"{").unwrap();
        fs::create_dir(folder.join("unreadable.meta.json")).unwrap();
        let names = ["missing.mp4", "broken.mp4", "unreadable.mp4"];
        for name in names {
            fs::write(folder.join(name), b"video").unwrap();
        }
        let rows = read_recordings_list(folder).unwrap();
        assert_eq!(rows.len(), names.len());
        for name in names {
            let video = folder.join(name);
            let created = video.metadata().unwrap().created().unwrap();
            let row = rows.iter().find(|row| row.filename == name).unwrap();
            assert_eq!(
                serde_json::to_value(row).unwrap(),
                json!({
                    "filename": name, "file_path": video, "size_bytes": 5,
                    "created_at": created.duration_since(UNIX_EPOCH).unwrap().as_secs()
                })
            );
        }
    });
}

#[test]
fn projects_legacy_sidecar_fields_and_keeps_the_initial_dungeon_name() {
    with_library(|folder| {
        let video = folder.join("legacy.mp4");
        fs::write(&video, b"video").unwrap();
        let sidecar = json!({
            "schemaVersion": 1, "recordingFile": "legacy.mp4", "capturedAtUnix": 1,
            "zoneName": "Floor", "encounterName": "Boss", "encounterCategory": "mythicPlus",
            "keyLevel": 12, "importantEvents": [{
                "timestampSeconds": 0, "eventType": "MAP_CHANGE", "zoneName": "Dungeon"
            }]
        });
        fs::write(video.with_extension("meta.json"), sidecar.to_string()).unwrap();
        let rows = read_recordings_list(folder).unwrap();
        assert_eq!(
            serde_json::to_value(&rows).unwrap(),
            json!([{
                "filename": "legacy.mp4", "file_path": video, "size_bytes": 5,
                "created_at": rows[0].created_at, "zone_name": "Dungeon", "encounter_name": "Boss",
                "encounter_category": "mythicPlus", "key_level": 12
            }])
        );
    });
}

#[test]
fn lists_oldest_first_by_creation_second_not_filename() {
    with_library(|folder| {
        let older = fs::File::create(folder.join("z.mp4")).unwrap();
        #[cfg(windows)]
        {
            use std::os::windows::fs::FileTimesExt;
            older
                .set_times(fs::FileTimes::new().set_created(UNIX_EPOCH))
                .unwrap();
        }
        drop(older);
        #[cfg(not(windows))]
        std::thread::sleep(std::time::Duration::from_secs(1));
        fs::write(folder.join("a.mp4"), b"new").unwrap();
        let rows = read_recordings_list(folder).unwrap();
        assert_eq!(rows[0].filename, "z.mp4");
        assert!(rows[0].created_at < rows[1].created_at);
    });
}

#[test]
fn deletes_an_unstamped_video_and_only_its_sidecars() {
    with_library(|folder| {
        let extensions = ["mp4", "meta.json", "meta.json.bak"];
        for extension in extensions {
            for stem in ["selected", "other"] {
                fs::write(folder.join(stem).with_extension(extension), b"data").unwrap();
            }
        }
        delete_recording_files(&folder.join("selected.mp4")).unwrap();
        for extension in extensions {
            assert!(!folder.join("selected").with_extension(extension).exists());
            assert_eq!(
                fs::read(folder.join("other").with_extension(extension)).unwrap(),
                b"data"
            );
        }
    });
}

#[test]
fn rejects_missing_videos_directories_and_other_extensions_before_cleanup() {
    with_library(|folder| {
        fs::create_dir(folder.join("dir.mp4")).unwrap();
        fs::write(folder.join("upper.MP4"), b"video").unwrap();
        fs::write(folder.join("notes.txt"), b"notes").unwrap();
        for (name, reason) in [
            ("missing.mp4", "Recording file does not exist"),
            ("dir.mp4", "Selected path is not a file"),
            ("upper.MP4", "Only .mp4 recordings can be deleted"),
            ("notes.txt", "Only .mp4 recordings can be deleted"),
        ] {
            let path = folder.join(name);
            let sidecar = path.with_extension("meta.json");
            fs::write(&sidecar, b"keep").unwrap();
            assert_eq!(delete_recording_files(&path).unwrap_err(), reason);
            assert_eq!(fs::read(sidecar).unwrap(), b"keep");
        }
        assert!(folder.join("dir.mp4").is_dir());
        assert!(folder.join("upper.MP4").is_file());
        assert!(folder.join("notes.txt").is_file());
    });
}

#[test]
fn metadata_cleanup_failure_does_not_fail_video_deletion() {
    with_library(|folder| {
        let video = folder.join("clip.mp4");
        fs::write(&video, b"video").unwrap();
        let sidecar = video.with_extension("meta.json");
        fs::create_dir(&sidecar).unwrap();
        delete_recording_files(&video).unwrap();
        assert!(!video.exists());
        assert!(sidecar.is_dir());
    });
}
