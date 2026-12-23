use std::fs;
#[cfg(target_os = "windows")]
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use super::model::CREATE_NO_WINDOW;

pub(crate) fn create_segment_workspace(output_path: &str) -> Result<PathBuf, String> {
    let output = PathBuf::from(output_path);
    let parent = output
        .parent()
        .ok_or_else(|| "Output path does not have a parent directory".to_string())?;
    let stem = output
        .file_stem()
        .and_then(|value| value.to_str())
        .unwrap_or("recording");
    let unique_suffix = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis())
        .unwrap_or(0);
    let workspace = parent.join(format!(".{stem}_segments_{unique_suffix}"));
    fs::create_dir_all(&workspace)
        .map_err(|error| format!("Failed to create recording segment workspace: {error}"))?;
    Ok(workspace)
}

pub(crate) fn build_segment_output_path(segment_workspace: &Path, index: usize) -> PathBuf {
    segment_workspace.join(format!("segment_{index:04}.mp4"))
}

fn concat_file_path(segment_workspace: &Path) -> PathBuf {
    segment_workspace.join("segments.txt")
}

fn format_concat_entry(path: &Path, duration: Option<Duration>) -> String {
    let normalized = path.to_string_lossy().replace('\\', "/");
    let escaped = normalized.replace('\'', "\\'");
    let mut entry = format!("file '{escaped}'\n");
    if let Some(dur) = duration {
        // The `duration` directive tells the concat demuxer the wall-clock length of each
        // segment, overriding any internal timestamps. This prevents synthetic sources
        // (like `color`) from inflating the final video duration beyond real time.
        entry.push_str(&format!("duration {:.6}\n", dur.as_secs_f64()));
    }
    entry
}

fn write_concat_file(
    segment_workspace: &Path,
    segment_paths: &[PathBuf],
    segment_durations: &[Duration],
) -> Result<PathBuf, String> {
    let concat_path = concat_file_path(segment_workspace);
    let mut contents = String::new();
    for (index, segment_path) in segment_paths.iter().enumerate() {
        let duration = segment_durations.get(index).copied();
        contents.push_str(&format_concat_entry(segment_path, duration));
    }

    fs::write(&concat_path, contents)
        .map_err(|error| format!("Failed to write FFmpeg concat file: {error}"))?;

    Ok(concat_path)
}

fn concat_segments(
    ffmpeg_binary_path: &Path,
    segment_workspace: &Path,
    segment_paths: &[PathBuf],
    segment_durations: &[Duration],
    output_path: &Path,
) -> Result<(), String> {
    let concat_path = write_concat_file(segment_workspace, segment_paths, segment_durations)?;

    let mut command = Command::new(ffmpeg_binary_path);
    #[cfg(target_os = "windows")]
    command.creation_flags(CREATE_NO_WINDOW);
    let status = command
        .arg("-hide_banner")
        .arg("-loglevel")
        .arg("warning")
        .arg("-y")
        .arg("-f")
        .arg("concat")
        .arg("-safe")
        .arg("0")
        .arg("-i")
        .arg(&concat_path)
        .arg("-c")
        .arg("copy")
        .arg(output_path)
        .status()
        .map_err(|error| format!("Failed to start FFmpeg concat process: {error}"))?;

    if !status.success() {
        return Err(format!(
            "FFmpeg concat process failed with status: {status}"
        ));
    }

    Ok(())
}

fn finalize_and_verify(
    ffmpeg_binary_path: &Path,
    segment_workspace: &Path,
    segment_paths: &[PathBuf],
    segment_durations: &[Duration],
    output_path: &str,
) -> Result<(), String> {
    // The workspace is on the output filesystem, so publishing needs only one rename.
    let staged_path = segment_workspace.join("finalized.mp4");
    let result = stage_segmented_recording(
        ffmpeg_binary_path,
        segment_workspace,
        segment_paths,
        segment_durations,
        &staged_path,
    )
    .and_then(|()| replace_video(&staged_path, Path::new(output_path)));
    if result.is_err() {
        remove_temporary_video(&staged_path);
    }
    result
}

fn stage_segmented_recording(
    ffmpeg_binary_path: &Path,
    segment_workspace: &Path,
    segment_paths: &[PathBuf],
    segment_durations: &[Duration],
    staged_path: &Path,
) -> Result<(), String> {
    match segment_paths {
        [] => Err("No recording segments were produced".to_string()),
        [segment_path] if super::mp4::probe_mp4(segment_path).is_library_ready() => {
            fs::copy(segment_path, staged_path)
                .map_err(|error| format!("Failed to stage recording segment: {error}"))?;
            Ok(())
        }
        [segment_path] => write_remuxed_video(ffmpeg_binary_path, segment_path, staged_path),
        _ => {
            concat_segments(
                ffmpeg_binary_path,
                segment_workspace,
                segment_paths,
                segment_durations,
                staged_path,
            )?;
            remux_to_library_mp4(ffmpeg_binary_path, staged_path)
        }
    }
}

pub(crate) fn remux_to_library_mp4(
    ffmpeg_binary_path: &Path,
    output_path: &Path,
) -> Result<(), String> {
    let probe = super::mp4::probe_mp4(output_path);
    if probe.is_library_ready() {
        return Ok(());
    }
    if !probe.has_media_fragment() {
        return Err(
            "Recording is missing media fragments and a duration-bearing MP4 header".to_string(),
        );
    }

    let file_stem = output_path
        .file_stem()
        .and_then(|value| value.to_str())
        .unwrap_or("recording");
    let temp_path = output_path.with_file_name(format!(".{file_stem}.library.mp4"));

    if temp_path.exists() {
        fs::remove_file(&temp_path).map_err(|error| {
            format!(
                "Failed to replace leftover remux file {}: {error}",
                temp_path.display()
            )
        })?;
    }

    let result = write_remuxed_video(ffmpeg_binary_path, output_path, &temp_path)
        .and_then(|()| replace_video(&temp_path, output_path));
    if result.is_err() {
        remove_temporary_video(&temp_path);
    }
    result
}

fn write_remuxed_video(
    ffmpeg_binary_path: &Path,
    input_path: &Path,
    temp_path: &Path,
) -> Result<(), String> {
    let mut command = Command::new(ffmpeg_binary_path);
    #[cfg(target_os = "windows")]
    command.creation_flags(CREATE_NO_WINDOW);
    let status = command
        .arg("-hide_banner")
        .arg("-loglevel")
        .arg("error")
        .arg("-y")
        .arg("-i")
        .arg(input_path)
        .arg("-c")
        .arg("copy")
        .arg("-movflags")
        .arg(super::mp4::LIBRARY_MOVFLAGS)
        .arg(temp_path)
        .status()
        .map_err(|error| format!("Failed to start FFmpeg remux process: {error}"))?;

    if !status.success() {
        return Err(format!("FFmpeg remux process failed with status: {status}"));
    }

    if !super::mp4::probe_mp4(temp_path).is_library_ready() {
        return Err("Remuxed recording is missing a duration-bearing MP4 movie header".to_string());
    }
    Ok(())
}

fn replace_video(staged_path: &Path, output_path: &Path) -> Result<(), String> {
    fs::rename(staged_path, output_path).map_err(|error| {
        format!(
            "Failed to replace recording '{}' with '{}': {error}",
            output_path.display(),
            staged_path.display()
        )
    })
}

fn collect_non_empty_segments(
    segment_paths: &[PathBuf],
    segment_durations: &[Duration],
) -> (Vec<PathBuf>, Vec<Duration>) {
    let mut paths = Vec::new();
    let mut durations = Vec::new();
    for (index, segment_path) in segment_paths.iter().enumerate() {
        if segment_path.exists()
            && segment_path
                .metadata()
                .is_ok_and(|metadata| metadata.len() > 0)
            && super::mp4::probe_mp4(segment_path).is_usable_segment()
        {
            paths.push(segment_path.clone());
            if let Some(dur) = segment_durations.get(index) {
                durations.push(*dur);
            }
        }
    }
    (paths, durations)
}

fn segment_is_decodable(ffmpeg_binary_path: &Path, segment_path: &Path) -> bool {
    let mut command = Command::new(ffmpeg_binary_path);
    #[cfg(target_os = "windows")]
    command.creation_flags(CREATE_NO_WINDOW);
    let status = command
        .arg("-hide_banner")
        .arg("-loglevel")
        .arg("error")
        .arg("-nostdin")
        .arg("-i")
        .arg(segment_path)
        .arg("-frames:v")
        .arg("1")
        .arg("-f")
        .arg("null")
        .arg("-")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();

    match status {
        Ok(status) => status.success(),
        Err(error) => {
            tracing::warn!(
                segment_path = %segment_path.display(),
                "Failed to validate recording segment readability: {error}"
            );
            false
        }
    }
}

fn collect_decodable_segments(
    ffmpeg_binary_path: &Path,
    segment_paths: &[PathBuf],
    segment_durations: &[Duration],
) -> (Vec<PathBuf>, Vec<Duration>) {
    let mut paths = Vec::new();
    let mut durations = Vec::new();
    for (index, segment_path) in segment_paths.iter().enumerate() {
        let is_decodable = segment_is_decodable(ffmpeg_binary_path, segment_path);
        if !is_decodable {
            tracing::warn!(
                segment_path = %segment_path.display(),
                "Skipping recording segment because FFmpeg could not decode it"
            );
        } else {
            paths.push(segment_path.clone());
            if let Some(dur) = segment_durations.get(index) {
                durations.push(*dur);
            }
        }
    }
    (paths, durations)
}

pub(crate) fn finalize_segmented_recording(
    ffmpeg_binary_path: &Path,
    segment_workspace: &Path,
    segment_paths: &[PathBuf],
    segment_durations: &[Duration],
    output_path: &str,
) -> Result<(), String> {
    let (non_empty_paths, non_empty_durations) =
        collect_non_empty_segments(segment_paths, segment_durations);

    if non_empty_paths.is_empty() {
        return Err("No recording segments were produced".to_string());
    }

    // Fast path: try concat with all non-empty segments first.
    // Only run decodability probing if this fails.
    if finalize_and_verify(
        ffmpeg_binary_path,
        segment_workspace,
        &non_empty_paths,
        &non_empty_durations,
        output_path,
    )
    .is_ok()
    {
        return Ok(());
    }

    tracing::warn!(
        "FFmpeg concat failed for full segment set. Probing segment decodability and trying recovery strategies"
    );

    // Slow path: probe each segment for decodability, then run recovery
    let (valid_paths, valid_durations) =
        collect_decodable_segments(ffmpeg_binary_path, &non_empty_paths, &non_empty_durations);

    if valid_paths.is_empty() {
        return Err("No valid recording segments were produced".to_string());
    }

    let mut last_error = String::new();

    if valid_paths.len() > 2 {
        for remove_index in 1..(valid_paths.len() - 1) {
            let mut candidate_paths = valid_paths.clone();
            let mut candidate_durations = valid_durations.clone();
            let removed_segment = candidate_paths.remove(remove_index);
            if remove_index < candidate_durations.len() {
                candidate_durations.remove(remove_index);
            }

            match finalize_and_verify(
                ffmpeg_binary_path,
                segment_workspace,
                &candidate_paths,
                &candidate_durations,
                output_path,
            ) {
                Ok(()) => {
                    tracing::warn!(
                        remove_index,
                        removed_segment = %removed_segment.display(),
                        total_segments = valid_paths.len(),
                        "Recovered recording by dropping one invalid middle segment"
                    );
                    return Ok(());
                }
                Err(error) => {
                    last_error = error;
                }
            }
        }
    }

    for prefix_len in (1..valid_paths.len()).rev() {
        let prefix_paths = &valid_paths[..prefix_len];
        let prefix_durations = &valid_durations[..prefix_len.min(valid_durations.len())];
        match finalize_and_verify(
            ffmpeg_binary_path,
            segment_workspace,
            prefix_paths,
            prefix_durations,
            output_path,
        ) {
            Ok(()) => {
                tracing::warn!(
                    prefix_len,
                    total_segments = valid_paths.len(),
                    "Recovered recording by concatenating the longest valid prefix"
                );
                return Ok(());
            }
            Err(error) => {
                last_error = error;
            }
        }
    }

    for suffix_start in 1..valid_paths.len() {
        let suffix_paths = &valid_paths[suffix_start..];
        let suffix_durations = if suffix_start < valid_durations.len() {
            &valid_durations[suffix_start..]
        } else {
            &[]
        };
        match finalize_and_verify(
            ffmpeg_binary_path,
            segment_workspace,
            suffix_paths,
            suffix_durations,
            output_path,
        ) {
            Ok(()) => {
                tracing::warn!(
                    suffix_start,
                    suffix_len = suffix_paths.len(),
                    total_segments = valid_paths.len(),
                    "Recovered recording by concatenating a valid suffix"
                );
                return Ok(());
            }
            Err(error) => {
                last_error = error;
            }
        }
    }

    Err(format!(
        "Failed to finalize recording after trying full/middle-drop/prefix/suffix concat strategies. Last error: {last_error}"
    ))
}

fn remove_temporary_video(temp_path: &Path) {
    if let Err(error) = fs::remove_file(temp_path) {
        if error.kind() != std::io::ErrorKind::NotFound {
            tracing::warn!(
                temp_path = %temp_path.display(),
                "Failed to remove temporary video: {error}"
            );
        }
    }
}

pub(crate) fn cleanup_segment_workspace(segment_workspace: &Path) {
    if let Err(error) = fs::remove_dir_all(segment_workspace) {
        tracing::warn!(
            segment_workspace = %segment_workspace.display(),
            "Failed to remove recording segment workspace: {error}"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    struct TestRecordingDirectory(PathBuf);

    impl TestRecordingDirectory {
        fn new() -> Self {
            let timestamp = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
            let directory = std::env::temp_dir().join(format!(
                "floorpov_video_test_{}_{}",
                std::process::id(),
                timestamp.as_nanos()
            ));
            fs::create_dir(&directory).unwrap();
            Self(directory)
        }
    }

    impl Drop for TestRecordingDirectory {
        fn drop(&mut self) {
            if let Err(error) = fs::remove_dir_all(&self.0) {
                eprintln!("Failed to remove test directory: {error}");
            }
        }
    }

    #[test]
    fn finalize_and_verify_keeps_existing_video_when_segment_remux_fails() {
        let directory = TestRecordingDirectory::new();
        let output = directory.0.join("capture.mp4");
        let output_path = output.to_str().unwrap();
        let workspace = create_segment_workspace(output_path).unwrap();
        let segment = build_segment_output_path(&workspace, 0);
        let fragmented_mp4 = b"\x00\x00\x00\x08moof";
        fs::write(&segment, fragmented_mp4).unwrap();
        fs::write(&output, b"existing recording").unwrap();

        let error = finalize_and_verify(
            &directory.0.join("missing-ffmpeg.exe"),
            &workspace,
            std::slice::from_ref(&segment),
            &[Duration::from_secs(1)],
            output_path,
        )
        .unwrap_err();

        assert!(error.contains("Failed to start FFmpeg remux process"));
        assert_eq!(fs::read(&output).unwrap(), b"existing recording");
        assert_eq!(fs::read(&segment).unwrap(), fragmented_mp4);
        assert!(!workspace.join("finalized.mp4").exists());
    }
}
