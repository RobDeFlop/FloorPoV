use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

#[cfg(target_os = "windows")]
use std::os::windows::process::CommandExt;

use tauri::path::BaseDirectory;
use tauri::{AppHandle, Manager};

use crate::wcl_upload::constants::{
    CREATE_NO_WINDOW, NODE_RESOURCE_PATH_WINDOWS_X64, PARSER_HARNESS_RESOURCE_PATH,
};
use crate::wcl_upload::error::UploadError;

pub(crate) fn resolve_parser_harness_path(app_handle: &AppHandle) -> Result<PathBuf, UploadError> {
    let mut candidates: Vec<PathBuf> = Vec::new();

    if let Ok(resource_path) = app_handle
        .path()
        .resolve(PARSER_HARNESS_RESOURCE_PATH, BaseDirectory::Resource)
    {
        candidates.push(resource_path);
    }

    let manifest_candidate = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("bin")
        .join("parser-harness.cjs");
    candidates.push(manifest_candidate.clone());
    candidates.push(
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("bin")
            .join("parser-harness.js"),
    );

    if let Ok(current_executable) = std::env::current_exe() {
        if let Some(executable_directory) = current_executable.parent() {
            candidates.push(executable_directory.join("parser-harness.js"));
            candidates.push(executable_directory.join("parser-harness.cjs"));
            candidates.push(
                executable_directory
                    .join("resources")
                    .join("bin")
                    .join("parser-harness.js"),
            );
            candidates.push(
                executable_directory
                    .join("resources")
                    .join("bin")
                    .join("parser-harness.cjs"),
            );
        }
    }

    if let Some(found_path) = candidates.into_iter().find(|candidate| {
        candidate
            .file_name()
            .and_then(|name| name.to_str())
            .map(|name| {
                (name.eq_ignore_ascii_case("parser-harness.cjs")
                    || name.eq_ignore_ascii_case("parser-harness.js"))
                    && candidate.is_file()
            })
            .unwrap_or(false)
    }) {
        return found_path.canonicalize().map_err(|error| {
            UploadError::Message(format!(
                "Failed to canonicalize parser harness path '{}': {error}",
                found_path.display()
            ))
        });
    }

    Err(UploadError::Message(format!(
        "Parser harness was not found. Expected '{}'.",
        manifest_candidate.display()
    )))
}

pub(crate) fn resolve_node_binary_path(app_handle: &AppHandle) -> Result<PathBuf, UploadError> {
    let mut candidates: Vec<PathBuf> = Vec::new();

    if let Ok(resource_path) = app_handle
        .path()
        .resolve(NODE_RESOURCE_PATH_WINDOWS_X64, BaseDirectory::Resource)
    {
        candidates.push(resource_path);
    }

    let manifest_candidate = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("bin")
        .join("node")
        .join("win-x64")
        .join("node.exe");
    candidates.push(manifest_candidate.clone());

    if let Ok(current_executable) = std::env::current_exe() {
        if let Some(executable_directory) = current_executable.parent() {
            candidates.push(executable_directory.join("node.exe"));
            candidates.push(
                executable_directory
                    .join("resources")
                    .join("bin")
                    .join("node")
                    .join("win-x64")
                    .join("node.exe"),
            );
        }
    }

    if let Some(found_path) = candidates.into_iter().find(|candidate| candidate.is_file()) {
        return found_path.canonicalize().map_err(|error| {
            UploadError::Message(format!(
                "Failed to canonicalize bundled Node path '{}': {error}",
                found_path.display()
            ))
        });
    }

    Err(UploadError::Message(format!(
        "Bundled Node runtime was not found. Expected '{}'.",
        manifest_candidate.display()
    )))
}

pub(crate) fn node_runtime_command(node_binary_path: &Path) -> Command {
    let mut command = Command::new(node_binary_path);
    // Do not inherit Node runtime options or unrelated app environment variables.
    command.env_clear();
    #[cfg(target_os = "windows")]
    {
        // Node needs SystemRoot to initialize on Windows.
        if let Some(system_root) = std::env::var_os("SystemRoot") {
            command.env("SystemRoot", system_root);
        }
        command.creation_flags(CREATE_NO_WINDOW);
    }
    command
}

pub(crate) fn check_node_runtime(node_binary_path: &Path) -> Result<(), UploadError> {
    let mut command = node_runtime_command(node_binary_path);
    command.arg("--version");
    command.stdout(Stdio::piped());
    command.stderr(Stdio::piped());

    let output = command.output().map_err(|error| {
        UploadError::Message(format!(
            "Bundled Node runtime failed to start. Ensure node runtime exists at '{}'. Details: {error}",
            node_binary_path.display()
        ))
    })?;

    if !output.status.success() {
        let stderr_text = String::from_utf8_lossy(&output.stderr).trim().to_string();
        if stderr_text.is_empty() {
            return Err(UploadError::Message(
                "Failed to run bundled 'node --version'.".to_string(),
            ));
        }

        return Err(UploadError::Message(format!(
            "Failed to run bundled 'node --version'. Details: {stderr_text}"
        )));
    }

    let stdout_text = String::from_utf8_lossy(&output.stdout).trim().to_string();
    let version_text = if stdout_text.is_empty() {
        String::from_utf8_lossy(&output.stderr).trim().to_string()
    } else {
        stdout_text
    };

    validate_node_version(&version_text)
}

fn validate_node_version(version_text: &str) -> Result<(), UploadError> {
    let version = parse_node_version(version_text).ok_or_else(|| {
        UploadError::Message(format!(
            "Could not parse bundled Node.js version '{version_text}'."
        ))
    })?;

    // Node 24.2 added implicit read access to the script entrypoint in permission mode.
    if version < (24, 2, 0) {
        return Err(UploadError::Message(format!(
            "Node.js 24.2.0 or later is required to run the parser in permission mode. Bundled runtime reports '{version_text}'."
        )));
    }

    Ok(())
}

fn parse_node_version(version_text: &str) -> Option<(u32, u32, u32)> {
    let mut components = version_text.strip_prefix('v')?.split('.');
    let major = components.next()?.parse().ok()?;
    let minor = components.next()?.parse().ok()?;
    let patch = components.next()?.parse().ok()?;
    components.next().is_none().then_some((major, minor, patch))
}

#[cfg(test)]
mod tests {
    use super::validate_node_version;

    #[test]
    fn validate_node_version_requires_permission_mode_with_implicit_entrypoint_reads() {
        for version in ["v18.0.0", "v22.13.0", "v24.1.9", "v24", "v24.2.0-pre"] {
            assert!(validate_node_version(version).is_err(), "{version}");
        }
        for version in ["v24.2.0", "v24.15.0", "v25.0.0"] {
            assert!(validate_node_version(version).is_ok(), "{version}");
        }
    }
}
