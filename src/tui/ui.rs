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
    // Leave room for at least eight cells of the session name after the marker.
    let available = usize::from(block.inner(area).width.saturating_sub(2));
    let show_state = agent_width + state_width + 4 + 8 <= available;
    let show_usage =
        usage_width > 0 && agent_width + state_width + usage_width + 6 + 8 <= available;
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
            let mut spans = vec![
                format!("{:<agent_width$}", session.agent.label()).bold(),
                Span::raw("  "),
            ];
            if show_state {
                spans.extend([state, Span::raw("  ")]);
            }
            if show_usage {
                spans.push(Span::raw(format!("{usage:<usage_width$}  ")));
            }
            spans.push(Span::raw(if session.name.is_empty() {
                format!("pid {}", session.pid)
            } else {
                session.name.clone()
            }));
            ListItem::new(Line::from(spans))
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

    let question_text = wrapped(&question.question).bold();
    let total_q_lines = question_text.line_count(inner.width).max(1);
    // The options get room for the tallest one, up to two thirds of the pane.
    // The question and context scroll, so they share what is left.
    let options = option_items(&question, inner.width);
    let tallest = options.iter().map(Text::height).max().unwrap_or(0) + 2;
    let reserved = tallest.min(usize::from(inner.height) * 2 / 3) as u16;
    let spare = inner.height - reserved;
    let question_height = (total_q_lines.min(usize::from(u16::MAX)) as u16)
        .min(if app.show_context { spare / 2 } else { spare })
        .max(1);
    let context_text = wrapped(&question.context).dim();
    let total_ctx_lines = context_text.line_count(inner.width.saturating_sub(2));
    let context_height = if app.show_context {
        (total_ctx_lines + 2)
            .min(usize::from(spare.saturating_sub(question_height)))
            .max(3) as u16
    } else {
        0
    };
    let answer_height = match &question.answer {
        Some(Answer::FreeText { text }) => {
            let options_height = options.iter().map(Text::height).sum::<usize>() + 2;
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
    app.question_rows = question_area.height;
    let block = if max_scroll > 0 {
        let hint = format!(" J/K +{} ", max_scroll - app.question_scroll);
        base_block.title(Line::from(hint).dim().right_aligned())
    } else {
        base_block
    };
    frame.render_widget(block, area);
    frame.render_widget(
        question_text.scroll((app.question_scroll, 0)),
        question_area,
    );

    if app.show_context {
        let ctx_visible = usize::from(context_area.height.saturating_sub(2));
        let max_ctx_scroll = total_ctx_lines
            .saturating_sub(ctx_visible)
            .min(usize::from(u16::MAX)) as u16;
        app.context_scroll = app.context_scroll.min(max_ctx_scroll);
        app.context_rows = ctx_visible as u16;
        let mut ctx_block = Block::bordered().title(" context (agent notes, c hides) ");
        if max_ctx_scroll > 0 {
            let hint = format!(" [/] scroll, {} more ", max_ctx_scroll - app.context_scroll);
            ctx_block = ctx_block.title(Line::from(hint).dim().right_aligned());
        }
        frame.render_widget(
            context_text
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
    let rows = usize::from(options_area.height.saturating_sub(2));
    let open = !question.is_answered();
    let other = if open {
        "   cut: choose it, then J/K"
    } else {
        &format!("   cut: quey get {} shows all", question.id)
    };
    let chosen = (open && app.focus == Focus::Options).then_some(app.option_selected);
    app.option_cut = false;
    let mut items = Vec::with_capacity(options.len());
    for (i, option) in options.into_iter().enumerate() {
        // With two rows, keep the label and scroll one line at a time.
        let scroll = chosen == Some(i) && option.height() > rows && rows >= 2;
        let skip = scroll.then(|| usize::from(app.option_offset()));
        let (item, skip) = fit(option, rows, skip, other);
        if chosen == Some(i) {
            app.option_scroll = (app.current_id(), i, skip as u16);
            app.option_cut = scroll;
        }
        items.push(item);
    }
    app.option_rows = rows.saturating_sub(2).max(1) as u16;
    let options = items;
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

/// A `List` draws nothing for an item taller than its area, so a taller option
/// keeps its first line and a notice. The option being chosen (`skip` is set)
/// shows the lines from `skip` on, which J/K move; the others show `other`.
/// Returns the item and the `skip` it used.
fn fit<'a>(
    mut option: Text<'a>,
    rows: usize,
    skip: Option<usize>,
    other: &str,
) -> (ListItem<'a>, usize) {
    if option.height() <= rows {
        return (ListItem::new(option), 0);
    }
    // Two rows or fewer hold no notice, so they show the text instead.
    let notice = rows > 2;
    let shown = if notice {
        rows - 2
    } else {
        rows.saturating_sub(1)
    };
    let rest = option.lines.split_off(1);
    let from = skip.map_or(0, |skip| skip.min(rest.len() - shown));
    let below = rest.len() - shown - from;
    option.lines.extend(rest.into_iter().skip(from).take(shown));
    if notice {
        let notice = match skip {
            Some(_) => format!("   J/K: {from} lines above, {below} below"),
            None => other.to_string(),
        };
        option.lines.push(Line::from(notice.yellow()));
    }
    (ListItem::new(option), from)
}

fn option_items(question: &Question, width: u16) -> Vec<Text<'_>> {
    let text_width = width.saturating_sub(9) as usize;
    let mut items: Vec<Text> = question
        .options
        .iter()
        .enumerate()
        .map(|(i, option)| {
            let mut lead = format!("{}. ", i + 1);
            let mut lines = Vec::new();
            for piece in wrap_words(&option.label, text_width) {
                lines.push(Line::from(vec![lead.bold(), piece.bold()]));
                lead = "   ".to_string();
            }
            for pro in &option.pros {
                push_bullet(&mut lines, "+", pro, text_width, |s| s.green());
            }
            for con in &option.cons {
                push_bullet(&mut lines, "-", con, text_width, |s| s.red());
            }
            lines.push(Line::raw(""));
            Text::from(lines)
        })
        .collect();
    items.push(Text::from(vec![
        Line::from(vec![
            format!("{}. ", question.options.len() + 1).bold(),
            "Free text".bold(),
        ]),
        Line::from(vec![Span::raw("   "), "type your own answer".dim()]),
    ]));
    items
}

fn draw_options(
    frame: &mut Frame,
    app: &mut App,
    answered: bool,
    items: Vec<ListItem<'_>>,
    area: Rect,
) {
    let rows: usize = items.iter().map(ListItem::height).sum();
    let all = format!(
        " Options offered: quey get {} shows all ",
        app.current_id().unwrap_or_default()
    );
    let title = if answered && rows + 2 > usize::from(area.height) {
        &all
    } else if answered {
        " Options offered "
    } else if app.focus == Focus::Options {
        " Options: Enter answers, Esc goes back "
    } else {
        " Options: Tab or Enter to choose "
    };
    let heights: Vec<usize> = items.iter().map(ListItem::height).collect();
    let block = Block::bordered().title(title);
    let inner = block.inner(area);
    let mut list = List::new(items);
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
    // Once the selection moves past the last item shown, a List draws only up
    // to it. The second pass starts at the offset the first one settled on
    // and draws every item that fits.
    frame.render_stateful_widget(&list, inner, &mut app.options_state);
    frame.render_stateful_widget(&list, inner, &mut app.options_state);
    // A List draws whole items only, so say how many it left out.
    let mut room = usize::from(inner.height);
    let shown = heights[app.options_state.offset().min(heights.len())..]
        .iter()
        .take_while(|height| room.checked_sub(**height).map(|left| room = left).is_some())
        .count();
    let hidden = heights.len() - shown;
    // A block one row tall has its top and bottom border on the same row.
    let block = if hidden > 0 && !answered && area.height >= 2 {
        block.title_bottom(Line::from(format!(" {hidden} more ")).right_aligned())
    } else {
        block
    };
    frame.render_widget(block, area);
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
            "Enter save   Ctrl+J newline   Left/Right move   Ctrl+W/U edit   Esc cancel"
        }
        (Mode::Browse, Focus::Questions) => {
            "j/k move   Enter open   Tab options   PgUp/PgDn sessions   J/K g/G scroll   f filter   c context   r reload   q quit"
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

/// Word-wraps to `width` terminal columns and breaks words longer than that.
fn wrap_words(text: &str, width: usize) -> Vec<String> {
    let width = width.max(8);
    let mut lines = Vec::new();
    for raw in text.replace('\t', "    ").lines() {
        let mut current = String::new();
        let mut current_width = 0usize;
        for word in raw.split(' ').flat_map(|word| pieces(word, width)) {
            let word_width = display_width(&word);
            let needed = current_width + usize::from(!current.is_empty()) + word_width;
            if !current.is_empty() && needed > width {
                lines.push(std::mem::take(&mut current));
                current_width = 0;
            }
            if !current.is_empty() {
                current.push(' ');
                current_width += 1;
            }
            current.push_str(&word);
            current_width += word_width;
        }
        lines.push(current);
    }
    if lines.is_empty() {
        lines.push(String::new());
    }
    lines
}

/// `word` in pieces no wider than `width`; all but the last fill it, so
/// `wrap_words` puts each on its own line.
fn pieces(word: &str, width: usize) -> Vec<String> {
    let mut pieces = vec![String::new()];
    let mut used = 0;
    for symbol in word.graphemes(true) {
        let cells = display_width(symbol);
        if used + cells > width {
            pieces.push(String::new());
            used = 0;
        }
        pieces.last_mut().unwrap().push_str(symbol);
        used += cells;
    }
    pieces
}

/// Wraps the way it draws, so `line_count` gives the exact scroll range. Tabs
/// become spaces because ratatui drops control characters.
fn wrapped(text: &str) -> Paragraph<'static> {
    Paragraph::new(text.replace('\t', "    ")).wrap(Wrap { trim: false })
}

/// Columns `s` takes when drawn; ratatui leaves control characters out.
fn display_width(s: &str) -> usize {
    s.graphemes(true)
        .filter(|g| !g.contains(char::is_control))
        .map(|g| usize::from(g.cell_width()))
        .sum()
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
        let narrow = screen_rows(&mut app, 80, 24).join("\n");
        assert!(
            narrow.contains("Session watcher") && narrow.contains("Look around"),
            "{narrow}"
        );
    }

    #[test]
    fn wraps_on_words_and_keeps_blank_lines() {
        assert_eq!(
            wrap_words("one two three four", 9),
            vec!["one two", "three", "four"]
        );
        assert_eq!(wrap_words("a\n\nb", 20), vec!["a", "", "b"]);
        assert_eq!(wrap_words("a  b", 20), vec!["a  b"]);
        assert_eq!(wrap_words("", 20), vec![""]);
        assert_eq!(
            wrap_words("see /a/very/long/path ok", 8),
            vec!["see", "/a/very/", "long/pat", "h ok"]
        );
        assert_eq!(wrap_words("界界界界界", 9), vec!["界界界界", "界"]);
        assert_eq!(wrap_words("red\x1b[31m\x07", 20).len(), 1);
    }

    #[test]
    fn every_line_of_a_question_and_its_context_can_be_scrolled_to() {
        use crate::model::NewQuestion;

        let dir = tempfile::tempdir().unwrap();
        let store = crate::store::Store::open(dir.path());
        let lines = |name: &str| (10..40).map(|i| format!("{name}{i}\n")).collect::<String>();
        let label = "a label much longer than the pane is wide ".repeat(2) + "TAIL";
        let option = crate::model::ChoiceOption {
            label,
            pros: vec!["p\n".repeat(5)],
            cons: vec!["c\n".repeat(5)],
        };
        for _ in 0..2 {
            store
                .create(NewQuestion {
                    context: lines("ctx"),
                    question: lines("line"),
                    options: vec![option.clone()],
                })
                .unwrap();
        }
        let mut app = super::App::new(store);
        app.toggle_context();
        let mut seen = String::new();
        for _ in 0..40 {
            seen += &screen_rows(&mut app, 80, 24).join("\n");
            app.scroll_question(5);
            app.scroll_context(3);
        }
        for i in 10..40 {
            assert!(seen.contains(&format!("line{i}")), "line{i}");
            assert!(seen.contains(&format!("ctx{i}")), "ctx{i}");
        }
        assert!(seen.contains("TAIL"), "the whole label is drawn");

        app.activate();
        app.activate(); // answers q0001; q0002 opens at its top
        assert_eq!((app.question_scroll, app.context_scroll), (0, 0));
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
            rows[0].contains("J/K +"),
            "scroll hint on border:\n{}",
            rows[0]
        );

        // Toggle context on and scroll down: later context lines become visible.
        app.toggle_context();
        let before = screen_rows(&mut app, 100, 20).join("\n");
        assert!(before.contains("ctx line 0"));
        assert!(!before.contains("ctx line 29"));
        app.context_scroll = u16::MAX;
        let after = screen_rows(&mut app, 100, 20).join("\n");
        assert!(
            after.contains("ctx line 29"),
            "context did not scroll:\n{after}"
        );
    }

    #[test]
    fn the_selected_option_is_drawn_however_long_the_rest_is() {
        use crate::model::{ChoiceOption, NewQuestion};

        for (question_lines, bullet_words) in [(2, 12), (40, 12), (2, 120), (40, 120)] {
            let bullet = "word ".repeat(bullet_words);
            let option = |label: &str| ChoiceOption {
                label: label.into(),
                pros: vec![bullet.clone(), bullet.clone()],
                cons: vec![bullet.clone(), bullet.clone()],
            };
            let dir = tempfile::tempdir().unwrap();
            let store = crate::store::Store::open(dir.path());
            store
                .create(NewQuestion {
                    context: "context\n".repeat(30),
                    question: "question\n".repeat(question_lines),
                    options: vec![option("First"), option("Second")],
                })
                .unwrap();
            let mut app = super::App::new(store);
            app.toggle_focus();
            for context in [false, true] {
                app.show_context = context;
                for (selected, label) in ["1. First", "2. Second", "3. Free text"]
                    .into_iter()
                    .enumerate()
                {
                    app.option_selected = selected;
                    let screen = screen_rows(&mut app, 80, 24).join("\n");
                    let case = format!("{question_lines} {bullet_words} {context}:\n{screen}");
                    assert!(screen.contains(label), "{case}");
                    let tiny = screen_rows(&mut app, 40, 12).join("\n");
                    assert!(tiny.contains(label), "{tiny}");
                    let cut = bullet_words == 120 && selected < 2;
                    assert!(!cut || screen.contains("J/K: 0 lines above"), "{case}");
                }
            }
        }
    }

    fn option(label: &str, pros: Vec<String>) -> crate::model::ChoiceOption {
        crate::model::ChoiceOption {
            label: label.into(),
            pros,
            cons: vec!["a con".into(), "another con".into()],
        }
    }

    #[test]
    fn options_left_out_of_the_pane_are_counted() {
        use crate::model::NewQuestion;

        let dir = tempfile::tempdir().unwrap();
        let store = crate::store::Store::open(dir.path());
        let pros = vec!["a pro".to_string(), "another pro".to_string()];
        store
            .create(NewQuestion {
                context: "c".into(),
                question: "Which store?\nIt holds the queue.".into(),
                options: ["Postgres", "SQLite", "Redis"]
                    .map(|label| option(label, pros.clone()))
                    .into(),
            })
            .unwrap();
        let mut app = super::App::new(store);
        let screen = screen_rows(&mut app, 80, 24).join("\n");
        assert!(!screen.contains("3. Redis"), "{screen}");
        assert!(screen.contains(" 2 more "), "{screen}");
        app.toggle_focus();
        app.move_selection(3);
        let screen = screen_rows(&mut app, 80, 24).join("\n");
        assert!(screen.contains("4. Free text"), "{screen}");
        assert!(
            screen.contains(" 1 more "),
            "option 1 is now above: {screen}"
        );
    }

    #[test]
    fn j_and_k_scroll_through_a_cut_option() {
        use crate::model::NewQuestion;
        use crate::tui::{Event, KeyCode, KeyEvent, KeyModifiers, handle_event};

        let dir = tempfile::tempdir().unwrap();
        let store = crate::store::Store::open(dir.path());
        let pros = (10..60).map(|i| format!("pro{i}")).collect();
        store
            .create(NewQuestion {
                context: "c".into(),
                question: "Go?".into(),
                options: vec![option("Tall", pros)],
            })
            .unwrap();
        let mut app = super::App::new(store);
        let press = |app: &mut super::App, c| {
            let key = KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE);
            handle_event(app, Event::Key(key));
        };
        let first = screen_rows(&mut app, 80, 24).join("\n");
        assert!(first.contains("cut: choose it, then J/K"), "{first}");
        app.toggle_focus();
        let mut seen = String::new();
        for _ in 0..20 {
            seen += &screen_rows(&mut app, 80, 24).join("\n");
            press(&mut app, 'J');
        }
        for i in 10..60 {
            assert!(seen.contains(&format!("pro{i}")), "pro{i}");
        }
        assert!(seen.contains("another con"));
        assert!(seen.contains(" 0 below"));
        for _ in 0..20 {
            press(&mut app, 'K');
        }
        let top = screen_rows(&mut app, 80, 24).join("\n");
        assert!(top.contains("J/K: 0 lines above"), "{top}");
        assert_eq!(
            app.question_scroll, 0,
            "J/K moved the option, not the question"
        );

        press(&mut app, 'J');
        app.move_selection(1); // Free text, which fits
        screen_rows(&mut app, 80, 24);
        app.move_selection(-1);
        let back = screen_rows(&mut app, 80, 24).join("\n");
        assert!(
            back.contains("J/K: 0 lines above"),
            "the option opens at its top: {back}"
        );
    }

    #[test]
    fn the_count_is_right_after_the_list_scrolls_down() {
        use crate::model::NewQuestion;

        let dir = tempfile::tempdir().unwrap();
        let store = crate::store::Store::open(dir.path());
        let one = |label: &str| crate::model::ChoiceOption {
            label: label.into(),
            pros: vec!["a pro".into()],
            cons: vec!["a con".into()],
        };
        store
            .create(NewQuestion {
                context: "c".into(),
                question: "Which?".into(),
                options: ["A", "B", "C", "D", "E"].map(one).into(),
            })
            .unwrap();
        let mut app = super::App::new(store);
        app.toggle_focus();
        app.move_selection(4); // option 5
        let screen = screen_rows(&mut app, 80, 24).join("\n");
        assert!(screen.contains("6. Free text"), "{screen}");
        assert!(screen.contains(" 1 more "), "{screen}");
    }

    #[test]
    fn j_and_k_scroll_the_question_when_the_option_fits() {
        use crate::model::NewQuestion;
        use crate::tui::{Event, KeyCode, KeyEvent, KeyModifiers, handle_event};

        let dir = tempfile::tempdir().unwrap();
        let store = crate::store::Store::open(dir.path());
        store
            .create(NewQuestion {
                context: "c".into(),
                question: "line\n".repeat(40),
                options: vec![option("Short", vec!["a pro".into()])],
            })
            .unwrap();
        let mut app = super::App::new(store);
        app.toggle_focus();
        screen_rows(&mut app, 80, 24);
        let key = KeyEvent::new(KeyCode::Char('J'), KeyModifiers::NONE);
        handle_event(&mut app, Event::Key(key));
        assert!(app.question_scroll > 0);
    }

    #[test]
    fn two_visible_rows_allow_scrolling_to_the_last_con() {
        use crate::model::NewQuestion;
        let dir = tempfile::tempdir().unwrap();
        let store = crate::store::Store::open(dir.path());
        store
            .create(NewQuestion {
                context: "c".into(),
                question: "long question\n".repeat(10),
                options: vec![option("Choice", vec!["pro".into()])],
            })
            .unwrap();
        let mut app = super::App::new(store);
        app.toggle_focus();
        let mut seen = String::new();
        for _ in 0..5 {
            seen += &screen_rows(&mut app, 80, 10).join("\n");
            assert!(app.option_cut);
            app.scroll_option(1);
        }
        assert!(seen.contains("another con"), "{seen}");
    }

    #[test]
    fn an_option_in_two_rows_shows_text_not_a_notice() {
        let tall =
            ratatui::text::Text::from((0..10).map(|i| format!("line {i}\n")).collect::<String>());
        let (item, _) = super::fit(tall, 2, None, "notice");
        assert_eq!(item.height(), 2);
        let text = format!("{item:?}");
        assert!(
            text.contains("line 1") && !text.contains("notice"),
            "{text}"
        );
    }
}
