//! The human-facing terminal UI.

mod app;
mod ui;

use std::io;
use std::time::{Duration, Instant};

use ratatui::DefaultTerminal;
use ratatui::crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};

use crate::store::Store;
use app::{App, Focus, Mode};

/// How often the queue directory is rescanned while idle.
const TICK: Duration = Duration::from_secs(1);

pub fn run() -> io::Result<()> {
    let mut app = App::new(Store::open_cwd()?);
    // `ratatui::init` also installs a panic hook that restores the terminal.
    let mut terminal = ratatui::init();
    let result = event_loop(&mut terminal, &mut app);
    ratatui::restore();
    result
}

fn event_loop(terminal: &mut DefaultTerminal, app: &mut App) -> io::Result<()> {
    let mut last_scan = Instant::now();
    while !app.should_quit {
        terminal.draw(|frame| ui::draw(frame, app))?;
        let timeout = TICK.saturating_sub(last_scan.elapsed());
        if event::poll(timeout)?
            && let Event::Key(key) = event::read()?
            && key.kind == KeyEventKind::Press
        {
            handle_key(app, key);
        }
        if last_scan.elapsed() >= TICK {
            app.reload();
            last_scan = Instant::now();
        }
    }
    Ok(())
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
        KeyCode::Char('j') | KeyCode::Down => app.move_selection(1),
        KeyCode::Char('k') | KeyCode::Up => app.move_selection(-1),
        KeyCode::Tab | KeyCode::BackTab => app.toggle_focus(),
        KeyCode::PageDown | KeyCode::Char('J') => app.scroll_question(5),
        KeyCode::PageUp | KeyCode::Char('K') => app.scroll_question(-5),
        KeyCode::Enter => app.activate(),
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
