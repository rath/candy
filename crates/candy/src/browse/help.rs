//! Scrollable keyboard reference. It occupies the frame without changing the selection.
use super::app::Screen;
use ratatui::{
    Frame,
    layout::Rect,
    style::{Modifier, Style},
    text::Line,
    widgets::Paragraph,
};

const BINDINGS: &[(&str, &str)] = &[
    ("Up/k Down/j", "Previous/next row or list item"),
    ("Left/h Right/l Space", "Previous/next item"),
    ("Page Up / Page Down", "Previous/next page"),
    ("Home/g End/G", "First/last item"),
    ("Enter", "Open folder or view image; again to return"),
    ("Tab / Shift-Tab", "Switch between list and grid"),
    ("Backspace", "Open parent folder"),
    ("e", "Open selected image in the editor"),
    ("r", "Refresh folder and retry previews"),
    ("Esc", "Return from viewer/grid, or quit list"),
    ("?", "Show or close keyboard help"),
    ("q / Ctrl-C", "Quit browser"),
];

fn lines(width: u16) -> Vec<Line<'static>> {
    let width = usize::from(width.max(1));
    let mut lines = Vec::new();
    for (keys, action) in BINDINGS {
        if width >= 64 {
            lines.push(Line::raw(format!("{keys:<22}{action}")));
            continue;
        }
        let text = format!("{keys}: {action}");
        let mut line = String::new();
        // The reference is ASCII; wrap words ourselves so scrolling uses
        // exactly the same line count at every terminal width.
        for word in text.split_whitespace() {
            if !line.is_empty() && line.len() + 1 + word.len() > width {
                lines.push(Line::raw(std::mem::take(&mut line)));
            }
            if !line.is_empty() {
                line.push(' ');
            }
            for c in word.chars() {
                if line.len() == width {
                    lines.push(Line::raw(std::mem::take(&mut line)));
                }
                line.push(c);
            }
        }
        lines.push(Line::raw(line));
    }
    lines
}

pub(super) fn max_scroll(screen: Screen) -> u16 {
    let count = lines(screen.columns).len();
    count.saturating_sub(usize::from(screen.rows.saturating_sub(2).max(1))) as u16
}

pub(super) fn draw(frame: &mut Frame, offset: u16) {
    let area = frame.area();
    if area.is_empty() {
        return;
    }
    frame.render_widget(
        Line::raw("Keyboard shortcuts").style(Style::new().add_modifier(Modifier::BOLD)),
        Rect::new(area.x, area.y, area.width, 1),
    );
    if area.height > 1 {
        frame.render_widget(
            Paragraph::new(lines(area.width)).scroll((offset, 0)),
            Rect::new(
                area.x,
                area.y + 1,
                area.width,
                area.height.saturating_sub(2),
            ),
        );
        let hint = if area.width >= 40 {
            "Up/Down scroll  ?/Esc close  q quit"
        } else {
            "Esc close  q quit"
        };
        frame.render_widget(
            Line::raw(hint),
            Rect::new(area.x, area.bottom() - 1, area.width, 1),
        );
    }
}
