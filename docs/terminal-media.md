# Terminal media

The CLI enables the `media` Cargo feature by default, including the helper in
the app bundle and Homebrew installation. FFmpeg is installed separately and
is needed only when previewing or playing media. Missing tools show installation
guidance; image browsing and editing work without them. No media code enters
`candy-ffi` or the Swift editor. Use `--no-default-features` to build an image-only
CLI without the audio dependency.

## Playback

- A directory opens for silent browsing. A video or audio file argument starts
  playback immediately; Esc returns to the directory with that file selected.
- FFprobe reads bounded metadata in a worker. Attached pictures are excluded
  from video selection; audio-only files can still contain album art.
- Navigating away cancels FFmpeg and FFprobe jobs for obsolete previews and
  thumbnails outside the grid cache. A canceled thumbnail can be queued again
  when it comes back into view.
- FFmpeg applies rotation, normalizes video to 12 fps, and emits RGB24 PPM frames
  at the original pixel dimensions. Each frame header supplies its actual
  dimensions, including FFmpeg's treatment of fractional rotation metadata.
  Only directory thumbnails are reduced to
  at most 854 × 480. Frame allocations use the shared limit of `64 × 1024 × 1024`
  pixels; larger frames report an error instead of being scaled down.
- During playback, Kitty scales these frames to the available terminal area
  while preserving the display aspect ratio, including sample aspect ratio.
  Payload dimensions (`s`/`v`) stay at source resolution independently of the
  placement cells (`c`/`r`). The title, filename, playback status and controls
  keep their rows.
- A second FFmpeg process emits PCM float samples at the output device's sample
  rate and channel count. CPAL supplies CoreAudio output, not codecs.
- The audio callback consumes a bounded half-second queue and advances the
  sample clock. It never waits for the decoding thread. Underruns stall media
  time; mute consumes samples normally; pause consumes none. Output latency is
  subtracted from the video clock. Silent video uses a monotonic clock.
- Pressing `m` during playback toggles mute for the rest of the browser session.
  Switching files or returning to the list keeps that choice. A new browser
  session starts with sound enabled.
- Video keeps only the latest due frame. A slow terminal cannot create an
  unbounded frame queue. The main thread alone transmits graphics, using the
  existing quiet Kitty commands, synchronized drawing and tmux passthrough.
- While a video frame is incomplete, the worker waits for pipe readiness with
  a 5 ms timeout so incoming bytes wake it immediately. Fixed sleeps between
  partial reads throttle large frames. Once a frame is complete, the worker
  sleeps until its next clock check. After the initial or seek frame, paused
  playback parks until a setting changes or cancellation wakes it. The browser
  redraws on playback notifications instead of a permanent refresh timer.
- Local tmux uses private temporary files containing raw RGB data. Only one
  playback frame can await terminal consumption. SSH keeps inline transmission.
- Seeking and resizing restart owned decoders at the requested position.
  Generation checks reject old frames and transfers. Pause and mute survive
  a resize. Escape, folder navigation and quit drop the worker, kill/reap its
  processes, delete temporary files and restore the terminal. SIGTERM and
  SIGHUP are forwarded to the event loop and use the same cleanup path.
- At the end of playback the worker releases its decoders and audio device.
  The final frame remains available and the browser waits for input. Press
  Space to replay, including after seeking directly to the end.

The file extension controls listing, while actual streams control playback.
Unknown durations are shown as `--:--`; corrupt files, missing tools and missing
audio devices report errors in the viewer. Press `r` to cancel a stalled probe,
read the file's metadata again and restart playback. Esc returns to browsing.
There are no playlists, network streams, subtitles or remote audio forwarding.
HDR tone mapping is not currently applied. Format support follows the installed
FFmpeg build. FFmpeg 6 or newer is recommended.

## Verification

```sh
cargo fmt --all --check
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --locked --workspace
cargo clippy --locked -p candy --all-targets --no-default-features -- -D warnings
cargo test --locked -p candy --no-default-features
# External-tool tests generate only synthetic media:
cargo test --locked -p candy ffmpeg_ -- --ignored
# Requires a working audio output device; the test output is muted:
cargo test --locked -p candy audio_device_ -- --ignored
```

The automated terminal test drives a controlling PTY, emulates the Kitty file
handoff, and checks original-resolution payloads, fitted placement, paused
seeking, idle pause redraws, returning to the list and signal cleanup. Decoder tests compare playback
pixels with an independent decode and check integer and fractional rotated
dimensions. A timed
1600 × 1200 playback check catches stalls between partial pipe reads; run the
external-tool tests with enough CPU capacity available for real-time playback.
It does not establish visual correctness in a real Ghostty/kitty window. For a
manual check, run an isolated tmux server with the user's configuration, attach
it in Ghostty or kitty, then play a local clip with sound. Check pause, seek,
resize, a neighboring scrolling pane and immediate quit. Preserve the user's
terminal setup and foreground focus.

To compare stripped CLI sizes, build the same revision with `--no-default-features`,
record `target/release/candy`, then rebuild with the default features. Cargo's
lockfile also records CPAL's other platform dependencies; those are not linked
into macOS builds. No FFmpeg binary or codec library is linked into either CLI.

Measured before the default changed, on Apple Silicon on 2026-12-01 with the
repository's stripped release profile: image-only CLI 3,315,648 bytes;
`media` CLI 3,498,928 bytes, an increase of
183,280 bytes (5.53%). Neither binary links a non-system dynamic library.
These figures exclude the separately installed FFmpeg tools and their codecs.
