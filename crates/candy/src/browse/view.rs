use super::{
    app::{App, Info, Screen},
    grid::{self, Thumb, Thumbs},
    listing::{Kind, display_text},
};
use crate::terminal::{self, DIACRITICS};
use ratatui::{
    Frame,
    layout::Rect,
    style::{Color, Modifier, Style},
    text::Line,
    widgets::{Block, Borders, List, ListState, Paragraph, Wrap},
};
use std::time::Instant;

#[derive(Clone, Copy)]
pub(super) struct Shown {
    pub generation: u64,
    pub id: u32,
    pub columns: u16,
    pub rows: u16,
}

pub(super) fn pixel_box(screen: Screen, list_width: u16) -> (u32, u32) {
    let limit = DIACRITICS.len() as u16;
    let cols = screen.columns.saturating_sub(list_width).min(limit);
    // The full-width viewer keeps a directory title above its image.
    let title_rows = u16::from(list_width == 0);
    let rows = screen.rows.saturating_sub(1 + title_rows).min(limit);
    (
        u32::from(cols) * screen.cell.0,
        u32::from(rows) * screen.cell.1,
    )
}

pub(super) fn span(width: u32, height: u32, cell: (u32, u32)) -> (u16, u16) {
    // The loader returns at most the pixel box (297 cells on either axis).
    (
        width.div_ceil(cell.0) as u16,
        height.div_ceil(cell.1) as u16,
    )
}

/// Centers an image's placeholder cells in `area`.
pub(super) fn draw_image(frame: &mut Frame, area: Rect, id: u32, columns: u16, rows: u16) {
    if columns > area.width || rows > area.height {
        return;
    }
    let x = area.x + (area.width - columns) / 2;
    let y = area.y + (area.height - rows) / 2;
    let mut symbol = String::with_capacity(16);
    let buffer = frame.buffer_mut();
    for row in 0..rows {
        for col in 0..columns {
            buffer[(x + col, y + row)]
                .set_symbol(terminal::placeholder(
                    &mut symbol,
                    row.into(),
                    col.into(),
                    (id >> 24) as usize,
                ))
                .set_fg(Color::Indexed(id as u8));
        }
    }
}

pub(super) fn draw(
    frame: &mut Frame,
    app: &App,
    list_state: &mut ListState,
    shown: Option<Shown>,
    thumbs: &Thumbs,
) {
    draw_at(frame, app, list_state, shown, thumbs, Instant::now());
}

fn draw_at(
    frame: &mut Frame,
    app: &App,
    list_state: &mut ListState,
    shown: Option<Shown>,
    thumbs: &Thumbs,
    now: Instant,
) {
    if let Some(offset) = app.help {
        super::help::draw(frame, offset);
        return;
    }
    #[cfg(feature = "media")]
    if let Some(state) = &app.playback {
        super::playback::draw(frame, app, state, shown);
        return;
    }
    let area = frame.area();
    let height = area.height.saturating_sub(1);
    // Placeholder sizes were computed for the app's screen; a frame of
    // another size is about to be replaced by a resize.
    let images = (area.width, area.height) == (app.screen.columns, app.screen.rows);
    if app.in_grid() {
        if height > 0 {
            frame.render_widget(
                title(app, area.width),
                Rect::new(area.x, area.y, area.width, 1),
            );
        }
        let tiles = Rect::new(
            area.x,
            area.y.saturating_add(1),
            area.width,
            height.saturating_sub(1),
        );
        grid::draw(frame, tiles, app, thumbs, images, now);
    } else {
        let width = app.list_width().min(area.width);
        let list = Rect::new(area.x, area.y, width, height);
        if width > 0 {
            draw_list(frame, list, app, list_state);
        }
        let title_rows = u16::from(app.in_viewer()).min(height);
        if title_rows > 0 {
            frame.render_widget(
                title(app, area.width),
                Rect::new(area.x, area.y, area.width, 1),
            );
        }
        let pane = Rect::new(
            list.right(),
            area.y + title_rows,
            area.width - width,
            height - title_rows,
        );
        if let Some(error) = &app.preview_error {
            centered_text(frame, pane, &format!("{error} — press r to retry"));
        } else if let Some(message) = empty_message(app) {
            centered_text(frame, pane, &message);
        } else if let Some(shown) = shown
            && shown.generation == app.generation
            && images
        {
            draw_image(frame, pane, shown.id, shown.columns, shown.rows);
        } else if app
            .loading_deadline()
            .is_some_and(|deadline| now >= deadline)
        {
            centered_text(frame, pane, "Loading…");
        }
    }
    if area.height > 0 {
        status(
            frame,
            Rect::new(area.x, area.y + height, area.width, 1),
            app,
            thumbs,
        );
    }
}

fn empty_message(app: &App) -> Option<String> {
    let none_here = || format!("No images in {}", app.listing.directory.display());
    match app.entry().map(|entry| entry.kind) {
        None => Some(none_here()),
        Some(Kind::Parent) if app.listing.entries.len() == 1 => Some(none_here()),
        Some(Kind::Folder) if matches!(app.info, Some(Info::Folder { images: 0, .. })) => {
            Some("No images".into())
        }
        #[cfg(feature = "media")]
        Some(Kind::Audio | Kind::Video) if matches!(&app.info, Some(Info::Media(m)) if m.video.is_none()) => {
            Some("Audio · Enter to play".into())
        }
        _ => None,
    }
}

pub(super) fn title(app: &App, width: u16) -> Line<'static> {
    let directory = &app.listing.directory;
    let title = std::env::home_dir()
        .and_then(|home| directory.strip_prefix(home).ok())
        .map_or_else(
            || directory.clone(),
            |rest| std::path::Path::new("~").join(rest),
        );
    let title = Line::from(display_text(&title.to_string_lossy()))
        .style(Style::new().add_modifier(Modifier::DIM));
    if title.width() > usize::from(width) {
        title.right_aligned()
    } else {
        title
    }
}

fn draw_list(frame: &mut Frame, list: Rect, app: &App, list_state: &mut ListState) {
    let borders = if list.width == app.screen.columns {
        Borders::NONE
    } else {
        Borders::RIGHT
    };
    let block = Block::new().borders(borders);
    let inner = block.inner(list);
    frame.render_widget(block, list);
    frame.render_widget(
        title(app, inner.width),
        Rect::new(inner.x, inner.y, inner.width, inner.height.min(1)),
    );
    let items =
        List::new(app.listing.entries.iter().map(|entry| {
            grid::fit_middle(&entry.name, usize::from(inner.width.saturating_sub(2)))
        }))
        .highlight_style(Style::new().add_modifier(Modifier::REVERSED))
        .highlight_symbol("> ");
    list_state.select(app.entry().map(|_| app.selected));
    frame.render_stateful_widget(
        items,
        Rect::new(
            inner.x,
            inner.y.saturating_add(1),
            inner.width,
            inner.height.saturating_sub(1),
        ),
        list_state,
    );
}

pub(super) fn centered_text(frame: &mut Frame, area: Rect, message: &str) {
    if area.is_empty() {
        return;
    }
    let line = Line::from(display_text(message));
    let lines = u16::try_from(line.width().div_ceil(usize::from(area.width)))
        .unwrap_or(u16::MAX)
        .clamp(1, area.height);
    let offset = (area.height - lines) / 2;
    let text = Paragraph::new(line).centered().wrap(Wrap { trim: true });
    frame.render_widget(
        text,
        Rect::new(area.x, area.y + offset, area.width, area.height - offset),
    );
}

fn count(n: usize, noun: &str) -> String {
    if n == 1 {
        format!("1 {noun}")
    } else {
        format!("{n} {noun}s")
    }
}

fn summary(images: usize, folders: usize) -> String {
    match (images, folders) {
        (0, 0) => "No images".into(),
        (_, 0) => count(images, "image"),
        (0, _) => count(folders, "folder"),
        _ => format!("{}, {}", count(images, "image"), count(folders, "folder")),
    }
}

fn compact_hint(width: u16, retry: bool) -> &'static str {
    let choices: &[&str] = if retry {
        &[
            "  r retry  ? help  q quit",
            "  r retry  ? q quit",
            "  r retry  ? q",
            "  r ? q",
            "? q",
            "q",
        ]
    } else {
        &["  ? help  q quit", "? q quit", "? q", "q"]
    };
    choices
        .iter()
        .copied()
        .find(|hint| Line::raw(*hint).width() <= usize::from(width))
        .unwrap_or("")
}

fn status(frame: &mut Frame, area: Rect, app: &App, thumbs: &Thumbs) {
    let entry = app.entry();
    let image = entry.is_some_and(|entry| entry.kind.is_file());
    let index = if image {
        format!(
            "{}/{}  ",
            app.selected - app.listing.first_file + 1,
            app.listing.files().len()
        )
    } else {
        String::new()
    };
    // The grid reads details from thumbnails; the list from its preview.
    let (info, error) = if app.in_grid() {
        match entry.and_then(|entry| thumbs.map.get(&entry.path)) {
            Some(Thumb::Ready { info, .. } | Thumb::Empty(info)) => (Some(info), None),
            Some(Thumb::Failed(error)) => (None, Some(error.as_str())),
            _ => (None, None),
        }
    } else {
        (app.info.as_ref(), app.preview_error.as_deref())
    };
    let details = match (info, error) {
        (
            Some(Info::File {
                metadata,
                file_size,
            }),
            _,
        ) => {
            let (w, h) = metadata.display_dimensions();
            let format = metadata.format.unwrap_or(&metadata.uti);
            vec![
                format!(
                    "  {format}  {w} × {h}  {}",
                    crate::inspect::human_size(*file_size)
                ),
                format!("  {format}  {w} × {h}"),
                format!("  {w} × {h}"),
                String::new(),
            ]
        }
        (Some(Info::Folder { images, folders }), _) => {
            vec![format!("  {}", summary(*images, *folders)), String::new()]
        }
        #[cfg(feature = "media")]
        (Some(Info::Media(metadata)), _) => {
            let kind = if metadata.video.is_some() {
                "Video"
            } else {
                "Audio"
            };
            let duration = metadata
                .duration
                .map(crate::media::timestamp)
                .unwrap_or_else(|| "--:--".into());
            vec![
                format!("  {kind}  {duration}"),
                format!("  {kind}"),
                String::new(),
            ]
        }
        (None, Some(error)) => vec![
            format!("  {}", display_text(error)),
            "  Cannot preview".into(),
            String::new(),
        ],
        (None, None) => vec![String::new()],
    };
    let context = match (image, app.screen.columns < 60) {
        _ if error.is_some() => "r retry",
        _ if entry.is_some_and(|entry| entry.kind.is_media()) => "⏎ play",
        (false, true) => "⏎ open",
        (false, false) => "⏎ open  ⌫ up",
        _ if app.viewer_from_grid() => "⏎ grid  e edit",
        _ if app.in_viewer() => "⏎ list  e edit",
        (true, true) => "⏎ view",
        _ if app.in_grid() => "⏎ view  ⇥ list  e edit",
        _ => "⏎ view  ⇥ grid  e edit",
    };
    let name = entry.map_or("", |entry| &entry.name);
    let width = usize::from(area.width);
    let index_width = index.len();
    let minimum_name = Line::raw(name)
        .width()
        .min(if app.screen.columns < 60 { 8 } else { 16 });
    let full_hint = format!("  {context}  ? help  q quit");
    let hint = if app.notice.is_none()
        && index_width
            + minimum_name
            + Line::raw(&details[0]).width()
            + Line::raw(&full_hint).width()
            <= width
    {
        full_hint.as_str()
    } else {
        compact_hint(area.width, error.is_some())
    };
    let hint_width = Line::raw(hint).width() as u16;
    let room = area.width.saturating_sub(hint_width);
    if let Some(notice) = &app.notice {
        frame.render_widget(
            Line::raw(grid::fit_middle(&display_text(notice), usize::from(room))),
            Rect::new(area.x, area.y, room, 1),
        );
    } else {
        let budget = usize::from(room).saturating_sub(index_width + minimum_name);
        let details = details
            .iter()
            .find(|text| Line::raw(*text).width() <= budget)
            .unwrap();
        let details_width = Line::raw(details).width() as u16;
        let index_width = index_width.min(usize::from(room)) as u16;
        let name_width = usize::from(room.saturating_sub(index_width + details_width))
            .min(Line::raw(name).width()) as u16;
        let mut x = area.x;
        for (line, width) in [
            (Line::raw(index), index_width),
            (
                Line::raw(grid::fit_middle(name, usize::from(name_width))),
                name_width,
            ),
            (Line::raw(details), details_width),
        ] {
            frame.render_widget(line, Rect::new(x, area.y, width, 1));
            // Keep metadata next to short names, rather than across empty space.
            x += width;
        }
    }
    frame.render_widget(
        Line::raw(hint),
        Rect::new(area.right() - hint_width, area.y, hint_width, 1),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::browse::app::{Action, Screen, sample_app};
    use ratatui::{Terminal, backend::TestBackend, buffer::Buffer};

    fn row(buf: &Buffer, y: u16) -> String {
        (0..buf.area.width).map(|x| buf[(x, y)].symbol()).collect()
    }

    #[test]
    fn error_hints_stay_inside_the_footer_at_every_compact_width() {
        let mut app = sample_app(&["broken.png"]);
        app.update(Action::Activate);
        let thumbs = Thumbs::default();
        app.preview_error = Some("Cannot read this image".into());
        for width in 1..=64 {
            app.screen.columns = width;
            let mut terminal = Terminal::new(TestBackend::new(width, 8)).unwrap();
            terminal
                .draw(|frame| status(frame, Rect::new(0, 7, width, 1), &app, &thumbs))
                .unwrap();
            let footer = row(terminal.backend().buffer(), 7);
            assert!(footer.contains('q'), "{width}: {footer}");
            if width >= 3 {
                assert!(footer.contains('?'), "{width}: {footer}");
            }
            if width >= 16 {
                assert!(footer.contains("r retry"), "{width}: {footer}");
            }
        }
    }

    #[test]
    fn loading_is_delayed_and_failure_replaces_it_with_retry_help() {
        for grid in [false, true] {
            let mut app = sample_app(&["a.png"]);
            app.update(Action::Resize(Screen {
                columns: 80,
                rows: 12,
                ..Screen::default()
            }));
            if grid {
                app.update(Action::ToggleGrid);
            }
            let mut thumbs = Thumbs::default();
            thumbs.retain(&app);
            let deadline = if grid {
                thumbs
                    .map
                    .get(&app.entry().unwrap().path)
                    .unwrap()
                    .loading_since()
                    .unwrap()
                    + super::super::LOADING_DELAY
            } else {
                app.loading_deadline().unwrap()
            };
            let mut terminal = Terminal::new(TestBackend::new(80, 12)).unwrap();
            for (now, visible) in [
                (deadline - std::time::Duration::from_millis(1), false),
                (deadline, true),
            ] {
                terminal
                    .draw(|frame| {
                        draw_at(frame, &app, &mut ListState::default(), None, &thumbs, now)
                    })
                    .unwrap();
                assert_eq!(
                    (0..11).any(|y| row(terminal.backend().buffer(), y).contains("Loading…")),
                    visible
                );
            }
            if grid {
                thumbs.map.insert(
                    app.entry().unwrap().path.clone(),
                    Thumb::Failed("Broken PNG".into()),
                );
            } else {
                app.apply_preview(app.generation, Err("Broken PNG".into()));
            }
            terminal
                .draw(|frame| {
                    draw_at(
                        frame,
                        &app,
                        &mut ListState::default(),
                        None,
                        &thumbs,
                        deadline,
                    )
                })
                .unwrap();
            assert!((0..11).all(|y| !row(terminal.backend().buffer(), y).contains("Loading…")));
            assert!(row(terminal.backend().buffer(), 11).contains("r retry"));
        }
    }

    #[test]
    fn narrow_status_keeps_help_quit_and_filename_ends_before_optional_details() {
        let mut app = sample_app(&["screenshot-2026-12-01-light.png"]);
        app.info = Some(Info::File {
            metadata: candy_macos::Metadata {
                uti: "public.png".into(),
                format: Some("PNG"),
                width: 1920,
                height: 1080,
                orientation: 1,
                color_model: None,
                depth: None,
                has_alpha: false,
                is_float: false,
                is_indexed: false,
                profile: None,
                dpi: None,
                images: 1,
            },
            file_size: 3_000_000,
        });
        for width in [100, 80, 70, 64, 59, 40, 24, 16, 8, 3, 1] {
            app.screen = Screen {
                columns: width,
                rows: 8,
                ..Screen::default()
            };
            let mut terminal = Terminal::new(TestBackend::new(width, 8)).unwrap();
            terminal
                .draw(|frame| {
                    draw(
                        frame,
                        &app,
                        &mut ListState::default(),
                        None,
                        &Thumbs::default(),
                    )
                })
                .unwrap();
            let footer = row(terminal.backend().buffer(), 7);
            if width >= 16 {
                assert!(footer.ends_with("? help  q quit"), "{width}: {footer}");
            }
            if width >= 40 {
                assert!(footer.contains(".png"), "{width}: {footer}");
            }
            if width >= 64 {
                assert!(footer.contains("1920 × 1080"), "{width}: {footer}");
            }
            assert!(footer.contains('q'));
        }
        app.notice = Some("Cannot open the selected file: permission denied".into());
        let mut terminal = Terminal::new(TestBackend::new(40, 8)).unwrap();
        terminal
            .draw(|frame| {
                draw(
                    frame,
                    &app,
                    &mut ListState::default(),
                    None,
                    &Thumbs::default(),
                )
            })
            .unwrap();
        assert!(row(terminal.backend().buffer(), 7).ends_with("? help  q quit"));
    }

    #[test]
    fn help_replaces_placeholders_and_scrolls_to_the_last_shortcut() {
        let mut app = sample_app(&["a.png"]);
        app.update(Action::Resize(Screen {
            columns: 40,
            rows: 8,
            ..Screen::default()
        }));
        app.update(Action::Activate);
        app.update(Action::ToggleHelp);
        let shown = Shown {
            generation: app.generation,
            id: 123,
            columns: 4,
            rows: 3,
        };
        let mut terminal = Terminal::new(TestBackend::new(40, 8)).unwrap();
        terminal
            .draw(|frame| {
                draw(
                    frame,
                    &app,
                    &mut ListState::default(),
                    Some(shown),
                    &Thumbs::default(),
                )
            })
            .unwrap();
        assert!(row(terminal.backend().buffer(), 0).contains("Keyboard shortcuts"));
        assert!((0..8).all(|y| !row(terminal.backend().buffer(), y).contains('\u{10eeee}')));
        app.update(Action::Last);
        terminal
            .draw(|frame| {
                draw(
                    frame,
                    &app,
                    &mut ListState::default(),
                    Some(shown),
                    &Thumbs::default(),
                )
            })
            .unwrap();
        assert!((1..7).any(|y| row(terminal.backend().buffer(), y).contains("Quit browser")));
        app.update(Action::Escape);
        terminal
            .draw(|frame| {
                draw(
                    frame,
                    &app,
                    &mut ListState::default(),
                    Some(shown),
                    &Thumbs::default(),
                )
            })
            .unwrap();
        assert!((0..7).any(|y| row(terminal.backend().buffer(), y).contains('\u{10eeee}')));
    }

    #[test]
    fn compact_lists_show_filenames_and_viewers_reserve_the_directory_title() {
        for columns in [40, 59, 60, 80] {
            let mut app = sample_app(&["../", "folder/", "a.png"]);
            app.update(Action::Resize(Screen {
                columns,
                rows: 12,
                ..Screen::default()
            }));
            app.update(Action::Last);
            let mut terminal = Terminal::new(TestBackend::new(columns, 12)).unwrap();
            terminal
                .draw(|frame| {
                    draw(
                        frame,
                        &app,
                        &mut ListState::default(),
                        None,
                        &Thumbs::default(),
                    )
                })
                .unwrap();
            assert!(row(terminal.backend().buffer(), 0).contains("/images"));
            assert!(row(terminal.backend().buffer(), 2).contains("folder/"));
            assert!(row(terminal.backend().buffer(), 3).contains("a.png"));
            if columns < 60 {
                assert!((0..11).all(|y| !row(terminal.backend().buffer(), y).contains('│')));
                assert!(app.loading_deadline().is_none());
                assert!(row(terminal.backend().buffer(), 11).contains("⏎ view"));
            }
            app.update(Action::Activate);
            let (width, height) = pixel_box(app.screen, app.list_width());
            let (image_columns, image_rows) = span(width, height, app.screen.cell);
            let shown = Shown {
                generation: app.generation,
                id: 123,
                columns: image_columns,
                rows: image_rows,
            };
            terminal
                .draw(|frame| {
                    draw(
                        frame,
                        &app,
                        &mut ListState::default(),
                        Some(shown),
                        &Thumbs::default(),
                    )
                })
                .unwrap();
            assert_eq!(row(terminal.backend().buffer(), 0).trim_end(), "/images");
            assert!(row(terminal.backend().buffer(), 1).contains('\u{10eeee}'));
            assert!(!row(terminal.backend().buffer(), 11).contains('\u{10eeee}'));
        }
    }

    #[test]
    fn list_clips_wide_names_and_draws_error_in_its_own_pane() {
        let mut app = sample_app(&["東京東京東京東京東京東京東京東京東京東京.png"]);
        app.screen = Screen {
            columns: 80,
            rows: 9,
            ..Screen::default()
        };
        app.preview_error = Some("Bad image".into());
        let mut terminal = Terminal::new(TestBackend::new(80, 9)).unwrap();
        terminal
            .draw(|frame| {
                draw(
                    frame,
                    &app,
                    &mut ListState::default(),
                    None,
                    &Thumbs::default(),
                )
            })
            .unwrap();
        let buf = terminal.backend().buffer();
        assert!(buf[(0, 1)].modifier.contains(Modifier::REVERSED));
        assert_eq!(buf[(2, 1)].symbol(), "東");
        assert_eq!(buf[(31, 1)].symbol(), "│");
        assert_eq!(buf[(32, 1)].symbol(), " ");
        assert_eq!(buf[(0, 8)].symbol(), "1");
        let middle: String = (32..80).map(|x| buf[(x, 3)].symbol()).collect();
        assert!(middle.contains("Bad image"));
    }

    #[test]
    fn fitted_cells_round_up_and_stay_within_the_diacritic_table() {
        let screen = Screen {
            columns: 800,
            rows: 500,
            cell: (10, 20),
        };
        assert_eq!(pixel_box(screen, 32), (2970, 5940));
        assert_eq!(span(13, 41, screen.cell), (2, 3));
        assert_eq!(
            pixel_box(
                Screen {
                    columns: 90,
                    rows: 10,
                    ..screen
                },
                30
            ),
            (600, 180)
        );
        assert_eq!(pixel_box(Screen::default(), 0), (0, 0));
    }

    #[test]
    fn centered_cells_name_their_image_row_and_column() {
        let mut app = sample_app(&["preview.png"]);
        app.screen = Screen {
            columns: 80,
            rows: 10,
            ..Screen::default()
        };
        let shown = Shown {
            id: (4 << 24) | 197,
            generation: 0,
            columns: 4,
            rows: 3,
        };
        let thumbs = Thumbs::default();
        let mut terminal = Terminal::new(TestBackend::new(80, 10)).unwrap();
        terminal
            .draw(|frame| draw(frame, &app, &mut ListState::default(), Some(shown), &thumbs))
            .unwrap();
        let buf = terminal.backend().buffer();
        let mut symbol = String::new();
        for row in 0..3u16 {
            for col in 0..4u16 {
                let cell = &buf[(54 + col, 3 + row)];
                assert_eq!(
                    cell.symbol(),
                    terminal::placeholder(&mut symbol, row.into(), col.into(), 4)
                );
                assert_eq!(cell.fg, Color::Indexed(197));
            }
        }
        for point in [(53, 3), (58, 5), (54, 2), (57, 6)] {
            assert_eq!(buf[point].symbol(), " ");
        }
        app.generation += 1;
        terminal
            .draw(|frame| draw(frame, &app, &mut ListState::default(), Some(shown), &thumbs))
            .unwrap();
        assert_eq!(terminal.backend().buffer()[(54, 3)].symbol(), " ");
    }

    #[test]
    fn folders_show_counts_and_empty_folders_say_so() {
        let mut app = sample_app(&["../", "cups/", "empty/", "a.png"]);
        app.update(Action::Resize(Screen {
            columns: 80,
            rows: 10,
            ..Screen::default()
        }));
        app.selected = 1;
        app.info = Some(Info::Folder {
            images: 14,
            folders: 1,
        });
        let mut terminal = Terminal::new(TestBackend::new(80, 10)).unwrap();
        let thumbs = Thumbs::default();
        terminal
            .draw(|frame| draw(frame, &app, &mut ListState::default(), None, &thumbs))
            .unwrap();
        let status = row(terminal.backend().buffer(), 9);
        assert!(status.starts_with("cups/  14 images, 1 folder"), "{status}");
        assert!(status.trim_end().ends_with("⏎ open  ⌫ up  ? help  q quit"));
        app.selected = 2;
        app.info = Some(Info::Folder {
            images: 0,
            folders: 0,
        });
        terminal
            .draw(|frame| draw(frame, &app, &mut ListState::default(), None, &thumbs))
            .unwrap();
        let buf = terminal.backend().buffer();
        assert!((0..9).any(|y| row(buf, y).contains("No images")));
        assert!(row(buf, 9).starts_with("empty/  No images"));
        // An emptied folder keeps only its parent link.
        let mut empty = sample_app(&["../"]);
        empty.screen = app.screen;
        terminal
            .draw(|frame| draw(frame, &empty, &mut ListState::default(), None, &thumbs))
            .unwrap();
        let buf = terminal.backend().buffer();
        assert!((0..9).any(|y| row(buf, y).contains("No images in /images")));
    }

    #[test]
    fn the_grid_frames_the_selection_and_names_every_tile() {
        let mut app = sample_app(&["../", "cups/", "a.png", "b.png", "02-high-priestess.webp"]);
        app.update(Action::Resize(Screen {
            columns: 100,
            rows: 30,
            cell: (18, 40),
        }));
        app.update(Action::ToggleGrid);
        app.update(Action::Last);
        app.update(Action::Previous);
        assert_eq!(app.entry().unwrap().name, "b.png");
        let mut thumbs = Thumbs::default();
        thumbs.retain(&app);
        thumbs.map.insert(
            "/images/b.png".into(),
            Thumb::Ready {
                id: (7 << 24) | 99,
                columns: 10,
                rows: 8,
                // Any details will do; the status line prints what it gets.
                info: Info::Folder {
                    images: 0,
                    folders: 0,
                },
            },
        );
        thumbs
            .map
            .insert("/images/a.png".into(), Thumb::Failed("Broken".into()));
        let mut terminal = Terminal::new(TestBackend::new(100, 30)).unwrap();
        terminal
            .draw(|frame| draw(frame, &app, &mut ListState::default(), None, &thumbs))
            .unwrap();
        let buf = terminal.backend().buffer();
        assert_eq!(row(buf, 0).trim_end(), "/images");
        // The fourth tile (columns 60..80) is selected and framed.
        assert_eq!(buf[(60, 1)].symbol(), "╭");
        assert_eq!(buf[(79, 14)].symbol(), "╯");
        assert_eq!(buf[(0, 1)].symbol(), " ", "unselected tiles have no frame");
        let names = row(buf, 13);
        for name in ["../", "cups/", "a.png", "b.png", "02-high-p…ess.webp"] {
            assert!(names.contains(name), "{names}");
        }
        assert!(buf[(68, 13)].modifier.contains(Modifier::REVERSED));
        assert!(!buf[(48, 13)].modifier.contains(Modifier::REVERSED));
        assert!(row(buf, 7).contains('↑') && row(buf, 7).contains("Cannot preview"));
        // A 10 × 8 thumbnail centered in the 18 × 11 box inside the frame.
        assert_eq!(buf[(65, 3)].fg, Color::Indexed(99));
        assert_eq!(buf[(64, 3)].symbol(), " ");
        assert_eq!(buf[(65, 2)].symbol(), " ");
        assert_eq!(buf[(74, 10)].fg, Color::Indexed(99));
        let status = row(buf, 29);
        assert!(status.starts_with("2/3  b.png  No images"), "{status}");
        assert!(
            status
                .trim_end()
                .ends_with("⏎ view  ⇥ list  e edit  ? help  q quit")
        );
        app.update(Action::Previous);
        terminal
            .draw(|frame| draw(frame, &app, &mut ListState::default(), None, &thumbs))
            .unwrap();
        assert!(row(terminal.backend().buffer(), 29).starts_with("1/3  a.png  Broken"));
    }
}
