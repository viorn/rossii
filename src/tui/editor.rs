//! External editor support for composing a prompt (`$VISUAL` / `$EDITOR`).

use std::fs;
use std::path::Path;
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

/// The editor command from its two environment variables.
pub fn external_editor_command_from(visual: Option<&str>, editor: Option<&str>) -> String {
    visual
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .or_else(|| editor.map(str::trim).filter(|value| !value.is_empty()))
        .unwrap_or("vi")
        .to_string()
}

/// `$VISUAL`, then `$EDITOR`, then `vi`.
pub fn external_editor_command() -> String {
    let visual = std::env::var("VISUAL").ok();
    let editor = std::env::var("EDITOR").ok();
    external_editor_command_from(visual.as_deref(), editor.as_deref())
}

/// What the editor left behind and how it exited.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditorOutcome {
    pub exit_code: i32,
    pub text: String,
}

fn temp_buffer_path() -> std::path::PathBuf {
    let dir = std::env::temp_dir();
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    dir.join(format!("rossii-edit-{}-{stamp}.md", std::process::id()))
}

/// Put `draft` in a temporary markdown buffer, run the editor on it through
/// the shell, read the result back and remove the buffer.
pub fn run_external_editor(
    draft: &str,
    command: &str,
) -> Result<EditorOutcome, String> {
    let path = temp_buffer_path();
    fs::write(&path, draft).map_err(|err| format!("cannot write the editor buffer: {err}"))?;
    let result = (|| -> Result<EditorOutcome, String> {
        let shell = std::env::var("SHELL")
            .ok()
            .filter(|value| !value.trim().is_empty())
            .unwrap_or_else(|| "/bin/sh".to_string());
        let status = Command::new(&shell)
            .arg("-c")
            .arg(format!("{command} \"$1\""))
            .arg("rossii-edit")
            .arg(&path)
            .status()
            .map_err(|err| format!("cannot run editor \"{command}\": {err}"))?;
        let exit_code = status.code().unwrap_or(-1);
        let text = fs::read_to_string(&path)
            .unwrap_or_default()
            .trim()
            .to_string();
        Ok(EditorOutcome { exit_code, text })
    })();
    let _ = fs::remove_file(Path::new(&path));
    result
}
