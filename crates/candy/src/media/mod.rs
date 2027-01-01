//! Optional terminal media engine. FFmpeg owns codecs; CPAL only outputs PCM.
mod audio;
#[cfg(test)]
mod integration;
mod player;
mod ppm;
mod process;

use anyhow::{Context, Result, ensure};
pub(crate) use player::{Player, Settings};
use process::capture;
use serde_json::Value;
use std::{path::Path, process::Command, sync::atomic::AtomicBool};

pub(crate) const FPS: u32 = 12;

#[derive(Clone, Debug)]
pub(crate) struct Video {
    pub index: u32,
    pub width: u32,
    pub height: u32,
    pub aspect: f64,
}

impl Video {
    /// FFmpeg's display matrix can retain fractions that ffprobe's `rotation`
    /// field truncates. The decoded frame is authoritative for its orientation.
    fn decoded_size(&mut self, width: u32, height: u32) {
        if (width, height) == (self.height, self.width) && self.width != self.height {
            self.aspect = 1.0 / self.aspect;
        } else {
            self.aspect *= f64::from(width) / f64::from(self.width) * f64::from(self.height)
                / f64::from(height);
        }
        self.width = width;
        self.height = height;
    }
}

#[derive(Clone, Debug)]
pub(crate) struct Metadata {
    pub duration: Option<f64>,
    pub video: Option<Video>,
    pub audio: Option<u32>,
}

pub(crate) struct Frame {
    pub rgb: Vec<u8>,
    pub width: u32,
    pub height: u32,
}

fn number(value: &Value) -> Option<f64> {
    value
        .as_f64()
        .or_else(|| value.as_str()?.parse().ok())
        .filter(|n| n.is_finite())
}

fn metadata(value: &Value) -> Result<Metadata> {
    let streams = value["streams"]
        .as_array()
        .context("FFprobe returned no streams")?;
    let audio = streams
        .iter()
        .find(|s| s["codec_type"] == "audio")
        .and_then(|s| s["index"].as_u64())
        .and_then(|n| u32::try_from(n).ok());
    let video = streams
        .iter()
        .find(|s| s["codec_type"] == "video" && s["disposition"]["attached_pic"] != 1)
        .map(|s| -> Result<Video> {
            let index = s["index"]
                .as_u64()
                .and_then(|n| u32::try_from(n).ok())
                .context("Invalid video stream index")?;
            let width = s["width"]
                .as_u64()
                .and_then(|n| u32::try_from(n).ok())
                .context("Missing video width")?;
            let height = s["height"]
                .as_u64()
                .and_then(|n| u32::try_from(n).ok())
                .context("Missing video height")?;
            ensure!(width > 0 && height > 0, "Invalid video dimensions");
            let sar = s["sample_aspect_ratio"]
                .as_str()
                .and_then(|s| s.split_once(':'))
                .and_then(|(a, b)| Some(a.parse::<f64>().ok()? / b.parse::<f64>().ok()?))
                .filter(|n| n.is_finite() && *n > 0.0)
                .unwrap_or(1.0);
            let rotation = s["side_data_list"]
                .as_array()
                .and_then(|items| items.iter().find_map(|s| number(&s["rotation"])))
                .or_else(|| number(&s["tags"]["rotate"]))
                .unwrap_or(0.0);
            let rotated = (rotation.round() as i64).rem_euclid(180) == 90;
            let aspect = f64::from(width) * sar / f64::from(height);
            Ok(if rotated {
                Video {
                    index,
                    width: height,
                    height: width,
                    aspect: 1.0 / aspect,
                }
            } else {
                Video {
                    index,
                    width,
                    height,
                    aspect,
                }
            })
        })
        .transpose()?;
    ensure!(
        audio.is_some() || video.is_some(),
        "No playable audio or video stream"
    );
    let duration = number(&value["format"]["duration"])
        .or_else(|| {
            streams
                .iter()
                .filter_map(|s| number(&s["duration"]))
                .reduce(f64::max)
        })
        .filter(|n| *n > 0.0);
    Ok(Metadata {
        duration,
        video,
        audio,
    })
}

pub(crate) fn probe(path: &Path, cancel: &AtomicBool) -> Result<Metadata> {
    let bytes = capture(Command::new("ffprobe")
        .args(["-v", "error", "-show_entries", "format=duration:stream=index,codec_type,width,height,sample_aspect_ratio,duration:stream_disposition=attached_pic:stream_tags=rotate:stream_side_data=rotation", "-of", "json"])
        .arg(path), 256 * 1024, cancel)?;
    metadata(&serde_json::from_slice(&bytes).context("Cannot read FFprobe metadata")?)
}

/// Fits the visible image without changing the source pixels sent to Kitty.
pub(crate) fn display_size(video: &Video, (width, height): (u32, u32)) -> (u32, u32) {
    if width == 0 || height == 0 {
        return (0, 0);
    }
    if f64::from(width) / f64::from(height) > video.aspect {
        (
            (f64::from(height) * video.aspect).round().max(1.0) as u32,
            height,
        )
    } else {
        (
            width,
            (f64::from(width) / video.aspect).round().max(1.0) as u32,
        )
    }
}

fn decoder(path: &Path, position: f64) -> Command {
    let mut command = Command::new("ffmpeg");
    command
        .args([
            "-nostdin",
            "-hide_banner",
            "-v",
            "error",
            "-threads",
            "1",
            "-ss",
        ])
        .arg(format!("{:.6}", position.max(0.0)))
        .arg("-i")
        .arg(path)
        .args(["-threads", "1", "-filter_threads", "1"]);
    command
}

fn video_decoder(
    path: &Path,
    video: &Video,
    position: f64,
    thumbnail: Option<(u32, u32)>,
) -> Command {
    let mut command = decoder(path, position);
    let mut filter = format!("fps={FPS}:start_time=0");
    // Only directory previews resize pixels. Playback keeps the rotated source
    // dimensions; Kitty handles fitting those pixels to the terminal's cells.
    if let Some((width, height)) = thumbnail {
        // Evaluate the fit after FFmpeg applies the complete display matrix,
        // including fractional rotations. Honor non-square source pixels.
        let sar = "if(gt(sar,0),sar,1)";
        let fit = format!("min(1,min({width}/(iw*{sar}),{height}/ih))");
        filter.push_str(&format!(
            ",scale=w='max(1,round(iw*{sar}*{fit}))':h='max(1,round(ih*{fit}))':flags=fast_bilinear,setsar=1"
        ));
    }
    command.args([
        "-map",
        &format!("0:{}", video.index),
        "-an",
        "-sn",
        "-dn",
        "-vf",
        &filter,
        "-pix_fmt",
        "rgb24",
        "-c:v",
        "ppm",
        "-f",
        "image2pipe",
    ]);
    command
}

pub(crate) fn preview(
    path: &Path,
    size: (u32, u32),
    cancel: &AtomicBool,
) -> Result<(Metadata, Option<Frame>)> {
    let info = probe(path, cancel)?;
    let frame = info
        .video
        .as_ref()
        .map(|video| -> Result<Frame> {
            let (width, height) = (size.0.clamp(1, 854), size.1.clamp(1, 480));
            let bytes = process::checked_frame_size(width, height)?;
            let encoded = capture(
                video_decoder(path, video, 0.0, Some((width, height))).args([
                    "-frames:v",
                    "1",
                    "pipe:1",
                ]),
                bytes + ppm::HEADER_LIMIT,
                cancel,
            )?;
            ppm::decode(&encoded)
        })
        .transpose()?;
    Ok((info, frame))
}

pub(crate) fn timestamp(seconds: f64) -> String {
    let seconds = seconds.max(0.0) as u64;
    if seconds >= 3600 {
        format!(
            "{}:{:02}:{:02}",
            seconds / 3600,
            seconds / 60 % 60,
            seconds % 60
        )
    } else {
        format!("{}:{:02}", seconds / 60, seconds % 60)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn video_display_fits_the_viewport() {
        let landscape = Video {
            index: 0,
            width: 1600,
            height: 1200,
            aspect: 4.0 / 3.0,
        };
        assert_eq!(display_size(&landscape, (1600, 1200)), (1600, 1200));
        assert_eq!(display_size(&landscape, (3200, 2400)), (3200, 2400));
        assert_eq!(display_size(&landscape, (1600, 900)), (1200, 900));
        assert_eq!(display_size(&landscape, (320, 400)), (320, 240));
        let portrait = Video {
            width: 1200,
            height: 1600,
            aspect: 3.0 / 4.0,
            ..landscape
        };
        assert_eq!(display_size(&portrait, (1600, 900)), (675, 900));
        for size in [(0, 900), (1600, 0), (0, 0)] {
            assert_eq!(display_size(&portrait, size), (0, 0));
        }
    }

    #[test]
    fn probe_skips_cover_art_and_handles_rotation_and_pixel_aspect() {
        let m = metadata(&json!({"format":{"duration":"23.5"},"streams":[
            {"index":0,"codec_type":"video","disposition":{"attached_pic":1}},
            {"index":1,"codec_type":"audio"},
            {"index":2,"codec_type":"video","width":720,"height":480,"sample_aspect_ratio":"4:3","side_data_list":[{"rotation":-90}]}
        ]})).unwrap();
        assert_eq!(m.audio, Some(1));
        assert_eq!(m.duration, Some(23.5));
        let video = m.video.unwrap();
        assert_eq!(video.index, 2);
    }

    #[test]
    fn probe_accepts_audio_without_duration_and_rejects_empty_streams() {
        let m = metadata(&json!({"streams":[{"index":0,"codec_type":"audio"}]})).unwrap();
        assert!(m.video.is_none() && m.duration.is_none());
        assert!(metadata(&json!({"streams":[]})).is_err());
    }
}
