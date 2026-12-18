//! TUI state and the transitions keys trigger. No rendering here.

use ratatui::widgets::ListState;

use crate::model::{Answer, Question};
use crate::sessions::Session;
use crate::store::{Loaded, Store};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Filter {
    Posed,
    Answered,
    All,
}

impl Filter {
    pub fn next(self) -> Self {
        match self {
            Filter::Posed => Filter::Answered,
            Filter::Answered => Filter::All,
            Filter::All => Filter::Posed,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Filter::Posed => "posed",
            Filter::Answered => "answered",
            Filter::All => "all",
        }
    }

    fn accepts(self, question: &Question) -> bool {
        match self {
            Filter::Posed => !question.is_answered(),
            Filter::Answered => question.is_answered(),
            Filter::All => true,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Focus {
    Questions,
    Options,
    /// Session select mode, entered with PgUp/PgDn.
    Sessions,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Mode {
    Browse,
    FreeText { buffer: String },
}

pub struct App {
    store: Store,
    /// Questions matching the filter, oldest first, plus unreadable files.
    pub items: Vec<Loaded>,
    /// Index into `items`.
    pub selected: usize,
    /// Index into the current question's options; `options.len()` is the free-text entry.
    pub option_selected: usize,
    pub focus: Focus,
    pub mode: Mode,
    pub filter: Filter,
    pub show_context: bool,
    /// First visible line of a long question text (PgUp/PgDn).
    pub question_scroll: u16,
    pub status_line: Option<String>,
    pub should_quit: bool,
    pub questions_state: ListState,
    pub options_state: ListState,
    /// Claude and Codex sessions running in this folder.
    pub sessions: Vec<Session>,
    /// Why sessions cannot be looked up on this machine, if they cannot.
    pub sessions_error: Option<String>,
    /// Index into `sessions`.
    pub session_selected: usize,
    /// Where focus goes back to when session select mode ends.
    pub return_focus: Focus,
    /// Pid of a session whose terminal the event loop should bring forward.
    pub pending_jump: Option<u32>,
    pub sessions_state: ListState,
}

impl App {
    pub fn new(store: Store) -> App {
        let mut app = App {
            store,
            items: Vec::new(),
            selected: 0,
            option_selected: 0,
            focus: Focus::Questions,
            mode: Mode::Browse,
            filter: Filter::Posed,
            show_context: false,
            question_scroll: 0,
            status_line: None,
            should_quit: false,
            questions_state: ListState::default(),
            options_state: ListState::default(),
            sessions: Vec::new(),
            sessions_error: None,
            session_selected: 0,
            return_focus: Focus::Questions,
            pending_jump: None,
            sessions_state: ListState::default(),
        };
        app.reload();
        app
    }

    /// Rescans the queue, keeping the selection on the same question id.
    pub fn reload(&mut self) {
        let current_id = self.current_id();
        let filter = self.filter;
        match self.store.list() {
            Ok(all) => {
                self.items = all
                    .into_iter()
                    .filter(|item| item.as_ref().map_or(true, |q| filter.accepts(q)))
                    .collect();
            }
            Err(e) => {
                self.status_line = Some(format!("cannot read queue: {e}"));
                return;
            }
        }
        if let Some(id) = current_id
            && let Some(pos) = self
                .items
                .iter()
                .position(|item| item.as_ref().is_ok_and(|q| q.id == id))
        {
            self.selected = pos;
        }
        self.clamp();
        if !self.current_is_open() {
            if self.focus == Focus::Options {
                self.focus = Focus::Questions;
            }
            if self.return_focus == Focus::Options {
                self.return_focus = Focus::Questions;
            }
        }
    }

    /// Replaces the session list, keeping the selection on the same process.
    pub fn set_sessions(&mut self, sessions: Vec<Session>) {
        let current = self.sessions.get(self.session_selected).map(|s| s.pid);
        self.sessions = sessions;
        if let Some(pid) = current
            && let Some(pos) = self.sessions.iter().position(|s| s.pid == pid)
        {
            self.session_selected = pos;
        }
        self.session_selected = self
            .session_selected
            .min(self.sessions.len().saturating_sub(1));
        if self.sessions.is_empty() && self.focus == Focus::Sessions {
            self.leave_sessions();
        }
    }

    /// PgUp/PgDn: enters session select mode, or moves within it.
    pub fn page_sessions(&mut self, delta: i32) {
        if self.sessions.is_empty() {
            return;
        }
        if self.focus == Focus::Sessions {
            self.session_selected = step(self.session_selected, delta, self.sessions.len() - 1);
        } else {
            self.return_focus = self.focus;
            self.focus = Focus::Sessions;
        }
    }

    /// Back to where the user was, with the selection they had.
    pub fn leave_sessions(&mut self) {
        if self.focus != Focus::Sessions {
            return;
        }
        self.focus = match self.return_focus {
            Focus::Options if self.current_is_open() => Focus::Options,
            _ => Focus::Questions,
        };
    }

    fn clamp(&mut self) {
        if self.items.is_empty() {
            self.selected = 0;
        } else if self.selected >= self.items.len() {
            self.selected = self.items.len() - 1;
        }
        let max = self.current_question().map_or(0, |q| q.options.len());
        if self.option_selected > max {
            self.option_selected = max;
        }
    }

    pub fn current(&self) -> Option<&Loaded> {
        self.items.get(self.selected)
    }

    pub fn current_question(&self) -> Option<&Question> {
        self.current().and_then(|item| item.as_ref().ok())
    }

    pub fn current_id(&self) -> Option<String> {
        self.current_question().map(|q| q.id.clone())
    }

    fn current_is_open(&self) -> bool {
        self.current_question().is_some_and(|q| !q.is_answered())
    }

    pub fn move_selection(&mut self, delta: i32) {
        match self.focus {
            Focus::Questions => {
                if self.items.is_empty() {
                    return;
                }
                self.selected = step(self.selected, delta, self.items.len() - 1);
                self.option_selected = 0;
                self.question_scroll = 0;
            }
            Focus::Options => {
                let max = self.current_question().map_or(0, |q| q.options.len());
                self.option_selected = step(self.option_selected, delta, max);
            }
            Focus::Sessions => self.leave_sessions(),
        }
    }

    pub fn toggle_focus(&mut self) {
        self.focus = match self.focus {
            Focus::Sessions => return self.leave_sessions(),
            Focus::Questions if self.current_is_open() => Focus::Options,
            _ => Focus::Questions,
        };
    }

    pub fn cycle_filter(&mut self) {
        self.filter = self.filter.next();
        self.selected = 0;
        self.option_selected = 0;
        self.question_scroll = 0;
        self.focus = Focus::Questions;
        self.reload();
    }

    pub fn toggle_context(&mut self) {
        self.show_context = !self.show_context;
    }

    /// Scrolls the question text; the renderer clamps the offset to the text.
    pub fn scroll_question(&mut self, delta: i32) {
        self.question_scroll = if delta < 0 {
            self.question_scroll
                .saturating_sub(delta.unsigned_abs() as u16)
        } else {
            self.question_scroll.saturating_add(delta as u16)
        };
    }

    /// Enter in browse mode: open the options, save an option, start free
    /// text, or jump to the selected session's terminal.
    pub fn activate(&mut self) {
        match self.focus {
            Focus::Sessions => {
                self.pending_jump = self.sessions.get(self.session_selected).map(|s| s.pid);
            }
            Focus::Questions => {
                if self.current_is_open() {
                    self.focus = Focus::Options;
                }
            }
            Focus::Options => {
                let Some(question) = self.current_question() else {
                    return;
                };
                if question.is_answered() {
                    return;
                }
                if let Some(option) = question.options.get(self.option_selected) {
                    let answer = Answer::Choice {
                        index: self.option_selected,
                        label: option.label.clone(),
                    };
                    self.submit(answer);
                } else {
                    self.mode = Mode::FreeText {
                        buffer: String::new(),
                    };
                }
            }
        }
    }

    fn submit(&mut self, answer: Answer) {
        let Some(id) = self.current_id() else {
            return;
        };
        match self.store.answer(&id, answer) {
            Ok(_) => {
                self.status_line = Some(format!("{id} answered"));
                self.focus = Focus::Questions;
                self.option_selected = 0;
            }
            Err(e) => self.status_line = Some(format!("could not save {id}: {e}")),
        }
        self.reload();
    }

    pub fn submit_free_text(&mut self) {
        let Mode::FreeText { buffer } = &self.mode else {
            return;
        };
        let text = buffer.trim().to_string();
        if text.is_empty() {
            self.status_line = Some("a free text answer must not be blank".to_string());
            return;
        }
        self.mode = Mode::Browse;
        self.submit(Answer::FreeText { text });
    }

    pub fn cancel_free_text(&mut self) {
        self.mode = Mode::Browse;
    }

    pub fn input_char(&mut self, c: char) {
        if let Mode::FreeText { buffer } = &mut self.mode {
            buffer.push(c);
        }
    }

    pub fn input_backspace(&mut self) {
        if let Mode::FreeText { buffer } = &mut self.mode {
            buffer.pop();
        }
    }
}

fn step(current: usize, delta: i32, max: usize) -> usize {
    if delta < 0 {
        current.saturating_sub(delta.unsigned_abs() as usize)
    } else {
        (current + delta as usize).min(max)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{ChoiceOption, NewQuestion};

    fn store_with(n: usize) -> (tempfile::TempDir, Store) {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path());
        for i in 0..n {
            store
                .create(NewQuestion {
                    context: "ctx".into(),
                    question: format!("Question {i}?"),
                    options: vec![
                        ChoiceOption {
                            label: "A".into(),
                            pros: vec!["p".into()],
                            cons: vec!["c".into()],
                        },
                        ChoiceOption {
                            label: "B".into(),
                            pros: vec!["p".into()],
                            cons: vec!["c".into()],
                        },
                    ],
                })
                .unwrap();
        }
        (dir, store)
    }

    #[test]
    fn answering_by_option_removes_it_from_the_posed_list() {
        let (dir, store) = store_with(2);
        let mut app = App::new(store);
        assert_eq!(app.items.len(), 2);
        app.activate(); // open options
        assert_eq!(app.focus, Focus::Options);
        app.move_selection(1); // option B
        app.activate(); // save
        assert_eq!(app.items.len(), 1);
        assert_eq!(app.current_id().as_deref(), Some("q0002"));
        assert_eq!(app.focus, Focus::Questions);
        let saved = Store::open(dir.path()).get("q0001").unwrap();
        assert_eq!(
            saved.answer,
            Some(Answer::Choice {
                index: 1,
                label: "B".into()
            })
        );
    }

    #[test]
    fn free_text_entry_is_the_last_option_and_blank_is_refused() {
        let (dir, store) = store_with(1);
        let mut app = App::new(store);
        app.activate();
        app.move_selection(5); // clamps to the free-text entry
        assert_eq!(app.option_selected, 2);
        app.activate();
        assert!(matches!(app.mode, Mode::FreeText { .. }));
        app.submit_free_text();
        assert!(matches!(app.mode, Mode::FreeText { .. }));
        for c in "use C".chars() {
            app.input_char(c);
        }
        app.input_backspace();
        app.input_char('D');
        app.submit_free_text();
        assert_eq!(app.mode, Mode::Browse);
        assert!(app.items.is_empty());
        let saved = Store::open(dir.path()).get("q0001").unwrap();
        assert_eq!(
            saved.answer,
            Some(Answer::FreeText {
                text: "use D".into()
            })
        );
    }

    #[test]
    fn paste_is_literal_in_the_editor_and_ignored_in_browse_mode() {
        use crate::tui::{Event, KeyCode, KeyEvent, KeyModifiers, handle_event};

        let (dir, store) = store_with(1);
        let mut app = App::new(store);
        handle_event(&mut app, Event::Paste("q\r\nf".into()));
        assert!(!app.should_quit);
        assert_eq!(app.filter, Filter::Posed);
        app.activate();
        app.move_selection(2);
        app.activate();
        app.input_char('a');
        let lines = "q\r\nf\rj\t界\x08\n🙂".repeat(500);
        handle_event(&mut app, Event::Paste(lines));
        assert!(app.current_is_open());
        assert!(!app.should_quit);
        let enter = Event::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        handle_event(&mut app, enter);
        assert_eq!(
            Store::open(dir.path()).get("q0001").unwrap().answer,
            Some(Answer::FreeText {
                text: format!("a{}", "q\nf\nj\t界\x08\n🙂".repeat(500))
            })
        );
    }

    #[test]
    fn filter_cycles_and_answered_questions_take_no_input() {
        let (_dir, store) = store_with(1);
        let mut app = App::new(store);
        app.activate();
        app.activate(); // answer with option A
        assert!(app.items.is_empty());
        app.cycle_filter();
        assert_eq!(app.filter, Filter::Answered);
        assert_eq!(app.items.len(), 1);
        app.toggle_focus();
        assert_eq!(app.focus, Focus::Questions);
        app.activate();
        assert_eq!(app.focus, Focus::Questions);
        app.cycle_filter();
        assert_eq!(app.filter, Filter::All);
        app.cycle_filter();
        assert_eq!(app.filter, Filter::Posed);
    }

    fn saved_free_text_screen(text: String) -> String {
        use ratatui::{Terminal, backend::TestBackend};

        let (_dir, store) = store_with(1);
        store.answer("q0001", Answer::FreeText { text }).unwrap();
        let mut app = App::new(store);
        app.cycle_filter();
        let question = app.items[0].as_mut().unwrap();
        question.options[0].pros.push("second pro".into());
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        terminal
            .draw(|frame| crate::tui::ui::draw(frame, &mut app))
            .unwrap();
        let buffer = terminal.backend().buffer();
        buffer.content.iter().map(|cell| cell.symbol()).collect()
    }

    #[test]
    fn saved_free_text_uses_spare_rows_without_displacing_options() {
        let text = format!("one\ntwo\nleft\tright\x08\n{}", "more\n".repeat(21));
        let screen = saved_free_text_screen(text);
        assert!(screen.contains("left⇥right�"));
        assert!(screen.contains("quey get q0001"));
        assert!(screen.contains("1. A"));
        assert!(screen.contains("second pro"));
        assert!(screen.contains("2. B"));
        assert!(screen.contains("3. Free text"));
    }

    #[test]
    fn saved_free_text_hints_when_arabic_graphemes_wrap() {
        let text = format!("one\n{}\n{}end", "لا".repeat(42), "لا".repeat(42));
        assert!(saved_free_text_screen(text).contains("quey get q0001"));
    }

    fn session(pid: u32, state: crate::sessions::State) -> Session {
        Session {
            agent: crate::sessions::Agent::Claude,
            pid,
            name: format!("session {pid}"),
            state,
            usage: Vec::new(),
        }
    }

    fn press(app: &mut App, code: crate::tui::KeyCode) {
        use crate::tui::{Event, KeyEvent, KeyModifiers, handle_event};
        handle_event(app, Event::Key(KeyEvent::new(code, KeyModifiers::NONE)));
    }

    #[test]
    fn page_keys_select_sessions_and_movement_keys_return() {
        use crate::sessions::State;
        use crate::tui::KeyCode;

        let (_dir, store) = store_with(2);
        let mut app = App::new(store);
        press(&mut app, KeyCode::PageDown);
        assert_eq!(app.focus, Focus::Questions, "no sessions, no mode");

        app.set_sessions(vec![
            session(10, State::Working),
            session(20, State::Idle),
            session(30, State::Waiting),
        ]);
        press(&mut app, KeyCode::Char('j')); // q0002
        press(&mut app, KeyCode::Enter); // its options
        press(&mut app, KeyCode::Char('j')); // option B
        press(&mut app, KeyCode::PageDown);
        assert_eq!(app.focus, Focus::Sessions);
        assert_eq!(app.session_selected, 0, "entering does not move");
        press(&mut app, KeyCode::PageDown);
        press(&mut app, KeyCode::PageDown);
        press(&mut app, KeyCode::PageDown);
        assert_eq!(app.session_selected, 2);
        press(&mut app, KeyCode::PageUp);
        assert_eq!(app.session_selected, 1);

        press(&mut app, KeyCode::Enter);
        assert_eq!(app.pending_jump, Some(20));
        assert_eq!(app.focus, Focus::Sessions);
        assert!(app.current_is_open(), "Enter did not answer the question");

        // A rescan in a new order keeps the selection on pid 20.
        app.set_sessions(vec![session(20, State::Idle), session(10, State::Idle)]);
        assert_eq!(app.session_selected, 0);

        for back in [KeyCode::Char('j'), KeyCode::Up, KeyCode::Tab, KeyCode::Esc] {
            press(&mut app, back);
            assert_eq!(app.focus, Focus::Options, "{back:?}");
            assert_eq!(app.current_id().as_deref(), Some("q0002"));
            assert_eq!(app.option_selected, 1, "{back:?} only leaves");
            press(&mut app, KeyCode::PageUp);
            assert_eq!(app.focus, Focus::Sessions);
        }
    }

    #[test]
    fn session_mode_survives_reloads_and_ends_when_sessions_do() {
        use crate::sessions::State;
        use crate::tui::KeyCode;

        let (dir, store) = store_with(1);
        let mut app = App::new(store);
        app.set_sessions(vec![session(10, State::Working)]);
        press(&mut app, KeyCode::Enter);
        press(&mut app, KeyCode::PageDown);
        app.reload();
        assert_eq!(app.focus, Focus::Sessions);
        // The question is answered elsewhere, so its options are gone.
        Store::open(dir.path())
            .answer("q0001", Answer::FreeText { text: "x".into() })
            .unwrap();
        app.reload();
        assert_eq!(app.focus, Focus::Sessions);
        app.set_sessions(Vec::new());
        assert_eq!(app.focus, Focus::Questions);
    }

    #[test]
    fn shift_j_and_k_scroll_the_question_and_page_keys_do_not() {
        use crate::tui::KeyCode;

        let (_dir, store) = store_with(1);
        let mut app = App::new(store);
        press(&mut app, KeyCode::Char('J'));
        assert_eq!(app.question_scroll, 5);
        press(&mut app, KeyCode::Char('K'));
        assert_eq!(app.question_scroll, 0);
        press(&mut app, KeyCode::PageDown);
        assert_eq!(app.question_scroll, 0);
    }

    #[test]
    fn reload_keeps_selection_by_id() {
        let (dir, store) = store_with(3);
        let mut app = App::new(store);
        app.move_selection(2);
        assert_eq!(app.current_id().as_deref(), Some("q0003"));
        Store::open(dir.path())
            .answer("q0001", Answer::FreeText { text: "x".into() })
            .unwrap();
        app.reload();
        assert_eq!(app.items.len(), 2);
        assert_eq!(app.current_id().as_deref(), Some("q0003"));
    }
}
