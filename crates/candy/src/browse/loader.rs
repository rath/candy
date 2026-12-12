use super::{
    Message,
    app::{Info, Request},
    listing::Listing,
};
use anyhow::{Context, Result};
use std::{
    collections::{HashMap, VecDeque},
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
    media: HashMap<usize, MediaJob>,
    closed: bool,
}

#[derive(Default)]
pub(super) struct Loader {
    mailbox: Arc<(Mutex<Mailbox>, Condvar)>,
    workers: Vec<Worker>,
}

struct Worker {
    thread: thread::JoinHandle<()>,
    cancel: Arc<AtomicBool>,
}

enum MediaJob {
    Preview(u64),
    Thumbnail(Thumbnail),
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
            let cancel = Arc::new(AtomicBool::new(false));
            let stopping = Arc::clone(&cancel);
            let thread = thread::Builder::new()
                .name(format!("candy-preview-{index}"))
                .spawn(move || work(index, &mailbox, &tx, &stopping))?;
            loader.workers.push(Worker { thread, cancel });
        }
        Ok(loader)
    }

    pub fn schedule(&self, generation: u64, preview: Option<Request>, list: Vec<Thumbnail>) {
        let (lock, ready) = &*self.mailbox;
        let mut mailbox = lock.lock().unwrap();
        // Free workers blocked in FFprobe or FFmpeg when their result is no
        // longer wanted. Grid movement can keep an in-flight tile in view.
        for (&index, job) in &mailbox.media {
            let wanted = match job {
                MediaJob::Preview(id) => *id == generation,
                MediaJob::Thumbnail(request) => list.contains(request),
            };
            if !wanted {
                self.workers[index].cancel.store(true, Ordering::Release);
            }
        }
        mailbox.preview = preview
            .or_else(|| mailbox.preview.take())
            .filter(|request| request.generation == generation);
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
        let mut mailbox = lock.lock().unwrap();
        mailbox.closed = true;
        let media = std::mem::take(&mut mailbox.media);
        for &index in media.keys() {
            self.workers[index].cancel.store(true, Ordering::Release);
        }
        drop(mailbox);
        ready.notify_all();
        // Native image workers own no subprocesses. Only wait for external
        // decoders, whose nonblocking reads check cancellation every 5 ms.
        for (index, worker) in self.workers.drain(..).enumerate() {
            if media.contains_key(&index) {
                let _ = worker.thread.join();
            }
        }
    }
}

fn work(
    index: usize,
    mailbox: &(Mutex<Mailbox>, Condvar),
    tx: &Sender<Message>,
    cancel: &AtomicBool,
) {
    let (lock, ready) = mailbox;
    loop {
        let (job, external) = {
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
            cancel.store(false, Ordering::Release);
            let external = !folder && super::listing::media_kind(path).is_some();
            if external {
                let active = match &job {
                    Job::Preview(r) => MediaJob::Preview(r.generation),
                    Job::Thumbnail(t) => MediaJob::Thumbnail(t.clone()),
                };
                state.media.insert(index, active);
            }
            (job, external)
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
                    result: (!cancel.load(Ordering::Acquire)).then_some(result),
                })
            }
        };
        if external {
            lock.lock().unwrap().media.remove(&index);
        }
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
    fn ffmpeg_stale_thumbnail_probes_yield_to_the_viewer() {
        use std::{
            ffi::CString,
            os::unix::ffi::OsStrExt,
            time::{Duration, Instant},
        };
        let dir = tempfile::tempdir().unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let loader = Loader::start(tx).unwrap();
        let requests: Vec<_> = (0..loader.workers.len())
            .map(|i| {
                let path = dir.path().join(format!("blocked-{i}.mp4"));
                let name = CString::new(path.as_os_str().as_bytes()).unwrap();
                // SAFETY: a terminated pathname inside the temporary test directory.
                assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
                Thumbnail {
                    scans: 1,
                    path,
                    folder: false,
                    size: (64, 64),
                }
            })
            .collect();
        loader.schedule(1, None, requests);
        let deadline = Instant::now() + Duration::from_secs(2);
        while loader.mailbox.0.lock().unwrap().busy.len() < loader.workers.len() {
            assert!(Instant::now() < deadline, "workers did not start");
            thread::sleep(Duration::from_millis(1));
        }
        loader.schedule(
            2,
            Some(Request {
                generation: 2,
                path: dir.path().into(),
                folder: true,
                max_width: 64,
                max_height: 64,
            }),
            Vec::new(),
        );
        let deadline = Instant::now() + Duration::from_secs(2);
        let mut preview = false;
        while !preview || !loader.mailbox.0.lock().unwrap().busy.is_empty() {
            match rx
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .unwrap()
            {
                Message::Thumbnail {
                    request,
                    result: None,
                } => loader.acknowledge(&request),
                Message::Preview {
                    generation: 2,
                    result: Ok(_),
                } => preview = true,
                _ => panic!("unexpected result"),
            }
        }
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
        loader.schedule(
            1,
            Some(Request {
                generation: 1,
                path,
                folder: false,
                max_width: 64,
                max_height: 64,
            }),
            Vec::new(),
        );
        let deadline = Instant::now() + Duration::from_secs(2);
        while loader.mailbox.0.lock().unwrap().media.is_empty() {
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
            loader.schedule(app.generation, None, thumbs.missing(&app));
            let old = take(&loader);
            // A frame must not decode the same request again while its result
            // is being produced or waiting in the event queue.
            loader.schedule(app.generation, None, thumbs.missing(&app));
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
            loader.schedule(app.generation, None, thumbs.missing(&app));
            let current = take(&loader);
            assert_ne!(current, old);
            assert!(!thumbs.wants(&app, &old));
            assert!(thumbs.wants(&app, &current));
            loader.acknowledge(&old);
            loader.schedule(app.generation, None, thumbs.missing(&app));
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
        loader.schedule(app.generation, None, thumbs.missing(&app));
        let old = take(&loader);
        app.update(Action::Activate);
        loader.schedule(app.generation, None, thumbs.missing(&app));
        assert!(loader.mailbox.0.lock().unwrap().next().is_none());
        // The event loop discards this result while the viewer is open.
        loader.acknowledge(&old);
        app.update(Action::Escape);
        thumbs.retain(&app);
        loader.schedule(app.generation, None, thumbs.missing(&app));
        assert_eq!(take(&loader), old);
    }

    #[test]
    fn queued_previews_survive_redraws_but_not_new_selections() {
        let loader = Loader::default();
        loader.schedule(
            5,
            Some(Request {
                generation: 5,
                path: "stale.png".into(),
                folder: false,
                max_width: 640,
                max_height: 480,
            }),
            Vec::new(),
        );
        loader.schedule(5, None, Vec::new());
        assert!(loader.mailbox.0.lock().unwrap().preview.is_some());
        loader.schedule(6, None, Vec::new());
        assert!(loader.mailbox.0.lock().unwrap().next().is_none());
    }

    #[test]
    fn a_preview_takes_priority_over_queued_thumbnails() {
        let app = grid_app();
        let mut thumbs = Thumbs::default();
        thumbs.retain(&app);
        let loader = Loader::default();
        loader.schedule(
            7,
            Some(Request {
                generation: 7,
                path: "viewer.png".into(),
                folder: false,
                max_width: 800,
                max_height: 600,
            }),
            thumbs.missing(&app),
        );
        assert!(matches!(
            loader.mailbox.0.lock().unwrap().next(),
            Some(Job::Preview(Request { generation: 7, .. }))
        ));
        assert_eq!(take(&loader).path, app.entry().unwrap().path);
    }
}
