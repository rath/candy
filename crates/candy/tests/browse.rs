mod common;
use std::{
    io::Write,
    path::{Path, PathBuf},
    process::Command,
};

fn failure(args: &[&str], path: &Path, expected: &str) {
    let output = Command::new(env!("CARGO_BIN_EXE_candy"))
        .args(args)
        .arg(path)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    let error = String::from_utf8(output.stderr).unwrap();
    assert!(
        error.starts_with("candy: ") && error.contains(expected),
        "{error}"
    );
}

#[test]
fn preflight_errors_precede_terminal_output_for_both_entry_points() {
    let dir = tempfile::tempdir().unwrap();
    failure(&["browse"], &dir.path().join("missing"), "Cannot open");
    for args in [&["browse"][..], &[][..]] {
        failure(args, dir.path(), "No images in");
    }
    std::fs::write(dir.path().join("a.png"), []).unwrap();
    for args in [&["browse"][..], &[][..]] {
        failure(
            args,
            dir.path(),
            "The browser needs an interactive terminal",
        );
    }
    for args in [
        &["browse", "--display", "gui"][..],
        &["--display", "gui"][..],
    ] {
        failure(
            args,
            dir.path(),
            "The browser runs in the terminal; use `candy edit <file>` for the editor",
        );
    }
}

fn browser(display: &str) -> Command {
    let fixtures = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../candy-macos/tests/fixtures");
    let mut command = Command::new(env!("CARGO_BIN_EXE_candy"));
    command
        .args(["browse", "--display", display])
        .arg(fixtures)
        .env_remove("TMUX")
        .env("TERM", "xterm-kitty");
    command
}

#[cfg(feature = "media")]
fn mock_movie(temp: &Path) -> Command {
    use std::os::unix::fs::PermissionsExt;
    let movie = temp.join("movie.mp4");
    std::fs::write(&movie, []).unwrap();
    for (name, script) in [
        (
            "ffprobe",
            "#!/bin/sh\nprintf '%s' '{\"format\":{\"duration\":20},\"streams\":[{\"index\":0,\"codec_type\":\"video\",\"width\":1,\"height\":1}]}'\n",
        ),
        (
            "ffmpeg",
            "#!/bin/sh\necho $$ > \"$0.pid\"\nwhile :; do\n  printf 'P6\\n1 1\\n255\\nabc'\n  /bin/sleep 0.03\ndone\n",
        ),
    ] {
        let path = temp.join(name);
        std::fs::write(&path, script).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    let mut command = Command::new(env!("CARGO_BIN_EXE_candy"));
    command
        .args(["browse", "--display", "kitty"])
        .arg(movie)
        .env_remove("TMUX")
        .env("PATH", temp);
    command
}

#[cfg(feature = "media")]
#[test]
fn paused_playback_stops_output_and_wakes_for_resume_seek_and_resize() {
    use std::{
        os::fd::AsRawFd,
        time::{Duration, Instant},
    };
    let temp = tempfile::tempdir().unwrap();
    let mut step = 0;
    let mut at = Instant::now();
    let mut baseline = 0;
    let mut frames = 0;
    let output =
        common::run_with_process(mock_movie(temp.path()), None, None, |bytes, master, pid| {
            let count = String::from_utf8_lossy(bytes)
                .matches("f=24,s=1,v=1")
                .count();
            match step {
                0 if count > 0 => {
                    master.write_all(b" ").unwrap();
                    at = Instant::now();
                    step = 1;
                }
                1 if at.elapsed() > Duration::from_millis(200) => {
                    baseline = bytes.len();
                    frames = count;
                    at = Instant::now();
                    step = 2;
                }
                2 if at.elapsed() > Duration::from_millis(300) => {
                    assert_eq!(bytes.len(), baseline, "paused browser kept redrawing");
                    master.write_all(b" ").unwrap();
                    step = 3;
                }
                3 if count > frames => {
                    master.write_all(b" l").unwrap();
                    frames = count;
                    step = 4;
                }
                4 if count > frames => {
                    let size = libc::winsize {
                        ws_row: 32,
                        ws_col: 90,
                        ws_xpixel: 720,
                        ws_ypixel: 512,
                    };
                    assert_eq!(
                        unsafe { libc::ioctl(master.as_raw_fd(), libc::TIOCSWINSZ, &size) },
                        0
                    );
                    assert_eq!(unsafe { libc::kill(pid as i32, libc::SIGWINCH) }, 0);
                    frames = count;
                    step = 5;
                }
                5 if count > frames => {
                    master.write_all(b"q").unwrap();
                    step = 6;
                }
                _ => {}
            }
        });
    assert_eq!(step, 6, "{}", String::from_utf8_lossy(&output.stderr));
    assert!(output.status.success());
}

#[cfg(feature = "media")]
#[test]
fn termination_signals_restore_tty_and_remove_decoder_and_handoff_files() {
    use base64::{Engine, engine::general_purpose::STANDARD};
    use std::{
        os::{fd::AsRawFd, unix::fs::PermissionsExt},
        time::Instant,
    };
    for signal in [libc::SIGTERM, libc::SIGHUP] {
        let temp = tempfile::tempdir().unwrap();
        let mut command = mock_movie(temp.path());
        let tmux = temp.path().join("tmux");
        std::fs::write(&tmux, "#!/bin/sh\necho on\n").unwrap();
        std::fs::set_permissions(tmux, std::fs::Permissions::from_mode(0o700)).unwrap();
        command.env("TMUX", "test").env("TMPDIR", temp.path());
        for name in ["SSH_CONNECTION", "SSH_CLIENT", "SSH_TTY"] {
            command.env_remove(name);
        }
        let mut sent = false;
        let mut restored = false;
        let mut file = None;
        let mut signaled_at = Instant::now();
        let output = common::run_with_process(command, None, None, |bytes, master, pid| {
            let text = String::from_utf8_lossy(bytes);
            if !sent
                && let Some((_, rest)) = text.split_once(",t=t;")
                && let Some((name, _)) = rest.split_once('\x1b')
            {
                let path =
                    PathBuf::from(String::from_utf8(STANDARD.decode(name).unwrap()).unwrap());
                assert!(path.exists());
                file = Some(path);
                assert_eq!(unsafe { libc::kill(pid as i32, signal) }, 0);
                signaled_at = Instant::now();
                sent = true;
            }
            if text.contains("\x1b[?1049l") {
                let mut mode = unsafe { std::mem::zeroed::<libc::termios>() };
                assert_eq!(unsafe { libc::tcgetattr(master.as_raw_fd(), &mut mode) }, 0);
                restored = mode.c_lflag & (libc::ICANON | libc::ECHO) == libc::ICANON | libc::ECHO;
            }
        });
        assert!(sent && restored && !output.status.success());
        assert!(signaled_at.elapsed().as_secs() < 2);
        let text = String::from_utf8_lossy(&output.stdout);
        assert!(text.contains("a=d,d=I") && text.contains("\x1b[?25h"));
        assert!(!file.unwrap().exists());
        let decoder: i32 = std::fs::read_to_string(temp.path().join("ffmpeg.pid"))
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        assert_eq!(
            unsafe { libc::kill(decoder, 0) },
            -1,
            "decoder survived signal"
        );
        assert_eq!(
            std::io::Error::last_os_error().raw_os_error(),
            Some(libc::ESRCH)
        );
    }
}

#[test]
fn previews_replace_the_previous_id_and_quit_restores_the_screen() {
    let mut navigated = false;
    let mut quit = false;
    let mut command = browser("kitty");
    command.env("NO_COLOR", "1");
    let output = common::run(command, None, None, |bytes, master| {
        if !navigated && bytes.windows(4).any(|s| s == "\u{10eeee}".as_bytes()) {
            master.write_all(b"j").unwrap();
            navigated = true;
        } else if navigated && !quit && bytes.windows(7).any(|s| s == b"a=d,d=I") {
            master.write_all(b"q").unwrap();
            quit = true;
        }
    });
    assert!(
        output.status.success(),
        "{:?}: {}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );
    let text = String::from_utf8(output.stdout).unwrap();
    // Each frame is one synchronized update, so no image is painted halfway.
    let first_cell = text.find('\u{10eeee}').unwrap();
    let begin = text[..first_cell].rfind("\x1b[?2026h").unwrap();
    assert!(!text[begin..first_cell].contains("\x1b[?2026l"));
    assert!(text[first_cell..].contains("\x1b[?2026l"));
    let ids: Vec<_> = text
        .split("a=T,U=1,i=")
        .skip(1)
        .map(|s| s.split_once(',').unwrap().0)
        .collect();
    assert_eq!(ids.len(), 2);
    assert_ne!(ids[0], ids[1]);
    for id in &ids {
        let color = id.parse::<u32>().unwrap() as u8;
        assert!(
            text.contains(&format!("38;5;{color}")),
            "missing indexed placement color"
        );
    }
    let replacement = text.find(&format!("a=T,U=1,i={}", ids[1])).unwrap();
    let painted = replacement + text[replacement..].find('\u{10eeee}').unwrap();
    let old_delete = text.find(&format!("a=d,d=I,i={},q=2", ids[0])).unwrap();
    let last_delete = text.find(&format!("a=d,d=I,i={},q=2", ids[1])).unwrap();
    assert!(
        painted < old_delete
            && old_delete < last_delete
            && last_delete < text.find("\x1b[?1049l").unwrap()
    );
    for chunk in text.split("\x1b_G").skip(1) {
        assert!(chunk.split([';', '\x1b']).next().unwrap().contains("q=2"));
    }
}

#[test]
fn graphics_without_a_placeholder_terminal_fails_before_the_alternate_screen() {
    let mut answered = false;
    let output = common::run(browser("auto"), None, None, |bytes, master| {
        if !answered && bytes.ends_with(b"\x1b[>0q") {
            master
                .write_all(b"\x1b_Gi=73921;OK\x1b\\\x1bP>|other 1.0\x1b\\")
                .unwrap();
            answered = true;
        }
    });
    assert!(answered);
    assert_eq!(output.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&output.stderr).contains("Unicode placeholders"));
    assert!(!String::from_utf8_lossy(&output.stdout).contains("\x1b[?1049h"));
}

#[test]
fn a_redirected_keyboard_fails_before_capture() {
    let output = common::run(
        browser("kitty"),
        Some(std::process::Stdio::null()),
        None,
        |_, _| {},
    );
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    assert!(String::from_utf8_lossy(&output.stderr).contains("interactive terminal"));
}

#[test]
fn a_dropped_tmux_file_retries_once_and_the_next_upload_can_quit_immediately() {
    use base64::{Engine, engine::general_purpose::STANDARD};
    use std::{
        ffi::OsString,
        os::unix::{ffi::OsStringExt, fs::PermissionsExt},
    };
    let temp = tempfile::tempdir().unwrap();
    let tmux = temp.path().join("tmux");
    std::fs::write(&tmux, "#!/bin/sh\necho on\n").unwrap();
    std::fs::set_permissions(&tmux, std::fs::Permissions::from_mode(0o700)).unwrap();
    let mut command = browser("kitty");
    command
        .env("TMUX", "test")
        .env("PATH", temp.path())
        .env("TMPDIR", temp.path());
    for var in ["SSH_CONNECTION", "SSH_CLIENT", "SSH_TTY"] {
        command.env_remove(var);
    }
    let mut moved = false;
    let mut quit = false;
    let output = common::run(command, None, None, |bytes, master| {
        let text = String::from_utf8_lossy(bytes);
        if !moved && text.contains("Terminal") && text.contains("passthrough") {
            master.write_all(b"j").unwrap();
            moved = true;
        } else if moved && !quit && text.matches(",t=t;").count() == 3 {
            master.write_all(&[3]).unwrap();
            quit = true;
        }
    });
    assert!(quit && output.status.success());
    let text = String::from_utf8(output.stdout).unwrap();
    // The browser rejects --display gui, so its timeout offers a retry instead.
    assert!(text.contains("retry") && !text.contains("--display"));
    let files: Vec<_> = text
        .split(",t=t;")
        .skip(1)
        .map(|chunk| {
            let name = STANDARD
                .decode(chunk.split('\x1b').next().unwrap())
                .unwrap();
            PathBuf::from(OsString::from_vec(name))
        })
        .collect();
    assert_eq!(files.len(), 3);
    assert_ne!(files[0], files[1]);
    let last_upload = text.rsplit_once(",t=t;").unwrap().1;
    assert_eq!(last_upload.matches("a=d,d=I,i=").count(), 2);
    for path in files {
        assert!(!path.exists(), "{}", path.display());
    }
}

#[test]
fn remote_tmux_sends_quiet_inline_chunks_through_passthrough() {
    use std::os::unix::fs::PermissionsExt;
    // Over SSH the terminal cannot open a local file, so each chunk travels
    // inline through its own tmux passthrough packet.
    let temp = tempfile::tempdir().unwrap();
    let tmux = temp.path().join("tmux");
    std::fs::write(&tmux, "#!/bin/sh\necho on\n").unwrap();
    std::fs::set_permissions(&tmux, std::fs::Permissions::from_mode(0o700)).unwrap();
    let mut command = browser("kitty");
    command
        .env("TMUX", "test")
        .env("PATH", temp.path())
        .env("SSH_CONNECTION", "192.0.2.1 50000 192.0.2.2 22");
    let mut quit = false;
    let output = common::run(command, None, None, |bytes, master| {
        if !quit && bytes.windows(4).any(|s| s == "\u{10eeee}".as_bytes()) {
            master.write_all(b"q").unwrap();
            quit = true;
        }
    });
    assert!(
        quit && output.status.success(),
        "{:?}: {}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(!text.contains(",t=t;"));
    let packets: Vec<_> = text
        .split("\x1bPtmux;")
        .skip(1)
        .map(|packet| {
            let end = packet.find("\x1b\x1b\\\x1b\\").unwrap() + 3;
            let inner = &packet[..end];
            assert!(!inner.replace("\x1b\x1b", "").contains('\x1b'));
            inner.strip_prefix("\x1b\x1b_G").unwrap()
        })
        .collect();
    let uploads: Vec<_> = packets
        .iter()
        .filter(|packet| !packet.starts_with("a=d"))
        .collect();
    assert!(uploads.len() > 1, "a preview spans several chunks");
    assert!(uploads[0].starts_with("a=T,U=1,") && uploads[0].contains(",t=d,m=1;"));
    for packet in &packets {
        assert!(packet.split(';').next().unwrap().contains("q=2"));
    }
    assert!(packets.iter().any(|packet| packet.starts_with("a=d,d=I,")));
}

#[cfg(feature = "media")]
#[test]
fn missing_ffmpeg_keeps_image_browsing_and_shows_installation_guidance() {
    let temp = tempfile::tempdir().unwrap();
    image::RgbImage::from_pixel(2, 2, image::Rgb([200, 100, 20]))
        .save(temp.path().join("a.png"))
        .unwrap();
    std::fs::write(temp.path().join("b.mp4"), []).unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_candy"));
    command
        .args(["browse", "--display", "kitty"])
        .arg(temp.path())
        .env_remove("TMUX")
        .env("PATH", temp.path().join("no-tools"));
    let mut saw_image = false;
    let mut saw_guidance = false;
    let output = common::run(command, None, None, |bytes, master| {
        let text = String::from_utf8_lossy(bytes);
        if !saw_image && text.contains('\u{10eeee}') {
            saw_image = true;
            master.write_all(b"j").unwrap();
        } else if saw_image && !saw_guidance && text.contains("FFmpeg") {
            saw_guidance = true;
            master.write_all(b"q").unwrap();
        }
    });
    assert!(saw_image && saw_guidance);
    assert!(output.status.success());
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(text.contains("install") && text.contains("\x1b[?1049l"));
}

#[cfg(feature = "media")]
#[test]
fn retry_interrupts_a_stalled_probe_and_refreshes_changed_stream_dimensions() {
    use std::{
        os::unix::fs::PermissionsExt,
        time::{Duration, Instant},
    };
    let temp = tempfile::tempdir().unwrap();
    let movie = temp.path().join("movie.mp4");
    std::fs::write(&movie, []).unwrap();
    let tool = |name: &str, script: &str| {
        let path = temp.path().join(name);
        std::fs::write(&path, script).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700)).unwrap();
    };
    // The first probe hangs. Subsequent probes describe two different files
    // at the same path, with one RGB pixel, then two, per frame.
    tool(
        "ffprobe",
        r#"#!/bin/sh
if [ ! -f "$0.started" ]; then
    : > "$0.started"
    exec /bin/sleep 30
fi
if [ ! -f "$0.ready" ]; then
    : > "$0.ready"
    width=1
else
    width=2
fi
printf '{"streams":[{"index":0,"codec_type":"video","width":%s,"height":1}]}' "$width"
"#,
    );
    tool(
        "ffmpeg",
        r#"#!/bin/sh
if [ ! -f "$0.started" ]; then
    : > "$0.started"
    printf 'P6\n1 1\n255\nabc'
else
    printf 'P6\n2 1\n255\nabcdef'
fi
exec /bin/sleep 30
"#,
    );
    let mut command = Command::new(env!("CARGO_BIN_EXE_candy"));
    command
        .args(["browse", "--display", "kitty"])
        .arg(movie)
        .env_remove("TMUX")
        .env("PATH", temp.path());
    let mut step = 0;
    let mut start = Instant::now();
    let output = common::run(command, None, None, |bytes, master| {
        let text = String::from_utf8_lossy(bytes);
        match step {
            0 if temp.path().join("ffprobe.started").exists() => {
                master.write_all(b"r").unwrap();
                start = Instant::now();
                step = 1;
            }
            1 if text.contains("f=24,s=1,v=1") => {
                master.write_all(b"r").unwrap();
                start = Instant::now();
                step = 2;
            }
            2 if text.contains("f=24,s=2,v=1") => {
                master.write_all(b"q").unwrap();
                step = 3;
            }
            0..=2 if start.elapsed() > Duration::from_secs(3) => {
                master.write_all(b"q").unwrap();
                step = 4;
            }
            _ => {}
        }
    });
    assert_eq!(step, 3, "retry did not refresh the media in time");
    assert!(output.status.success());
}

#[cfg(feature = "media")]
#[test]
#[ignore = "requires ffmpeg and ffprobe on PATH"]
fn ffmpeg_video_plays_seeks_and_returns_from_local_tmux_with_cleanup() {
    use base64::{Engine, engine::general_purpose::STANDARD};
    use std::{collections::HashSet, os::unix::fs::PermissionsExt};
    let temp = tempfile::tempdir().unwrap();
    let movie = temp.path().join("movie.mp4");
    let generated = Command::new("ffmpeg")
        .args([
            "-nostdin",
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=1600x1200:rate=30:duration=8",
            "-c:v",
            "mpeg4",
        ])
        .arg(&movie)
        .output()
        .unwrap();
    assert!(
        generated.status.success(),
        "{}",
        String::from_utf8_lossy(&generated.stderr)
    );
    let tmux = temp.path().join("tmux");
    std::fs::write(&tmux, "#!/bin/sh\necho on\n").unwrap();
    std::fs::set_permissions(&tmux, std::fs::Permissions::from_mode(0o700)).unwrap();
    let mut paths = vec![temp.path().to_owned()];
    paths.extend(std::env::split_paths(&std::env::var_os("PATH").unwrap()));
    for direct_file in [false, true] {
        let mut command = Command::new(env!("CARGO_BIN_EXE_candy"));
        command
            .args(["browse", "--display", "kitty"])
            .arg(if direct_file {
                movie.as_path()
            } else {
                temp.path()
            })
            .env("TMUX", "test")
            .env("TMPDIR", temp.path())
            .env("PATH", std::env::join_paths(&paths).unwrap());
        for name in ["SSH_CONNECTION", "SSH_CLIENT", "SSH_TTY"] {
            command.env_remove(name);
        }
        let mut files = HashSet::new();
        let mut saw_fitted_playback = false;
        let mut saw_thumbnail = false;
        let mut step = usize::from(direct_file);
        // Direct files must produce a playing frame without any initial input.
        // Directories first show a silent poster, then play on Enter.
        let first_playing_frame = if direct_file { 1 } else { 2 };
        let output = common::run(command, None, None, |bytes, master| {
            let text = String::from_utf8_lossy(bytes);
            for packet in text.split("\x1b\x1b_G").skip(1) {
                let Some((control, chunk)) = packet.split_once(",t=t;") else {
                    continue;
                };
                let Some((name, _)) = chunk.split_once('\x1b') else {
                    continue;
                };
                let path =
                    PathBuf::from(String::from_utf8(STANDARD.decode(name).unwrap()).unwrap());
                assert!(path.starts_with(temp.path()));
                if files.insert(path.clone()) {
                    // Emulate a Kitty terminal reading and unlinking its handoff file.
                    let data = std::fs::read(&path).unwrap();
                    let field = |key: &str| {
                        control
                            .split(',')
                            .filter_map(|s| s.split_once('='))
                            .find(|(k, _)| *k == key)
                            .map(|(_, v)| v.parse::<u32>().unwrap())
                    };
                    let (width, height) = (field("s").unwrap(), field("v").unwrap());
                    assert_eq!(data.len(), width as usize * height as usize * 3);
                    match (width, height) {
                        (1600, 1200) => {
                            // Original pixels fit the 640×416 playback box at
                            // 555×416. Only Kitty's display placement is reduced.
                            assert_eq!((field("c"), field("r")), (Some(70), Some(26)));
                            saw_fitted_playback = true;
                        }
                        (448, 336) => saw_thumbnail = true,
                        dimensions => panic!("unexpected video dimensions: {dimensions:?}"),
                    }
                    std::fs::remove_file(path).unwrap();
                }
            }
            match step {
                0 if text.contains('\u{10eeee}') => {
                    master.write_all(b"\r").unwrap();
                    step = 1;
                }
                1 if files.len() >= first_playing_frame => {
                    master.write_all(b" l").unwrap();
                    step = 2;
                }
                2 if files.len() > first_playing_frame => {
                    master.write_all(b"\x1b").unwrap();
                    step = 3;
                }
                3 if files.len() > first_playing_frame + 1 => {
                    master.write_all(b"q").unwrap();
                    step = 4;
                }
                _ => {}
            }
        });
        assert_eq!(step, 4, "{}", String::from_utf8_lossy(&output.stdout));
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let text = String::from_utf8_lossy(&output.stdout);
        assert!(text.contains("f=24") && text.contains("\x1b[?1049l"));
        assert!(
            saw_fitted_playback,
            "playback never filled the terminal area"
        );
        assert!(
            saw_thumbnail,
            "the directory never showed a reduced preview"
        );
        assert!(files.iter().all(|path| !path.exists()));
    }
}
