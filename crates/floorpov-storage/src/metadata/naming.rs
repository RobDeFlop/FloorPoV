use super::*;

const LIBRARY_ZONE_SLUG_MAX_CHARS: usize = 48;

pub fn rename_finalized_recording_if_named(
    output_path: &str,
    fallback_timestamp: impl FnOnce() -> String,
) -> String {
    rename_for_library(Path::new(output_path), fallback_timestamp)
        .0
        .to_string_lossy()
        .into_owned()
}

pub(crate) fn rename_for_library(
    output_path: &Path,
    fallback_timestamp: impl FnOnce() -> String,
) -> (PathBuf, bool) {
    match try_rename_finalized_recording(output_path, fallback_timestamp) {
        Ok(Some(renamed)) => renamed,
        Ok(None) => (output_path.to_owned(), true),
        Err(error) => {
            tracing::warn!(output_path = %output_path.display(), "Failed to rename recording from combat metadata: {error}");
            (output_path.to_owned(), false)
        }
    }
}

fn try_rename_finalized_recording(
    output_path: &Path,
    fallback_timestamp: impl FnOnce() -> String,
) -> Result<Option<(PathBuf, bool)>, String> {
    let mut metadata_update = lock_recording_metadata_update()?;
    if !output_path.exists() {
        return Ok(None);
    }

    let Some(metadata) = read_recording_metadata(output_path)? else {
        return Ok(None);
    };

    let Some(key_level) = metadata.key_level else {
        return Ok(None);
    };
    let Some(zone_name) = metadata.library_zone_name() else {
        return Ok(None);
    };

    let timestamp_label =
        timestamp_label_from_recording_path(output_path).unwrap_or_else(fallback_timestamp);
    let Some(stem) = library_filename_stem(&zone_name, key_level, &timestamp_label) else {
        return Ok(None);
    };

    let parent_directory = output_path.parent().ok_or_else(|| {
        format!(
            "Recording path '{}' has no parent directory",
            output_path.display()
        )
    })?;
    let target_path = unique_library_path(parent_directory, output_path, &stem);
    if target_path == output_path {
        return Ok(None);
    }

    let recorded_file = File::open(output_path).ok();
    std::fs::rename(output_path, &target_path).map_err(|error| {
        format!(
            "Failed to rename recording '{}' to '{}': {error}",
            output_path.display(),
            target_path.display()
        )
    })?;

    let mut metadata_ok = false;
    let source_sidecar = metadata_sidecar_path(output_path);
    let target_sidecar = metadata_sidecar_path(&target_path);
    if source_sidecar.exists() {
        match std::fs::rename(&source_sidecar, &target_sidecar) {
            Ok(()) => {
                metadata_ok = true;
                if let Some(identity) = recorded_file
                    .as_ref()
                    .and_then(|file| crate::file::recording_file_identity(file).ok())
                {
                    metadata_update.record_rename(output_path, &target_path, identity);
                }
            }
            Err(error) => tracing::warn!(
                source = %source_sidecar.display(),
                target = %target_sidecar.display(),
                "Failed to rename recording metadata sidecar after library rename: {error}"
            ),
        }
    }

    if let Ok(Some(mut renamed_metadata)) = read_recording_metadata(&target_path) {
        if let Some(file_name) = target_path.file_name().and_then(|value| value.to_str()) {
            renamed_metadata.recording_file = file_name.to_string();
            if let Err(error) = write_recording_metadata(&target_path, &renamed_metadata) {
                metadata_ok = false;
                tracing::warn!(
                    target = %target_path.display(),
                    "Failed to update recording_file after library rename: {error}"
                );
            }
        }
    } else {
        metadata_ok = false;
    }

    Ok(Some((target_path, metadata_ok)))
}

fn unique_library_path(parent_directory: &Path, current_path: &Path, stem: &str) -> PathBuf {
    let first_candidate = parent_directory.join(format!("{stem}.mp4"));
    if !first_candidate.exists() || first_candidate == current_path {
        return first_candidate;
    }

    for index in 2..100 {
        let candidate = parent_directory.join(format!("{stem}-{index}.mp4"));
        if !candidate.exists() {
            return candidate;
        }
    }

    parent_directory.join(format!(
        "{stem}-{}.mp4",
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_millis())
            .unwrap_or(0)
    ))
}

fn timestamp_label_from_recording_path(path: &Path) -> Option<String> {
    path.file_stem()
        .and_then(|value| value.to_str())
        .and_then(timestamp_label_from_stem)
}

pub(super) fn timestamp_label_from_stem(stem: &str) -> Option<String> {
    let date_start = stem.len().checked_sub(15)?;
    let date = stem.get(date_start..date_start + 8)?;
    let separator = stem.as_bytes().get(date_start + 8)?;
    let time = stem.get(date_start + 9..)?;
    if *separator != b'_'
        || !date.chars().all(|character| character.is_ascii_digit())
        || time.len() < 4
        || !time
            .chars()
            .take(4)
            .all(|character| character.is_ascii_digit())
    {
        return None;
    }

    Some(format!("{date}-{}", &time[..4]))
}

pub(super) fn library_filename_stem(
    zone_name: &str,
    key_level: u32,
    timestamp_label: &str,
) -> Option<String> {
    let slug = slugify_library_name(zone_name);
    if slug.is_empty() {
        return None;
    }

    Some(format!("{slug}-{key_level}-{timestamp_label}"))
}

pub(super) fn slugify_library_name(input: &str) -> String {
    let mut slug = String::new();
    let mut last_was_hyphen = false;

    for character in input.chars() {
        if character.is_ascii_alphanumeric() {
            slug.push(character.to_ascii_lowercase());
            last_was_hyphen = false;
            continue;
        }

        if !last_was_hyphen && !slug.is_empty() {
            slug.push('-');
            last_was_hyphen = true;
        }
    }

    let trimmed = slug.trim_end_matches('-').to_string();
    trimmed.chars().take(LIBRARY_ZONE_SLUG_MAX_CHARS).collect()
}
