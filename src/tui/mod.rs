//! The human-facing terminal UI.

mod app;
mod ui;

use std::io::{self, IsTerminal};
use std::path::Path;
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

pub fn run(dir: Option<&Path>) -> io::Result<()> {
    if !io::stdout().is_terminal() {
        let message = "the TUI needs a terminal; agents use quey ask, list, get and wait";
        return Err(io::Error::other(message));
    }
    let mut app = App::new(Store::resolve(dir)?);
    // `ratatui::init` also installs a panic hook that restores the terminal.
    let mut terminal = ratatui::init();
    let result = event_loop(&mut terminal, &mut app);
    ratatui::restore();
    result
}

#[cfg(unix)]
fn set_bracketed_paste(enable: bool) -> io::Result<()> {
    use ratatui::crossterm::execute;
    if enable {
        execute!(io::stdout(), event::EnableBracketedPaste)
    } else {
        execute!(io::stdout(), event::DisableBracketedPaste)
    }
}

#[cfg(not(unix))]
fn set_bracketed_paste(_enable: bool) -> io::Result<()> {
    Ok(())
}

fn event_loop(terminal: &mut DefaultTerminal, app: &mut App) -> io::Result<()> {
    // Only Crossterm's Unix input backend emits Event::Paste.
    #[cfg(unix)]
    let _paste_guard = {
        struct PasteGuard;
        impl Drop for PasteGuard {
            fn drop(&mut self) {
                let _ = set_bracketed_paste(false);
            }
        }

        set_bracketed_paste(true)?;
        PasteGuard
    };
    // Without a process table the queue still works; the pane says why it is empty.
    let mut watcher = match Watcher::new(app.root()) {
        Ok(watcher) => Some(watcher),
        Err(e) => {
            app.sessions_error = Some(e);
            None
        }
    };
    if let Some(watcher) = &mut watcher {
        app.set_sessions(watcher.scan());
        watcher.prune_usage();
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
            && let Some(watcher) = &mut watcher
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
            if matches!(app.mode, Mode::FreeText { .. }) {
                let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
                app.input_str(&normalized);
            }
        }
        _ => {}
    }
}

fn handle_key(app: &mut App, key: KeyEvent) {
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    let shift = key.modifiers.contains(KeyModifiers::SHIFT);
    let alt = key.modifiers.contains(KeyModifiers::ALT);
    if matches!(app.mode, Mode::FreeText { .. }) {
        match key.code {
            KeyCode::Enter if shift || alt => app.input_char('\n'),
            KeyCode::Char('j') if ctrl => app.input_char('\n'),
            KeyCode::Enter => app.submit_free_text(),
            KeyCode::Esc => app.cancel_free_text(),
            KeyCode::Backspace => app.input_backspace(),
            KeyCode::Delete => app.input_delete(),
            KeyCode::Left => app.input_left(),
            KeyCode::Right => app.input_right(),
            KeyCode::Home => app.input_line_start(),
            KeyCode::End => app.input_line_end(),
            KeyCode::Char('a') if ctrl => app.input_line_start(),
            KeyCode::Char('e') if ctrl => app.input_line_end(),
            KeyCode::Char('w') if ctrl => app.input_delete_word(),
            KeyCode::Char('u') if ctrl => app.input_kill_line(),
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
        KeyCode::Char('J') if app.focus == Focus::Options && app.option_cut => app.scroll_option(5),
        KeyCode::Char('K') if app.focus == Focus::Options && app.option_cut => {
            app.scroll_option(-5)
        }
        KeyCode::Char('J') => app.scroll_question(5),
        KeyCode::Char('K') => app.scroll_question(-5),
        KeyCode::Char('g') => app.scroll_question_to(0),
        KeyCode::Char('G') => app.scroll_question_to(u16::MAX),
        KeyCode::Char('[') => app.scroll_context(-3),
        KeyCode::Char(']') => app.scroll_context(3),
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
