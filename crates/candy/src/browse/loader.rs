use super::{
    Message,
    app::{Info, Request},
    listing::Listing,
};
use anyhow::{Context, Result};
use std::{
    collections::VecDeque,
    panic::catch_unwind,
    path::{Path, PathBuf},
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::Sender,
    },
    thread,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Thumbnail {
    pub scans: u64,
    pub path: PathBuf,
    pub folder: bool,
    pub size: (u32, u32),
}

/// The latest preview request, then thumbnails in the order the grid wants
/// them. Each new thumbnail list replaces the queue; requests being decoded
/// or awaiting acknowledgement by the event loop are not queued twice.
#[derive(Default)]
struct Mailbox {
    preview: Option<Request>,
    thumbnails: VecDeque<Thumbnail>,
    busy: Vec<Thumbnail>,
    closed: bool,
}

#[derive(Default)]
pub(super) struct Loader {
    mailbox: Arc<(Mutex<Mailbox>, Condvar)>,
    cancel: Arc<AtomicBool>,
    workers: Vec<(thread::JoinHandle<()>, Arc<AtomicBool>)>,
}

enum Job {
    Preview(Request),
    Thumbnail(Thumbnail),
}

impl Mailbox {
    fn next(&mut self) -> Option<Job> {
        if let Some(request) = self.preview.take() {
            return Some(Job::Preview(request));
        }
        let thumbnail = self.thumbnails.pop_front()?;
        self.busy.push(thumbnail.clone());
        Some(Job::Thumbnail(thumbnail))
    }
}

impl Loader {
    pub fn start(tx: Sender<Message>) -> Result<Self> {
        let mut loader = Self::default();
        let workers = thread::available_parallelism().map_or(2, |n| n.get().clamp(2, 4));
        for index in 0..workers {
            let mailbox = Arc::clone(&loader.mailbox);
            let tx = tx.clone();
            let cancel = loader.cancel.clone();
            let external = Arc::new(AtomicBool::new(false));
            let active = external.clone();
            let worker = thread::Builder::new()
                .name(format!("candy-preview-{index}"))
                .spawn(move || work(&mailbox, &tx, &cancel, &active))?;
            loader.workers.push((worker, external));
        }
        Ok(loader)
    }

    pub fn request(&self, request: Request) {
        let (lock, ready) = &*self.mailbox;
        lock.lock().unwrap().preview = Some(request);
        ready.notify_one();
    }

    pub fn thumbnails(&self, list: Vec<Thumbnail>) {
        let (lock, ready) = &*self.mailbox;
        let mut mailbox = lock.lock().unwrap();
        let Mailbox {
            thumbnails, busy, ..
        } = &mut *mailbox;
        *thumbnails = list
            .into_iter()
            .filter(|thumbnail| !busy.contains(thumbnail))
            .collect();
        ready.notify_all();
    }

    /// Release a request only after the event loop accepted or discarded its
    /// result. The next sync can then retry anything that is still missing.
    pub fn acknowledge(&self, request: &Thumbnail) {
        self.mailbox
            .0
            .lock()
            .unwrap()
            .busy
            .retain(|busy| busy != request);
    }
}

impl Drop for Loader {
    fn drop(&mut self) {
        let (lock, ready) = &*self.mailbox;
        lock.lock().unwrap().closed = true;
        self.cancel.store(true, Ordering::Release);
        ready.notify_all();
        // Native image workers own no subprocesses. Only wait for external
        // decoders, whose nonblocking reads check cancellation every 5 ms.
        for (worker, external) in self.workers.drain(..) {
            if external.load(Ordering::Acquire) {
                let _ = worker.join();
            }
        }
    }
}

fn work(
    mailbox: &(Mutex<Mailbox>, Condvar),
    tx: &Sender<Message>,
    cancel: &AtomicBool,
    external: &AtomicBool,
) {
    let (lock, ready) = mailbox;
    loop {
        let job = {
            let mut state = ready
                .wait_while(lock.lock().unwrap(), |m| {
                    !m.closed && m.preview.is_none() && m.thumbnails.is_empty()
                })
                .unwrap();
            if state.closed {
                return;
            }
            let job = state.next().unwrap();
            let (path, folder) = match &job {
                Job::Preview(r) => (&r.path, r.folder),
                Job::Thumbnail(t) => (&t.path, t.folder),
            };
            // Set under the mailbox lock so Drop cannot miss a child that is
            // about to start and skip joining its owner.
            external.store(
                !folder && super::listing::media_kind(path).is_some(),
                Ordering::Release,
            );
            job
        };
        let sent = match job {
            Job::Preview(request) => tx.send(Message::Preview {
                generation: request.generation,
                result: guarded(
                    &request.path,
                    request.folder,
                    request.max_width,
                    request.max_height,
                    cancel,
                ),
            }),
            Job::Thumbnail(thumbnail) => {
                let result = guarded(
                    &thumbnail.path,
                    thumbnail.folder,
                    thumbnail.size.0,
                    thumbnail.size.1,
                    cancel,
                );
                tx.send(Message::Thumbnail {
                    request: thumbnail,
                    result,
                })
            }
        };
        external.store(false, Ordering::Release);
        if sent.is_err() {
            return;
        }
    }
}

fn guarded(
    path: &Path,
    folder: bool,
    max_width: u32,
    max_height: u32,
    cancel: &AtomicBool,
) -> Result<Loaded, String> {
    catch_unwind(|| load(path, folder, max_width, max_height, cancel))
        .map_err(|_| String::from("Image decoder panicked"))
        .and_then(|r| r.map_err(|error| format!("{error:#}")))
}

pub(super) struct Rendered {
    pub data: Vec<u8>,
    pub format: Format,
    /// Optional terminal placement in pixels, separate from encoded dimensions.
    pub display_size: Option<(u32, u32)>,
    pub width: u32,
    pub height: u32,
    pub info: Info,
}

pub(super) enum Format {
    Png,
    #[cfg(feature = "media")]
    Rgb,
}

pub(super) enum Loaded {
    Picture(Rendered),
    /// A folder with nothing to show; its counts still go in the status line.
    Empty(Info),
}

fn load(
    path: &Path,
    folder: bool,
    max_width: u32,
    max_height: u32,
    _cancel: &AtomicBool,
) -> Result<Loaded> {
    if !folder {
        #[cfg(feature = "media")]
        if super::listing::media_kind(path).is_some() {
            let (metadata, frame) = crate::media::preview(path, (max_width, max_height), _cancel)?;
            let info = Info::Media(metadata);
            return Ok(match frame {
                Some(frame) => Loaded::Picture(Rendered {
                    data: frame.rgb,
                    format: Format::Rgb,
                    display_size: None,
                    width: frame.width,
                    height: frame.height,
                    info,
                }),
                None => Loaded::Empty(info),
            });
        }
        let preview = candy_macos::load_preview(path, max_width, max_height)?;
        let info = Info::File {
            metadata: preview.metadata,
            file_size: preview.file_size,
        };
        return render(preview.pixels, info).map(Loaded::Picture);
    }
    // A folder shows its first image, the one opening it would select.
    let listing = Listing::scan(path)?;
    let info = Info::Folder {
        images: listing
            .files()
            .iter()
            .filter(|e| e.kind == super::listing::Kind::Image)
            .count(),
        folders: listing.folders(),
    };
    let Some(cover) = listing
        .files()
        .iter()
        .find(|e| e.kind == super::listing::Kind::Image)
    else {
        return Ok(Loaded::Empty(info));
    };
    let preview = candy_macos::load_preview(&cover.path, max_width, max_height)
        .with_context(|| format!("Cannot preview folder cover {}", cover.path.display()))?;
    render(preview.pixels, info).map(Loaded::Picture)
}

fn render(pixels: image::RgbaImage, info: Info) -> Result<Rendered> {
    let (width, height) = pixels.dimensions();
    Ok(Rendered {
        data: crate::terminal::encode_png(pixels)?,
        format: Format::Png,
        display_size: None,
        width,
        height,
        info,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::browse::{
        app::{Action, App, Screen, sample_app},
        grid::Thumbs,
    };

    fn grid_app() -> App {
        let mut app = sample_app(&["a.png"]);
        app.update(Action::Resize(Screen {
            columns: 100,
            rows: 30,
            cell: (8, 16),
        }));
        app.update(Action::ToggleGrid);
        app
    }

    #[cfg(feature = "media")]
    #[test]
    #[ignore = "requires ffprobe on PATH"]
    fn ffmpeg_thumbnail_probe_is_canceled_when_the_browser_closes() {
        use std::{
            ffi::CString,
            os::unix::ffi::OsStrExt,
            time::{Duration, Instant},
        };
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("blocked.mp4");
        let name = CString::new(path.as_os_str().as_bytes()).unwrap();
        // SAFETY: a terminated pathname in an owned test directory. FFprobe
        // blocks opening this FIFO; cancellation must not wait for its input.
        assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
        let (tx, _rx) = std::sync::mpsc::channel();
        let loader = Loader::start(tx).unwrap();
        loader.request(Request {
            generation: 1,
            path,
            folder: false,
            max_width: 64,
            max_height: 64,
        });
        let deadline = Instant::now() + Duration::from_secs(2);
        while !loader
            .workers
            .iter()
            .any(|(_, active)| active.load(Ordering::Acquire))
        {
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(1));
        }
        thread::sleep(Duration::from_millis(20));
        let closing = Instant::now();
        drop(loader);
        assert!(closing.elapsed() < Duration::from_secs(1));
    }

    #[test]
    fn a_broken_folder_cover_is_an_error_not_an_empty_folder() {
        let folder = tempfile::tempdir().unwrap();
        assert!(matches!(
            load(folder.path(), true, 64, 64, &AtomicBool::new(false)).unwrap(),
            Loaded::Empty(Info::Folder { images: 0, .. })
        ));
        std::fs::write(folder.path().join("broken.png"), b"not an image").unwrap();
        let Err(error) = load(folder.path(), true, 64, 64, &AtomicBool::new(false)) else {
            panic!("a damaged folder cover must report an error");
        };
        assert!(error.to_string().contains("Cannot preview folder cover"));
        assert!(error.to_string().contains("broken.png"));
    }

    fn take(loader: &Loader) -> Thumbnail {
        let Some(Job::Thumbnail(request)) = loader.mailbox.0.lock().unwrap().next() else {
            panic!("missing thumbnail work");
        };
        request
    }

    #[test]
    fn resizing_and_rescanning_schedule_new_work_while_old_results_are_pending() {
        for rescan in [false, true] {
            let mut app = grid_app();
            let mut thumbs = Thumbs::default();
            let loader = Loader::default();
            thumbs.retain(&app);
            loader.thumbnails(thumbs.missing(&app));
            let old = take(&loader);
            // A frame must not decode the same request again while its result
            // is being produced or waiting in the event queue.
            loader.thumbnails(thumbs.missing(&app));
            assert!(loader.mailbox.0.lock().unwrap().next().is_none());
            if rescan {
                app.update(Action::Rescanned(sample_app(&["a.png"]).listing));
            } else {
                app.update(Action::Resize(Screen {
                    rows: 32,
                    ..app.screen
                }));
            }
            thumbs.retain(&app);
            loader.thumbnails(thumbs.missing(&app));
            let current = take(&loader);
            assert_ne!(current, old);
            assert!(!thumbs.wants(&app, &old));
            assert!(thumbs.wants(&app, &current));
            loader.acknowledge(&old);
            loader.thumbnails(thumbs.missing(&app));
            assert!(loader.mailbox.0.lock().unwrap().next().is_none());
            assert_eq!(loader.mailbox.0.lock().unwrap().busy, [current]);
        }
    }

    #[test]
    fn discarded_results_can_be_requested_again_after_leaving_the_grid() {
        let mut app = grid_app();
        let mut thumbs = Thumbs::default();
        let loader = Loader::default();
        thumbs.retain(&app);
        loader.thumbnails(thumbs.missing(&app));
        let old = take(&loader);
        app.update(Action::Activate);
        loader.thumbnails(thumbs.missing(&app));
        assert!(loader.mailbox.0.lock().unwrap().next().is_none());
        // The event loop discards this result while the viewer is open.
        loader.acknowledge(&old);
        app.update(Action::Escape);
        thumbs.retain(&app);
        loader.thumbnails(thumbs.missing(&app));
        assert_eq!(take(&loader), old);
    }

    #[test]
    fn a_preview_takes_priority_over_queued_thumbnails() {
        let app = grid_app();
        let mut thumbs = Thumbs::default();
        thumbs.retain(&app);
        let loader = Loader::default();
        loader.thumbnails(thumbs.missing(&app));
        loader.request(Request {
            generation: 7,
            path: "viewer.png".into(),
            folder: false,
            max_width: 800,
            max_height: 600,
        });
        assert!(matches!(
            loader.mailbox.0.lock().unwrap().next(),
            Some(Job::Preview(Request { generation: 7, .. }))
        ));
        assert_eq!(take(&loader).path, app.entry().unwrap().path);
    }
}
