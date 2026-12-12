//! The thumbnail grid: geometry, uploaded thumbnails and tile drawing.
use super::{
    app::{App, Info, Screen},
    listing::Kind,
    loader::Thumbnail,
    view,
};
use crate::terminal::DIACRITICS;
use ratatui::{
    Frame,
    layout::Rect,
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType},
};
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    time::Instant,
};

/// Target tile width in cells, frame included.
const TILE_COLUMNS: u16 = 20;
/// The viewer may retain the grid while replacing its current image.
pub(super) const MAX_THUMBNAILS: usize = crate::terminal::IMAGE_ID_COUNT - 2;

/// Tiles are a frame drawn around the selection, a square image box and a
/// name row. The folder title and the status line take one row each.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Grid {
    pub columns: usize,
    pub rows: usize,
    pub tile_width: u16,
    pub tile_height: u16,
    pub left: u16,
}

impl Grid {
    pub fn new(screen: Screen) -> Self {
        let height = screen.rows.saturating_sub(2);
        let columns = (screen.columns / TILE_COLUMNS).clamp(1, MAX_THUMBNAILS as u16);
        let tile_width = screen.columns / columns;
        let limit = DIACRITICS.len() as u16;
        let inner = tile_width.saturating_sub(2).min(limit);
        let square = (u32::from(inner) * screen.cell.0 + screen.cell.1 / 2) / screen.cell.1;
        // Shorten the box rather than show a single row of tiles.
        let fit = if height / 2 >= 6 {
            height / 2 - 3
        } else {
            height.saturating_sub(3)
        };
        let image_rows = u16::try_from(square)
            .unwrap_or(u16::MAX)
            .min(fit)
            .min(limit)
            .max(1);
        let rows = (height / (image_rows + 3)).min(MAX_THUMBNAILS as u16 / columns);
        // Spread the rows left below the last tile over the boxes, which
        // lets portrait images grow; wide ones stay limited by the width.
        let tile_height = height
            .checked_div(rows)
            .map_or(image_rows + 3, |height| height.min(limit + 3));
        Self {
            columns: usize::from(columns),
            rows: usize::from(rows),
            tile_width,
            tile_height,
            left: (screen.columns - columns * tile_width) / 2,
        }
    }

    pub fn page(&self) -> usize {
        self.rows.max(1) * self.columns
    }

    fn inner_width(&self) -> u16 {
        self.tile_width
            .saturating_sub(2)
            .min(DIACRITICS.len() as u16)
    }

    fn image_rows(&self) -> u16 {
        self.tile_height - 3
    }

    /// The pixel box each thumbnail is fitted to.
    pub fn image_size(&self, cell: (u32, u32)) -> (u32, u32) {
        (
            u32::from(self.inner_width()) * cell.0,
            u32::from(self.image_rows()) * cell.1,
        )
    }
}

pub(super) enum Thumb {
    Loading(Instant),
    /// Sent as a local tmux file the terminal has not read yet.
    Uploading(Instant),
    Ready {
        id: u32,
        columns: u16,
        rows: u16,
        info: Info,
    },
    /// A folder without a cover image.
    Empty(Info),
    Failed(String),
}

impl Thumb {
    pub fn loading_since(&self) -> Option<Instant> {
        match self {
            Self::Loading(since) | Self::Uploading(since) => Some(*since),
            _ => None,
        }
    }
}

/// Thumbnails uploaded for one folder listing at one tile size.
#[derive(Default)]
pub(super) struct Thumbs {
    directory: PathBuf,
    scans: u64,
    size: (u32, u32),
    cell: (u32, u32),
    pub map: HashMap<PathBuf, Thumb>,
}

impl Thumbs {
    pub fn is_current(&self, request: &Thumbnail) -> bool {
        request.scans == self.scans && request.size == self.size
    }

    /// Forgets thumbnails of another listing or tile size, and those more
    /// than a page off screen. Their IDs are deleted after the next frame.
    pub fn retain(&mut self, app: &App) {
        let size = app.grid().image_size(app.screen.cell);
        // A font change can leave the same pixel box but change how many
        // cells a Kitty placement spans. Reuse only matching placements.
        if self.directory != app.listing.directory
            || self.scans != app.scans
            || self.size != size
            || self.cell != app.screen.cell
        {
            self.map.clear();
            self.directory.clone_from(&app.listing.directory);
            self.scans = app.scans;
            self.size = size;
            self.cell = app.screen.cell;
        }
        let kept: HashSet<&Path> = app.listing.entries[app.kept_tiles()]
            .iter()
            .map(|entry| entry.path.as_path())
            .collect();
        self.map.retain(|path, _| kept.contains(path.as_path()));
        if app.in_grid() && self.size.0 > 0 && self.size.1 > 0 {
            let now = Instant::now();
            for entry in &app.listing.entries[app.kept_tiles()] {
                if entry.kind != Kind::Parent {
                    self.map
                        .entry(entry.path.clone())
                        .or_insert(Thumb::Loading(now));
                }
            }
        }
    }

    pub fn loading_deadline(&self, app: &App, after: Instant) -> Option<Instant> {
        if !app.in_grid() {
            return None;
        }
        app.listing.entries[app.visible_tiles()]
            .iter()
            .filter_map(|entry| self.map.get(&entry.path)?.loading_since())
            .map(|since| since + super::LOADING_DELAY)
            .filter(|deadline| *deadline > after)
            .min()
    }

    fn missing_path(&self, path: &Path) -> bool {
        matches!(self.map.get(path), None | Some(Thumb::Loading(_)))
    }

    /// Thumbnails to decode, most wanted first: the selection, the screen,
    /// the next page, then the previous one.
    pub fn missing(&self, app: &App) -> Vec<Thumbnail> {
        if !app.in_grid() || self.size.0 == 0 || self.size.1 == 0 {
            return Vec::new();
        }
        let visible = app.visible_tiles();
        if visible.is_empty() {
            return Vec::new();
        }
        let kept = app.kept_tiles();
        let order = std::iter::once(app.selected)
            .chain(visible.clone())
            .chain(visible.end..kept.end)
            .chain((kept.start..visible.start).rev());
        let mut seen = HashSet::new();
        order
            .filter_map(|index| app.listing.entries.get(index))
            .filter(|entry| entry.kind != Kind::Parent && self.missing_path(&entry.path))
            .filter(|entry| seen.insert(&entry.path))
            .map(|entry| Thumbnail {
                scans: self.scans,
                path: entry.path.clone(),
                folder: entry.kind == Kind::Folder,
                size: self.size,
            })
            .collect()
    }

    /// Whether a decoded thumbnail still belongs on screen or near it.
    pub fn wants(&self, app: &App, request: &Thumbnail) -> bool {
        self.is_current(request)
            && self.missing_path(&request.path)
            && app.listing.entries[app.kept_tiles()]
                .iter()
                .any(|entry| entry.path == request.path)
    }

    pub fn ids(&self) -> impl Iterator<Item = u32> + '_ {
        self.map.values().filter_map(|thumb| match thumb {
            Thumb::Ready { id, .. } => Some(*id),
            _ => None,
        })
    }
}

/// Draws the visible tiles. `images` is false while the frame and the
/// thumbnails disagree about the screen size.
pub(super) fn draw(
    frame: &mut Frame,
    area: Rect,
    app: &App,
    thumbs: &Thumbs,
    images: bool,
    now: Instant,
) {
    let grid = app.grid();
    let image_rows = grid.image_rows();
    for index in app.visible_tiles() {
        let entry = &app.listing.entries[index];
        let row = (index / grid.columns - app.grid_top) as u16;
        let column = (index % grid.columns) as u16;
        let tile = Rect::new(
            area.x + grid.left + column * grid.tile_width,
            area.y + row * grid.tile_height,
            grid.tile_width,
            grid.tile_height,
        )
        .intersection(area);
        if tile.width < 3 || tile.height < grid.tile_height {
            continue;
        }
        let selected = index == app.selected;
        if selected {
            frame.render_widget(Block::bordered().border_type(BorderType::Rounded), tile);
        }
        let inner = Rect::new(tile.x + 1, tile.y + 1, tile.width - 2, image_rows);
        match (entry.kind, thumbs.map.get(&entry.path)) {
            (Kind::Parent, _) => note(frame, inner, "↑"),
            (
                _,
                Some(Thumb::Ready {
                    id, columns, rows, ..
                }),
            ) if images => view::draw_image(frame, inner, *id, *columns, *rows),
            (_, Some(Thumb::Empty(Info::Folder { images: 0, .. }))) => {
                note(frame, inner, "No images");
            }
            #[cfg(feature = "media")]
            (_, Some(Thumb::Empty(Info::Media(_)))) => note(frame, inner, "Audio"),
            (_, Some(Thumb::Failed(_))) => note(frame, inner, "Cannot preview"),
            (_, Some(thumb))
                if thumb
                    .loading_since()
                    .is_some_and(|since| now >= since + super::LOADING_DELAY) =>
            {
                note(frame, inner, "Loading…");
            }
            _ => {}
        }
        let name = Rect::new(inner.x, inner.bottom(), inner.width, 1);
        let style = if selected {
            Style::new().add_modifier(Modifier::REVERSED)
        } else {
            Style::new()
        };
        frame.render_widget(
            Line::from(Span::styled(
                fit_middle(&entry.name, usize::from(name.width)),
                style,
            ))
            .centered(),
            name,
        );
    }
}

/// A dim one-line note centered in a tile, omitted when it does not fit.
fn note(frame: &mut Frame, area: Rect, text: &str) {
    let line = Line::from(text).style(Style::new().add_modifier(Modifier::DIM));
    if line.width() > usize::from(area.width) || area.height == 0 {
        return;
    }
    let row = Rect::new(area.x, area.y + area.height / 2, area.width, 1);
    frame.render_widget(line.centered(), row);
}

/// Shortens a name to `width` columns by replacing its middle with an
/// ellipsis, keeping numbers and extensions at both ends readable. Match
/// Ratatui's grapheme boundaries, including decomposed jamo and joined emoji.
pub(super) fn fit_middle(text: &str, width: usize) -> String {
    let span = Span::raw(text);
    if span.width() <= width {
        return text.to_owned();
    }
    if width == 0 {
        return String::new();
    }
    let symbols: Vec<_> = span
        .styled_graphemes(Style::new())
        .map(|g| g.symbol)
        .collect();
    let budget = width - 1;
    let mut used = 0;
    let mut result = String::new();
    for &symbol in &symbols {
        let cells = Span::raw(symbol).width();
        if used + cells > budget.div_ceil(2) {
            break;
        }
        result.push_str(symbol);
        used += cells;
    }
    result.push('…');
    let mut tail = symbols.len();
    for &symbol in symbols.iter().rev() {
        let cells = Span::raw(symbol).width();
        if used + cells > budget {
            break;
        }
        used += cells;
        tail -= 1;
    }
    result.extend(symbols[tail..].iter().copied());
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::browse::app::{Action, sample_app};

    #[test]
    fn large_grids_leave_room_for_the_viewer_and_its_replacement() {
        let names: Vec<_> = (0..1200).map(|i| format!("{i:04}.png")).collect();
        let mut app = sample_app(&names.iter().map(String::as_str).collect::<Vec<_>>());
        app.update(Action::ToggleGrid);
        let mut thumbs = Thumbs::default();
        for (columns, rows) in [(300, 80), (500, 170), (100, 4)] {
            app.update(Action::Resize(Screen {
                columns,
                rows,
                ..Screen::default()
            }));
            for action in [
                Action::First,
                Action::PageDown,
                Action::PageDown,
                Action::Last,
            ] {
                app.update(action);
                thumbs.retain(&app);
                let requests = thumbs.missing(&app);
                if rows < 6 {
                    assert!(requests.is_empty());
                    continue;
                }
                assert!(app.visible_tiles().contains(&app.selected));
                assert!(
                    app.visible_tiles()
                        .all(|i| thumbs.map.contains_key(&app.listing.entries[i].path))
                );
                assert_eq!(requests.len(), app.kept_tiles().len());
                let mut ids = crate::terminal::ImageIds::new();
                for _ in 0..requests.len() + 2 {
                    assert!(ids.next().is_some(), "requested {} tiles", requests.len());
                }
            }
        }
    }

    #[test]
    fn changing_cell_metrics_replaces_placements_even_when_pixel_size_matches() {
        let mut app = sample_app(&["a.png"]);
        app.update(Action::Resize(Screen {
            columns: 100,
            rows: 26,
            cell: (8, 16),
        }));
        app.update(Action::ToggleGrid);
        let mut thumbs = Thumbs::default();
        thumbs.retain(&app);
        let size = thumbs.size;
        thumbs.map.insert(
            app.entry().unwrap().path.clone(),
            Thumb::Ready {
                id: 16,
                columns: 18,
                rows: 9,
                info: Info::Folder {
                    images: 1,
                    folders: 0,
                },
            },
        );
        app.update(Action::Resize(Screen {
            columns: 78,
            cell: (6, 16),
            ..app.screen
        }));
        thumbs.retain(&app);
        assert_eq!(thumbs.size, size);
        assert_eq!(thumbs.ids().count(), 0);
        assert_eq!(thumbs.missing(&app).len(), 1);
    }

    #[test]
    fn tiles_fill_the_width_and_keep_two_rows_when_they_can() {
        let screen = |columns, rows| Screen {
            columns,
            rows,
            cell: (18, 40),
        };
        // Square 18 × 8 boxes fit two rows; the spare rows make them 18 × 11.
        let grid = Grid::new(screen(100, 30));
        assert_eq!(
            (
                grid.columns,
                grid.rows,
                grid.tile_width,
                grid.tile_height,
                grid.left
            ),
            (5, 2, 20, 14, 0)
        );
        assert_eq!(grid.image_size((18, 40)), (18 * 18, 11 * 40));
        // A square box would allow one row; shorter boxes keep two.
        let short = Grid::new(screen(76, 26));
        assert_eq!((short.columns, short.rows, short.tile_width), (3, 2, 25));
        assert_eq!(short.tile_height, 12);
        assert_eq!(short.left, 0);
        let tiny = Grid::new(screen(10, 4));
        assert_eq!((tiny.columns, tiny.rows, tiny.image_rows()), (1, 0, 1));
        assert_eq!(Grid::new(Screen::default()).image_size((8, 16)), (0, 16));
        let centered = Grid::new(screen(103, 30));
        assert_eq!((centered.tile_width, centered.left), (20, 1));
    }

    #[test]
    fn long_names_keep_both_ends_and_whole_characters() {
        assert_eq!(fit_middle("cups-01-ace.webp", 16), "cups-01-ace.webp");
        assert_eq!(
            fit_middle("02-high-priestess.webp", 17),
            "02-high-…ess.webp"
        );
        assert_eq!(Line::raw(fit_middle("東京東京東京.png", 9)).width(), 9);
        // Decomposed syllables keep their vowel and final jamo on either side.
        let han = "\u{1112}\u{1161}\u{11ab}";
        assert_eq!(
            fit_middle(&format!("{han}{han}{han}.png"), 7),
            format!("{han}….png")
        );
        assert_eq!(fit_middle(&format!("abcdef{han}"), 6), format!("abc…{han}"));
        for cluster in ["👨‍👩‍👧‍👦", "👩🏽‍💻", "🇰🇷"] {
            assert_eq!(
                fit_middle(&format!("{cluster}abcde.png"), 5),
                format!("{cluster}…ng")
            );
            assert_eq!(
                fit_middle(&format!("abcdef{cluster}"), 5),
                format!("ab…{cluster}")
            );
        }
        assert_eq!(fit_middle("abc", 0), "");
        assert_eq!(fit_middle("abcdef", 1), "…");
    }
}
