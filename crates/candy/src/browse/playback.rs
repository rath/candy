//! Playback state belongs to the selected viewer, never to a background selection.
use super::{
    Session, Target,
    app::{App, Info, Screen},
    loader::{Format, Rendered},
    view,
};
use crate::media::{self, Metadata, Settings};
use ratatui::{
    Frame,
    layout::Rect,
    style::{Modifier, Style},
    text::Line,
    widgets::Paragraph,
};

#[derive(Default)]
pub(super) struct State {
    started: bool,
    pub metadata: Option<Metadata>,
    pub position: f64,
    pub seek: f64,
    pub paused: bool,
    pub ended: bool,
    pub error: Option<String>,
}

pub(super) fn pixel_box(screen: Screen) -> (u32, u32) {
    view::pixel_box(
        Screen {
            rows: screen.rows.saturating_sub(2),
            ..screen
        },
        0,
    )
}

impl Session {
    pub(super) fn playback(&mut self, app: &mut App, tx: &std::sync::mpsc::Sender<super::Message>) {
        let Some(state) = &mut app.playback else {
            self.player = None;
            return;
        };
        if let Some(error) = &app.preview_error {
            state.error = Some(error.clone());
            self.player = None;
            return;
        }
        let path = app.listing.entries[app.selected].path.clone();
        let size = pixel_box(app.screen);
        let settings = Settings {
            generation: app.generation,
            position: state.seek,
            paused: state.paused,
            muted: app.muted,
        };
        // Dropping the old player interrupts even a stalled FFprobe. Only a
        // seek or resize within the same playback may reuse cached metadata.
        if !state.started || self.player.as_ref().is_some_and(|p| p.path != path) {
            self.player = None;
        }
        if self.player.is_none() && state.error.is_none() {
            let tx = tx.clone();
            match media::Player::start(path, settings, move || {
                let _ = tx.send(super::Message::Playback);
            }) {
                Ok(player) => {
                    self.player = Some(player);
                    state.started = true;
                }
                Err(error) => state.error = Some(format!("{error:#}")),
            }
        }
        let Some(player) = &self.player else {
            return;
        };
        player.configure(settings);
        // Keep an unsent frame while help is open, while paused, or while tmux
        // still owns the previous file. This also preserves a paused resize.
        let can_upload = app.help.is_none()
            && size.0 > 0
            && size.1 > 0
            && !self
                .pending
                .iter()
                .any(|p| matches!(p.target, Target::Preview(_)));
        let Some(update) = player
            .take(can_upload)
            .filter(|u| u.generation == app.generation)
        else {
            return;
        };
        state.metadata = update.metadata.or(state.metadata.take());
        state.position = update.position;
        state.ended = update.ended;
        state.error = update.error;
        if state.error.is_some() {
            self.player = None;
            return;
        }
        // One in-flight video file at most. The worker keeps only its latest frame.
        if let Some(frame) = update.frame
            && let Some(metadata) = state.metadata.clone()
        {
            let image = Rendered {
                data: frame.rgb,
                format: Format::Rgb,
                display_size: metadata
                    .video
                    .as_ref()
                    .map(|video| media::display_size(video, size)),
                width: frame.width,
                height: frame.height,
                info: Info::Media(metadata),
            };
            if let Err(error) = self.upload(app, image) {
                app.playback.as_mut().unwrap().error = Some(format!("{error:#}"));
                self.player = None;
            }
        }
    }
}

pub(super) fn draw(frame: &mut Frame, app: &App, state: &State, shown: Option<view::Shown>) {
    let area = frame.area();
    if area.is_empty() {
        return;
    }
    frame.render_widget(
        view::title(app, area.width),
        Rect::new(area.x, area.y, area.width, 1),
    );
    if area.height >= 2 {
        let name = app.entry().map_or("", |e| e.name.as_str());
        frame.render_widget(
            Line::raw(super::grid::fit_middle(name, area.width as usize))
                .style(Style::new().add_modifier(Modifier::BOLD)),
            Rect::new(area.x, area.y + 1, area.width, 1),
        );
    }
    let pane = Rect::new(
        area.x,
        area.y.saturating_add(2),
        area.width,
        area.height.saturating_sub(4),
    );
    if let Some(error) = state.error.as_ref().or(app.preview_error.as_ref()) {
        view::centered_text(frame, pane, &format!("{error} — r retry"));
    } else if state.metadata.as_ref().is_some_and(|m| m.video.is_none()) {
        view::centered_text(frame, pane, "Audio");
    } else if let Some(shown) = shown.filter(|s| s.generation == app.generation) {
        view::draw_image(frame, pane, shown.id, shown.columns, shown.rows);
    } else if state.ended {
        view::centered_text(frame, pane, "End of video — Space to replay");
    } else {
        view::centered_text(frame, pane, "Loading…");
    }
    if area.height >= 3 {
        let status = if state.error.is_some() {
            "Stopped"
        } else if state.ended {
            "Finished"
        } else if state.paused {
            "Paused"
        } else if state.metadata.is_none() {
            "Loading"
        } else {
            "Playing"
        };
        let duration = state
            .metadata
            .as_ref()
            .and_then(|m| m.duration)
            .map(media::timestamp)
            .unwrap_or_else(|| "--:--".into());
        let sound = if app.muted {
            " · Muted"
        } else if state.metadata.as_ref().is_some_and(|m| m.audio.is_none()) {
            " · No audio"
        } else {
            ""
        };
        let time = format!(
            "{status}  {} / {duration}{sound}",
            media::timestamp(state.position)
        );
        frame.render_widget(
            Paragraph::new(time),
            Rect::new(area.x, area.bottom() - 2, area.width, 1),
        );
    }
    if area.height >= 4 {
        let hints: &[&str] = if state.error.is_some() {
            &[
                "r retry  ↑/↓ file  Esc back  ? help  q quit",
                "r retry  Esc back  ? q",
                "r  Esc back  ? q",
            ]
        } else if state.ended {
            &[
                "Space replay  ←/→ seek 5s  m mute  ↑/↓ file  Esc back  ? help  q quit",
                "Space replay  ←/→ seek  Esc back  ? q",
                "Space replay  Esc back  ? q",
                "Space  Esc back  ? q",
            ]
        } else {
            &[
                "Space pause/play  ←/→ seek 5s  m mute  ↑/↓ file  Esc back  ? help  q quit",
                "Space pause/play  ←/→ seek  m mute  Esc back  ? q",
                "Space toggle  ←/→ seek  Esc back  ? q",
                "Space toggle  Esc back  ? q",
                "Space  Esc back  ? q",
            ]
        };
        let hint = hints
            .iter()
            .copied()
            .chain(["Esc back ? q", "Esc ? q", "q"])
            .find(|hint| Line::raw(*hint).width() <= usize::from(area.width))
            .unwrap_or("");
        frame.render_widget(
            Line::raw(hint),
            Rect::new(area.x, area.bottom() - 1, area.width, 1),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::browse::app::{Action, sample_app};
    use ratatui::{Terminal, backend::TestBackend};

    #[test]
    fn large_playback_fills_its_pane_without_covering_titles_or_controls() {
        let mut app = sample_app(&["movie.mp4"]);
        app.update(Action::Resize(Screen {
            columns: 160,
            rows: 64,
            cell: (10, 20),
        }));
        app.update(Action::Activate);
        let video = media::Video {
            index: 0,
            width: 1600,
            height: 1200,
            aspect: 4.0 / 3.0,
        };
        let display = media::display_size(&video, pixel_box(app.screen));
        assert_eq!(display, (1600, 1200));
        let (columns, rows) = view::span(display.0, display.1, app.screen.cell);
        assert_eq!((columns, rows), (160, 60));
        app.playback.as_mut().unwrap().metadata = Some(Metadata {
            duration: Some(60.0),
            video: Some(video),
            audio: None,
        });
        let shown = view::Shown {
            generation: app.generation,
            id: 0x0100_0010,
            columns,
            rows,
        };
        let mut terminal = Terminal::new(TestBackend::new(160, 64)).unwrap();
        terminal
            .draw(|f| view::draw(f, &app, Some(shown), &super::super::grid::Thumbs::default()))
            .unwrap();
        let buffer = terminal.backend().buffer();
        for y in 0..64 {
            for x in 0..160 {
                assert_eq!(
                    buffer[(x, y)].symbol().starts_with('\u{10eeee}'),
                    (2..62).contains(&y),
                    "cell ({x}, {y})"
                );
            }
        }
        let line = |y| {
            (0..160)
                .map(|x| buffer[(x, y)].symbol())
                .collect::<String>()
        };
        assert!(line(1).contains("movie.mp4"));
        assert!(line(62).contains("Playing"));
        assert!(line(63).contains("Esc back"));
    }

    #[test]
    fn media_starts_only_in_the_viewer_and_keeps_controls_across_resize() {
        let mut app = sample_app(&["movie.mp4", "sound.mp3", "still.png"]);
        app.update(Action::Resize(Screen {
            columns: 80,
            rows: 24,
            ..Screen::default()
        }));
        assert!(app.playback.is_none());
        assert!(app.update(Action::Edit).is_empty());
        app.update(Action::Activate);
        assert!(app.playback.is_some());
        let state = app.playback.as_mut().unwrap();
        state.position = 12.0;
        state.metadata = Some(Metadata {
            duration: Some(20.0),
            video: None,
            audio: Some(0),
        });
        app.update(Action::Space);
        app.update(Action::Mute);
        app.update(Action::Next);
        assert_eq!(app.selected, 0);
        let state = app.playback.as_ref().unwrap();
        assert!(state.paused && app.muted);
        assert_eq!(state.seek, 17.0);
        app.update(Action::Resize(Screen {
            columns: 40,
            ..app.screen
        }));
        let state = app.playback.as_ref().unwrap();
        assert!(state.paused && app.muted);
        assert_eq!(state.seek, 17.0);
        app.update(Action::Next);
        assert_eq!(app.playback.as_ref().unwrap().seek, 20.0);
        app.update(Action::ToggleHelp);
        app.update(Action::Previous);
        assert_eq!(app.playback.as_ref().unwrap().seek, 20.0);
        app.update(Action::Escape);
        assert!(app.playback.is_some());
        app.update(Action::Down);
        assert_eq!(app.selected, 1);
        assert_eq!(app.playback.as_ref().unwrap().position, 0.0);
        assert!(app.muted);
        app.update(Action::Down);
        assert!(app.playback.is_none() && app.muted);
        app.update(Action::Escape);
        app.update(Action::First);
        app.update(Action::Activate);
        assert!(app.playback.is_some() && app.muted);
        let state = app.playback.as_mut().unwrap();
        state.started = true;
        state.position = 8.0;
        state.paused = true;
        app.update(Action::Rescan);
        let state = app.playback.as_ref().unwrap();
        assert!(!state.started && !state.paused && app.muted);
        assert_eq!(state.seek, 0.0);
        app.update(Action::Mute);
        assert!(!app.muted);
        assert!(!sample_app(&["other.mp3"]).muted);
    }

    #[test]
    fn seeking_to_eof_without_a_frame_offers_replay_and_restarts_the_clock() {
        let mut app = sample_app(&["movie.mp4"]);
        app.update(Action::Resize(Screen {
            columns: 80,
            rows: 12,
            ..Screen::default()
        }));
        app.update(Action::Activate);
        let state = app.playback.as_mut().unwrap();
        state.position = 5.0;
        state.ended = true;
        let mut terminal = Terminal::new(TestBackend::new(80, 12)).unwrap();
        terminal
            .draw(|f| draw(f, &app, app.playback.as_ref().unwrap(), None))
            .unwrap();
        let text: String = terminal
            .backend()
            .buffer()
            .content
            .iter()
            .map(|c| c.symbol())
            .collect();
        assert!(text.contains("Space to replay") && text.contains("Space replay"));
        assert!(!text.contains("Loading"));
        app.update(Action::Space);
        let state = app.playback.as_ref().unwrap();
        assert!(!state.ended && !state.paused);
        assert_eq!(state.seek, 0.0);
        app.playback.as_mut().unwrap().ended = true;
        app.update(Action::Resize(Screen {
            rows: 13,
            ..app.screen
        }));
        assert!(!app.playback.unwrap().ended);
    }

    #[test]
    fn audio_view_has_transport_status_and_keeps_escape_at_narrow_widths() {
        for (width, height) in [(100, 24), (44, 12), (25, 8), (12, 5)] {
            let mut app = sample_app(&["음성 recording.mp3"]);
            app.update(Action::Resize(Screen {
                columns: width,
                rows: height,
                ..Screen::default()
            }));
            app.update(Action::Activate);
            let state = app.playback.as_mut().unwrap();
            state.metadata = Some(Metadata {
                duration: Some(90.0),
                video: None,
                audio: Some(0),
            });
            state.position = 12.0;
            state.paused = true;
            let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
            terminal
                .draw(|f| view::draw(f, &app, None, &super::super::grid::Thumbs::default()))
                .unwrap();
            let buffer = terminal.backend().buffer();
            let text = (0..height)
                .map(|y| {
                    (0..width)
                        .map(|x| buffer[(x, y)].symbol())
                        .collect::<String>()
                })
                .collect::<Vec<_>>()
                .join("\n");
            assert!(
                text.contains("Audio") && text.contains("Paused") && text.contains("Esc back"),
                "{text}"
            );
            if width >= 44 {
                assert!(text.contains("0:12 / 1:30"), "{text}");
            }
        }
    }
}
