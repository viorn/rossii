//! `rossii update` — check GitHub releases and replace the installed binary.
//!
//! Port of `src/update.ts` from the TS tree. Mirrors install-release.sh:
//! `/releases/latest` for a stable release (`--pre` looks at the newest
//! published one, prereleases included), the `rossii-<ver>-linux-x86_64`
//! asset (legacy `cgoose-…` names still resolve), SHA-256 verification against
//! the asset digest or sibling `.sha256`, and an atomic rename in the
//! destination directory.
//!
//! HTTP goes through `curl` (like `models.rs`), so no extra crates are needed
//! and an API token is passed via `--config -` on stdin, never in `argv`.

use std::env;
use std::fs;
use std::io::Read;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use serde::Deserialize;
use sha2::{Digest, Sha256};
use tokio::io::AsyncWriteExt;
use tokio::process::Command;

// ─── Constants ───────────────────────────────────────────────────────────────

const DEFAULT_REPO: &str = "viorn/rossii";
const BIN_NAME: &str = "rossii";
const VERSION: &str = env!("CARGO_PKG_VERSION");
const STATUS_MARKER: &str = "\n__ROSSII_STATUS__";

// ─── Pure helpers (unit-tested) ──────────────────────────────────────────────

/// A parsed semver-ish tag: numeric major/minor/patch and an optional
/// prerelease suffix (`rc.1` in `3.5.2-rc.1`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedVersion {
    pub core: [u64; 3],
    pub pre: Option<String>,
}

/// Parse `3.5.2`, `v3.5.2` or `v3.5.2-rc.1`; `None` when it is not a version.
pub fn parse_version(value: &str) -> Option<ParsedVersion> {
    let trimmed = value.trim();
    let stripped = trimmed
        .strip_prefix('v')
        .or_else(|| trimmed.strip_prefix('V'))
        .unwrap_or(trimmed);
    let (core_part, pre) = match stripped.split_once('-') {
        Some((core, pre)) => {
            if pre.is_empty()
                || !pre
                    .chars()
                    .all(|ch| ch.is_ascii_alphanumeric() || ch == '.' || ch == '-')
            {
                return None;
            }
            (core, Some(pre.to_string()))
        }
        None => (stripped, None),
    };
    let mut parts = core_part.split('.');
    let major = parts.next()?;
    let minor = parts.next()?;
    let patch = parts.next()?;
    if parts.next().is_some() {
        return None;
    }
    for part in [major, minor, patch] {
        if part.is_empty() || !part.chars().all(|ch| ch.is_ascii_digit()) {
            return None;
        }
    }
    Some(ParsedVersion {
        core: [
            major.parse().ok()?,
            minor.parse().ok()?,
            patch.parse().ok()?,
        ],
        pre,
    })
}

/// Negative when `a` is older than `b`, positive when newer, 0 when equal.
/// A release outranks a prerelease of the same core (`3.5.2` > `3.5.2-rc.1`).
pub fn compare_versions(a: &str, b: &str) -> i32 {
    let (Some(left), Some(right)) = (parse_version(a), parse_version(b)) else {
        return 0;
    };
    for index in 0..3 {
        if left.core[index] != right.core[index] {
            return if left.core[index] > right.core[index] {
                1
            } else {
                -1
            };
        }
    }
    match (&left.pre, &right.pre) {
        (None, None) => 0,
        (None, Some(_)) => 1,
        (Some(_), None) => -1,
        (Some(left), Some(right)) => match left.cmp(right) {
            std::cmp::Ordering::Less => -1,
            std::cmp::Ordering::Equal => 0,
            std::cmp::Ordering::Greater => 1,
        },
    }
}

/// `v3.5.2` from `3.5.2`; an already prefixed tag is returned as-is.
pub fn normalize_tag(value: &str) -> String {
    let tag = value.trim();
    if tag.starts_with('v') {
        tag.to_string()
    } else {
        format!("v{tag}")
    }
}

/// Release asset name for a version and platform (`linux`/`x86_64`).
pub fn asset_name(version: &str, os: &str, arch: &str) -> String {
    format!("{BIN_NAME}-{version}-{os}-{arch}")
}

/// First SHA-256 in a `.sha256` file (`<hash>  <name>`).
pub fn parse_checksum(text: &str) -> Option<String> {
    text.split_whitespace()
        .find(|token| {
            token.len() == 64 && token.chars().all(|ch| ch.is_ascii_hexdigit())
        })
        .map(str::to_ascii_lowercase)
}

/// Where the new binary goes.
///
/// A standalone `rossii` replaces itself in place; anything else (a hand-renamed
/// release file, or a dev binary under another name) installs to
/// `~/.local/bin/rossii`, the same place install-release.sh uses.
pub fn resolve_install_target(dir: Option<&str>, exec_path: &str, home: &str) -> PathBuf {
    if let Some(dir) = dir {
        return Path::new(dir).join(BIN_NAME);
    }
    if Path::new(exec_path).file_name() == Some(std::ffi::OsStr::new(BIN_NAME)) {
        PathBuf::from(exec_path)
    } else {
        Path::new(home).join(".local").join("bin").join(BIN_NAME)
    }
}

/// Platform names used by the release assets, or `None` when none is published.
pub fn release_platform(os: &str, arch: &str) -> Option<(&'static str, &'static str)> {
    if os != "linux" {
        return None;
    }
    if arch != "x64" && arch != "x86_64" {
        return None;
    }
    Some(("linux", "x86_64"))
}

// ─── Command line ────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UpdateOptions {
    pub check: bool,
    pub pre: bool,
    pub force: bool,
    pub no_checksum: bool,
    pub version: Option<String>,
    pub dir: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParseArgs {
    Help,
    Options(UpdateOptions),
    Invalid(String),
}

pub fn parse_args(args: &[String]) -> ParseArgs {
    let mut opts = UpdateOptions::default();
    let mut index = 0;
    while index < args.len() {
        let arg = args[index].as_str();
        match arg {
            "-h" | "--help" => return ParseArgs::Help,
            "-c" | "--check" => opts.check = true,
            "--pre" | "--prerelease" => opts.pre = true,
            "--force" => opts.force = true,
            "--no-checksum" => opts.no_checksum = true,
            "-v" | "--version" => {
                index += 1;
                let Some(value) = args.get(index) else {
                    return ParseArgs::Invalid("missing value for --version".into());
                };
                opts.version = Some(value.clone());
            }
            "-d" | "--dir" => {
                index += 1;
                let Some(value) = args.get(index) else {
                    return ParseArgs::Invalid("missing value for --dir".into());
                };
                opts.dir = Some(value.clone());
            }
            other => {
                if let Some(value) = other.strip_prefix("--version=") {
                    opts.version = Some(value.to_string());
                } else if let Some(value) = other.strip_prefix("--dir=") {
                    opts.dir = Some(value.to_string());
                } else {
                    return ParseArgs::Invalid(format!("unknown option: {other}"));
                }
            }
        }
        index += 1;
    }
    ParseArgs::Options(opts)
}

pub fn print_update_help() {
    println!(
        "rossii update — install a newer release of rossii

Usage:
  rossii update [options]

Options:
  -c, --check          only report whether a newer release exists
      --pre            consider prereleases (the newest published release)
  -v, --version <tag>  install a specific release (e.g. 3.5.2 or v3.5.2)
  -d, --dir <path>     install into <path> (default: the running binary, else ~/.local/bin)
      --force          reinstall even when the version is the same or older
      --no-checksum    install without verifying SHA-256 (not recommended)
  -h, --help           show this help

Environment:
  ROSSII_INSTALL_DIR   same as --dir
  ROSSII_REPO          GitHub repo to update from (default: viorn/rossii)
  GITHUB_TOKEN         sent to the API when set (higher rate limit)"
    );
}

// ─── GitHub API ──────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Deserialize)]
struct ReleaseAsset {
    name: String,
    browser_download_url: String,
    #[serde(default)]
    digest: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
struct Release {
    tag_name: String,
    #[serde(default)]
    #[allow(dead_code)]
    prerelease: bool,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    assets: Vec<ReleaseAsset>,
}

fn repo() -> String {
    env::var("ROSSII_REPO")
        .ok()
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| DEFAULT_REPO.to_string())
}

fn curl_config_escape(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            other => out.push(other),
        }
    }
    out
}

struct HttpResponse {
    status: u16,
    body: String,
}

/// GET a URL with `curl`. Headers go through `--config -` so a token never
/// appears in `argv`. When `output` is set the body is written to that file
/// and only the status marker is returned on stdout.
async fn curl_request(
    url: &str,
    headers: &[(String, String)],
    output: Option<&Path>,
    timeout_secs: u64,
) -> Result<HttpResponse, String> {
    let mut command = Command::new("curl");
    command
        .arg("--silent")
        .arg("--show-error")
        .arg("--location")
        .arg("--max-redirs")
        .arg("5")
        .arg("--max-time")
        .arg(timeout_secs.to_string())
        .arg("--config")
        .arg("-")
        .arg("--write-out")
        .arg(format!("{STATUS_MARKER}%{{http_code}}"));
    if let Some(path) = output {
        command.arg("--output").arg(path);
    }
    command
        .arg("--url")
        .arg(url)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let mut child = command
        .spawn()
        .map_err(|error| format!("could not run curl: {error}"))?;
    let mut config = String::new();
    for (name, value) in headers {
        config.push_str(&format!(
            "header = \"{}: {}\"\n",
            curl_config_escape(name),
            curl_config_escape(value)
        ));
    }
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(config.as_bytes()).await;
        drop(stdin);
    }
    let wait = Duration::from_secs(timeout_secs + 10);
    let output = match tokio::time::timeout(wait, child.wait_with_output()).await {
        Ok(Ok(output)) => output,
        Ok(Err(error)) => return Err(format!("could not run curl: {error}")),
        Err(_) => return Err("request timed out".into()),
    };
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(if stderr.is_empty() {
            format!("curl exited with {}", output.status)
        } else {
            stderr
        });
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    let Some(marker) = stdout.rfind(STATUS_MARKER) else {
        return Err("no HTTP response".into());
    };
    let body = stdout[..marker].to_string();
    let status: u16 = stdout[marker + STATUS_MARKER.len()..]
        .trim()
        .parse()
        .map_err(|_| "could not read HTTP status".to_string())?;
    Ok(HttpResponse { status, body })
}

fn user_agent_headers(extra: Option<(&str, String)>) -> Vec<(String, String)> {
    let mut headers = vec![
        ("Accept".to_string(), "application/vnd.github+json".to_string()),
        ("User-Agent".to_string(), format!("rossii/{VERSION}")),
    ];
    if let Some((name, value)) = extra {
        headers.push((name.to_string(), value));
    }
    headers
}

async fn github_json(path: &str) -> Result<String, String> {
    let url = format!("https://api.github.com/repos/{}{}", repo(), path);
    let extra = env::var("GITHUB_TOKEN")
        .ok()
        .filter(|token| !token.is_empty())
        .map(|token| ("Authorization", format!("Bearer {token}")));
    let headers = user_agent_headers(extra);
    let response = curl_request(&url, &headers, None, 60)
        .await
        .map_err(|error| format!("cannot reach api.github.com: {error}"))?;
    if !(200..300).contains(&response.status) {
        let hint = if response.status == 403 {
            " (GitHub API rate limit? set GITHUB_TOKEN)"
        } else {
            ""
        };
        return Err(format!(
            "GitHub API {} for {}{}",
            response.status, path, hint
        ));
    }
    Ok(response.body)
}

fn parse_release(body: &str) -> Result<Release, String> {
    serde_json::from_str(body).map_err(|error| format!("invalid release JSON: {error}"))
}

fn percent_encode(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        let keep = byte.is_ascii_alphanumeric()
            || matches!(byte, b'-' | b'_' | b'.' | b'!' | b'~' | b'*' | b'\'' | b'(' | b')');
        if keep {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// The release to install: a pinned tag, the newest (--pre), or stable latest.
async fn find_release(opts: &UpdateOptions) -> Result<Release, String> {
    if let Some(version) = &opts.version {
        let tag = normalize_tag(version);
        let body = github_json(&format!("/releases/tags/{}", percent_encode(&tag))).await?;
        return parse_release(&body);
    }
    if opts.pre {
        let body = github_json("/releases?per_page=20").await?;
        let releases: Vec<Release> = serde_json::from_str(&body)
            .map_err(|error| format!("invalid releases JSON: {error}"))?;
        return releases
            .into_iter()
            .find(|candidate| !candidate.draft)
            .ok_or_else(|| "no published releases yet".to_string());
    }
    let body = github_json("/releases/latest").await?;
    parse_release(&body)
}

// ─── Download ────────────────────────────────────────────────────────────────

fn sha256_file(path: &Path) -> std::io::Result<String> {
    let mut file = fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect())
}

/// Expected checksum: the asset digest, else the sibling `.sha256` asset.
async fn expected_checksum(release: &Release, asset: &ReleaseAsset) -> (Option<String>, &'static str) {
    if let Some(digest) = &asset.digest {
        if let Some((algorithm, hex)) = digest.trim().split_once(':') {
            if algorithm.eq_ignore_ascii_case("sha256")
                && hex.len() == 64
                && hex.chars().all(|ch| ch.is_ascii_hexdigit())
            {
                return (Some(hex.to_ascii_lowercase()), "asset digest");
            }
        }
    }
    let sibling_name = format!("{}.sha256", asset.name);
    if let Some(sibling) = release.assets.iter().find(|entry| entry.name == sibling_name) {
        let headers = vec![("User-Agent".to_string(), format!("rossii/{VERSION}"))];
        if let Ok(response) =
            curl_request(&sibling.browser_download_url, &headers, None, 60).await
        {
            if (200..300).contains(&response.status) {
                if let Some(parsed) = parse_checksum(&response.body) {
                    return (Some(parsed), "sha256 file");
                }
            }
        }
    }
    (None, "none")
}

// ─── Command ─────────────────────────────────────────────────────────────────

/// Run `rossii update` and return the process exit code.
pub async fn run_update(args: &[String]) -> i32 {
    let opts = match parse_args(args) {
        ParseArgs::Help => {
            print_update_help();
            return 0;
        }
        ParseArgs::Invalid(error) => {
            eprintln!("✗ {error}");
            if error.starts_with("unknown option") {
                print_update_help();
            }
            return 1;
        }
        ParseArgs::Options(opts) => opts,
    };

    let install_dir = opts
        .dir
        .clone()
        .or_else(|| env::var("ROSSII_INSTALL_DIR").ok());
    let Some((os, arch)) = release_platform(env::consts::OS, env::consts::ARCH) else {
        eprintln!(
            "✗ no {}-{} build is published — releases carry linux-x86_64 only",
            env::consts::OS,
            env::consts::ARCH
        );
        eprintln!("  build from source instead: git clone … && bash build.sh");
        return 1;
    };

    let release = match find_release(&opts).await {
        Ok(release) => release,
        Err(error) => {
            eprintln!("✗ {error}");
            return 1;
        }
    };

    let version = release
        .tag_name
        .strip_prefix('v')
        .unwrap_or(&release.tag_name)
        .to_string();
    let current = VERSION;
    let comparison = compare_versions(&version, current);

    println!(
        "installed: {current}   available: {}",
        release.tag_name
    );

    if opts.check {
        if comparison > 0 {
            println!("✓ rossii {version} is available — run `rossii update`");
        } else {
            println!("· already up to date");
        }
        return 0;
    }

    // An explicitly pinned version installs even when it is the same or older;
    // an unpinned update only moves forward.
    if comparison <= 0 && opts.version.is_none() && !opts.force {
        println!("· already up to date");
        return 0;
    }

    let expected_name = asset_name(&version, os, arch);
    let legacy_name = format!("cgoose-{version}-{os}-{arch}");
    let Some(asset) = release
        .assets
        .iter()
        .find(|candidate| candidate.name == expected_name || candidate.name == legacy_name)
    else {
        eprintln!(
            "✗ release {} has no {expected_name} asset",
            release.tag_name
        );
        return 1;
    };

    let current_exec = env::current_exe()
        .map(|path| path.to_string_lossy().into_owned())
        .unwrap_or_default();
    let home = env::var("HOME").unwrap_or_default();
    let target =
        resolve_install_target(install_dir.as_deref(), &current_exec, &home);
    let temp = PathBuf::from(format!("{}.new-{}", target.display(), std::process::id()));

    let result: Result<(), String> = async {
        if let Some(parent) = target.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)
                    .map_err(|error| format!("cannot create {}: {error}", parent.display()))?;
            }
        }

        println!("  downloading {}…", asset.name);
        let headers = vec![("User-Agent".to_string(), format!("rossii/{VERSION}"))];
        let response = curl_request(
            &asset.browser_download_url,
            &headers,
            Some(&temp),
            300,
        )
        .await
        .map_err(|error| format!("download failed: {error}"))?;
        if !(200..300).contains(&response.status) {
            return Err(format!("download failed: HTTP {}", response.status));
        }

        let actual = sha256_file(&temp)
            .map_err(|error| format!("cannot read {}: {error}", temp.display()))?;

        if opts.no_checksum {
            println!("⚠ checksum verification skipped (--no-checksum)");
        } else {
            let (expected, source) = expected_checksum(&release, asset).await;
            let Some(expected) = expected else {
                return Err(format!(
                    "release {} publishes no checksum for {} — pass --no-checksum to install anyway",
                    release.tag_name, asset.name
                ));
            };
            if actual != expected {
                return Err(format!(
                    "SHA-256 mismatch for {}\n  expected {expected}\n  actual   {actual}",
                    asset.name
                ));
            }
            println!("  sha256 ok ({source})");
        }

        fs::set_permissions(&temp, fs::Permissions::from_mode(0o755))
            .map_err(|error| format!("cannot chmod {}: {error}", temp.display()))?;
        fs::rename(&temp, &target)
            .map_err(|error| format!("cannot install {}: {error}", target.display()))?;
        Ok(())
    }
    .await;

    if let Err(error) = result {
        if temp.exists() {
            let _ = fs::remove_file(&temp);
        }
        eprintln!("✗ {error}");
        if error.contains("Permission denied") || error.contains("os error 13") {
            eprintln!(
                "  {} is not writable — pass --dir <dir> or fix the permissions",
                target.display()
            );
        }
        return 1;
    }

    println!("\n  ✓ rossii {version} installed");
    println!("    binary: {}", target.display());

    let target_dir = target.parent().unwrap_or_else(|| Path::new(""));
    let in_path = env::var_os("PATH")
        .map(|path| env::split_paths(&path).any(|entry| entry == target_dir))
        .unwrap_or(false);
    if target != Path::new(&current_exec) && !in_path {
        println!(
            "\n  ⚠ {} is not in PATH",
            target_dir.display()
        );
    }
    0
}
