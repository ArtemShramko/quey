//! The human-facing terminal UI.

mod app;
mod ui;

use std::io;
use std::time::{Duration, Instant};

use ratatui::DefaultTerminal;
use ratatui::crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};

use crate::sessions::Watcher;
use crate::store::Store;
use app::{App, Focus, Mode};

/// How often the queue directory is rescanned while idle.
const TICK: Duration = Duration::from_secs(1);
/// How often running sessions are looked up.
const SESSIONS_TICK: Duration = Duration::from_secs(2);

pub fn run() -> io::Result<()> {
    let mut app = App::new(Store::open_cwd()?);
    // `ratatui::init` also installs a panic hook that restores the terminal.
    let mut terminal = ratatui::init();
    let result = event_loop(&mut terminal, &mut app);
    ratatui::restore();
    result
}

fn event_loop(terminal: &mut DefaultTerminal, app: &mut App) -> io::Result<()> {
    // Only Crossterm's Unix input backend emits Event::Paste.
    #[cfg(unix)]
    let _paste_guard = {
        use ratatui::crossterm::execute;

        struct PasteGuard;
        impl Drop for PasteGuard {
            fn drop(&mut self) {
                let _ = execute!(io::stdout(), event::DisableBracketedPaste);
            }
        }

        execute!(io::stdout(), event::EnableBracketedPaste)?;
        PasteGuard
    };
    // Without a process table the queue still works; the pane says why it is empty.
    let mut watcher = match Watcher::new(&std::env::current_dir()?) {
        Ok(watcher) => Some(watcher),
        Err(e) => {
            app.sessions_error = Some(e);
            None
        }
    };
    if let Some(watcher) = &mut watcher {
        watcher.prune_usage();
        app.set_sessions(watcher.scan());
    }
    let mut last_scan = Instant::now();
    let mut last_sessions = Instant::now();
    while !app.should_quit {
        terminal.draw(|frame| ui::draw(frame, app))?;
        let timeout = TICK.saturating_sub(last_scan.elapsed());
        if event::poll(timeout)? {
            handle_event(app, event::read()?);
        }
        if let Some(pid) = app.pending_jump.take()
            && let Some(watcher) = &watcher
        {
            app.status_line = watcher.focus(pid).err();
        }
        if last_scan.elapsed() >= TICK {
            app.reload();
            last_scan = Instant::now();
        }
        if last_sessions.elapsed() >= SESSIONS_TICK
            && let Some(watcher) = &mut watcher
        {
            app.set_sessions(watcher.scan());
            last_sessions = Instant::now();
        }
    }
    Ok(())
}

fn handle_event(app: &mut App, event: Event) {
    match event {
        Event::Key(key) if key.kind == KeyEventKind::Press => handle_key(app, key),
        Event::Paste(text) => {
            if let Mode::FreeText { buffer } = &mut app.mode {
                buffer.push_str(&text.replace("\r\n", "\n").replace('\r', "\n"));
            }
        }
        _ => {}
    }
}

fn handle_key(app: &mut App, key: KeyEvent) {
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    if matches!(app.mode, Mode::FreeText { .. }) {
        match key.code {
            KeyCode::Enter => app.submit_free_text(),
            KeyCode::Esc => app.cancel_free_text(),
            KeyCode::Backspace => app.input_backspace(),
            KeyCode::Char('c') if ctrl => app.should_quit = true,
            KeyCode::Char(c) if !ctrl => app.input_char(c),
            _ => {}
        }
        return;
    }
    match key.code {
        KeyCode::Char('q') => app.should_quit = true,
        KeyCode::Char('c') if ctrl => app.should_quit = true,
        // In session select mode the movement keys only lead back out.
        KeyCode::Char('j') | KeyCode::Down => app.move_selection(1),
        KeyCode::Char('k') | KeyCode::Up => app.move_selection(-1),
        KeyCode::Tab | KeyCode::BackTab => app.toggle_focus(),
        KeyCode::PageDown => app.page_sessions(1),
        KeyCode::PageUp => app.page_sessions(-1),
        KeyCode::Char('J') => app.scroll_question(5),
        KeyCode::Char('K') => app.scroll_question(-5),
        KeyCode::Enter => app.activate(),
        KeyCode::Esc if app.focus == Focus::Sessions => app.leave_sessions(),
        KeyCode::Esc if app.focus == Focus::Options => app.focus = Focus::Questions,
        KeyCode::Char('f') => app.cycle_filter(),
        KeyCode::Char('c') => app.toggle_context(),
        KeyCode::Char('r') => {
            app.reload();
            app.status_line = Some("reloaded".to_string());
        }
        _ => {}
    }
}
