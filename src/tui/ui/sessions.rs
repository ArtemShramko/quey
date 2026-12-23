//! The Sessions pane. Each session is one selectable item, even when its
//! usage takes several lines.

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, HighlightSpacing, List, ListItem, Paragraph, Wrap};

use super::{App, Focus, display_width, wrap_words};
use crate::sessions::{Session, State};

const MARKER: &str = "> ";
const GAP: usize = 2;
const MIN_NAME: usize = 8;

pub(super) fn draw(frame: &mut Frame, app: &mut App, area: Rect) {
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
    let inner = block.inner(area);
    let items = session_items(&app.sessions, inner);
    // A resize or a shorter quota report can make the whole list fit again.
    if items.iter().map(ListItem::height).sum::<usize>() <= usize::from(inner.height) {
        *app.sessions_state.offset_mut() = 0;
    }
    let mut list = List::new(items)
        .block(block)
        .highlight_symbol(MARKER)
        .highlight_spacing(HighlightSpacing::Always);
    if app.focus == Focus::Sessions {
        list = list.highlight_style(Style::new().reversed());
        app.sessions_state.select(Some(app.session_selected));
    } else {
        app.sessions_state.select(None);
    }
    frame.render_stateful_widget(list, area, &mut app.sessions_state);
}

fn session_items(sessions: &[Session], inner: Rect) -> Vec<ListItem<'_>> {
    let width = usize::from(inner.width).saturating_sub(display_width(MARKER));
    let agent_width = column_width(sessions.iter().map(|s| s.agent.label()));
    let state_width = column_width(sessions.iter().map(|s| s.state.label()));
    let with_state = agent_width + state_width + 2 * GAP + MIN_NAME;
    let show_state = width >= with_state;
    let inline_limit = width.saturating_sub(with_state + GAP);

    // Only readings that fit contribute to the shared usage column.
    let rows: Vec<_> = sessions
        .iter()
        .map(|session| {
            let (inline, below) = usage(session, inline_limit, width);
            (session, inline, below)
        })
        .collect();
    let usage_width = column_width(rows.iter().map(|(_, inline, _)| inline.as_str()));
    rows.into_iter()
        .map(|(session, inline, below)| {
            let mut spans = vec![column(session.agent.label(), agent_width).bold()];
            if show_state {
                let state = column(session.state.label(), state_width);
                spans.push(match session.state {
                    State::Working => state.yellow(),
                    State::Idle => state.green(),
                    State::Waiting => state.red(),
                    State::Other(_) => state.dim(),
                });
            }
            if usage_width > 0 {
                spans.push(Span::raw(column(&inline, usage_width)));
            }
            spans.push(if session.name.is_empty() {
                Span::raw(format!("pid {}", session.pid))
            } else {
                Span::raw(&session.name)
            });
            // Ratatui only draws whole items. Keep the heading selectable even
            // if the pane is too short for every limit.
            let mut lines = vec![Line::from(spans)];
            let room = usize::from(inner.height.saturating_sub(1));
            lines.extend(below.into_iter().take(room).map(Line::from));
            ListItem::new(lines)
        })
        .collect()
}

fn column_width<'a>(cells: impl Iterator<Item = &'a str>) -> usize {
    cells.map(display_width).max().unwrap_or(0)
}

fn column(text: &str, width: usize) -> String {
    format!("{text}{}", " ".repeat(width - display_width(text) + GAP))
}

/// Return either the inline column or continuation lines. Wrap between
/// windows so that a label such as "alpha 1h" stays with its percentage.
fn usage(session: &Session, inline_limit: usize, width: usize) -> (String, Vec<String>) {
    let windows: Vec<_> = session
        .usage
        .iter()
        .map(|window| {
            format!("{} {:.0}%", window.label, window.used_percent)
                .trim_start()
                .to_string()
        })
        .collect();
    let text = windows.join(" ");
    if display_width(&text) <= inline_limit {
        return (text, Vec::new());
    }

    let mut lines: Vec<String> = Vec::new();
    for window in windows {
        let cells = display_width(&window);
        if let Some(last) = lines.last_mut()
            && display_width(last) + 1 + cells <= width
        {
            last.push(' ');
            last.push_str(&window);
        } else if cells > width {
            lines.extend(wrap_words(&window, width));
        } else {
            lines.push(window);
        }
    }
    (String::new(), lines)
}
