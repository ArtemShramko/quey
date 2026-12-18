//! Rendering. Reads `App`, writes only the `ListState`s.

use ratatui::Frame;
use ratatui::buffer::CellWidth;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Style, Stylize};
use ratatui::text::{Line, Span, Text};
use ratatui::widgets::{Block, Clear, HighlightSpacing, List, ListItem, Paragraph, Wrap};
use unicode_segmentation::UnicodeSegmentation;

use super::app::{App, Filter, Focus, Mode};
use crate::model::{Answer, Question};
use crate::sessions::{Session, State};

pub fn draw(frame: &mut Frame, app: &mut App) {
    let [main, footer] =
        Layout::vertical([Constraint::Min(1), Constraint::Length(1)]).areas(frame.area());
    let [left, right] =
        Layout::horizontal([Constraint::Percentage(35), Constraint::Percentage(65)]).areas(main);
    let [questions, sessions] =
        Layout::vertical([Constraint::Fill(5), Constraint::Fill(3)]).areas(left);
    draw_questions(frame, app, questions);
    draw_sessions(frame, app, sessions);
    draw_detail(frame, app, right);
    draw_footer(frame, app, footer);
    if let Mode::FreeText { buffer } = &app.mode {
        let id = app.current_id().unwrap_or_default();
        draw_input(frame, &id, buffer, main);
    }
}

fn draw_questions(frame: &mut Frame, app: &mut App, area: Rect) {
    let items: Vec<ListItem> = app
        .items
        .iter()
        .map(|item| match item {
            Ok(q) => {
                let mark = if q.is_answered() {
                    "[x]".green()
                } else {
                    "[ ]".yellow()
                };
                let first_line = q.question.lines().next().unwrap_or("").to_string();
                ListItem::new(Line::from(vec![
                    mark,
                    Span::raw(" "),
                    q.id.clone().bold(),
                    Span::raw("  "),
                    Span::raw(first_line),
                ]))
            }
            Err(e) => {
                let name = e
                    .path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                ListItem::new(Line::from(vec![
                    "[!]".red(),
                    Span::raw(" "),
                    name.red(),
                    Span::raw("  "),
                    e.message.clone().dim(),
                ]))
            }
        })
        .collect();
    let title = format!(" Questions: {} ({}) ", app.filter.label(), app.items.len());
    let highlight = if app.focus == Focus::Questions {
        Style::new().reversed()
    } else {
        Style::new().bold()
    };
    let list = List::new(items)
        .block(Block::bordered().title(title))
        .highlight_style(highlight)
        .highlight_symbol("> ");
    let selected = (!app.items.is_empty()).then_some(app.selected);
    app.questions_state.select(selected);
    frame.render_stateful_widget(list, area, &mut app.questions_state);
}

fn draw_sessions(frame: &mut Frame, app: &mut App, area: Rect) {
    let block = Block::bordered().title(format!(" Sessions ({}) ", app.sessions.len()));
    if app.sessions.is_empty() {
        let text = match &app.sessions_error {
            Some(e) => format!("Cannot look up sessions: {e}"),
            None => "No Claude, Codex or Antigravity sessions here.".to_string(),
        };
        frame.render_widget(
            Paragraph::new(text)
                .dim()
                .wrap(Wrap { trim: false })
                .block(block),
            area,
        );
        return;
    }
    let usage: Vec<String> = app.sessions.iter().map(usage_text).collect();
    let agent_width = column_width(app.sessions.iter().map(|s| s.agent.label()));
    let state_width = column_width(app.sessions.iter().map(|s| s.state.label()));
    let usage_width = column_width(usage.iter().map(String::as_str));
    let items: Vec<ListItem> = app
        .sessions
        .iter()
        .zip(&usage)
        .map(|(session, usage)| {
            let state = format!("{:<state_width$}", session.state.label());
            let state = match session.state {
                State::Working => state.yellow(),
                State::Idle => state.green(),
                State::Waiting => state.red(),
                State::Other(_) => state.dim(),
            };
            ListItem::new(Line::from(vec![
                format!("{:<agent_width$}", session.agent.label()).bold(),
                Span::raw("  "),
                state,
                Span::raw("  "),
                Span::raw(format!("{usage:<usage_width$}")),
                Span::raw(if usage_width > 0 { "  " } else { "" }),
                Span::raw(session.name.clone()),
            ]))
        })
        .collect();
    let mut list = List::new(items)
        .block(block)
        .highlight_symbol("> ")
        .highlight_spacing(HighlightSpacing::Always);
    if app.focus == Focus::Sessions {
        list = list.highlight_style(Style::new().reversed());
        app.sessions_state.select(Some(app.session_selected));
    } else {
        app.sessions_state.select(None);
    }
    frame.render_stateful_widget(list, area, &mut app.sessions_state);
}

/// `5h 42% 7d 18%`, or nothing when the session has reported no limits.
fn usage_text(session: &Session) -> String {
    session
        .usage
        .iter()
        .map(|window| {
            format!("{} {:.0}%", window.label, window.used_percent)
                .trim_start()
                .to_string()
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn column_width<'a>(cells: impl Iterator<Item = &'a str>) -> usize {
    cells.map(|cell| cell.chars().count()).max().unwrap_or(0)
}

fn draw_detail(frame: &mut Frame, app: &mut App, area: Rect) {
    let Some(item) = app.current().cloned() else {
        let text = match app.filter {
            Filter::Posed => {
                "No open questions.\n\nAgents post with `quey ask`; new ones appear here within a second. Press f to see answered questions."
            }
            _ => "No questions match this filter. Press f to change it.",
        };
        frame.render_widget(
            Paragraph::new(text)
                .wrap(Wrap { trim: false })
                .block(Block::bordered().title(" Question ")),
            area,
        );
        return;
    };
    let question = match item {
        Ok(q) => q,
        Err(e) => {
            let text = format!(
                "This file is not a readable question.\n\n{}\n\n{}\n\nFix or delete it; the queue keeps working around it.",
                e.path.display(),
                e.message
            );
            frame.render_widget(
                Paragraph::new(text)
                    .wrap(Wrap { trim: false })
                    .red()
                    .block(Block::bordered().title(" Unreadable file ")),
                area,
            );
            return;
        }
    };

    let title = format!(
        " {}  {}  {} ",
        question.id,
        question.status.as_str(),
        question.created_at
    );
    let block = Block::bordered().title(title);
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.height == 0 || inner.width == 0 {
        return;
    }

    let question_lines = wrap_words(&question.question, inner.width as usize);
    let question_height = (question_lines.len() as u16)
        .min(inner.height.saturating_sub(8))
        .max(1);
    let context_height = if app.show_context {
        let lines = wrap_words(&question.context, inner.width.saturating_sub(2) as usize);
        (lines.len() as u16 + 2).min(inner.height / 2)
    } else {
        0
    };
    let options = option_items(&question, inner.width);
    let answer_height = match &question.answer {
        Some(Answer::FreeText { text }) => {
            let options_height = options.iter().map(ListItem::height).sum::<usize>() + 2;
            let occupied =
                usize::from(question_height) + usize::from(context_height) + options_height;
            let available = usize::from(inner.height).saturating_sub(occupied);
            (text.lines().count() + 1).min(available.max(2)) as u16
        }
        Some(Answer::Choice { .. }) => 2,
        None => 0,
    };
    let [question_area, context_area, answer_area, options_area] = Layout::vertical([
        Constraint::Length(question_height),
        Constraint::Length(context_height),
        Constraint::Length(answer_height),
        Constraint::Min(1),
    ])
    .areas(inner);

    let max_scroll = (question_lines.len() as u16).saturating_sub(question_area.height);
    app.question_scroll = app.question_scroll.min(max_scroll);
    frame.render_widget(
        Paragraph::new(question.question.as_str())
            .bold()
            .wrap(Wrap { trim: false })
            .scroll((app.question_scroll, 0)),
        question_area,
    );
    if max_scroll > 0 {
        let hint = format!(
            " J/K scroll, {} more lines ",
            max_scroll - app.question_scroll
        );
        let hint_width = (hint.chars().count() as u16).min(question_area.width);
        let hint_area = Rect {
            x: question_area.x + question_area.width - hint_width,
            y: question_area.y + question_area.height.saturating_sub(1),
            width: hint_width,
            height: 1,
        };
        frame.render_widget(Paragraph::new(hint).dim().right_aligned(), hint_area);
    }
    if app.show_context {
        frame.render_widget(
            Paragraph::new(question.context.as_str())
                .wrap(Wrap { trim: false })
                .dim()
                .block(Block::bordered().title(" context (agent notes, c hides) ")),
            context_area,
        );
    }
    if let Some(answer) = &question.answer {
        let when = question.answered_at.clone().unwrap_or_default();
        let text = match answer {
            Answer::Choice { index, label } => {
                format!("Answered {when}: option {} ({label})", index + 1)
            }
            Answer::FreeText { text } => {
                let text: String = text.graphemes(true).map(answer_symbol).collect();
                format!("Answered {when}: free text \"{text}\"")
            }
        };
        if matches!(answer, Answer::FreeText { .. }) && answer_may_overflow(&text, answer_area) {
            let hint = format!(" quey get {} (full answer) ", question.id);
            frame.render_widget(
                Paragraph::new(hint).green(),
                Rect::new(inner.x, inner.bottom(), inner.width, 1),
            );
        }
        frame.render_widget(
            Paragraph::new(text).green().wrap(Wrap { trim: false }),
            answer_area,
        );
    }
    draw_options(frame, app, question.is_answered(), options, options_area);
}

// Paragraph wraps individual graphemes, which can be wider than the whole string.
fn answer_may_overflow(text: &str, area: Rect) -> bool {
    text.lines().enumerate().any(|(row, line)| {
        row >= usize::from(area.height)
            || line
                .graphemes(true)
                .map(|symbol| usize::from(symbol.cell_width()))
                .sum::<usize>()
                > usize::from(area.width)
    })
}

fn option_items(question: &Question, width: u16) -> Vec<ListItem<'_>> {
    let text_width = width.saturating_sub(9) as usize;
    let mut items: Vec<ListItem> = question
        .options
        .iter()
        .enumerate()
        .map(|(i, option)| {
            let mut lines = vec![Line::from(vec![
                format!("{}. ", i + 1).bold(),
                option.label.clone().bold(),
            ])];
            for pro in &option.pros {
                push_bullet(&mut lines, "+", pro, text_width, |s| s.green());
            }
            for con in &option.cons {
                push_bullet(&mut lines, "-", con, text_width, |s| s.red());
            }
            lines.push(Line::raw(""));
            ListItem::new(Text::from(lines))
        })
        .collect();
    items.push(ListItem::new(Text::from(vec![
        Line::from(vec![
            format!("{}. ", question.options.len() + 1).bold(),
            "Free text".bold(),
        ]),
        Line::from(vec![Span::raw("   "), "type your own answer".dim()]),
    ])));
    items
}

fn draw_options(
    frame: &mut Frame,
    app: &mut App,
    answered: bool,
    items: Vec<ListItem<'_>>,
    area: Rect,
) {
    let title = if answered {
        " Options offered "
    } else if app.focus == Focus::Options {
        " Options: Enter answers, Esc goes back "
    } else {
        " Options: Tab or Enter to choose "
    };
    let mut list = List::new(items).block(Block::bordered().title(title));
    if answered {
        app.options_state.select(None);
    } else {
        let highlight = if app.focus == Focus::Options {
            Style::new().reversed()
        } else {
            Style::new().bold()
        };
        list = list.highlight_style(highlight).highlight_symbol("> ");
        app.options_state.select(Some(app.option_selected));
    }
    frame.render_stateful_widget(list, area, &mut app.options_state);
}

fn push_bullet<'a>(
    lines: &mut Vec<Line<'a>>,
    marker: &'a str,
    text: &str,
    width: usize,
    style: impl Fn(String) -> Span<'a>,
) {
    for (i, piece) in wrap_words(text, width).into_iter().enumerate() {
        let lead = if i == 0 {
            format!("   {marker} ")
        } else {
            "     ".to_string()
        };
        lines.push(Line::from(vec![Span::raw(lead), style(piece)]));
    }
}

fn draw_footer(frame: &mut Frame, app: &App, area: Rect) {
    let keys = match (&app.mode, app.focus) {
        (Mode::FreeText { .. }, _) => "type your answer   Enter save   Esc cancel",
        (Mode::Browse, Focus::Questions) => {
            "j/k move   Enter open   Tab options   PgUp/PgDn sessions   J/K scroll text   f filter   c context   r reload   q quit"
        }
        (Mode::Browse, Focus::Options) => {
            "j/k move   Enter answer   Esc back   Tab questions   PgUp/PgDn sessions   c context   q quit"
        }
        (Mode::Browse, Focus::Sessions) => {
            "PgUp/PgDn move   Enter bring to front   j/k or Tab back   q quit"
        }
    };
    let status = app.status_line.clone().unwrap_or_default();
    let status_width = (status.chars().count() as u16).saturating_add(1);
    let [left, right] =
        Layout::horizontal([Constraint::Min(0), Constraint::Length(status_width)]).areas(area);
    frame.render_widget(Paragraph::new(keys).dim(), left);
    frame.render_widget(Paragraph::new(status).yellow(), right);
}

fn draw_input(frame: &mut Frame, id: &str, buffer: &str, area: Rect) {
    let width = ((u32::from(area.width) * 7 / 10) as u16).clamp(area.width.min(24), area.width);
    let border = if width >= 3 && area.height >= 3 { 2 } else { 0 };
    let lines: Vec<_> = buffer
        .rsplit('\n')
        .take(usize::from(area.height - border))
        .collect();
    let height = lines.len() as u16 + border;
    let popup = Rect {
        x: area.x + (area.width - width) / 2,
        y: area.y + (area.height - height) / 2,
        width,
        height,
    };
    frame.render_widget(Clear, popup);
    let inner = if border > 0 {
        let block = Block::bordered()
            .title(format!(" Free text answer for {id} "))
            .title_bottom(" Enter saves   Esc cancels ");
        frame.render_widget(&block, popup);
        block.inner(popup)
    } else {
        popup
    };
    for (i, (row, text)) in inner.rows().rev().zip(lines).enumerate() {
        let line = input_line(text, row.width, i == 0);
        frame.buffer_mut().set_line(row.x, row.y, &line, row.width);
    }
}

fn answer_symbol(symbol: &str) -> &str {
    match symbol {
        "\t" => "⇥",
        "\n" | "\r\n" => "\n",
        _ if symbol.contains(char::is_control) => "�",
        _ => symbol,
    }
}

// Ratatui draws each grapheme separately. Measuring a whole string can merge
// adjacent letters (e.g. Arabic lam and alef) and place the cursor too early.
fn input_line(text: &str, width: u16, cursor: bool) -> Line<'_> {
    let mut remaining = width.saturating_sub(u16::from(cursor));
    let mut spans = Vec::new();
    for symbol in text.graphemes(true).rev().map(answer_symbol) {
        let cells = symbol.cell_width();
        if cells > remaining {
            break;
        }
        if cells > 0 {
            spans.push(Span::raw(symbol));
            remaining -= cells;
        }
    }
    spans.reverse();
    if cursor {
        spans.push("▏".yellow());
    }
    Line::from(spans)
}

/// Word-wraps to `width` columns; words longer than the width overflow.
fn wrap_words(text: &str, width: usize) -> Vec<String> {
    let width = width.max(8);
    let mut lines = Vec::new();
    for raw in text.lines() {
        let mut current = String::new();
        for word in raw.split_whitespace() {
            let needed = current.chars().count() + 1 + word.chars().count();
            if !current.is_empty() && needed > width {
                lines.push(std::mem::take(&mut current));
            }
            if !current.is_empty() {
                current.push(' ');
            }
            current.push_str(word);
        }
        lines.push(current);
    }
    if lines.is_empty() {
        lines.push(String::new());
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::wrap_words;
    use ratatui::{Terminal, backend::TestBackend, buffer::CellWidth};

    fn input_row(draft: &str) -> String {
        let mut terminal = Terminal::new(TestBackend::new(20, 3)).unwrap();
        terminal
            .draw(|frame| super::draw_input(frame, "q0001", draft, frame.area()))
            .unwrap();
        let screen = terminal.backend().buffer();
        (1..19).map(|x| screen[(x, 1)].symbol()).collect()
    }

    #[test]
    fn editor_positions_cursor_after_rendered_cells() {
        assert!(input_row("لاxyz").starts_with("لاxyz▏"));
        for symbol in ["界", "👩‍💻", "ｶﾞ"] {
            let padding = " ".repeat(usize::from(symbol.cell_width() - 1));
            assert_eq!(input_row(symbol).trim_end(), format!("{symbol}{padding}▏"));
        }
    }

    #[test]
    fn editor_clips_whole_graphemes_from_the_left() {
        assert_eq!(input_row("1234567890abcde لاxyz"), "567890abcde لاxyz▏");
        let draft = format!("{}e\u{301}{}", "界".repeat(70_000), "b".repeat(16));
        assert_eq!(input_row(&draft), format!("e\u{301}{}▏", "b".repeat(16)));
    }

    #[test]
    fn editor_shows_pasted_controls() {
        assert!(input_row("A\tB").starts_with("A⇥B▏"));
        assert!(input_row("\x08").starts_with("�▏"));
        assert!(input_row("\x1bX\x7f\u{9b}").starts_with("�X��▏"));
    }

    #[test]
    fn tall_editor_keeps_blank_answer_error_and_cursor_visible() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = super::App::new(crate::store::Store::open(dir.path()));
        app.mode = super::Mode::FreeText {
            buffer: "\n".repeat(10),
        };
        app.submit_free_text();
        for height in [8, 3, 2] {
            let mut terminal = Terminal::new(TestBackend::new(48, height)).unwrap();
            terminal.draw(|frame| super::draw(frame, &mut app)).unwrap();
            let screen = terminal.backend().buffer();
            let footer: String = (0..48).map(|x| screen[(x, height - 1)].symbol()).collect();
            assert!(footer.contains("a free text answer must not be blank"));
            assert!(screen.content().iter().any(|cell| cell.symbol() == "▏"));
        }
    }

    #[test]
    fn multiline_editor_shows_the_end_of_the_draft_and_cursor() {
        let mut terminal = Terminal::new(TestBackend::new(48, 8)).unwrap();
        let draft = format!(
            "{}previous line\n{}end",
            "older\n".repeat(20),
            "界".repeat(50)
        );
        terminal
            .draw(|frame| super::draw_input(frame, "q0001", &draft, frame.area()))
            .unwrap();
        let screen = terminal.backend().buffer();
        let row = |y| (0..48).map(|x| screen[(x, y)].symbol()).collect::<String>();
        assert!(row(5).contains("previous line"));
        assert!(row(6).contains("end▏"));
    }

    fn screen_rows(app: &mut super::App, width: u16, height: u16) -> Vec<String> {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal.draw(|frame| super::draw(frame, app)).unwrap();
        let screen = terminal.backend().buffer();
        (0..height)
            .map(|y| (0..width).map(|x| screen[(x, y)].symbol()).collect())
            .collect()
    }

    #[test]
    fn sessions_pane_sits_under_the_questions_with_aligned_columns() {
        use crate::sessions::{Agent, Session, State, Window};

        let dir = tempfile::tempdir().unwrap();
        let mut app = super::App::new(crate::store::Store::open(dir.path()));
        let rows = screen_rows(&mut app, 160, 24);
        let title = rows
            .iter()
            .position(|r| r.contains(" Sessions (0) "))
            .unwrap();
        assert!(title > 8, "below the questions list, not above it");
        assert!(rows[title + 1].contains("No Claude, Codex or Antigravity sessions here."));
        app.sessions_error = Some("no process table".into());
        let failed = screen_rows(&mut app, 160, 24);
        assert!(failed[title + 1].contains("Cannot look up sessions: no process table"));
        app.sessions_error = None;
        assert!(rows[0].contains(" Questions: posed (0) "));

        let window = |label: &str, used_percent| Window {
            label: label.into(),
            used_percent,
        };
        app.set_sessions(vec![
            Session {
                agent: Agent::Claude,
                pid: 1,
                name: "Session watcher".into(),
                state: State::Working,
                usage: vec![window("5h", 41.6), window("7d", 18.0)],
            },
            Session {
                agent: Agent::Codex,
                pid: 2,
                name: "Look around".into(),
                state: State::Idle,
                usage: vec![window("7d", 98.0)],
            },
            Session {
                agent: Agent::Claude,
                pid: 3,
                name: "No usage yet".into(),
                state: State::Waiting,
                usage: Vec::new(),
            },
        ]);
        let rows = screen_rows(&mut app, 160, 24);
        let title = rows
            .iter()
            .position(|r| r.contains(" Sessions (3) "))
            .unwrap();
        // The left column is 56 cells wide; the last one is its border.
        let left = |y: usize| rows[y].chars().take(55).collect::<String>();
        assert_eq!(
            left(title + 1).trim_end(),
            "│  claude  working  5h 42% 7d 18%  Session watcher"
        );
        assert_eq!(
            left(title + 2).trim_end(),
            "│  codex   idle     7d 98%         Look around"
        );
        assert_eq!(
            left(title + 3).trim_end(),
            "│  claude  waiting                 No usage yet"
        );

        app.page_sessions(1);
        app.page_sessions(1);
        let rows = screen_rows(&mut app, 160, 24);
        assert!(rows[title + 2].starts_with("│> codex "));
        assert!(rows[23].contains("Enter bring to front"));
    }

    #[test]
    fn wraps_on_words_and_keeps_blank_lines() {
        assert_eq!(
            wrap_words("one two three four", 9),
            vec!["one two", "three", "four"]
        );
        assert_eq!(wrap_words("a\n\nb", 20), vec!["a", "", "b"]);
        assert_eq!(wrap_words("", 20), vec![""]);
    }
}
