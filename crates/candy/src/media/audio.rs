use super::process::{Process, ReadResult};
use anyhow::{Context, Result, bail, ensure};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use std::{
    collections::VecDeque,
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
};

struct Pcm {
    queue: VecDeque<f32>,
    started: bool,
    ended: bool,
}

struct Shared {
    pcm: Mutex<Pcm>,
    paused: AtomicBool,
    muted: AtomicBool,
    frames: AtomicU64,
    latency_us: AtomicU64,
    error: Mutex<Option<String>>,
}

pub(super) struct Audio {
    process: Process,
    shared: Arc<Shared>,
    _stream: cpal::Stream,
    rate: u32,
    channels: usize,
    capacity: usize,
    pending: Vec<u8>,
    eof: bool,
    decoded_frames: u64,
}

impl Audio {
    pub fn start(
        path: &Path,
        index: u32,
        position: f64,
        paused: bool,
        muted: bool,
    ) -> Result<Self> {
        let device = cpal::default_host()
            .default_output_device()
            .context("No audio output device is available")?;
        let config = device
            .default_output_config()
            .context("Cannot use the audio output device")?;
        let rate = config.sample_rate();
        let channels = usize::from(config.channels());
        ensure!(
            rate > 0 && channels > 0 && channels <= 32,
            "Unsupported audio output configuration"
        );
        let capacity = rate as usize * channels / 2;
        let shared = Arc::new(Shared {
            pcm: Mutex::new(Pcm {
                queue: VecDeque::with_capacity(capacity),
                started: false,
                ended: false,
            }),
            paused: AtomicBool::new(paused),
            muted: AtomicBool::new(muted),
            frames: AtomicU64::new(0),
            latency_us: AtomicU64::new(0),
            error: Mutex::new(None),
        });
        let stream_config = config.config();
        let stream = match config.sample_format() {
            cpal::SampleFormat::F32 => output::<f32>(&device, &stream_config, shared.clone()),
            cpal::SampleFormat::F64 => output::<f64>(&device, &stream_config, shared.clone()),
            cpal::SampleFormat::I16 => output::<i16>(&device, &stream_config, shared.clone()),
            cpal::SampleFormat::I32 => output::<i32>(&device, &stream_config, shared.clone()),
            cpal::SampleFormat::U16 => output::<u16>(&device, &stream_config, shared.clone()),
            format => bail!("Unsupported audio output format: {format}"),
        }
        .context("Cannot start audio output")?;
        let process = Process::spawn(super::decoder(path, position).args([
            "-map",
            &format!("0:{index}"),
            "-vn",
            "-sn",
            "-dn",
            "-af",
            "aresample=async=1:first_pts=0",
            "-ar",
            &rate.to_string(),
            "-ac",
            &channels.to_string(),
            "-f",
            "f32le",
            "pipe:1",
        ]))?;
        stream
            .play()
            .context("Cannot play through the audio output device")?;
        Ok(Self {
            process,
            shared,
            _stream: stream,
            rate,
            channels,
            capacity,
            pending: Vec::new(),
            eof: false,
            decoded_frames: 0,
        })
    }

    pub fn controls(&self, paused: bool, muted: bool) {
        self.shared.paused.store(paused, Ordering::Release);
        self.shared.muted.store(muted, Ordering::Release);
    }

    pub fn seconds(&self) -> f64 {
        (self.shared.frames.load(Ordering::Acquire) as f64 / f64::from(self.rate)
            - self.shared.latency_us.load(Ordering::Acquire) as f64 / 1_000_000.0)
            .max(0.0)
    }

    pub fn finished(&self) -> bool {
        self.eof && self.seconds() >= self.decoded_frames as f64 / f64::from(self.rate)
    }

    pub fn pump(&mut self) -> Result<()> {
        if let Some(error) = self.shared.error.lock().unwrap().take() {
            bail!("Audio output failed: {error}");
        }
        if self.eof {
            return Ok(());
        }
        // At most half a second of PCM is queued. Pipe backpressure bounds the decoder too.
        let free = self.capacity - self.shared.pcm.lock().unwrap().queue.len();
        let room = (free * 4).saturating_sub(self.pending.len()).min(32768);
        if room == 0 {
            return Ok(());
        }
        let mut bytes = [0; 32768];
        match self.process.read(&mut bytes[..room])? {
            ReadResult::Data(n) => self.pending.extend_from_slice(&bytes[..n]),
            ReadResult::Pending => return Ok(()),
            ReadResult::End => {
                ensure!(self.pending.is_empty(), "Incomplete decoded audio frame");
                self.eof = true;
            }
        }
        let count = self.pending.len() / (4 * self.channels) * (4 * self.channels);
        self.decoded_frames += (count / (4 * self.channels)) as u64;
        let mut pcm = self.shared.pcm.lock().unwrap();
        for sample in self.pending[..count].as_chunks::<4>().0 {
            let sample = f32::from_le_bytes(*sample);
            pcm.queue.push_back(if sample.is_finite() {
                sample.clamp(-1.0, 1.0)
            } else {
                0.0
            });
        }
        self.pending.drain(..count);
        pcm.ended = self.eof;
        pcm.started |= self.eof || pcm.queue.len() >= self.rate as usize * self.channels / 10;
        Ok(())
    }
}

fn output<T: cpal::SizedSample + cpal::FromSample<f32>>(
    device: &cpal::Device,
    config: &cpal::StreamConfig,
    shared: Arc<Shared>,
) -> Result<cpal::Stream, cpal::BuildStreamError> {
    let errors = shared.clone();
    let channels = usize::from(config.channels);
    device.build_output_stream(
        config,
        move |data: &mut [T], info: &cpal::OutputCallbackInfo| {
            data.fill(T::from_sample(0.0));
            if shared.paused.load(Ordering::Acquire) {
                return;
            }
            // Never wait or allocate on CoreAudio's callback thread.
            let Ok(mut pcm) = shared.pcm.try_lock() else {
                return;
            };
            if !pcm.started {
                return;
            }
            let muted = shared.muted.load(Ordering::Acquire);
            let frames = render_pcm(data, channels, &mut pcm, muted);
            shared.frames.fetch_add(frames, Ordering::Release);
            let stamp = info.timestamp();
            if let Some(latency) = stamp.playback.duration_since(&stamp.callback) {
                shared
                    .latency_us
                    .store(latency.as_micros() as u64, Ordering::Release);
            }
        },
        move |error| {
            *errors.error.lock().unwrap() = Some(error.to_string());
        },
        None,
    )
}

fn render_pcm<T: cpal::SizedSample + cpal::FromSample<f32>>(
    data: &mut [T],
    channels: usize,
    pcm: &mut Pcm,
    muted: bool,
) -> u64 {
    let mut frames = 0;
    for frame in data.chunks_exact_mut(channels) {
        if pcm.queue.len() < channels && !pcm.ended {
            break;
        }
        for sample in frame {
            let value = pcm.queue.pop_front().unwrap_or(0.0);
            if !muted {
                *sample = T::from_sample(value);
            }
        }
        frames += 1;
    }
    frames
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn audio_clock_stalls_on_underrun_but_mute_keeps_consuming() {
        let mut pcm = Pcm {
            queue: VecDeque::from([0.5, -0.5, 0.25, -0.25]),
            started: true,
            ended: false,
        };
        let mut output = [0.0f32; 6];
        assert_eq!(render_pcm(&mut output, 2, &mut pcm, true), 2);
        assert_eq!(output, [0.0; 6]);
        assert_eq!(render_pcm(&mut output, 2, &mut pcm, false), 0);
        pcm.ended = true;
        assert_eq!(render_pcm(&mut output, 2, &mut pcm, false), 3);
    }

    #[test]
    fn pcm_reaches_the_output_without_channel_swapping() {
        let mut pcm = Pcm {
            queue: VecDeque::from([0.5, -0.25, 0.75, -1.0]),
            started: true,
            ended: false,
        };
        let mut data = [0.0f32; 6];
        assert_eq!(render_pcm(&mut data, 2, &mut pcm, false), 2);
        assert_eq!(data, [0.5, -0.25, 0.75, -1.0, 0.0, 0.0]);
    }
}
