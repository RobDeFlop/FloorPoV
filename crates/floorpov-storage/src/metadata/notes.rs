use super::*;

const MAX_NOTE_TEXT_CHARS: usize = 2000;

fn require_mp4_recording_path(recording_path: &Path) -> Result<(), String> {
    if recording_path.extension().and_then(|value| value.to_str()) != Some("mp4") {
        return Err("Only .mp4 recordings are supported".to_string());
    }

    if !recording_path.is_file() {
        return Err("Recording file does not exist".to_string());
    }

    Ok(())
}

pub(super) fn normalize_note_text(text: &str) -> Result<String, String> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Err("Note text cannot be empty".to_string());
    }

    if trimmed.chars().count() > MAX_NOTE_TEXT_CHARS {
        return Err(format!(
            "Note text cannot exceed {MAX_NOTE_TEXT_CHARS} characters"
        ));
    }

    Ok(trimmed.to_string())
}

fn generate_note_id() -> String {
    let timestamp_nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    format!("note-{timestamp_nanos}")
}

fn normalize_note_id(note_id: Option<String>) -> Result<String, String> {
    let Some(note_id) = note_id else {
        return Ok(generate_note_id());
    };

    let trimmed = note_id.trim();
    if trimmed.is_empty() {
        return Ok(generate_note_id());
    }

    if trimmed.len() > 80 {
        return Err("Note id is too long".to_string());
    }

    if !trimmed
        .chars()
        .all(|character| character.is_ascii_alphanumeric() || character == '-' || character == '_')
    {
        return Err("Note id contains invalid characters".to_string());
    }

    Ok(trimmed.to_string())
}

fn sort_notes_by_timestamp(notes: &mut [RecordingNoteMetadata]) {
    notes.sort_by(|left, right| {
        left.timestamp_seconds
            .partial_cmp(&right.timestamp_seconds)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| left.id.cmp(&right.id))
    });
}

pub fn upsert_recording_note(
    recording_path: &Path,
    note_id: Option<String>,
    timestamp_seconds: f64,
    text: &str,
) -> Result<RecordingNoteMetadata, String> {
    if !timestamp_seconds.is_finite() || timestamp_seconds < 0.0 {
        return Err("Note timestamp must be a finite non-negative number".to_string());
    }

    let normalized_text = normalize_note_text(text)?;
    let _metadata_update = lock_recording_metadata_update()?;
    require_mp4_recording_path(recording_path)?;
    let normalized_id = normalize_note_id(note_id)?;
    let mut metadata = read_recording_metadata(recording_path)?
        .unwrap_or_else(|| RecordingMetadata::new(recording_path));

    let saved_note = if let Some(existing_note) = metadata
        .notes
        .iter_mut()
        .find(|note| note.id == normalized_id)
    {
        existing_note.timestamp_seconds = timestamp_seconds;
        existing_note.text = normalized_text;
        existing_note.clone()
    } else {
        let created_note = RecordingNoteMetadata {
            id: normalized_id,
            timestamp_seconds,
            text: normalized_text,
        };
        metadata.notes.push(created_note.clone());
        created_note
    };

    sort_notes_by_timestamp(&mut metadata.notes);
    write_recording_metadata(recording_path, &metadata)?;
    Ok(saved_note)
}

pub fn delete_recording_note(recording_path: &Path, note_id: &str) -> Result<(), String> {
    let trimmed_id = note_id.trim();
    if trimmed_id.is_empty() {
        return Err("Note id cannot be empty".to_string());
    }

    let _metadata_update = lock_recording_metadata_update()?;
    require_mp4_recording_path(recording_path)?;
    let mut metadata = read_recording_metadata(recording_path)?
        .ok_or_else(|| "Recording metadata does not exist".to_string())?;
    let Some(note_index) = metadata.notes.iter().position(|note| note.id == trimmed_id) else {
        return Err("Note not found".to_string());
    };

    metadata.notes.remove(note_index);
    write_recording_metadata(recording_path, &metadata)?;
    Ok(())
}
