<p align="center"><img src="docs/assets/app-icon.png" width="128" height="128" alt="Candy app icon" /></p>

# Candy

A small image tool for your Mac. View an image in a Kitty-compatible terminal,
then open a lightweight editor when you need to change it.

```sh
candy photo.png
candy edit photo.png
```

Candy uses a native Swift/AppKit editor and a shared Rust image engine, with
macOS Image I/O and Apple Vision. Requires **macOS 14+**. Release binaries
support **Apple Silicon**.

## Install

Install the app and CLI together with Homebrew:

```sh
brew install --cask rath/tap/candy
```

Or download the ZIP from [GitHub Releases](https://github.com/rath/candy/releases/latest),
unzip it, and drag `Candy.app` to Applications. Release apps are signed with
Developer ID and notarized by Apple. Rust and Xcode are not needed to run them.
The Homebrew installation also puts `candy` on your PATH.

To update, quit Candy and run `brew update && brew upgrade --cask candy`.

## Build and run

Install Rust 1.95 or newer and Xcode 16 or newer (Swift 6), then build the
application and CLI together from this repository:

```sh
scripts/build-app.sh
./target/release/candy edit photo.png
```

Install just the CLI into Cargo's bin directory (make sure it is on your PATH):

```sh
cargo install --locked --path crates/candy
```

`cargo install` does not build the Swift editor. Build `dist/Candy.app` with the
script above and open it, or copy it to `/Applications` or `~/Applications`:

```sh
open dist/Candy.app
```

The bundle includes a CLI at `Contents/Helpers/candy`. The GUI executable is
`Contents/MacOS/Candy`; they are in separate directories for case-insensitive
macOS filesystems. The CLI uses `CANDY_APP` when set, otherwise a bundle beside
or containing the executable, a repository `dist/Candy.app`, or the app
registered with LaunchServices. An invalid `CANDY_APP` is reported explicitly.

```sh
CANDY_APP=/path/to/Candy.app candy edit photo.png
```

The script builds for the current architecture; `--debug` selects a debug build.
The bundle is ad-hoc signed for local use, not Developer ID signed or notarized.
Each build stages a clean bundle before replacing `dist/Candy.app`.
Open images from the File menu, drag and drop, Finder Open With, or the CLI.
The bundle declares supported document types without changing your default
image application.

## Terminal workflow

`candy photo.png` probes Kitty graphics support and fits the preview to the
current pane, leaving up to three rows for the shell. If graphics are
unavailable, Candy launches the editor. `candy edit photo.png`
launches a detached editor and returns control to the shell immediately.
Running `candy` without arguments in an interactive terminal opens an empty editor.

Pipe or redirect an image into Candy to display it without naming a file. `-`
explicitly selects stdin; an explicit file path takes precedence over piped input.

```sh
cat photo.png | candy
candy < photo.heic
cat drawing.svg | candy -
cat photo.jpg | candy --display gui
```

Candy reads one image through EOF and detects its format from the contents,
including SVG and SVGZ. Empty or invalid input is an error. Relative resources
in a piped SVG resolve against the current directory. Stdin is supported for
display only; `edit`, `inspect` and CLI editing commands still take file paths.
Use `./-` to display a file literally named `-`.

The same automatic GUI fallback applies to stdin. The editor opens it as
`stdin.png`; first Save asks for a destination, and closing before making edits
does not ask to save. A private cache file carries the full-resolution image to
the editor and is removed after loading.

```sh
candy --display gui photo.heic
candy --display kitty photo.avif
```

When using a subcommand, put it first. For the browser, use
`candy browse --display kitty ~/Pictures`. Editing commands and `inspect`
take their own file argument and reject `--display`.

Inside tmux, previews travel through tmux passthrough, which needs
`set -g allow-passthrough on` or `all`, and are placed with Kitty Unicode
placeholders so tmux scrolls and redraws them like text. There, automatic
detection asks tmux instead of probing the terminal: it displays inline when
passthrough is enabled and tmux reports a Ghostty or kitty client, and launches
the editor otherwise. `--display kitty` skips capability detection. GNU screen
passthrough and the iTerm image protocol are not implemented. Redirected
image-display output is rejected rather than writing escape sequences into a
file. Automatic detection has been checked in Ghostty, both directly and inside
tmux.

In local tmux sessions, Candy hands the preview to the terminal in a private
temporary PNG file using Kitty's temporary-file transport. This avoids chunked
image uploads colliding with graphics from another pane, such as a video player.
The terminal deletes the file after reading it. One-shot display waits up to two seconds
for that deletion; failed or timed-out transfers are cleaned up and reported as
errors. Sessions with `SSH_CONNECTION`, `SSH_CLIENT` or `SSH_TTY` set keep the
inline data transport, since the terminal cannot read files on the remote host;
concurrent graphics uploads can still collide there.

With `allow-passthrough on`, tmux drops passthrough data that arrives while it
has a redraw pending. That happens when another pane in the same window
scrolls by inserting or deleting lines while a preview uploads. Local file
transfers report a timeout; inline data transfers can leave a blank preview
without an error, because terminal replies reach Candy through tmux as keystrokes.
`set -g allow-passthrough all` forwards image data even while a redraw is
pending, but it also lets panes in hidden windows write to the terminal.

### Browse a directory

```sh
candy browse
candy ~/Pictures
candy browse ~/Pictures/trip/photo42.heic
```

The first command browses the current directory. An image argument to
`candy browse` selects that file in its directory. After the parent link
(`../`), Candy lists visible folders, then supported image, video and audio
files, including links. Each group sorts by name with numbers in numeric order.
The preview fits the available space up to the image's original resolution.
A selected folder previews its first image and shows image and folder counts.
For an image, the status line shows its filename, format, oriented dimensions
and file size. A damaged image displays its error in the preview pane and
navigation continues.
Previews that take more than 150 ms show a loading label. A damaged folder
cover reports an error rather than looking empty; the folder still opens
with Enter. Preview errors include an `r` retry hint.

Tab switches to a grid with one tile per entry. Arrow keys move across and
between rows. Enter opens the selected file in the viewer. Enter or Esc
returns to the grid.

| Key | Action |
| --- | --- |
| ↓ / ↑, `j` / `k` | Next / previous entry; next / previous row in the grid |
| → / ←, `l` / `h`, Space | Next / previous entry |
| Page Down / Page Up | Move one page |
| Home, `g` / End, `G` | First / last entry |
| Enter | Open a folder or file, or return from the viewer |
| Backspace | Open the parent folder |
| Tab or Shift+Tab | Switch between the list and the grid |
| `e` | Open the selected image in Candy.app and keep browsing |
| `r` | Rescan the folder and refresh its previews |
| `?` | Show keyboard help; scroll with arrows or Page Up/Down, close with `?` or Esc |
| Esc | Return from the large image or the grid, or quit from the list |
| `q`, Ctrl-C | Quit |

In a narrow pane, the status line prioritizes retry, help and quit hints.
Long filenames shorten in the middle without splitting emoji or combining
characters. Help preserves the selection and view. `q` and Ctrl-C also quit
directly from help.

The viewer skips folders. Moving to a video or audio file starts playback.
Leaving a folder selects it in its parent. Below 60 columns the list fills
the width and omits the side preview; Enter opens the selected image in the
viewer, and Esc returns to the list. Resizing keeps the current view and
selection. The viewer keeps the directory title visible. For images with
multiple frames, Candy shows the first frame.

### Video and audio playback

Video and audio playback is included in the CLI, including the Homebrew and
app downloads. Install FFmpeg separately (`ffmpeg` and `ffprobe` must be on PATH):

```sh
brew install ffmpeg
candy browse ~/Downloads
candy browse clip.mp4
candy browse recording.m4a
```

The browser also lists common video and audio files, such as MP4, MOV, MKV,
WebM, MP3, M4A, WAV, FLAC and Opus. A video has a still preview; an audio file
shows its duration and an Audio label. Selecting a file in the directory list
is silent; press Enter to play it with sound through the Mac's default audio
output. Passing a video or audio file directly to `candy browse` starts playback
immediately. Esc stops playback and returns to that file's directory list.

| Key during playback | Action |
| --- | --- |
| Space | Pause/resume, or replay a finished file |
| ← / →, `h` / `l` | Seek backward/forward 5 seconds |
| Home, `g` | Return to the beginning, preserving pause |
| `r` | Reopen the file and restart playback, even after a stall |
| `m` | Mute or unmute for this browser session |
| ↑ / ↓, `k` / `j` | Open the previous/next file |
| Enter / Esc | Stop and return to the list or grid |
| `?` | Show help while playback continues |
| `q`, Ctrl-C | Stop and quit |

Mute stays in effect across file changes, retries and returns to the list
or grid. A new browser session starts with sound enabled.

Video fills the available playback area while preserving its aspect ratio.
Playback keeps the original pixel dimensions after rotation and outputs 12 fps;
the terminal fits those pixels to the available space. Only directory thumbnails
are reduced, to at most 854 × 480 pixels. Sound drives the playback clock; slow
terminal rendering drops frames without interrupting audio. Resizing preserves
position and pause state, restarting the decoders at that position. Both media
files and images stay read-only.

The CLI adds PCM audio output through CPAL; codec libraries are not linked or
bundled. FFmpeg has its own installation size and is needed only for media
previews and playback. Without it, those files show installation guidance;
image browsing and editing still work. The GUI remains an image editor.
Playback does not launch another app or window, and it stops when you leave
the viewer or quit Candy. For an image-only CLI, build with
`cargo install --locked --path crates/candy --no-default-features`.
Over SSH, sound plays on the Mac running Candy, not on the SSH client. The
browser still requires a Kitty-compatible terminal, including for audio.
See [terminal media implementation and checks](docs/terminal-media.md).

Both stdin and stdout must be interactive. Automatic detection requires
Ghostty or kitty with Kitty graphics and Unicode placeholders, directly or as
the tmux client. Use `candy browse --display kitty` to try another terminal.
Local tmux uploads wait up to 500 ms for file consumption and retry once.
You can keep navigating or quit while a transfer is pending. Under heavy
output load tmux can also discard graphics commands. The browser draws from a
pool of 240 image IDs, reserving two for viewer updates and keeping at most
238 grid thumbnails. It repeats the cleanup of every ID it used on exit.
Over SSH, a dropped inline upload can leave a blank preview. Press `r` to
send it again. Normal exit, SIGTERM and SIGHUP restore the shell screen and
terminal mode, stop owned decoders and remove their temporary files.

## Editing

- **Select:** drag a rectangle, move it or resize its corners, then extract it into a new tab.
- **Mosaic:** pixelate the selected rectangle with an adjustable block size.
- **Highlight:** draw translucent strokes with adjustable color, size and opacity.
- **Text mosaic:** detect text locally with Apple Vision, review or adjust boxes, then apply mosaic to the selected box or to all boxes. Applying to one box keeps the others available for review. Cancel or press Escape to clear the remaining boxes without changing the image. Detection is script-independent; English, Korean and Japanese text are checked.
- **Resize:** set dimensions, optionally preserving the aspect ratio, or rotate by 90° in either direction.
- **Flatten alpha:** composite transparency onto a chosen solid color.
- **Eyedropper:** read a pixel's color. A loupe beside the pointer magnifies the
  surrounding 11 × 11 pixels and shows the center pixel as hex (`#faac30`) and
  decimal (`250, 172, 48`). Click to pin a pixel, then use the arrow keys to move
  the pin one pixel at a time, or ten with Shift. Click the hex or RGB value
  above the canvas to copy it; Cmd+C copies the hex value. Values are the 8-bit
  sRGB pixels Candy edits and exports, read at full resolution; a pixel that is
  not opaque adds its alpha (`#faac3080`, `250, 172, 48, 128`).

File, Edit, View and Tools actions live in the macOS menu bar. Each document
has a native window, toolbar, contextual controls, canvas, and undo/redo. Native
tabs follow your macOS preference; use Window → Merge All Windows or Move Tab
to New Window to group or separate documents.
The interface follows your macOS language: English, or Korean or Japanese when
macOS prefers one of them. Detailed error messages from the image engine stay in
English.
First Save asks for a new file; subsequent saves update that copy. Save As
creates another copy. The save panel has a Format selector for PNG, JPEG, HEIC,
WebP, AVIF (where macOS can encode it), TIFF, GIF, BMP, JPEG 2000 and
TGA. JPEG, HEIC, AVIF and JPEG 2000 offer a quality slider and numeric input
from 1–100. WebP offers lossless or lossy compression, with quality controls
in lossy mode. Each document remembers its settings by format after a successful
save, including for Save As; new documents start with the defaults.
Original input paths, including
symlink and hardlink aliases, are protected. Files are encoded before an atomic
replacement, and closing unsaved documents prompts to save or discard.
If another application changes or removes the last saved output, Save reports
a conflict and keeps the document edited; use Save As to choose another path.
The destination selected for Save As is also checked again after encoding.

| Shortcut | Action |
| --- | --- |
| Cmd+O | Open image |
| Cmd+S / Shift+Cmd+S | Save / Save as |
| Cmd+Z / Shift+Cmd+Z | Undo / Redo |
| Cmd+W / Cmd+Q | Close document / Quit |
| Cmd+0 / Cmd+9 | Actual size / Zoom to fit |
| Cmd+1 … Cmd+7 | Select, Mosaic, Highlight, Text mosaic, Resize, Flatten alpha, Eyedropper |
| Cmd+C | Copy the eyedropper color as hex |
| Arrow keys / Shift+arrow keys | Move the eyedropper pin by 1 / 10 pixels |
| Escape | Cancel a drag, clear text boxes, clear the eyedropper pin, or clear selection |
| Delete / Backspace | Remove the selected OCR box |
| Space + drag | Pan |
| Scroll / pinch | Zoom |

Actual Size maps one image pixel to one display backing pixel (so a 1000 px
image occupies 500 logical points on a 2× Retina display). Fit never enlarges
images beyond that size. Manual zoom reaches 1600%; its minimum is 1% or one
screen point along the longer image side, whichever is smaller. Percentages
below 1% retain significant digits. A new window sizes itself to show its
first image at Actual Size, or as large as the screen allows.

In Resize, Keep ratio updates the other dimension as you type. Turning it
back on uses the last dimension you edited.

OCR boxes are locked while detection runs. Other tools remain available, and
detected boxes leave your selection intact. A successful edit discards results
for the previous image. If the edit fails, Candy keeps the matching boxes.
During quit confirmation all documents are locked. Canceling restores
interaction and opens queued files. Pending image loads can be closed or
cancelled by quitting; late results cannot reopen their windows.
Creating a text box requires a drag; a click does not create a one-pixel box.

Text detection finds candidate bounds without transcribing the words. It uses
Vision's text-region detector with full-resolution pixels supplied directly,
avoiding PNG conversion and OCR language-model startup even on images without text. It can miss text or mistake graphics for text. Review the detected
regions before sharing an edited image;
mosaic is a visual effect, not a guarantee of irreversible redaction.
Overlapping boxes are applied in order to the already processed pixels, as
with separate mosaic edits; later boxes do not restore the original detail.

## CLI edits

Editing commands write to an output path (`-o`), whose extension selects the
format, or replace the input itself with `-i`/`--in-place`. Rectangle
coordinates are `x,y,width,height` in image pixels, measured from the top-left
after EXIF rotation.

```sh
candy resize photo.heic --width 1200 -o smaller.png
candy resize scan.tif --width 800 --height 600 -o exact.webp
candy rotate photo.heic --cw -o upright.heic
candy rotate photo.jpg --ccw -i
candy crop photo.png --rect 20,30,300,200 -o crop.heic
candy mosaic photo.png --rect 20,30,300,200 --block-size 16 -o mosaic.png
candy mosaic screenshot.png --text -o text-mosaic.png
candy flatten logo.png --background '#ffffff' -o flat.jpg
candy resize photo.png --width 1200 -o photo.jpg --quality 80
candy resize photo.png --width 1200 -o photo.webp --webp-mode lossy --quality 80
candy rotate photo.heic --cw -o rotated.heic --quality 90
```

Resize dimensions must be positive. Specify one to preserve the aspect ratio
or both to set the exact size. `rotate` turns a quarter turn clockwise (`--cw`)
or counterclockwise (`--ccw`). For `flatten`, use six hexadecimal digits for
`--background`, optionally prefixed with `#`.

Use `--force` to replace an existing output. Only `--in-place` can replace
the input. Candy follows symlinks to the target file. In-place edits require
Image I/O to report a single image or frame and the target extension to
support saving in the original format. Candy replaces the file atomically
and keeps its permissions. It refuses replacement if the input changed since
it was read, and rejects incomplete or damaged pixel data. Use `-o` to edit
the first frame of an animation,
convert formats, or keep the original. Re-encoding removes metadata such as
EXIF and recompresses lossy formats. Run `candy --help` or
`candy <command> --help` for details.

`mosaic --text` exits with status 1 when no text regions are detected. It does
not rewrite the input or create an output file in that case.

For in-place edits and editor saves, Candy checks the file identity, size,
modification timestamp and change timestamp before replacement. A short advisory directory lock serializes this check
and replacement between Candy writers. Other applications may ignore that
lock; the filesystem does not provide an atomic version-check-and-replace
operation, so concurrent writes in the final check/rename interval cannot be
fully excluded.

All CLI editing commands accept `--quality <1–100>` for JPEG, lossy WebP,
HEIC, AVIF and JPEG 2000. WebP defaults to lossless; select
`--webp-mode lossy` to use quality (80 when omitted), or `--webp-mode lossless`
to explicitly request lossless output. Quality with lossless WebP, quality on
other formats, and WebP mode on a different format are errors. A quality of 100
does not select WebP lossless compression.
HEIC and AVIF quality 100 map to Image I/O quality 0.999 to avoid native
encoder failures at exactly 1.0 on some macOS versions and hardware.

`candy inspect photo.heic` reads the file once for both metadata and pixel
statistics. It reports the stored format, dimensions, frame count, EXIF
orientation, color model, bit depth, alpha, color profile and DPI. For the
8-bit sRGB pixels Candy would edit after orientation, it counts opaque,
translucent and transparent pixels, calculates the alpha-weighted average
color and counts distinct visible RGB values. The terminal report replaces
control characters in filenames and metadata. `--json` preserves the original
values. If headers are readable but decoding fails, the JSON report
sets `pixels` to `null` and gives the reason in `pixels_error`.

## Formats and current limits

| Operation | Formats |
| --- | --- |
| Open | Anything Image I/O on your Mac decodes: PNG, JPEG, WebP, HEIC/HEIF, AVIF, GIF, TIFF, BMP, JPEG 2000, PSD, TGA, ICO, ICNS, OpenEXR, Radiance HDR, PBM, camera RAW and DNG, and JPEG XL on macOS 26 or later; plus SVG and SVGZ, rasterized by resvg |
| Save | PNG, JPEG (default quality 92), WebP (default lossless; lossy default quality 80), HEIC, AVIF and JPEG 2000 (default quality 85), TIFF (LZW), GIF (256 colors), BMP, TGA |

Images are edited as 8-bit sRGB RGBA. EXIF orientation is applied on load;
source metadata, HDR data and wide-gamut profiles are not retained on export.
JPEG exports flatten transparency onto white; GIF keeps pixels at or above 50%
alpha and drops the rest. TIFF uses LZW with unassociated alpha and an sRGB
profile to retain all RGBA channels, including colors at very low alpha.
AVIF saving needs an Image I/O with an AVIF encoder,
which arrived after macOS 14 (verified on macOS 26); older systems explain this
when asked. RAW files are developed with Image I/O's defaults. Camera RAW is
recognized by its filename extension; RAW data piped to stdin or renamed to a
non-RAW extension opens as the small TIFF thumbnail at the start of the file.
Only the first image/frame is loaded. Images are limited to approximately 64
megapixels. The GUI preview is limited to 4096 pixels per side; edits and saves use full image resolution.
Terminal previews use reduced decoding; a successful JPEG preview is not a
full-file integrity check. Editing always decodes and validates the full image.
File paths must refer to regular files; named pipes and devices are rejected.
Piped image input remains available through stdin. Encoded files and stdin
are limited to 512 MiB. SVG/SVGZ input and the total
decoded XML of the document and its referenced or embedded SVGs are limited to
32 MiB; excessive input is rejected before decoding or saving.
Export limits per side are 65,535 pixels for JPEG, GIF and TGA, 16,384 for
lossless WebP and 16,383 for lossy WebP. The app and CLI include both WebP
encoders.

SVG files are rendered with the bundled resvg at their own size, enlarged so
the longer side is at least 1024 pixels and reduced to fit the pixel limit, with
transparency preserved. Text uses the fonts installed on your Mac. Nested SVG
`<image>` references resolve against the actual file's directory, including
when opened through a symlink; embedded or linked
raster images (PNG, JPEG, GIF, WebP) inside an SVG are skipped to keep the
binaries small. The browser renders SVG previews directly at thumbnail or
viewer size. `candy inspect` reports the full editing dimensions. Save edited
SVGs in a raster format.

This version has no layers, animation editing, cloud services or LLM integration.
Text detection runs locally and sends no image data to a service. Detection quality and
codec availability depend on the installed macOS version.

## Development

```sh
cargo fmt --all --check
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --locked --workspace
scripts/build-app.sh --debug
scripts/swift.sh test
scripts/build-app.sh
```

- `candy-core`: pixel operations, edit history and atomic export.
- `candy-macos`: shared Image I/O decoding, oriented thumbnails and Apple Vision text detection.
- `candy-ffi`: synchronous C ABI, owned document/image handles, bounded previews.
- `candy`: Rust CLI, ratatui directory browser, Kitty graphics transport and native-app launcher.
- `macos`: SwiftPM AppKit application, document coordination and canvas interaction.

New edits apply to the current pixels. Undo/redo reuse up to 16 rendered
checkpoints within a 64 MiB budget per document, in addition to the original and
current image; evicted states are reconstructed from the nearest earlier
checkpoint. Failed edits preserve both pixels and redo history.

The Swift target links the Rust engine statically. Build `candy-ffi` before running
Swift tests alone (`cargo build --locked -p candy-ffi`). `scripts/swift.sh` keeps
Swift caches in `macos/.build` and disables the nested package-manifest sandbox
so it can run inside an existing development sandbox. It fingerprints the Rust
archive to force relinking after Rust-only changes; use the wrapper for builds
and tests. Native OCR and UI checks need normal macOS access to Vision/pixel
buffers and the window server.

Interface text uses the English text as its key (`localized(_:)` in CandyKit).
Korean and Japanese translations live in `macos/Resources/ko.lproj/` and
`macos/Resources/ja.lproj/Localizable.strings`; a Swift test fails when an entry
is missing, unused or has different placeholders, or when `scripts/build-app.sh`
does not ship a table. To see a translated interface without changing system
settings, pass the language to that process only:

```sh
open -n -a dist/Candy.app --args -AppleLanguages '(ko)'
open -n -a dist/Candy.app --args -AppleLanguages '(ja)'
```

Debug builds support a process-only appearance override for visual checks:

```sh
CANDY_TEST_APPEARANCE=dark dist/Candy.app/Contents/MacOS/Candy
```

Quit any existing test instance first. This does not change system preferences
and is not included in release builds.

Tests cover edit boundaries, alpha compositing, save protection, undo state,
terminal encoding, FFI ownership, native document/async-state regressions, a save-and-reopen
round trip through every export format, PSD/ICO/ICNS/OpenEXR/PBM decoding, SVG
rasterization, EXIF
orientation and Korean/English text-region coverage. Synthetic fixtures can be regenerated with
`swift scripts/make-fixtures.swift crates/candy-macos/tests/fixtures`.
GitHub Actions runs the checks and builds a debug app bundle on macOS. It does
not upload an app archive; the signed, notarized ZIP is produced by the release
procedure in `docs/releasing.md`.

The application icon is committed as `macos/Resources/AppIcon.icns`. Its sources
are `scripts/icon/app-icon.svg` and the simplified 16-point
`scripts/icon/app-icon-small.svg`. After editing either, regenerate it with
`scripts/build-icon.sh` (requires `rsvg-convert` from Homebrew `librsvg`).

To profile text detection on synthetic blank, graphical, Korean/English and large
images (requires normal macOS Vision access):

```sh
CANDY_OCR_TIMING=1 cargo run --locked --release -p candy-macos --example ocr-timing
```

The opt-in log separates image preparation from Vision execution and reports no
image contents. Timings depend on the machine and macOS version.

Made by [Jang-Ho Hwang](https://xrath.com). MIT licensed. See [PRODUCT.md](PRODUCT.md) for scope and [DESIGN.md](DESIGN.md)
for the editor's visual conventions.

Maintainers: see [releasing](docs/releasing.md) for signing, notarization,
GitHub Releases, and Homebrew distribution.

The GitHub Pages landing page in English, Korean and Japanese is in `site/`. See [website maintenance](docs/website.md) for preview, publishing, and DNS setup.
