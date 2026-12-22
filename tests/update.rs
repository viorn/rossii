//! `rossii update` — pure helpers and CLI dispatch (port of the TS
//! `src/update.ts` + `scripts/update-test.ts`).

use std::path::PathBuf;
use std::process::Command;

use rossii::update::{
    ParseArgs, UpdateOptions, asset_name, compare_versions, normalize_tag, parse_args,
    parse_checksum, parse_version, release_platform, resolve_install_target,
};

#[test]
fn parse_version_understands_tags_releases_and_prereleases() {
    assert_eq!(
        parse_version("3.5.2").map(|v| (v.core, v.pre)),
        Some(([3, 5, 2], None))
    );
    assert_eq!(
        parse_version("v3.5.2").map(|v| (v.core, v.pre)),
        Some(([3, 5, 2], None))
    );
    assert_eq!(
        parse_version("v3.5.2-rc.1").map(|v| (v.core, v.pre)),
        Some(([3, 5, 2], Some("rc.1".into())))
    );
    assert!(parse_version("3.5").is_none());
    assert!(parse_version("vNext").is_none());
    assert!(parse_version("").is_none());
}

#[test]
fn compare_versions_orders_releases_and_prereleases() {
    assert!(compare_versions("3.5.2", "3.5.1") > 0);
    assert!(compare_versions("3.5.1", "3.5.2") < 0);
    assert_eq!(compare_versions("3.5.2", "v3.5.2"), 0);
    assert!(compare_versions("3.10.0", "3.9.9") > 0, "numeric, not string order");
    assert!(
        compare_versions("3.5.2", "3.5.2-rc.1") > 0,
        "a release beats its prerelease"
    );
    assert!(compare_versions("3.5.2-rc.1", "3.5.2-rc.2") < 0);
}

#[test]
fn normalize_tag_adds_the_v_prefix_once() {
    assert_eq!(normalize_tag("3.5.2"), "v3.5.2");
    assert_eq!(normalize_tag("v3.5.2"), "v3.5.2");
    assert_eq!(normalize_tag(" 3.5.2 "), "v3.5.2");
}

#[test]
fn asset_name_matches_the_release_naming() {
    assert_eq!(asset_name("3.5.2", "linux", "x86_64"), "rossii-3.5.2-linux-x86_64");
}

#[test]
fn parse_checksum_reads_the_first_hash_of_a_sha256_file() {
    let hash = "7826ec0265883033985d755a5395cfae2dc65acd86a0ddcd0c1d12811d5494c9";
    assert_eq!(
        parse_checksum(&format!("{hash}  rossii-3.5.2-linux-x86_64\n")),
        Some(hash.to_string())
    );
    assert_eq!(
        parse_checksum(&format!("  {} *rossii", hash.to_uppercase())),
        Some(hash.to_string()),
        "lowercased"
    );
    assert_eq!(parse_checksum("not a checksum"), None);
    assert_eq!(parse_checksum(""), None);
}

#[test]
fn resolve_install_target_replaces_a_rossii_binary_else_uses_local_bin() {
    let home = "/home/tester";
    assert_eq!(
        resolve_install_target(Some("/opt/bin"), "/usr/local/bin/rossii", home),
        PathBuf::from("/opt/bin/rossii"),
        "--dir wins"
    );
    assert_eq!(
        resolve_install_target(None, "/usr/local/bin/rossii", home),
        PathBuf::from("/usr/local/bin/rossii"),
        "a standalone binary updates itself"
    );
    assert_eq!(
        resolve_install_target(None, "/home/tester/.bun/bin/bun", home),
        PathBuf::from("/home/tester/.local/bin/rossii"),
        "running from source installs to the conventional place"
    );
    assert_eq!(
        resolve_install_target(None, "/home/tester/bin/rossii-3.5.1-linux-x86_64", home),
        PathBuf::from("/home/tester/.local/bin/rossii"),
        "a renamed release file does not overwrite itself"
    );
}

#[test]
fn release_platform_knows_what_is_actually_published() {
    assert_eq!(release_platform("linux", "x64"), Some(("linux", "x86_64")));
    assert_eq!(release_platform("linux", "x86_64"), Some(("linux", "x86_64")));
    assert_eq!(release_platform("linux", "arm64"), None);
    assert_eq!(release_platform("darwin", "x64"), None);
}

#[test]
fn parse_args_reads_every_flag_and_rejects_unknown_options() {
    match parse_args(&[
        "--check".into(),
        "--prerelease".into(),
        "--force".into(),
        "--no-checksum".into(),
        "--version".into(),
        "v3.5.2".into(),
        "--dir=/tmp/bin".into(),
    ]) {
        ParseArgs::Options(opts) => assert_eq!(
            opts,
            UpdateOptions {
                check: true,
                pre: true,
                force: true,
                no_checksum: true,
                version: Some("v3.5.2".into()),
                dir: Some("/tmp/bin".into()),
            }
        ),
        other => panic!("expected options, got {other:?}"),
    }
    assert!(matches!(parse_args(&["-h".into()]), ParseArgs::Help));
    assert!(matches!(parse_args(&["--help".into()]), ParseArgs::Help));
    assert!(matches!(parse_args(&["--nope".into()]), ParseArgs::Invalid(_)));
    assert!(matches!(parse_args(&["--version".into()]), ParseArgs::Invalid(_)));
    assert!(matches!(parse_args(&["-d".into()]), ParseArgs::Invalid(_)));
}

#[test]
fn update_help_runs_without_a_tty_or_network() {
    let output = Command::new(env!("CARGO_BIN_EXE_rossii"))
        .args(["update", "--help"])
        .output()
        .expect("run rossii update --help");
    assert!(output.status.success(), "exit status: {:?}", output.status);
    let stdout = String::from_utf8_lossy(&output.stdout);
    for needle in [
        "Usage:",
        "rossii update [options]",
        "--check",
        "--pre",
        "--version",
        "--dir",
        "--force",
        "--no-checksum",
        "--help",
        "ROSSII_INSTALL_DIR",
        "ROSSII_REPO",
        "GITHUB_TOKEN",
    ] {
        assert!(stdout.contains(needle), "missing {needle:?} in:\n{stdout}");
    }
}

#[test]
fn update_rejects_unknown_option_with_exit_code_one() {
    let output = Command::new(env!("CARGO_BIN_EXE_rossii"))
        .args(["update", "--definitely-not-an-option"])
        .output()
        .expect("run rossii update --bad");
    assert_eq!(output.status.code(), Some(1));
    let combined = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(combined.contains("unknown option"), "output:\n{combined}");
}
