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
    if let Mode::FreeText { buffer, cursor } = &app.mode {
        let id = app.current_id().unwrap_or_default();
        draw_input(frame, &id, buffer, *cursor, main);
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
    let base_block = Block::bordered().title(title);
    let inner = base_block.inner(area);
    if inner.height == 0 || inner.width == 0 {
        frame.render_widget(base_block, area);
        return;
    }

    let question_lines = wrap_preserve(&question.question, usize::from(inner.width));
    let total_q_lines = question_lines.len().max(1);
    let question_height = (total_q_lines.min(usize::from(u16::MAX)) as u16)
        .min(inner.height.saturating_sub(8))
        .max(1);
    let ctx_lines = if app.show_context {
        wrap_preserve(
            &question.context,
            usize::from(inner.width.saturating_sub(2)),
        )
    } else {
        Vec::new()
    };
    let total_ctx_lines = ctx_lines.len();
    let context_height = if app.show_context {
        (total_ctx_lines.min(usize::from(u16::MAX)) as u16 + 2)
            .min(inner.height / 2)
            .max(3)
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

    let max_scroll = total_q_lines
        .saturating_sub(usize::from(question_area.height))
        .min(usize::from(u16::MAX)) as u16;
    app.question_scroll = app.question_scroll.min(max_scroll);
    let block = if max_scroll > 0 {
        let hint = format!(" J/K +{} (v pager) ", max_scroll - app.question_scroll);
        base_block.title(Line::from(hint).dim().right_aligned())
    } else {
        base_block
    };
    frame.render_widget(block, area);
    let question_text: Text = question_lines.into_iter().map(Line::raw).collect();
    frame.render_widget(
        Paragraph::new(question_text)
            .bold()
            .scroll((app.question_scroll, 0)),
        question_area,
    );

    if app.show_context {
        let ctx_visible = usize::from(context_area.height.saturating_sub(2));
        let max_ctx_scroll = total_ctx_lines
            .saturating_sub(ctx_visible)
            .min(usize::from(u16::MAX)) as u16;
        app.context_scroll = app.context_scroll.min(max_ctx_scroll);
        let mut ctx_block = Block::bordered().title(" context (agent notes, c hides) ");
        if max_ctx_scroll > 0 {
            let hint = format!(" [/] scroll, {} more ", max_ctx_scroll - app.context_scroll);
            ctx_block = ctx_block.title(Line::from(hint).dim().right_aligned());
        }
        let ctx_text: Text = ctx_lines.into_iter().map(Line::raw).collect();
        frame.render_widget(
            Paragraph::new(ctx_text)
                .dim()
                .scroll((app.context_scroll, 0))
                .block(ctx_block),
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
        (Mode::FreeText { .. }, _) => {
            "Enter save   Ctrl+J/Shift+Enter newline   Left/Right move   Ctrl+W/U edit   Esc cancel"
        }
        (Mode::Browse, Focus::Questions) => {
            "j/k move   Enter open   Tab options   PgUp/PgDn sessions   J/K g/G scroll   v pager   f filter   c context   r reload   q quit"
        }
        (Mode::Browse, Focus::Options) => {
            "j/k move   Enter answer   Esc back   Tab questions   PgUp/PgDn sessions   v pager   c context   q quit"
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

fn draw_input(frame: &mut Frame, id: &str, buffer: &str, cursor: usize, area: Rect) {
    let width = ((u32::from(area.width) * 7 / 10) as u16).clamp(area.width.min(24), area.width);
    let border = if width >= 3 && area.height >= 3 { 2 } else { 0 };
    let cursor = cursor.min(buffer.len());
    let mut all_lines: Vec<(usize, &str)> = Vec::new();
    let mut start = 0;
    for part in buffer.split('\n') {
        all_lines.push((start, part));
        start += part.len() + 1;
    }
    let cursor_line = all_lines
        .iter()
        .position(|(line_start, text)| cursor >= *line_start && cursor <= line_start + text.len())
        .unwrap_or(all_lines.len().saturating_sub(1));
    let max_rows = usize::from(area.height - border);
    let visible_count = all_lines.len().min(max_rows);
    let first_line = (cursor_line + 1).saturating_sub(visible_count);
    let visible = &all_lines[first_line..first_line + visible_count];
    let height = visible.len() as u16 + border;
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
            .title_bottom(" Enter saves   Ctrl+J newline   Esc cancels ");
        frame.render_widget(&block, popup);
        block.inner(popup)
    } else {
        popup
    };
    for (idx, (row, (line_start, text))) in inner.rows().zip(visible).enumerate() {
        let line_idx = first_line + idx;
        let line = if line_idx == cursor_line {
            input_line_with_cursor(text, cursor - line_start, row.width)
        } else {
            input_line_plain(text, row.width)
        };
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

fn input_line_plain(text: &str, width: u16) -> Line<'_> {
    let mut remaining = width;
    let mut spans = Vec::new();
    for symbol in text.graphemes(true).map(answer_symbol) {
        let cells = symbol.cell_width();
        if cells > remaining {
            break;
        }
        if cells > 0 {
            spans.push(Span::raw(symbol));
            remaining -= cells;
        }
    }
    Line::from(spans)
}

// Ratatui draws each grapheme separately. Measuring a whole string can merge
// adjacent letters (e.g. Arabic lam and alef) and place the cursor too early.
fn input_line_with_cursor(text: &str, cursor_col: usize, width: u16) -> Line<'_> {
    let avail = width.saturating_sub(1);
    let cursor_col = cursor_col.min(text.len());
    let before_text = &text[..cursor_col];
    let after_text = &text[cursor_col..];

    // Collect up to `avail` cells of `after_text` from the left (O(width)).
    let mut after_pool: Vec<(&str, u16)> = Vec::new();
    let mut after_total: u16 = 0;
    for symbol in after_text.graphemes(true).map(answer_symbol) {
        let cells = symbol.cell_width();
        if cells == 0 {
            continue;
        }
        if after_total + cells > avail {
            break;
        }
        after_pool.push((symbol, cells));
        after_total += cells;
    }

    // Collect up to `avail` cells of `before_text` from the right (O(width)).
    let mut before_rev: Vec<(&str, u16)> = Vec::new();
    let mut before_total: u16 = 0;
    let mut before_truncated = false;
    for symbol in before_text.graphemes(true).rev().map(answer_symbol) {
        let cells = symbol.cell_width();
        if cells == 0 {
            continue;
        }
        if before_total + cells > avail {
            before_truncated = true;
            break;
        }
        before_rev.push((symbol, cells));
        before_total += cells;
    }

    // When `before` overflows, reserve a small lookahead for `after` so editing
    // mid-line stays legible.
    if before_truncated && after_total > 0 {
        let reserve = after_total.min(avail / 4);
        let max_before = avail.saturating_sub(reserve);
        while before_total > max_before {
            if let Some((_, cells)) = before_rev.pop() {
                before_total -= cells;
            } else {
                break;
            }
        }
    }

    let mut spans = Vec::with_capacity(before_rev.len() + after_pool.len() + 1);
    for (symbol, _) in before_rev.into_iter().rev() {
        spans.push(Span::raw(symbol));
    }
    if width > 0 {
        spans.push("▏".yellow());
    }
    let mut remaining = avail.saturating_sub(before_total);
    for (symbol, cells) in after_pool {
        if cells > remaining {
            break;
        }
        spans.push(Span::raw(symbol));
        remaining -= cells;
    }
    Line::from(spans)
}

/// Word-wraps to `width` terminal columns; words longer than the width overflow.
fn wrap_words(text: &str, width: usize) -> Vec<String> {
    let width = width.max(8);
    let mut lines = Vec::new();
    for raw in text.lines() {
        let mut current = String::new();
        let mut current_width = 0usize;
        for word in raw.split_whitespace() {
            let word_width = display_width(word);
            let needed = current_width + usize::from(!current.is_empty()) + word_width;
            if !current.is_empty() && needed > width {
                lines.push(std::mem::take(&mut current));
                current_width = 0;
            }
            if !current.is_empty() {
                current.push(' ');
                current_width += 1;
            }
            current.push_str(word);
            current_width += word_width;
        }
        lines.push(current);
    }
    if lines.is_empty() {
        lines.push(String::new());
    }
    lines
}

/// Wraps text to `width` terminal columns while preserving indentation and
/// breaking overlong tokens (URLs, paths) at grapheme boundaries. Rendered
/// directly without a second Paragraph wrap, so line counts are exact.
fn wrap_preserve(text: &str, width: usize) -> Vec<String> {
    let width = width.max(1);
    let mut lines = Vec::new();
    for raw in text.lines() {
        let expanded = raw.replace('\t', "    ");
        if expanded.is_empty() {
            lines.push(String::new());
            continue;
        }
        let mut current = String::new();
        let mut current_w = 0usize;
        let mut at_line_start = true;
        let mut rest = expanded.as_str();
        while !rest.is_empty() {
            let is_space = rest.chars().next().is_some_and(char::is_whitespace);
            let split = rest
                .char_indices()
                .find(|(_, c)| c.is_whitespace() != is_space)
                .map_or(rest.len(), |(i, _)| i);
            let token = &rest[..split];
            rest = &rest[split..];
            let leading = at_line_start;
            at_line_start = false;

            if is_space {
                if current.is_empty() && !leading {
                    // Drop the space that triggered a soft wrap.
                    continue;
                }
                let tw = display_width(token);
                if current_w + tw <= width {
                    current.push_str(token);
                    current_w += tw;
                } else if current.is_empty() {
                    // Indentation wider than the pane: keep what fits.
                    for g in token.graphemes(true) {
                        let gw = usize::from(g.cell_width());
                        if current_w + gw > width {
                            break;
                        }
                        current.push_str(g);
                        current_w += gw;
                    }
                } else {
                    lines.push(std::mem::take(&mut current));
                    current_w = 0;
                }
                continue;
            }

            let tw = display_width(token);
            if current_w + tw <= width {
                current.push_str(token);
                current_w += tw;
                continue;
            }
            if !current.is_empty() {
                let trimmed = current.trim_end_matches(char::is_whitespace).to_string();
                lines.push(trimmed);
                current.clear();
                current_w = 0;
            }
            if tw <= width {
                current.push_str(token);
                current_w = tw;
            } else {
                for g in token.graphemes(true) {
                    let gw = usize::from(g.cell_width());
                    if !current.is_empty() && current_w + gw > width {
                        lines.push(std::mem::take(&mut current));
                        current_w = 0;
                    }
                    current.push_str(g);
                    current_w += gw;
                }
            }
        }
        lines.push(current);
    }
    if lines.is_empty() {
        lines.push(String::new());
    }
    lines
}

fn display_width(s: &str) -> usize {
    s.graphemes(true).map(|g| usize::from(g.cell_width())).sum()
}

#[cfg(test)]
mod tests {
    use super::wrap_words;
    use ratatui::{Terminal, backend::TestBackend, buffer::CellWidth};

    fn input_row_at(draft: &str, cursor: usize) -> String {
        let mut terminal = Terminal::new(TestBackend::new(20, 3)).unwrap();
        terminal
            .draw(|frame| super::draw_input(frame, "q0001", draft, cursor, frame.area()))
            .unwrap();
        let screen = terminal.backend().buffer();
        (1..19).map(|x| screen[(x, 1)].symbol()).collect()
    }

    fn input_row(draft: &str) -> String {
        input_row_at(draft, draft.len())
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
            cursor: 10,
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
            .draw(|frame| super::draw_input(frame, "q0001", &draft, draft.len(), frame.area()))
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

    #[test]
    fn wrap_preserve_keeps_indentation_and_breaks_long_tokens() {
        assert_eq!(
            super::wrap_preserve("    indented line here", 14),
            vec!["    indented", "line here"]
        );
        assert_eq!(
            super::wrap_preserve("abcdefghij", 4),
            vec!["abcd", "efgh", "ij"]
        );
        assert_eq!(super::wrap_preserve("界界界界", 4), vec!["界界", "界界"]);
    }

    #[test]
    fn editor_renders_mid_line_cursor_and_lookahead() {
        assert_eq!(input_row_at("hello world", 5).trim_end(), "hello▏ world");
        assert_eq!(input_row_at("hello world", 0).trim_end(), "▏hello world");
        let long = format!("{}MIDDLE{}", "a".repeat(40), "z".repeat(40));
        let row = input_row_at(&long, 46);
        assert!(row.contains("MIDDLE▏z"), "got: {row:?}");
    }

    #[test]
    fn long_question_tail_is_reachable_and_context_scrolls() {
        use crate::model::{ChoiceOption, NewQuestion};

        let dir = tempfile::tempdir().unwrap();
        let store = crate::store::Store::open(dir.path());
        let long_url = "https://example.com/".to_string() + &"segment/".repeat(90);
        let question = format!("Header\n    {long_url}\nFINAL_MARKER");
        let context = (0..30)
            .map(|i| format!("ctx line {i}"))
            .collect::<Vec<_>>()
            .join("\n");
        store
            .create(NewQuestion {
                context,
                question,
                options: vec![ChoiceOption {
                    label: "Ok".into(),
                    pros: vec!["p".into()],
                    cons: vec!["c".into()],
                }],
            })
            .unwrap();
        let mut app = super::App::new(store);
        let top = screen_rows(&mut app, 100, 20).join("\n");
        assert!(!top.contains("FINAL_MARKER"), "expected overflow at top");
        // Jump to bottom of question: FINAL_MARKER must be visible.
        app.scroll_question_to(u16::MAX);
        let rows = screen_rows(&mut app, 100, 20);
        let full = rows.join("\n");
        assert!(full.contains("FINAL_MARKER"), "tail not reachable:\n{full}");
        assert!(
            rows[0].contains("v pager"),
            "scroll hint on border:\n{}",
            rows[0]
        );

        // Toggle context on and scroll down: later context lines become visible.
        app.toggle_context();
        let before = screen_rows(&mut app, 100, 20).join("\n");
        assert!(before.contains("ctx line 0"));
        assert!(!before.contains("ctx line 29"));
        app.scroll_context(100);
        let after = screen_rows(&mut app, 100, 20).join("\n");
        assert!(
            after.contains("ctx line 29"),
            "context did not scroll:\n{after}"
        );
    }
}
