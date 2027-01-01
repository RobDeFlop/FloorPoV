use std::fs;
use std::io::{self, Read};
#[cfg(target_os = "windows")]
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use super::model::{VideoError, CREATE_NO_WINDOW};
use super::mp4::{probe_segment_media, SegmentMedia};

const STAGED_RECORDING_FILE_NAME: &str = "finalized.mp4";

pub(crate) fn create_segment_workspace(
    output_path: impl AsRef<Path>,
) -> Result<PathBuf, VideoError> {
    let output = output_path.as_ref();
    let parent = output
        .parent()
        .ok_or_else(|| "Output path does not have a parent directory".to_string())?;
    let stem = output
        .file_stem()
        .and_then(|value| value.to_str())
        .unwrap_or("recording");
    let unique_suffix = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    let workspace = parent.join(format!(".{stem}_segments_{unique_suffix}"));
    fs::create_dir(&workspace)
        .map_err(|error| VideoError::io("Failed to create recording segment workspace", error))?;
    Ok(workspace)
}

#[cfg(test)]
pub(crate) use floorpov_capture::recorder::build_segment_output_path;

fn concat_file_path(segment_workspace: &Path) -> PathBuf {
    segment_workspace.join("segments.txt")
}

fn format_concat_entry(path: &Path, duration: Option<Duration>) -> String {
    let normalized = path.to_string_lossy().replace('\\', "/");
    let escaped = normalized.replace('\'', "'\\''");
    let mut entry = format!("file '{escaped}'\n");
    if let Some(dur) = duration {
        // Each interval must accommodate every track, including trailing AAC packets.
        entry.push_str(&format!("duration {:.6}\n", dur.as_secs_f64()));
    }
    entry
}

fn write_concat_file(
    segment_workspace: &Path,
    segment_paths: &[PathBuf],
    segment_durations: &[Duration],
) -> Result<PathBuf, VideoError> {
    let concat_path = concat_file_path(segment_workspace);
    let mut contents = String::new();
    for (index, segment_path) in segment_paths.iter().enumerate() {
        let duration = segment_durations.get(index).copied();
        contents.push_str(&format_concat_entry(segment_path, duration));
    }

    fs::write(&concat_path, contents)
        .map_err(|error| VideoError::io("Failed to write FFmpeg concat file", error))?;

    Ok(concat_path)
}

fn concat_segments(
    ffmpeg_binary_path: &Path,
    segment_workspace: &Path,
    segment_paths: &[PathBuf],
    segment_durations: &[Duration],
    output_path: &Path,
) -> Result<(), VideoError> {
    let (intervals, expected) =
        super::packets::boundaries(ffmpeg_binary_path, segment_paths, segment_durations)?;
    let concat_path = write_concat_file(segment_workspace, segment_paths, &intervals)?;

    let mut command = Command::new(ffmpeg_binary_path);
    #[cfg(target_os = "windows")]
    command.creation_flags(CREATE_NO_WINDOW);
    let status = command
        .arg("-hide_banner")
        .arg("-loglevel")
        .arg("warning")
        // FFmpeg can exit successfully after demuxing only a prefix of the list.
        .arg("-xerror")
        .arg("-abort_on")
        .arg("empty_output")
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
        .map_err(|error| VideoError::io("Failed to start FFmpeg concat process", error))?;

    if !status.success() {
        return Err(format!("FFmpeg concat process failed with status: {status}").into());
    }

    super::packets::verify_join(ffmpeg_binary_path, output_path, expected).map_err(Into::into)
}

fn stage_and_verify(
    ffmpeg_binary_path: &Path,
    segment_workspace: &Path,
    segment_paths: &[PathBuf],
    segment_durations: &[Duration],
    staged_path: &Path,
) -> Result<(), VideoError> {
    let result = stage_segmented_recording(
        ffmpeg_binary_path,
        segment_workspace,
        segment_paths,
        segment_durations,
        staged_path,
    )
    .and_then(|()| {
        super::mp4::has_complete_segment_media(staged_path)
            .then_some(())
            .ok_or_else(|| "Staged video is missing complete MP4 media data".into())
    });
    if result.is_err() {
        remove_temporary_video(staged_path);
    }
    result
}

fn stage_segmented_recording(
    ffmpeg_binary_path: &Path,
    segment_workspace: &Path,
    segment_paths: &[PathBuf],
    segment_durations: &[Duration],
    staged_path: &Path,
) -> Result<(), VideoError> {
    match segment_paths {
        [] => Err("No recording segments were produced".into()),
        [segment_path] if super::mp4::probe_mp4(segment_path).is_library_ready() => {
            fs::copy(segment_path, staged_path)
                .map_err(|error| VideoError::io("Failed to stage recording segment", error))?;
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
            remux_to_library_mp4(ffmpeg_binary_path, staged_path, None)
        }
    }
}

pub(super) fn remux_to_library_mp4(
    ffmpeg_binary_path: &Path,
    output_path: &Path,
    reserved_identity: Option<super::storage::RecordingFileIdentity>,
) -> Result<(), VideoError> {
    let capture_handle = if let Some(reserved_identity) = reserved_identity {
        // Never remux a replacement at a caller's reserved path.
        let (file, identity) = super::storage::open_recording_source(output_path)
            .map_err(|error| VideoError::io("Failed to open recorded monitor capture", error))?;
        if identity != reserved_identity {
            return Err("The monitor recording file was replaced before finalization".into());
        }
        Some(file)
    } else {
        None
    };
    let probe = super::mp4::probe_mp4(output_path);
    if probe.is_library_ready() {
        return Ok(());
    }
    if !probe.has_media_fragment() {
        return Err(
            "Recording is missing media fragments and a duration-bearing MP4 header".into(),
        );
    }

    let workspace = create_segment_workspace(output_path)?;
    let temp_path = workspace.join(STAGED_RECORDING_FILE_NAME);
    let result = write_remuxed_video(ffmpeg_binary_path, output_path, &temp_path);
    // Only the staged output is stamped. Release the input handle so Windows can replace it.
    drop(capture_handle);
    let result = result.and_then(|()| replace_video(&temp_path, output_path));
    cleanup_segment_workspace(&workspace);
    result
}

fn write_remuxed_video(
    ffmpeg_binary_path: &Path,
    input_path: &Path,
    temp_path: &Path,
) -> Result<(), VideoError> {
    let mut command = Command::new(ffmpeg_binary_path);
    #[cfg(target_os = "windows")]
    command.creation_flags(CREATE_NO_WINDOW);
    let status = command
        .arg("-hide_banner")
        .arg("-loglevel")
        .arg("error")
        .args([
            "-xerror",
            "-abort_on",
            "empty_output+empty_output_stream",
            "-n",
            "-i",
        ])
        .arg(input_path)
        .args(["-map", "0:v:0", "-map", "0:a:0?"])
        .arg("-c")
        .arg("copy")
        .arg("-movflags")
        .arg(super::mp4::LIBRARY_MOVFLAGS)
        .arg(temp_path)
        .status()
        .map_err(|error| VideoError::io("Failed to start FFmpeg remux process", error))?;

    if !status.success() {
        return Err(format!("FFmpeg remux process failed with status: {status}").into());
    }

    if !super::mp4::probe_mp4(temp_path).is_library_ready() {
        return Err("Remuxed recording is missing a duration-bearing MP4 movie header".into());
    }
    Ok(())
}

fn replace_video(staged_path: &Path, output_path: &Path) -> Result<(), VideoError> {
    // Stamp the workspace file, never a public path that another program can replace.
    if let Err(error) = super::storage::stamp_recording_ownership(staged_path) {
        tracing::warn!(
            recording = %staged_path.display(),
            "Saved recording without storage ownership: {error}"
        );
    }
    fs::rename(staged_path, output_path).map_err(|error| {
        VideoError::io(
            format_args!(
                "Failed to replace recording '{}' with '{}'",
                output_path.display(),
                staged_path.display()
            ),
            error,
        )
    })
}

#[derive(Default)]
struct UsableSegments {
    paths: Vec<PathBuf>,
    durations: Vec<Duration>,
    recovered_prefixes: Vec<PathBuf>,
}

fn collect_usable_segments(
    segment_workspace: &Path,
    segment_paths: &[PathBuf],
    segment_durations: &[Duration],
) -> UsableSegments {
    let mut usable = UsableSegments::default();
    for (index, segment_path) in segment_paths.iter().enumerate() {
        if !super::mp4::probe_mp4(segment_path).is_usable_segment() {
            continue;
        }
        let usable_path = match probe_segment_media(segment_path) {
            SegmentMedia::Complete => segment_path.clone(),
            SegmentMedia::Truncated {
                complete_prefix_len,
            } => {
                let prefix_path =
                    segment_workspace.join(format!("recovered_prefix_{index:04}.mp4"));
                if let Err(error) =
                    stage_segment_prefix(segment_path, &prefix_path, complete_prefix_len)
                {
                    remove_temporary_video(&prefix_path);
                    tracing::warn!(
                        segment_path = %segment_path.display(),
                        "Failed to recover the complete prefix of a truncated segment: {error}"
                    );
                    continue;
                }
                usable.recovered_prefixes.push(prefix_path.clone());
                prefix_path
            }
            SegmentMedia::Missing => continue,
        };
        usable.paths.push(usable_path);
        if let Some(duration) = segment_durations.get(index) {
            usable.durations.push(*duration);
        }
    }
    usable
}

fn stage_segment_prefix(source: &Path, prefix_path: &Path, prefix_len: u64) -> io::Result<()> {
    let mut source_prefix = fs::File::open(source)?.take(prefix_len);
    let mut prefix = fs::File::create(prefix_path)?;
    if io::copy(&mut source_prefix, &mut prefix)? != prefix_len {
        return Err(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "segment ended before the complete prefix",
        ));
    }
    Ok(())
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
        .arg("-abort_on")
        .arg("empty_output")
        .arg("-i")
        .arg(segment_path)
        .arg("-map")
        .arg("0:v:0")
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

#[cfg(test)]
fn finalize_segmented_recording(
    ffmpeg_binary_path: &Path,
    segment_workspace: &Path,
    segment_paths: &[PathBuf],
    segment_durations: &[Duration],
    output_path: &str,
) -> Result<(), String> {
    publish_segments(
        ffmpeg_binary_path,
        segment_workspace,
        segment_paths,
        segment_durations,
        Path::new(output_path),
        None,
        false,
    )
    .map(|_| ())
    .map_err(|error| error.to_string())
}

pub(super) enum Publication {
    Complete(super::storage::PublishedRecording),
    Intermediate,
    Partial(Option<super::storage::PublishedRecording>),
}

impl Publication {
    pub(super) fn is_complete(&self) -> bool {
        !matches!(self, Self::Partial(_))
    }
}

pub(super) fn publish_segments(
    ffmpeg_binary_path: &Path,
    segment_workspace: &Path,
    segment_paths: &[PathBuf],
    segment_durations: &[Duration],
    output_path: &Path,
    reservation: Option<super::storage::RecordingFileIdentity>,
    retain_parts: bool,
) -> Result<Publication, VideoError> {
    let publish = |source: &Path| {
        if let Some(identity) = reservation {
            return super::storage::publish_recording(source, output_path, identity)
                .map(Publication::Complete)
                .map_err(|error| VideoError::io("Could not publish recording", error));
        }
        replace_video(source, output_path).map(|()| Publication::Intermediate)
    };
    let result = match segment_paths {
        [segment_path]
            if !retain_parts
                && super::mp4::probe_mp4(segment_path).is_library_ready()
                && super::mp4::has_complete_segment_media(segment_path) =>
        {
            publish(segment_path).map(|video| (1, video))
        }
        _ => {
            // Publish only after recovery succeeds. A failed rename says nothing about the footage.
            let staged_path = segment_workspace.join(STAGED_RECORDING_FILE_NAME);
            let usable =
                collect_usable_segments(segment_workspace, segment_paths, segment_durations);
            let staged = stage_with_recovery(
                ffmpeg_binary_path,
                segment_workspace,
                &usable.paths,
                &usable.durations,
                &staged_path,
            );
            for prefix_path in &usable.recovered_prefixes {
                remove_temporary_video(prefix_path);
            }
            staged.and_then(|joined_segments| {
                let video = publish(&staged_path)?;
                let complete =
                    joined_segments == segment_paths.len() && usable.recovered_prefixes.is_empty();
                Ok((
                    joined_segments,
                    if complete {
                        video
                    } else {
                        Publication::Partial(match video {
                            Publication::Complete(published) => Some(published),
                            _ => None,
                        })
                    },
                ))
            })
        }
    };
    match result {
        Ok((joined_segments, Publication::Partial(published))) => {
            tracing::warn!(
                segment_workspace = %segment_workspace.display(),
                joined_segments,
                total_segments = segment_paths.len(),
                "Saved a partial recording; kept all recording segments"
            );
            Ok(Publication::Partial(published))
        }
        Ok((_, video)) => {
            if !retain_parts {
                cleanup_segment_workspace(segment_workspace);
            }
            Ok(video)
        }
        Err(error) => {
            tracing::warn!(
                segment_workspace = %segment_workspace.display(),
                "Kept recording segments after finalization failed: {error}"
            );
            Err(error)
        }
    }
}

fn stage_with_recovery(
    ffmpeg_binary_path: &Path,
    segment_workspace: &Path,
    usable_paths: &[PathBuf],
    usable_durations: &[Duration],
    staged_path: &Path,
) -> Result<usize, VideoError> {
    if usable_paths.is_empty() {
        return Err("No usable recording segments were found".into());
    }

    // Probe decodability only if joining all usable segments fails.
    let mut last_error = match stage_and_verify(
        ffmpeg_binary_path,
        segment_workspace,
        usable_paths,
        usable_durations,
        staged_path,
    ) {
        Ok(()) => return Ok(usable_paths.len()),
        Err(error) => error,
    };

    tracing::warn!("Failed to join all usable segments; trying recovery strategies: {last_error}");

    // Slow path: probe each segment for decodability, then run recovery
    let (valid_paths, valid_durations) =
        collect_decodable_segments(ffmpeg_binary_path, usable_paths, usable_durations);

    if valid_paths.is_empty() {
        return Err(last_error.with_context("No decodable recording segments were found"));
    }

    if valid_paths.len() < usable_paths.len() {
        match stage_and_verify(
            ffmpeg_binary_path,
            segment_workspace,
            &valid_paths,
            &valid_durations,
            staged_path,
        ) {
            Ok(()) => return Ok(valid_paths.len()),
            Err(error) => last_error = error,
        }
    }

    if valid_paths.len() > 2 {
        for remove_index in 1..(valid_paths.len() - 1) {
            let mut candidate_paths = valid_paths.clone();
            let mut candidate_durations = valid_durations.clone();
            let removed_segment = candidate_paths.remove(remove_index);
            if remove_index < candidate_durations.len() {
                candidate_durations.remove(remove_index);
            }

            match stage_and_verify(
                ffmpeg_binary_path,
                segment_workspace,
                &candidate_paths,
                &candidate_durations,
                staged_path,
            ) {
                Ok(()) => {
                    tracing::warn!(
                        remove_index,
                        removed_segment = %removed_segment.display(),
                        total_segments = valid_paths.len(),
                        "Recovered recording by dropping one invalid middle segment"
                    );
                    return Ok(candidate_paths.len());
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
        match stage_and_verify(
            ffmpeg_binary_path,
            segment_workspace,
            prefix_paths,
            prefix_durations,
            staged_path,
        ) {
            Ok(()) => {
                tracing::warn!(
                    prefix_len,
                    total_segments = valid_paths.len(),
                    "Recovered recording by concatenating the longest valid prefix"
                );
                return Ok(prefix_len);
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
        match stage_and_verify(
            ffmpeg_binary_path,
            segment_workspace,
            suffix_paths,
            suffix_durations,
            staged_path,
        ) {
            Ok(()) => {
                tracing::warn!(
                    suffix_start,
                    suffix_len = suffix_paths.len(),
                    total_segments = valid_paths.len(),
                    "Recovered recording by concatenating a valid suffix"
                );
                return Ok(suffix_paths.len());
            }
            Err(error) => {
                last_error = error;
            }
        }
    }

    Err(last_error.with_context(
        "Failed to finalize recording after trying full/middle-drop/prefix/suffix concat strategies. Last error"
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

fn cleanup_segment_workspace(segment_workspace: &Path) {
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

    const TEST_LIBRARY_MP4: &[u8] = b"\x00\x00\x00\x08moov\x00\x00\x00\x09mdat\x00";
    const TEST_FRAGMENTED_MP4: &[u8] = b"\x00\x00\x00\x08moof\x00\x00\x00\x09mdat\x00";

    struct TestRecordingDirectory(PathBuf);

    impl TestRecordingDirectory {
        fn new() -> Self {
            let timestamp = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
            let directory = std::env::temp_dir().join(format!(
                "floorpov's_video_test_{}_{}",
                std::process::id(),
                timestamp.as_nanos()
            ));
            fs::create_dir(&directory).unwrap();
            Self(directory)
        }

        fn new_workspace(&self) -> (PathBuf, PathBuf) {
            let output = self.0.join("capture.mp4");
            let workspace = create_segment_workspace(output.to_str().unwrap()).unwrap();
            (output, workspace)
        }
    }

    impl Drop for TestRecordingDirectory {
        fn drop(&mut self) {
            if let Err(error) = fs::remove_dir_all(&self.0) {
                eprintln!("Failed to remove test directory: {error}");
            }
        }
    }

    #[cfg(windows)]
    #[test]
    fn reserved_publication_retains_evidence_for_complete_and_partial_saves() {
        use crate::recording::{prepare_recording_storage, tests::write_library_mp4_fixture};

        for (partial, competing_output) in [(false, false), (true, false), (false, true)] {
            let directory = TestRecordingDirectory::new();
            let (output, identity, _) =
                prepare_recording_storage(&directory.0, "screen", "now", u64::MAX, 0).unwrap();
            let output = Path::new(&output);
            let workspace = create_segment_workspace(output).unwrap();
            let mut segments = vec![build_segment_output_path(&workspace, 0)];
            write_library_mp4_fixture(&segments[0], 1024);
            let original = fs::read(&segments[0]).unwrap();
            if partial {
                segments.push(build_segment_output_path(&workspace, 1));
                fs::write(&segments[1], b"damaged").unwrap();
            }
            if competing_output {
                fs::rename(output, directory.0.join("reservation.mp4")).unwrap();
                fs::write(output, b"unrelated").unwrap();
            }
            let result = publish_segments(
                Path::new("missing-ffmpeg.exe"),
                &workspace,
                &segments,
                &[],
                output,
                Some(identity),
                false,
            );
            if competing_output {
                assert!(result.is_err());
                assert_eq!(fs::read(output).unwrap(), b"unrelated");
                assert!(fs::read(&segments[0]).unwrap().starts_with(&original));
            } else if partial {
                assert!(matches!(result, Ok(Publication::Partial(Some(_)))));
                assert!(fs::read(output).unwrap().starts_with(&original));
                assert_eq!(fs::read(&segments[0]).unwrap(), original);
                assert_eq!(fs::read(&segments[1]).unwrap(), b"damaged");
            } else {
                let Publication::Complete(recording) = result.unwrap() else {
                    panic!("expected complete recording")
                };
                assert_eq!(recording.path(), output);
                assert!(!workspace.exists());
                recording.discard_short_pull();
                assert!(!output.exists());
            }
        }
    }

    #[test]
    fn finalize_segmented_recording_keeps_existing_video_when_segment_remux_fails() {
        let directory = TestRecordingDirectory::new();
        let (output, workspace) = directory.new_workspace();
        let output_path = output.to_str().unwrap();
        let segment = build_segment_output_path(&workspace, 0);
        fs::write(&segment, TEST_FRAGMENTED_MP4).unwrap();
        fs::write(&output, b"existing recording").unwrap();

        let error = finalize_segmented_recording(
            &directory.0.join("missing-ffmpeg.exe"),
            &workspace,
            std::slice::from_ref(&segment),
            &[Duration::from_secs(1)],
            output_path,
        )
        .unwrap_err();

        assert!(error.contains("Failed to start FFmpeg remux process"));
        assert_eq!(fs::read(&output).unwrap(), b"existing recording");
        assert_eq!(fs::read(&segment).unwrap(), TEST_FRAGMENTED_MP4);
        assert!(!workspace.join(STAGED_RECORDING_FILE_NAME).exists());
    }

    #[test]
    fn format_concat_entry_quotes_apostrophes_outside_the_quoted_path() {
        let path = Path::new(r"C:\Someone's Videos\.capture_segments\segment_0000.mp4");
        assert_eq!(
            format_concat_entry(path, Some(Duration::from_millis(1250))),
            "file 'C:/Someone'\\''s Videos/.capture_segments/segment_0000.mp4'\nduration 1.250000\n"
        );
    }

    #[test]
    fn finalize_segmented_recording_keeps_every_file_when_a_segment_is_filtered_out() {
        let directory = TestRecordingDirectory::new();
        let (output, workspace) = directory.new_workspace();
        let segments = [0, 1, 2].map(|index| build_segment_output_path(&workspace, index));
        let contents: [&[u8]; 3] = [b"", TEST_LIBRARY_MP4, b"a broken segment"];
        for (path, bytes) in segments.iter().zip(contents) {
            fs::write(path, bytes).unwrap();
        }

        finalize_segmented_recording(
            &directory.0.join("missing-ffmpeg.exe"),
            &workspace,
            &segments,
            &[Duration::from_secs(1); 3],
            output.to_str().unwrap(),
        )
        .unwrap();

        assert_eq!(fs::read(output).unwrap(), contents[1]);
        for (path, bytes) in segments.iter().zip(contents) {
            assert_eq!(fs::read(path).unwrap(), bytes);
        }
    }

    #[test]
    fn finalize_segmented_recording_keeps_every_file_when_joining_fails() {
        let directory = TestRecordingDirectory::new();
        let (output, workspace) = directory.new_workspace();
        let segments = [0, 1].map(|index| build_segment_output_path(&workspace, index));
        for path in &segments {
            fs::write(path, TEST_FRAGMENTED_MP4).unwrap();
        }

        assert!(finalize_segmented_recording(
            &directory.0.join("missing-ffmpeg.exe"),
            &workspace,
            &segments,
            &[Duration::from_secs(1); 2],
            output.to_str().unwrap(),
        )
        .is_err());

        assert!(!output.exists());
        assert!(!workspace.join(STAGED_RECORDING_FILE_NAME).exists());
        for path in &segments {
            assert_eq!(fs::read(path).unwrap(), TEST_FRAGMENTED_MP4);
        }
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn finalize_segmented_recording_keeps_the_verified_video_when_publish_fails() {
        use std::os::windows::fs::OpenOptionsExt;

        let directory = TestRecordingDirectory::new();
        let (output, workspace) = directory.new_workspace();
        let segments = [0, 1].map(|index| build_segment_output_path(&workspace, index));
        fs::write(&segments[0], TEST_LIBRARY_MP4).unwrap();
        fs::write(&segments[1], b"bad segment").unwrap();
        fs::write(&output, b"existing recording").unwrap();
        let destination_lock = fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&output)
            .unwrap();

        let error = finalize_segmented_recording(
            &directory.0.join("missing-ffmpeg.exe"),
            &workspace,
            &segments,
            &[Duration::from_secs(1); 2],
            output.to_str().unwrap(),
        )
        .unwrap_err();

        assert!(error.starts_with("Failed to replace recording"));
        drop(destination_lock);
        assert_eq!(fs::read(output).unwrap(), b"existing recording");
        assert_eq!(fs::read(&segments[0]).unwrap(), TEST_LIBRARY_MP4);
        assert_eq!(fs::read(&segments[1]).unwrap(), b"bad segment");
        assert_eq!(
            fs::read(workspace.join(STAGED_RECORDING_FILE_NAME)).unwrap(),
            TEST_LIBRARY_MP4
        );
    }

    #[test]
    fn finalize_segmented_recording_renames_a_sole_library_ready_segment_directly() {
        let directory = TestRecordingDirectory::new();
        let (output, workspace) = directory.new_workspace();
        let segment = build_segment_output_path(&workspace, 0);
        fs::write(&segment, TEST_LIBRARY_MP4).unwrap();
        // Force staging to fail if finalization tries to copy the ready segment.
        fs::create_dir(workspace.join(STAGED_RECORDING_FILE_NAME)).unwrap();

        finalize_segmented_recording(
            &directory.0.join("missing-ffmpeg.exe"),
            &workspace,
            &[segment],
            &[Duration::from_secs(1)],
            output.to_str().unwrap(),
        )
        .unwrap();

        assert_eq!(fs::read(output).unwrap(), TEST_LIBRARY_MP4);
        assert!(!workspace.exists());
    }

    fn pinned() -> &'static Path {
        Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/bin/ffmpeg.exe"))
    }

    fn write_ffmpeg_segment(path: &Path) {
        write_ffmpeg_segment_for_seconds(path, "1");
    }

    fn write_ffmpeg_segment_for_seconds(path: &Path, seconds: &str) {
        let status = Command::new(pinned())
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-y",
                "-f",
                "lavfi",
                "-i",
                "color=s=32x32:r=10",
                "-t",
                seconds,
                "-c:v",
                "mpeg4",
                "-g",
                "10",
                "-movflags",
                super::super::mp4::RECORDING_MOVFLAGS,
            ])
            .arg(path)
            .status()
            .unwrap();
        assert!(status.success());
    }

    fn count_video_frames(output: &Path) -> usize {
        let frame_checksums = Command::new(pinned())
            .args(["-hide_banner", "-loglevel", "error", "-xerror", "-i"])
            .arg(output)
            .args(["-fps_mode", "passthrough", "-f", "framecrc", "-"])
            .output()
            .unwrap();
        assert!(frame_checksums.status.success());
        String::from_utf8_lossy(&frame_checksums.stdout)
            .lines()
            .filter(|line| line.starts_with("0,"))
            .count()
    }

    #[test]
    #[ignore = "requires pinned FFmpeg"]
    fn finalize_segmented_recording_joins_paths_with_apostrophes_in_ffmpeg() {
        let directory = TestRecordingDirectory::new();
        let (output, workspace) = directory.new_workspace();
        let segments = [0, 1].map(|index| build_segment_output_path(&workspace, index));
        for segment in &segments {
            write_ffmpeg_segment(segment);
        }

        finalize_segmented_recording(
            pinned(),
            &workspace,
            &segments,
            &[Duration::from_secs(1); 2],
            output.to_str().unwrap(),
        )
        .unwrap();

        assert_eq!(count_video_frames(&output), 20);
        assert_eq!(
            super::super::storage::owned_recording_metadata(&output)
                .unwrap()
                .is_some(),
            cfg!(windows)
        );
        assert!(!workspace.exists());
    }

    #[test]
    #[ignore = "requires pinned FFmpeg"]
    fn remux_stamps_the_candidate_without_marking_an_existing_public_video() {
        let directory = TestRecordingDirectory::new();
        let (output, expected, _) = floorpov_storage::quota::prepare_recording_storage(
            &directory.0,
            "screen",
            "20260908_151832",
            u64::MAX,
            0,
        )
        .unwrap();
        let output = std::path::PathBuf::from(output);
        write_ffmpeg_segment(&output);
        let captured = fs::File::open(&output).unwrap();
        super::remux_to_library_mp4(pinned(), &output, Some(expected)).unwrap();
        assert_eq!(
            super::super::storage::owned_recording_metadata(&output)
                .unwrap()
                .is_some(),
            cfg!(windows)
        );

        let replacement = directory.0.join("replacement.mp4");
        write_ffmpeg_segment(&replacement);
        fs::rename(replacement, &output).unwrap();
        let contents = fs::read(&output).unwrap();
        assert!(super::super::mp4::probe_mp4(&output).has_media_fragment());
        let error = super::remux_to_library_mp4(pinned(), &output, Some(expected)).unwrap_err();
        assert!(error.to_string().contains("replaced before finalization"));
        assert_eq!(fs::read(&output).unwrap(), contents);
        assert!(super::super::storage::owned_recording_metadata(&output)
            .unwrap()
            .is_none());
        drop(captured);
    }

    #[test]
    #[ignore = "requires pinned FFmpeg"]
    fn finalize_segmented_recording_keeps_a_fragment_truncated_before_mdat() {
        let directory = TestRecordingDirectory::new();
        let (output, workspace) = directory.new_workspace();
        let segments = [0, 1].map(|index| build_segment_output_path(&workspace, index));
        write_ffmpeg_segment(&segments[0]);
        let healthy = fs::read(&segments[0]).unwrap();
        let moof_end = healthy
            .windows(4)
            .position(|bytes| bytes == b"moof")
            .unwrap()
            + 4;
        let truncated = &healthy[..moof_end];
        fs::write(&segments[1], truncated).unwrap();
        assert!(super::super::mp4::probe_mp4(&segments[1]).is_usable_segment());

        assert!(!publish_segments(
            pinned(),
            &workspace,
            &segments,
            &[Duration::from_secs(1); 2],
            &output,
            None,
            false
        )
        .unwrap()
        .is_complete());

        assert_eq!(count_video_frames(&output), 10);
        assert_eq!(fs::read(&segments[0]).unwrap(), healthy);
        assert_eq!(fs::read(&segments[1]).unwrap(), truncated);
    }

    #[test]
    #[ignore = "requires pinned FFmpeg"]
    fn finalize_segmented_recording_recovers_a_complete_fragment_before_a_torn_tail() {
        for include_complete_segment in [false, true] {
            let directory = TestRecordingDirectory::new();
            let (output, workspace) = directory.new_workspace();
            let torn_segment = build_segment_output_path(&workspace, 0);
            write_ffmpeg_segment_for_seconds(&torn_segment, "2");
            let bytes = fs::read(&torn_segment).unwrap();
            let second_mdat = bytes
                .windows(4)
                .enumerate()
                .filter(|(_, header)| *header == b"mdat")
                .nth(1)
                .unwrap()
                .0;
            // Leave the second `mdat` header and only its first payload byte on disk.
            let truncated = &bytes[..second_mdat + 5];
            fs::write(&torn_segment, truncated).unwrap();

            let mut segments = vec![torn_segment.clone()];
            let mut durations = vec![Duration::from_secs(2)];
            let mut expected_frames = 10;
            if include_complete_segment {
                let complete_segment = build_segment_output_path(&workspace, 1);
                write_ffmpeg_segment(&complete_segment);
                segments.push(complete_segment);
                durations.push(Duration::from_secs(1));
                expected_frames += 10;
            }
            let originals: Vec<_> = segments
                .iter()
                .map(|path| fs::read(path).unwrap())
                .collect();

            assert!(!publish_segments(
                pinned(),
                &workspace,
                &segments,
                &durations,
                &output,
                None,
                false
            )
            .unwrap()
            .is_complete());

            assert_eq!(count_video_frames(&output), expected_frames);
            assert!(workspace.is_dir());
            for (segment, original) in segments.iter().zip(originals) {
                assert_eq!(fs::read(segment).unwrap(), original);
            }
        }
    }

    #[test]
    #[ignore = "requires pinned FFmpeg"]
    fn finalize_segmented_recording_recovers_a_prefix_without_removing_inputs() {
        let directory = TestRecordingDirectory::new();
        let (output, workspace) = directory.new_workspace();
        let segments = [0, 1].map(|index| build_segment_output_path(&workspace, index));
        write_ffmpeg_segment(&segments[0]);
        // Satisfies the header probes but lacks the initialization data FFmpeg needs.
        fs::write(&segments[1], TEST_FRAGMENTED_MP4).unwrap();
        let first_segment = fs::read(&segments[0]).unwrap();

        assert!(!publish_segments(
            pinned(),
            &workspace,
            &segments,
            &[Duration::from_secs(1); 2],
            &output,
            None,
            false
        )
        .unwrap()
        .is_complete());

        assert!(super::super::mp4::probe_mp4(&output).is_library_ready());
        assert_eq!(fs::read(&segments[0]).unwrap(), first_segment);
        assert_eq!(fs::read(&segments[1]).unwrap(), TEST_FRAGMENTED_MP4);
    }

    fn check_audio_cuts(direct: bool) {
        let directory = TestRecordingDirectory::new();
        let (output, workspace) = directory.new_workspace();
        let paths = [0, 1, 2].map(|index| build_segment_output_path(&workspace, index));
        for (index, path) in paths.iter().enumerate() {
            let mut command = Command::new(pinned());
            command.args(["-v", "error"]);
            if direct {
                command.args([
                    "-init_hw_device",
                    "d3d11va=gpu:0",
                    "-filter_hw_device",
                    "gpu",
                ]);
            }
            let color = if index == 1 { "black" } else { "red" };
            command.args([
                "-f",
                "lavfi",
                "-i",
                &format!("color={color}:s=1920x1080:r=60,format=bgra"),
                "-f",
                "lavfi",
                "-i",
                "anullsrc=r=48000:cl=stereo",
                "-t",
                "2",
                "-vf",
                if direct { "hwupload" } else { "format=yuv420p" },
                "-c:v",
                if direct { "h264_nvenc" } else { "libx264" },
                "-preset",
                if direct { "p3" } else { "superfast" },
                "-c:a",
                "aac",
                "-b:a",
                "192k",
                "-movflags",
                super::super::mp4::RECORDING_MOVFLAGS,
            ]);
            assert!(command.arg(path).status().unwrap().success());
        }
        let exact = [Duration::from_secs(2); 3];
        let list = write_concat_file(&workspace, &paths, &exact).unwrap();
        let control = Command::new(pinned())
            .args([
                "-v", "warning", "-xerror", "-f", "concat", "-safe", "0", "-i",
            ])
            .arg(list)
            .args(["-c", "copy"])
            .arg(workspace.join("control.mp4"))
            .output()
            .unwrap();
        assert!(!control.status.success());
        assert!(String::from_utf8_lossy(&control.stderr)
            .to_lowercase()
            .contains("non-monotonic"));
        let (intervals, counts) =
            super::super::packets::boundaries(pinned(), &paths, &exact).unwrap();
        println!("direct={direct}, intervals={intervals:?}, packets={counts:?}");
        assert!(intervals
            .iter()
            .all(|interval| *interval > exact[0] && *interval < Duration::from_millis(2050)));
        assert!(
            publish_segments(pinned(), &workspace, &paths, &exact, &output, None, false)
                .unwrap()
                .is_complete()
        );
        assert_eq!(count_video_frames(&output), 360);
        let decoded = Command::new(pinned())
            .args(["-v", "error", "-xerror", "-i"])
            .arg(output)
            .args([
                "-vf",
                "scale=1:1",
                "-fps_mode",
                "passthrough",
                "-pix_fmt",
                "rgb24",
                "-f",
                "rawvideo",
                "-",
            ])
            .output()
            .unwrap();
        assert!(decoded.status.success());
        for (index, pixel) in decoded.stdout.as_chunks::<3>().0.iter().enumerate() {
            assert!(pixel[1] < 12 && pixel[2] < 12);
            assert!(if (120..240).contains(&index) {
                pixel[0] < 12
            } else {
                pixel[0] > 235
            });
        }
    }

    #[test]
    #[ignore = "requires pinned FFmpeg"]
    fn measured_aac_boundaries_preserve_1080p60_cuts() {
        check_audio_cuts(false);
    }

    #[test]
    #[ignore = "requires pinned FFmpeg and NVIDIA D3D11/NVENC"]
    fn measured_aac_boundaries_preserve_direct_1080p60_cuts() {
        check_audio_cuts(true);
    }
}
