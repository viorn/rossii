//! Tests for the external editor helper (`src/tui/editor.rs`).

use std::os::unix::fs::PermissionsExt;

use rossii::tui::editor::{external_editor_command_from, run_external_editor};

#[test]
fn editor_command_prefers_visual_then_editor_then_vi() {
    assert_eq!(external_editor_command_from(Some("nano -w"), Some("vim")), "nano -w");
    assert_eq!(external_editor_command_from(Some("  "), Some("vim")), "vim");
    assert_eq!(external_editor_command_from(None, None), "vi");
}

#[test]
fn run_external_editor_roundtrips_the_draft() {
    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("editor.sh");
    std::fs::write(&script, "#!/bin/sh\nprintf 'middle text' >> \"$1\"\n").unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    let result = run_external_editor("draft: ", script.to_str().unwrap()).unwrap();
    assert_eq!(result.exit_code, 0);
    assert_eq!(result.text, "draft: middle text");
}

#[test]
fn run_external_editor_reports_nonzero_exit() {
    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("fail.sh");
    std::fs::write(&script, "#!/bin/sh\nexit 3\n").unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    let result = run_external_editor("", script.to_str().unwrap()).unwrap();
    assert_eq!(result.exit_code, 3);
    assert_eq!(result.text, "");
}
