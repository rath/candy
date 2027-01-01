//! Synthetic media only. External-tool and audio-device checks are opt-in.
use super::*;
use std::{
    sync::Mutex,
    thread,
    time::{Duration, Instant},
};

static AUDIO_DEVICE: Mutex<()> = Mutex::new(());

fn ffmpeg(args: &[&str], path: &Path) {
    let result = Command::new("ffmpeg")
        .args(["-nostdin", "-v", "error"])
        .args(args)
        .arg(path)
        .output()
        .expect("install FFmpeg for this check");
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
}

fn movie(path: &Path) {
    ffmpeg(
        &[
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=96x64:rate=12:duration=4",
            "-c:v",
            "mpeg4",
        ],
        path,
    );
}

fn settings() -> Settings {
    Settings {
        generation: 1,
        position: 0.0,
        paused: true,
        muted: true,
    }
}

fn start(path: std::path::PathBuf, settings: Settings) -> Result<Player> {
    Player::start(path, settings, || {})
}

fn next(player: &Player, predicate: impl Fn(&player::Update) -> bool) -> player::Update {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if let Some(update) = player.take(true) {
            assert!(update.error.is_none(), "{:?}", update.error);
            if predicate(&update) {
                return update;
            }
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for media update"
        );
        thread::sleep(Duration::from_millis(10));
    }
}

#[test]
#[ignore = "requires ffmpeg and ffprobe on PATH"]
fn ffmpeg_reads_rotated_video_and_audio_without_cover_art() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("source.mp4");
    movie(&source);
    let rotated = temp.path().join("rotated.mp4");
    ffmpeg(
        &[
            "-display_rotation",
            "90",
            "-i",
            source.to_str().unwrap(),
            "-c",
            "copy",
        ],
        &rotated,
    );
    let (metadata, frame) = preview(&rotated, (48, 48), &AtomicBool::new(false)).unwrap();
    assert!(metadata.audio.is_none());
    let frame = frame.unwrap();
    assert_eq!((frame.width, frame.height), (32, 48));
    assert_eq!(frame.rgb.len(), 32 * 48 * 3);
    let player = start(rotated, settings()).unwrap();
    let frame = next(&player, |u| u.frame.is_some()).frame.unwrap();
    assert_eq!((frame.width, frame.height), (64, 96));
    assert_eq!(frame.rgb.len(), 64 * 96 * 3);
    drop(player);
    let audio = temp.path().join("audio.wav");
    ffmpeg(
        &["-f", "lavfi", "-i", "sine=frequency=440:duration=0.25"],
        &audio,
    );
    let (metadata, frame) = preview(&audio, (48, 48), &AtomicBool::new(false)).unwrap();
    assert!(metadata.audio.is_some() && metadata.video.is_none() && frame.is_none());
    assert!((metadata.duration.unwrap() - 0.25).abs() < 0.001);
}

#[test]
#[ignore = "requires ffmpeg and ffprobe on PATH"]
fn ffmpeg_fractional_rotation_uses_decoded_dimensions_and_pixels() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("source.mp4");
    movie(&source);
    for angle in ["89.9", "90.9", "-89.9", "-90.9"] {
        let rotated = temp.path().join(format!("rotated-{angle}.mp4"));
        ffmpeg(
            &[
                "-display_rotation",
                angle,
                "-i",
                source.to_str().unwrap(),
                "-c",
                "copy",
            ],
            &rotated,
        );
        let expected = temp.path().join(format!("frame-{angle}.png"));
        ffmpeg(
            &[
                "-i",
                rotated.to_str().unwrap(),
                "-vf",
                "fps=12:start_time=0",
                "-frames:v",
                "1",
                "-c:v",
                "png",
            ],
            &expected,
        );
        let expected = image::open(expected).unwrap().to_rgb8();
        let player = start(rotated.clone(), settings()).unwrap();
        let update = next(&player, |u| u.frame.is_some());
        let frame = update.frame.unwrap();
        assert_eq!(
            (frame.width, frame.height),
            expected.dimensions(),
            "rotation {angle}"
        );
        assert_eq!(frame.rgb, expected.into_raw(), "rotation {angle}");
        let video = update.metadata.unwrap().video.unwrap();
        assert_eq!((video.width, video.height), (frame.width, frame.height));
        assert!((video.aspect - f64::from(frame.width) / f64::from(frame.height)).abs() < 1e-9);
        let (_, frame) = preview(&rotated, (48, 48), &AtomicBool::new(false)).unwrap();
        let frame = frame.unwrap();
        let expected = if video.width > video.height {
            (48, 32)
        } else {
            (32, 48)
        };
        assert_eq!((frame.width, frame.height), expected);
    }
}

#[test]
#[ignore = "requires ffmpeg and ffprobe on PATH"]
fn ffmpeg_playback_keeps_original_resolution_and_pixels() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("source.mp4");
    ffmpeg(
        &[
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=1600x1200:rate=30:duration=1",
            "-c:v",
            "mpeg4",
        ],
        &source,
    );
    // Compare real pixels against an independent decode with only FPS changed.
    // Checking dimensions alone would miss a downscale followed by an upscale.
    let expected = temp.path().join("first-frame.rgb");
    ffmpeg(
        &[
            "-i",
            source.to_str().unwrap(),
            "-vf",
            "fps=12:start_time=0",
            "-frames:v",
            "1",
            "-pix_fmt",
            "rgb24",
            "-f",
            "rawvideo",
        ],
        &expected,
    );
    let (_, thumbnail) = preview(&source, (3200, 2400), &AtomicBool::new(false)).unwrap();
    let thumbnail = thumbnail.unwrap();
    assert_eq!((thumbnail.width, thumbnail.height), (640, 480));
    let player = start(source, settings()).unwrap();
    let frame = next(&player, |u| u.frame.is_some()).frame.unwrap();
    assert_eq!((frame.width, frame.height), (1600, 1200));
    assert_eq!(frame.rgb.len(), 1600 * 1200 * 3);
    assert!(
        frame.rgb == std::fs::read(expected).unwrap(),
        "playback changed the source pixels"
    );
}

#[test]
#[ignore = "requires ffmpeg, ffprobe and real-time playback on an otherwise idle machine"]
fn ffmpeg_full_resolution_playback_keeps_up_with_the_clock() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("source.mp4");
    ffmpeg(
        &[
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=1600x1200:rate=30:duration=4",
            "-c:v",
            "mpeg4",
        ],
        &source,
    );
    let player = start(
        source,
        Settings {
            paused: false,
            ..settings()
        },
    )
    .unwrap();
    let started = Instant::now();
    let mut frames = 0;
    while started.elapsed() < Duration::from_secs(3) {
        if let Some(update) = player.take(true) {
            assert!(update.error.is_none(), "{:?}", update.error);
            if let Some(frame) = update.frame {
                assert_eq!((frame.width, frame.height), (1600, 1200));
                frames += 1;
            }
        }
        thread::sleep(Duration::from_millis(2));
    }
    // Allow a second for startup and scheduling. A fixed sleep after every
    // partial pipe read used to limit these frames to about 3 fps.
    assert!(
        frames >= 24,
        "only {frames} frames arrived in three seconds"
    );
}

#[test]
#[ignore = "requires ffmpeg and ffprobe on PATH"]
fn ffmpeg_retry_after_failure_and_replay_after_eof() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("source.mp4");
    let mut want = settings();
    let player = start(source.clone(), want).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while player.take(false).is_none_or(|u| u.error.is_none()) {
        assert!(Instant::now() < deadline, "missing file did not fail");
        thread::sleep(Duration::from_millis(10));
    }

    // Retry can arrive after the worker has published an error but before
    // the UI reads it. An old failure must not strand the new generation.
    movie(&source);
    want.generation += 1;
    want.position = 4.0;
    player.configure(want);
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if let Some(update) = player.take(false)
            && update.generation == want.generation
        {
            assert!(update.error.is_none(), "{:?}", update.error);
            if update.ended {
                break;
            }
        }
        assert!(Instant::now() < deadline, "retry did not reach EOF");
        thread::sleep(Duration::from_millis(10));
    }
    want.generation += 1;
    want.position = 0.0;
    player.configure(want);
    let update = next(&player, |u| {
        u.generation == want.generation && u.frame.is_some()
    });
    assert!(!update.ended);
    assert_eq!(update.position, 0.0);
}

#[test]
#[ignore = "requires ffmpeg and ffprobe on PATH"]
fn ffmpeg_player_seeks_pauses_and_exits_without_waiting_for_eof() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("source.mp4");
    movie(&source);
    let mut want = settings();
    let player = start(source, want).unwrap();
    next(&player, |u| u.frame.is_some());
    want.generation += 1;
    want.position = 1.0;
    player.configure(want);
    let update = next(&player, |u| {
        u.generation == want.generation && u.frame.is_some()
    });
    assert_eq!(update.position, 1.0);
    let frame = update.frame.unwrap();
    assert_eq!((frame.width, frame.height), (96, 64));
    want.paused = false;
    player.configure(want);
    next(&player, |u| u.position > 1.2);
    want.paused = true;
    player.configure(want);
    thread::sleep(Duration::from_millis(40));
    let position = player.take(false).unwrap().position;
    thread::sleep(Duration::from_millis(80));
    assert_eq!(player.take(false).unwrap().position, position);
    let stopped = Instant::now();
    drop(player);
    assert!(stopped.elapsed() < Duration::from_secs(1));
}

#[test]
#[ignore = "requires FFmpeg and a real audio output device; output is muted"]
fn audio_device_plays_pcm_and_uses_the_sample_clock() {
    let _device = AUDIO_DEVICE.lock().unwrap();
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("sound.wav");
    ffmpeg(
        &["-f", "lavfi", "-i", "sine=frequency=440:duration=1"],
        &source,
    );
    let mut want = settings();
    want.paused = false;
    let player = start(source, want).unwrap();
    next(&player, |u| u.position > 0.2);
    want.paused = true;
    player.configure(want);
    thread::sleep(Duration::from_millis(60));
    let paused = player.take(false).unwrap().position;
    thread::sleep(Duration::from_millis(100));
    assert_eq!(paused, player.take(false).unwrap().position);
    want.paused = false;
    player.configure(want);
    let ended = next(&player, |u| u.ended);
    assert!(ended.position >= 0.99);
}

#[test]
#[ignore = "requires FFmpeg and a real audio output device; output is muted"]
fn audio_device_keeps_video_running_after_the_audio_stream_ends() {
    let _device = AUDIO_DEVICE.lock().unwrap();
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("movie.mkv");
    ffmpeg(
        &[
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=96x64:rate=12:duration=1.5",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=440:duration=0.5",
            "-c:v",
            "mpeg4",
            "-c:a",
            "pcm_s16le",
        ],
        &source,
    );
    let player = start(
        source,
        Settings {
            paused: false,
            ..settings()
        },
    )
    .unwrap();
    let done = next(&player, |u| u.ended);
    assert!(done.position >= 1.4, "{}", done.position);
    assert!(done.metadata.unwrap().video.is_some());
}
