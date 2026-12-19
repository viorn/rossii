//! Launch-flag parsing (`rossii a`, `rossii s`, …) — mirrors the single-letter
//! tmux-style flags of the original rossii CLI (leading dashes optional).

use rossii::cli::{StartupMode, startup_mode_from_args};

fn mode(args: &[&str]) -> StartupMode {
    startup_mode_from_args(args.iter().map(|value| (*value).to_string()))
}

#[test]
fn bare_rossii_opens_the_session_picker() {
    assert_eq!(mode(&[]), StartupMode::PickSession);
    assert_eq!(mode(&["foo"]), StartupMode::PickSession);
    // Worktree flags collapse to the plain (default) mode — no worktrees.
    assert_eq!(mode(&["m"]), StartupMode::PickSession);
    assert_eq!(mode(&["w"]), StartupMode::PickSession);
    assert_eq!(mode(&["mc"]), StartupMode::PickSession);
    assert_eq!(mode(&["wc"]), StartupMode::PickSession);
}

#[test]
fn n_and_its_aliases_skip_the_picker_and_start_a_new_session() {
    for flag in ["n", "-n", "--n", "mn", "wn", "nc", "cn", "-wn"] {
        assert_eq!(mode(&[flag]), StartupMode::New, "flag {flag}");
    }
}

#[test]
fn a_and_its_pairs_resume_the_last_session() {
    for flag in ["a", "-a", "--a", "ma", "wa", "ac", "ca", "-ma"] {
        assert_eq!(mode(&[flag]), StartupMode::ResumeLast, "flag {flag}");
    }
}

#[test]
fn s_and_its_pairs_pick_a_session() {
    for flag in ["s", "-s", "--s", "ms", "ws", "sc", "cs", "-ws"] {
        assert_eq!(mode(&[flag]), StartupMode::PickSession, "flag {flag}");
    }
}

#[test]
fn e_and_its_pairs_enter_edit_mode() {
    for flag in ["e", "-e", "--e", "me", "we", "-we"] {
        assert_eq!(mode(&[flag]), StartupMode::Edit, "flag {flag}");
    }
}

#[test]
fn e_wins_over_everything_then_a_then_s_then_n() {
    assert_eq!(mode(&["n", "s", "a", "e"]), StartupMode::Edit);
    assert_eq!(mode(&["s", "a"]), StartupMode::ResumeLast);
    assert_eq!(mode(&["n", "s"]), StartupMode::PickSession);
    assert_eq!(mode(&["n", "a"]), StartupMode::ResumeLast);
}
