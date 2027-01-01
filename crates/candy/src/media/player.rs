use super::{
    Frame, Metadata,
    audio::Audio,
    process::{Process, ReadResult},
};
use anyhow::{Context, Result, ensure};
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Settings {
    pub generation: u64,
    pub position: f64,
    pub paused: bool,
    pub muted: bool,
}

pub(crate) struct Update {
    pub generation: u64,
    pub metadata: Option<Metadata>,
    pub position: f64,
    pub frame: Option<Frame>,
    pub ended: bool,
    pub error: Option<String>,
}

pub(crate) struct Player {
    pub path: PathBuf,
    desired: Arc<Mutex<Settings>>,
    latest: Arc<Mutex<Option<Update>>>,
    cancel: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

impl Player {
    pub fn start(
        path: PathBuf,
        settings: Settings,
        notify: impl Fn() + Send + 'static,
    ) -> Result<Self> {
        let desired = Arc::new(Mutex::new(settings));
        let latest = Arc::new(Mutex::new(None));
        let cancel = Arc::new(AtomicBool::new(false));
        let (want, updates, stopping, source) = (
            desired.clone(),
            latest.clone(),
            cancel.clone(),
            path.clone(),
        );
        let worker = thread::Builder::new()
            .name("candy-media".into())
            .spawn(move || work(&source, &want, &updates, &stopping, &notify))
            .context("Cannot start media worker")?;
        Ok(Self {
            path,
            desired,
            latest,
            cancel,
            worker: Some(worker),
        })
    }

    pub fn configure(&self, settings: Settings) {
        let mut desired = self.desired.lock().unwrap();
        let changed = *desired != settings;
        *desired = settings;
        if changed && let Some(worker) = &self.worker {
            worker.thread().unpark();
        }
    }

    pub fn take(&self, with_frame: bool) -> Option<Update> {
        self.latest.lock().unwrap().as_mut().map(|u| Update {
            generation: u.generation,
            metadata: u.metadata.clone(),
            position: u.position,
            frame: if with_frame { u.frame.take() } else { None },
            ended: u.ended,
            error: u.error.clone(),
        })
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release);
        if let Some(worker) = self.worker.take() {
            worker.thread().unpark();
            let _ = worker.join();
        }
    }
}

struct Video {
    process: Process,
    width: u32,
    height: u32,
    bytes: Vec<u8>,
    header: Vec<u8>,
    filled: usize,
    index: u64,
    ended: bool,
}

impl Video {
    fn start(path: &Path, video: &super::Video, settings: Settings) -> Result<Self> {
        let process = Process::spawn(
            super::video_decoder(path, video, settings.position, None).arg("pipe:1"),
        )?;
        Ok(Self {
            process,
            width: 0,
            height: 0,
            bytes: Vec::new(),
            header: Vec::new(),
            filled: 0,
            index: 0,
            ended: false,
        })
    }

    fn pump(&mut self, seconds: f64) -> Result<Option<Frame>> {
        let mut latest = None;
        // Bound work per iteration so decoding cannot starve PCM feeding or cancellation.
        for _ in 0..64 {
            if self.ended {
                break;
            }
            if self.width == 0 {
                let mut byte = [0];
                match self.process.read(&mut byte)? {
                    ReadResult::Data(_) => {
                        self.header.push(byte[0]);
                        if let Some((width, height)) = super::ppm::dimensions(&self.header)? {
                            let length = super::process::checked_frame_size(width, height)?;
                            if length > self.bytes.len() {
                                self.bytes
                                    .try_reserve_exact(length - self.bytes.len())
                                    .context("Cannot allocate video frame buffer")?;
                            }
                            self.bytes.resize(length, 0);
                            self.width = width;
                            self.height = height;
                            self.header.clear();
                        }
                        continue;
                    }
                    ReadResult::Pending => break,
                    ReadResult::End => {
                        ensure!(self.header.is_empty(), "Incomplete decoded video header");
                        self.ended = true;
                        break;
                    }
                }
            }
            if self.filled == self.bytes.len() {
                let due = self.index as f64 / f64::from(super::FPS);
                if due > seconds {
                    break;
                }
                // Retain only the newest due frame. Even a slow decoder must
                // show progress rather than discarding every late frame.
                latest = Some(Frame {
                    rgb: self.bytes.clone(),
                    width: self.width,
                    height: self.height,
                });
                self.index += 1;
                self.filled = 0;
                self.width = 0;
                continue;
            }
            match self.process.read(&mut self.bytes[self.filled..])? {
                ReadResult::Data(n) => self.filled += n,
                ReadResult::Pending => break,
                ReadResult::End => {
                    anyhow::bail!("Incomplete decoded video frame");
                }
            }
        }
        Ok(latest)
    }
}

fn work(
    path: &Path,
    desired: &Mutex<Settings>,
    updates: &Mutex<Option<Update>>,
    cancel: &AtomicBool,
    notify: &impl Fn(),
) {
    let mut metadata = None;
    while !cancel.load(Ordering::Acquire) {
        // Attribute failures to the generation that actually ran. A seek or
        // retry may already be waiting by the time a decoder exits.
        let settings = *desired.lock().unwrap();
        let run = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            play(path, settings, metadata, desired, updates, cancel, notify)
        }))
        .unwrap_or_else(|_| Err(anyhow::anyhow!("Media decoder panicked")));
        metadata = match run {
            Ok(info) => Some(info),
            Err(error) => {
                *updates.lock().unwrap() = Some(Update {
                    generation: settings.generation,
                    metadata: None,
                    position: settings.position,
                    frame: None,
                    ended: false,
                    error: Some(format!("{error:#}")),
                });
                notify();
                None
            }
        };
        // The decoders and audio device have been released. Keep the final
        // update available without polling until a new generation or quit.
        while !cancel.load(Ordering::Acquire)
            && desired.lock().unwrap().generation == settings.generation
        {
            thread::park();
        }
    }
}

fn play(
    path: &Path,
    mut settings: Settings,
    metadata: Option<Metadata>,
    desired: &Mutex<Settings>,
    updates: &Mutex<Option<Update>>,
    cancel: &AtomicBool,
    notify: &impl Fn(),
) -> Result<Metadata> {
    let mut metadata = match metadata {
        Some(info) => info,
        None => super::probe(path, cancel)?,
    };
    if cancel.load(Ordering::Acquire) || desired.lock().unwrap().generation != settings.generation {
        return Ok(metadata);
    }
    let mut audio = metadata
        .audio
        .map(|index| {
            Audio::start(
                path,
                index,
                settings.position,
                settings.paused,
                settings.muted,
            )
        })
        .transpose()?;
    let mut video = metadata
        .video
        .as_ref()
        .map(|video| Video::start(path, video, settings))
        .transpose()?;
    let mut elapsed = 0.0;
    let mut last = Instant::now();
    let mut published = None;
    loop {
        if cancel.load(Ordering::Acquire) {
            break;
        }
        let next = *desired.lock().unwrap();
        if next.generation != settings.generation {
            break;
        }
        // The monotonic fallback is used only when the file has no audio.
        let now = Instant::now();
        if audio.is_none() && !settings.paused {
            elapsed += now.duration_since(last).as_secs_f64();
        }
        last = now;
        let changed = settings.paused != next.paused || settings.muted != next.muted;
        settings.paused = next.paused;
        settings.muted = next.muted;
        if let Some(audio) = &mut audio {
            audio.controls(settings.paused, settings.muted);
            audio.pump()?;
            elapsed = elapsed.max(audio.seconds());
        }
        let frame = video
            .as_mut()
            .map(|v| v.pump(elapsed))
            .transpose()?
            .flatten();
        if let Some(frame) = &frame
            && let Some(video) = &mut metadata.video
        {
            video.decoded_size(frame.width, frame.height);
        }
        let ended = audio.as_ref().is_none_or(Audio::finished)
            && video
                .as_ref()
                .is_none_or(|v| v.ended && elapsed >= v.index as f64 / f64::from(super::FPS));
        let position = settings.position + elapsed;
        let position = metadata.duration.map_or(position, |d| position.min(d));
        // Publish frames immediately and clock changes at most 25 times per
        // second. A paused player wakes the UI only while its first frame loads.
        if changed
            || frame.is_some()
            || ended
            || published.is_none_or(|at: Instant| {
                !settings.paused && at.elapsed() >= Duration::from_millis(40)
            })
        {
            let mut latest = updates.lock().unwrap();
            let pending = latest
                .take()
                .filter(|u| u.generation == settings.generation)
                .and_then(|u| u.frame);
            *latest = Some(Update {
                generation: settings.generation,
                metadata: Some(metadata.clone()),
                position,
                frame: frame.or(pending),
                ended,
                error: None,
            });
            drop(latest);
            published = Some(Instant::now());
            notify();
        }
        if ended {
            break;
        }
        if settings.paused && video.as_ref().is_none_or(|v| v.index > 0 || v.ended) {
            // A settings change or cancellation leaves a park token even if
            // it races this check. Keep the initial/seek frame loading first.
            if *desired.lock().unwrap() == settings && !cancel.load(Ordering::Acquire) {
                thread::park();
            }
            last = Instant::now();
            continue;
        }
        let interval = Duration::from_millis(5);
        if let Some(video) = video
            .as_ref()
            .filter(|v| !v.ended && (v.width == 0 || v.filled < v.bytes.len()))
        {
            // A frame spans many pipe writes. Wake on data instead of
            // adding a full sleep to every partially received frame.
            video.process.wait_readable(interval)?;
        } else {
            // Complete frames wait on the playback clock. Do not spin on
            // a readable pipe while paused or ahead of the next deadline.
            thread::sleep(interval);
        }
    }
    Ok(metadata)
}
