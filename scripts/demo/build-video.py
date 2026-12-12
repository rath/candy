#!/usr/bin/env python3
"""Encode the localized Candy demos, posters and social-card sources.

Run record-demo.sh first. Requires ffmpeg, ffprobe and ImageMagick.
"""

import argparse
import json
import subprocess
from pathlib import Path
from tempfile import TemporaryDirectory

ROOT = Path(__file__).resolve().parents[2]
WIDTH, HEIGHT = 1280, 1100
FPS = 30
OPENING = 15
FADE = 12


def sequence():
    """Each pair names a capture and how many frames it stays on screen."""
    yield "start", FADE + 18
    for action, holds in (
        ("mosaic", [("selected", 17), ("mosaic", 23), ("brush", 16)]),
        ("highlight", [("highlight", 30), ("eyedropper", 14)]),
        ("pick", [("pick", 83)]),
    ):
        for index in range(1, 25):
            yield f"{action}-{index:03}", 1
        yield from holds


def encode(frames: Path, video: Path):
    # Specify the PNG timebase explicitly. The default 25 Hz shifts the
    # gesture frames when the output is 30 Hz. Repeat the last file to give
    # the final hold an end timestamp, then trim the extra frame.
    playlist = frames / "timeline.ffconcat"
    length = OPENING
    with playlist.open("w") as out:
        for name, count in sequence():
            out.write(f"file {name}.png\noption framerate {FPS}\nduration {count / FPS:.9f}\n")
            length += count
        out.write(f"file pick.png\noption framerate {FPS}\n")

    scale = (
        f"scale={WIDTH}:{HEIGHT}:flags=lanczos:out_color_matrix=bt709:out_range=tv,"
        f"format=yuv420p,setsar=1,settb=1/{FPS}"
    )
    # Begin on the pinned sample, matching the poster and the end of the loop.
    filters = (
        f"[0:v]trim=end_frame={OPENING + FADE},{scale}[still];"
        f"[1:v]fps={FPS},{scale}[edits];"
        f"[still][edits]xfade=transition=fade:offset={OPENING / FPS}:"
        f"duration={FADE / FPS},format=yuv420p[v]"
    )
    subprocess.run([
        "ffmpeg", "-v", "error", "-y",
        "-loop", "1", "-framerate", str(FPS), "-i", frames / "pick.png",
        "-f", "concat", "-safe", "0", "-i", playlist,
        "-filter_complex", filters, "-map", "[v]", "-an", "-frames:v", str(length),
        # A second full keyframe during the closing hold would encode the photo twice.
        "-c:v", "libx264", "-g", str(length), "-preset", "slow", "-tune", "stillimage", "-crf", "22",
        "-profile:v", "high", "-pix_fmt", "yuv420p",
        "-colorspace", "bt709", "-color_primaries", "bt709", "-color_trc", "bt709",
        "-color_range", "tv", "-movflags", "+faststart", video,
    ], check=True)
    tracks = json.loads(subprocess.check_output([
        "ffprobe", "-v", "error", "-show_entries", "stream=width,height,duration",
        "-of", "json", video,
    ]))["streams"]
    if len(tracks) != 1 or (tracks[0]["width"], tracks[0]["height"]) != (WIDTH, HEIGHT):
        raise ValueError(f"Unexpected tracks in {video}: {tracks}")
    if abs(float(tracks[0]["duration"]) - length / FPS) > 0.001:
        raise ValueError(f"Expected {length} frames at {FPS} fps in {video}")
    print(f"{video.name}: {length / FPS:g} s, {video.stat().st_size / 1e6:.2f} MB")


def build(work: Path, languages: list[str], assets: Path):
    assets.mkdir(exist_ok=True, parents=True)
    with TemporaryDirectory(dir=assets) as tmp:
        for lang in languages:
            frames = work / lang / "frames"
            encode(frames, Path(tmp) / f"candy-demo-{lang}.mp4")
            png = Path(tmp) / f"candy-editor-{lang}.png"
            subprocess.run([
                "magick", frames / "pick.png", "-filter", "Lanczos",
                "-resize", f"{WIDTH}x{HEIGHT}!", "-alpha", "off", "-strip", png,
            ], check=True)
            subprocess.run([
                "magick", png, "-quality", "80", "-define", "webp:method=6", png.with_suffix(".webp"),
            ], check=True)
        for path in Path(tmp).iterdir():
            path.replace(assets / path.name)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("work", nargs="?", type=Path, default=ROOT / ".impeccable/review/demo")
    parser.add_argument("--langs", default="en,ko,ja", help="comma-separated language codes")
    parser.add_argument("--out", type=Path, default=ROOT / "site/assets")
    args = parser.parse_args()
    languages = args.langs.split(",")
    if not set(languages) <= {"en", "ko", "ja"}:
        parser.error("Expected en, ko or ja")
    build(args.work, languages, args.out)
