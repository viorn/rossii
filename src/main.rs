//! `rossii` — ACP chat client for goose (TUI on ratatui + crossterm).

use std::collections::VecDeque;
use std::io::Stdout;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use crossterm::cursor::{Hide, Show};
use crossterm::event::{
    DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, Event, KeyEventKind,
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
use rossii::tui::input::{InputBuffer, coalesce_burst};

use rossii::tui::session::ChatSession;
use rossii::tui::selection::osc52_copy_sequence;
use rossii::tui::widget::{MouseOutcome, handle_mouse, render_app};
use rossii::rossii_config::{resolve_acp_blocks, rossii_paths};
use rossii::util::ProcessEnv;

/// Mouse modes matching pi-tui's alt-screen setup: clicks, drags (button
/// motion) and SGR coordinates. No 1003 all-motion reporting and no rxvt 1015:
/// hover events would flood an SSH connection, and every extra sequence is one
/// more chance to be split across reads.
const ENABLE_MOUSE: &[u8] = b"\x1b[?1000h\x1b[?1002h\x1b[?1006h";
/// Restore sequence written on exit and from the panic hook; it also clears
/// 1003/1015 in case an earlier run or another program left them enabled.
const RESTORE_TERMINAL: &[u8] =
    b"\x1b[?2004l\x1b[?1004l\x1b[?1006l\x1b[?1015l\x1b[?1003l\x1b[?1002l\x1b[?1000l\x1b[?1049l\x1b[?25h";

static TERMINAL_ACTIVE: AtomicBool = AtomicBool::new(false);

fn write_stdout_raw(bytes: &[u8]) {
    unsafe {
        libc::write(1, bytes.as_ptr() as *const libc::c_void, bytes.len());
    }
}

fn restore_terminal() {
    if TERMINAL_ACTIVE.swap(false, Ordering::SeqCst) {
        let _ = disable_raw_mode();
        write_stdout_raw(RESTORE_TERMINAL);
    }
}

/// Restores alt screen, raw mode and mouse/paste modes on normal return and
/// on panic (an abort or kill -9 still leaves the terminal to the emulator).
struct TerminalGuard;

impl TerminalGuard {
    fn activate() -> Self {
        TERMINAL_ACTIVE.store(true, Ordering::SeqCst);
        Self
    }

    fn restore(&mut self) {
        restore_terminal();
    }
}

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        restore_terminal();
    }
}

fn lock_app(app: &Mutex<ChatApp>) -> MutexGuard<'_, ChatApp> {
    app.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let command = args
        .first()
        .map(|arg| arg.trim_start_matches('-').to_ascii_lowercase());
    if command.as_deref() == Some("update") {
        std::process::exit(rossii::update::run_update(&args[1..]).await);
    }
    if let Err(err) = run().await {
        eprintln!("rossii: {err}");
        std::process::exit(1);
    }
}

async fn run() -> Result<(), Box<dyn std::error::Error>> {
    let main_thread = std::thread::current().id();
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        if std::thread::current().id() == main_thread {
            restore_terminal();
        }
        default_hook(info);
    }));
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
            "Type / for the command list (Tab completes it, /help prints it) · /config changes provider, model, set or session · Ctrl+P config · Ctrl+O model · Ctrl+E $EDITOR · Ctrl+T collapse/expand blocks",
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

    let mut guard = TerminalGuard::activate();
    execute!(
        std::io::stdout(),
        EnterAlternateScreen,
        EnableBracketedPaste,
        Hide
    )?;
    enable_raw_mode()?;
    write_stdout_raw(ENABLE_MOUSE);
    let backend = CrosstermBackend::new(std::io::stdout());
    let mut terminal = Terminal::new(backend)?;

    let loop_result = event_loop(&mut terminal, &session, &app, &notifier, &cwd_label, startup_mode).await;

    guard.restore();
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
const READ_CHUNK: usize = 4096;

enum StdinRead {
    Bytes(usize),
    Empty,
    Eof,
}

/// Wait up to `timeout_ms` for the tty to become readable.
fn poll_stdin(timeout_ms: i32) -> bool {
    let mut descriptor = libc::pollfd {
        fd: 0,
        events: libc::POLLIN,
        revents: 0,
    };
    let result = unsafe { libc::poll(&mut descriptor, 1, timeout_ms) };
    result > 0 && (descriptor.revents & (libc::POLLIN | libc::POLLHUP)) != 0
}

fn read_stdin(buffer: &mut [u8]) -> StdinRead {
    loop {
        let count = unsafe {
            libc::read(0, buffer.as_mut_ptr() as *mut libc::c_void, buffer.len())
        };
        if count > 0 {
            return StdinRead::Bytes(count as usize);
        }
        if count == 0 {
            return StdinRead::Eof;
        }
        let error = std::io::Error::last_os_error();
        match error.kind() {
            std::io::ErrorKind::Interrupted => continue,
            std::io::ErrorKind::WouldBlock => return StdinRead::Empty,
            _ => return StdinRead::Eof,
        }
    }
}

/// Poll the tty for up to `timeout_ms`, feed raw bytes into the reassembling
/// buffer and flush a timed-out sequence if its deadline passed.
fn read_input_events(input: &mut InputBuffer, timeout_ms: i32) -> Vec<Event> {
    let mut events = Vec::new();
    if poll_stdin(timeout_ms) {
        let mut buffer = [0u8; READ_CHUNK];
        match read_stdin(&mut buffer) {
            StdinRead::Bytes(count) => {
                let now = Instant::now();
                events.extend(input.feed(&buffer[..count], now));
            }
            StdinRead::Eof => std::thread::sleep(Duration::from_millis(50)),
            StdinRead::Empty => {}
        }
    }
    let now = Instant::now();
    events.extend(input.tick(now));
    events
}

struct EventReader {
    stop: Arc<AtomicBool>,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl EventReader {
    fn spawn(tx: mpsc::UnboundedSender<Event>) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let thread_stop = Arc::clone(&stop);
        let handle = std::thread::spawn(move || {
            // Raw tty reads go through our own reassembler: crossterm's
            // parser turns a split `ESC` into the Escape key and types the
            // rest of the mouse sequence into the composer.
            let mut input = InputBuffer::from_env();
            let mut queue: VecDeque<Event> = VecDeque::new();
            let mut last_size = crossterm::terminal::size().ok();
            while !thread_stop.load(Ordering::SeqCst) {
                let timeout_ms = input
                    .deadline()
                    .map(|deadline| {
                        deadline
                            .saturating_duration_since(Instant::now())
                            .as_millis()
                            .min(100) as i32
                    })
                    .unwrap_or(100);
                let mut events = read_input_events(&mut input, timeout_ms);
                if let Ok(size) = crossterm::terminal::size() {
                    if Some(size) != last_size {
                        last_size = Some(size);
                        events.push(Event::Resize(size.0, size.1));
                    }
                }
                queue.extend(events);
                while let Some(first) = queue.pop_front() {
                    // Fold an unbracketed paste (keys all landing at once) into
                    // a single Event::Paste so a raw \r or a leading `/` inside
                    // it cannot submit or open the completion menu.
                    let folded = coalesce_burst(first, || {
                        if let Some(event) = queue.pop_front() {
                            return Some(event);
                        }
                        let more = read_input_events(&mut input, 2);
                        queue.extend(more);
                        queue.pop_front()
                    });
                    for event in folded {
                        if tx.send(event).is_err() {
                            return;
                        }
                    }
                }
                if tx.is_closed() {
                    break;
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
        EnableBracketedPaste,
        Hide
    );
    let _ = enable_raw_mode();
    write_stdout_raw(ENABLE_MOUSE);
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
