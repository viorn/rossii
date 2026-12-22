//! `rossii` — ACP chat client for goose (TUI on ratatui + crossterm).

use std::io::Stdout;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use crossterm::cursor::{Hide, Show};
use crossterm::event::{
    self, DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste,
    EnableMouseCapture, Event, KeyEventKind,
};
use crossterm::execute;
use crossterm::terminal::{EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode};
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;
use tokio::sync::{Notify, mpsc};

use rossii::acp::block_mode::parse_block_mode;
use rossii::acp::{AcpClient, AcpClientOptions};
use rossii::cli::startup_mode_from_args;
use rossii::tui::app::{AppAction, ChatApp};
use rossii::tui::editor::{external_editor_command, run_external_editor};
use rossii::tui::input::coalesce_burst;
use rossii::tui::session::ChatSession;
use rossii::tui::selection::osc52_copy_sequence;
use rossii::tui::widget::{MouseOutcome, handle_mouse, render_app};
use rossii::rossii_config::{resolve_acp_blocks, rossii_paths};
use rossii::util::ProcessEnv;

fn lock_app(app: &Mutex<ChatApp>) -> MutexGuard<'_, ChatApp> {
    app.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

#[tokio::main]
async fn main() {
    if let Err(err) = run().await {
        eprintln!("rossii: {err}");
        std::process::exit(1);
    }
}

async fn run() -> Result<(), Box<dyn std::error::Error>> {
    let startup_mode = startup_mode_from_args(std::env::args().skip(1));
    let cwd = std::env::current_dir()?;
    let cwd_label = cwd.to_string_lossy().into_owned();

    // `ROSSII_ACP_BLOCKS` wins over `acp_blocks` in `~/.config/rossii/config.json`.
    let home = std::env::var_os("HOME")
        .map(std::path::PathBuf::from)
        .unwrap_or_default();
    let config_path = rossii_paths(&home, &ProcessEnv).config_path;
    let blocks = resolve_acp_blocks(&config_path, &ProcessEnv);
    let resolved = parse_block_mode(blocks.as_deref());
    let app = Arc::new(Mutex::new(ChatApp::new(resolved.mode)));
    {
        let mut state = lock_app(&app);
        state.set_cwd(&cwd_label);
        if let Some(warning) = &resolved.invalid {
            state.transcript_mut().notice(format!("⚠ {warning}"));
        }
        state.transcript_mut().notice(
            "Type / for the command list (Tab completes it, /help prints it) · /config changes provider, model, set or session · Ctrl+P config · Ctrl+O model · Ctrl+E $EDITOR",
        );
        state.transcript_mut().notice(
            "Enter sends; Ctrl+J or Shift+Enter adds a line (\\ then Enter works anywhere) · Enter during a turn adds to that turn, Esc cancels it",
        );
    }

    let client = Arc::new(AcpClient::spawn(AcpClientOptions {
        cwd: Some(cwd.clone()),
        ..Default::default()
    })?);
    let session = Arc::new(ChatSession::new(client.clone(), app.clone()));
    let notifier = session.notifier();

    enable_raw_mode()?;
    execute!(
        std::io::stdout(),
        EnterAlternateScreen,
        EnableMouseCapture,
        EnableBracketedPaste,
        Hide
    )?;
    let backend = CrosstermBackend::new(std::io::stdout());
    let mut terminal = Terminal::new(backend)?;

    let loop_result = event_loop(&mut terminal, &session, &app, &notifier, &cwd_label, startup_mode).await;

    let _ = disable_raw_mode();
    let _ = execute!(
        std::io::stdout(),
        DisableBracketedPaste,
        DisableMouseCapture,
        LeaveAlternateScreen,
        Show
    );
    let _ = terminal.show_cursor();
    session.client().stop(Duration::from_millis(500)).await;

    loop_result
}

/// Put `text` on the terminal clipboard with OSC 52 (the original's default
/// copy path: it works over ssh/tmux without shelling out to xclip/wl-copy).
fn copy_to_clipboard(text: &str) {
    use std::io::Write;
    let sequence = osc52_copy_sequence(text);
    let mut stdout = std::io::stdout();
    let _ = stdout.write_all(sequence.as_bytes());
    let _ = stdout.flush();
}

/// How long the reader waits for the next already-arriving event before it
/// decides a key burst is over. Same-chunk events are available instantly;
/// the small window also covers a paste split across tty reads (>1024 bytes)
/// without merging human key presses (auto-repeat is ~30 ms).
const BURST_GAP: Duration = Duration::from_millis(2);

struct EventReader {
    stop: Arc<AtomicBool>,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl EventReader {
    fn spawn(tx: mpsc::UnboundedSender<Event>) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let thread_stop = Arc::clone(&stop);
        let handle = std::thread::spawn(move || {
            while !thread_stop.load(Ordering::SeqCst) {
                match event::poll(Duration::from_millis(100)) {
                    Ok(true) => match event::read() {
                        Ok(event) => {
                            // Fold an unbracketed paste (keys all landing at
                            // once) into a single Event::Paste so a raw \r or
                            // a leading `/` inside it cannot submit or open
                            // the completion menu.
                            let events = coalesce_burst(event, || {
                                if matches!(event::poll(BURST_GAP), Ok(true)) {
                                    event::read().ok()
                                } else {
                                    None
                                }
                            });
                            for event in events {
                                if tx.send(event).is_err() {
                                    return;
                                }
                            }
                        }
                        Err(_) => break,
                    },
                    Ok(false) => {
                        if tx.is_closed() {
                            break;
                        }
                    }
                    Err(_) => break,
                }
            }
        });
        Self {
            stop,
            handle: Some(handle),
        }
    }

    fn stop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

async fn event_loop(
    terminal: &mut Terminal<CrosstermBackend<Stdout>>,
    session: &Arc<ChatSession>,
    app: &Arc<Mutex<ChatApp>>,
    notifier: &Arc<Notify>,
    cwd: &str,
    startup_mode: rossii::cli::StartupMode,
) -> Result<(), Box<dyn std::error::Error>> {
    // Terminal events arrive from a blocking reader thread; it is stopped
    // while an external editor owns the terminal.
    let (tx, mut rx) = mpsc::unbounded_channel::<Event>();
    let mut reader = EventReader::spawn(tx.clone());

    // Watchdog: check once a second from the current thresholds.
    {
        let session = Arc::clone(session);
        tokio::spawn(async move {
            let mut interval = tokio::time::interval(Duration::from_secs(1));
            interval.tick().await;
            loop {
                interval.tick().await;
                session.watchdog_tick().await;
            }
        });
    }

    // Loader spinner: advance only while a turn is running.
    {
        let session = Arc::clone(session);
        tokio::spawn(async move {
            let mut interval = tokio::time::interval(Duration::from_millis(120));
            loop {
                interval.tick().await;
                session.tick_spinner();
            }
        });
    }

    // initialize + session/new in the background so the screen stays live.
    {
        let session = Arc::clone(session);
        let cwd = cwd.to_string();
        tokio::spawn(async move {
            match session.connect_with_mode(&cwd, startup_mode).await {
                Ok(_) => session.wake(),
                Err(err) => {
                    {
                        let app = session.app();
                        let mut state = lock_app(&app);
                        state
                            .transcript_mut()
                            .notice(format!("⚠ ACP setup failed: {err}"));
                    }
                    session.wake();
                }
            }
        });
    }

    loop {
        let screen_area = terminal
            .draw(|frame| {
                let area = frame.area();
                let state = lock_app(app);
                render_app(frame, area, &state);
            })?
            .area;

        tokio::select! {
            _ = notifier.notified() => {
                // A burst of `session/update` wakeups (e.g. session/load
                // replaying history chunk by chunk) folds into one redraw:
                // wait briefly so the producer can queue more updates.
                tokio::time::sleep(Duration::from_millis(4)).await;
            }
            maybe_event = rx.recv() => {
                let Some(event) = maybe_event else { break };
                match event {
                    Event::Key(key) => {
                        if key.kind == KeyEventKind::Release {
                            continue;
                        }
                        let action = {
                            let mut state = lock_app(app);
                            state.handle_key(key)
                        };
                        match action {
                            AppAction::None => {}
                            AppAction::Submit(text) => {
                                let session = Arc::clone(session);
                                tokio::spawn(async move { session.submit(&text).await });
                            }
                            AppAction::CancelTurn => {
                                let session = Arc::clone(session);
                                tokio::spawn(async move { session.cancel().await });
                            }
                            AppAction::Permission(option_id) => {
                                session.answer_permission(option_id);
                            }
                            AppAction::Choice(value) => {
                                session.answer_choice(value);
                            }
                            AppAction::CancelRename => {
                                session.cancel_rename();
                            }
                            AppAction::CancelPrompt => {
                                session.cancel_text_prompt();
                            }
                            AppAction::Edit(draft) => {
                                handle_edit(
                                    session,
                                    app,
                                    terminal,
                                    &mut reader,
                                    &tx,
                                    &mut rx,
                                    draft,
                                )
                                .await?;
                            }
                            AppAction::Exit => break,
                        }
                    }
                    Event::Paste(text) => {
                        let mut state = lock_app(app);
                        state.handle_paste(&text);
                    }
                    Event::Mouse(mouse) => {
                        let outcome = {
                            let mut state = lock_app(app);
                            handle_mouse(&mut state, screen_area, mouse)
                        };
                        if let MouseOutcome::Copy(text) = outcome {
                            copy_to_clipboard(&text);
                        }
                    }
                    Event::Resize(_, _) => {}
                    _ => {}
                }
            }
        }
    }

    reader.stop();
    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn handle_edit(
    session: &Arc<ChatSession>,
    app: &Arc<Mutex<ChatApp>>,
    terminal: &mut Terminal<CrosstermBackend<Stdout>>,
    reader: &mut EventReader,
    tx: &mpsc::UnboundedSender<Event>,
    rx: &mut mpsc::UnboundedReceiver<Event>,
    draft: String,
) -> Result<(), Box<dyn std::error::Error>> {
    reader.stop();
    while rx.try_recv().is_ok() {}

    let command = external_editor_command();
    let _ = disable_raw_mode();
    let _ = execute!(
        std::io::stdout(),
        DisableBracketedPaste,
        DisableMouseCapture,
        LeaveAlternateScreen,
        Show
    );
    let outcome = run_external_editor(&draft, &command);
    let _ = execute!(
        std::io::stdout(),
        EnterAlternateScreen,
        EnableMouseCapture,
        EnableBracketedPaste,
        Hide
    );
    let _ = enable_raw_mode();
    terminal.clear()?;
    *reader = EventReader::spawn(tx.clone());
    while rx.try_recv().is_ok() {}

    match outcome {
        Ok(result) if result.exit_code != 0 => {
            let mut state = lock_app(app);
            state.transcript_mut().notice(format!(
                "⚠ Editor \"{command}\" exited with code {} — nothing sent.",
                result.exit_code
            ));
        }
        Ok(result) if result.text.is_empty() => {
            let mut state = lock_app(app);
            state
                .transcript_mut()
                .notice("Editor closed with an empty buffer — nothing sent.");
        }
        Ok(result) => {
            let session = Arc::clone(session);
            tokio::spawn(async move { session.submit(&result.text).await });
        }
        Err(err) => {
            let mut state = lock_app(app);
            state.transcript_mut().notice(format!("⚠ {err}"));
        }
    }
    session.wake();
    Ok(())
}
