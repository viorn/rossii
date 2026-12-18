//! Launch-flag parsing (`rossii a`, `rossii s`, …) — mirrors the single-letter
//! tmux-style flags of the original rossii CLI (leading dashes optional).

use rossii::cli::{StartupMode, startup_mode_from_args};

fn mode(args: &[&str]) -> StartupMode {
    startup_mode_from_args(args.iter().map(|value| (*value).to_string()))
}

#[test]
fn no_flags_starts_a_new_session() {
    assert_eq!(mode(&[]), StartupMode::New);
    assert_eq!(mode(&["foo"]), StartupMode::New);
    assert_eq!(mode(&["m"]), StartupMode::New);
    assert_eq!(mode(&["w"]), StartupMode::New);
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
fn a_wins_over_s_when_both_are_given() {
    assert_eq!(mode(&["s", "a"]), StartupMode::ResumeLast);
}
