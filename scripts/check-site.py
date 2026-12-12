"""Check the published HTML, JSON-LD and sitemap offline with the standard library."""

import json
import struct
import sys
from datetime import datetime
from html.parser import HTMLParser
from pathlib import Path
from urllib.parse import urljoin, urlsplit
from xml.etree import ElementTree

SITE = Path(__file__).resolve().parents[1] / "site"
ROOT = f"https://{(SITE / 'CNAME').read_text().strip()}/"
PAGES = {"en": ROOT, "ko": ROOT + "ko/", "ja": ROOT + "ja/"}


def demo_metadata(path):
    """Read the movie duration and display size of our single-track MP4 demos."""

    def box(data, name):
        # Walk box boundaries so a marker in the compressed video cannot match.
        while len(data) >= 8:
            size, kind = struct.unpack_from(">I4s", data)
            if not 8 <= size <= len(data):
                break
            if kind == name:
                return data[8:size]
            data = data[size:]
        raise ValueError(f"Missing or invalid MP4 box {name!r}")

    movie = box(memoryview(path.read_bytes()), b"moov")
    header = box(movie, b"mvhd")
    if header[0] == 0:
        scale, duration = struct.unpack_from(">II", header, 12)
    elif header[0] == 1:
        scale, duration = struct.unpack_from(">IQ", header, 20)
    else:
        raise ValueError("Unknown MP4 movie header version")
    if not scale or not duration:
        raise ValueError(f"Missing duration in {path.name}")
    # Track dimensions are 16.16 fixed-point values, sometimes fractional.
    track = box(box(movie, b"trak"), b"tkhd")
    size = tuple(round(n / 65536) for n in struct.unpack(">II", track[-8:]))
    return duration / scale, size


def image_size(path):
    """Read the canvas size of the site's PNG and WebP stills."""
    with path.open("rb") as f:
        header = f.read(30)
    if path.suffix == ".png" and header.startswith(
        b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR"
    ):
        return struct.unpack_from(">II", header, 16)
    if (
        path.suffix == ".webp"
        and header.startswith(b"RIFF")
        and header[8:12] == b"WEBP"
    ):
        if header[12:16] == b"VP8X":
            return tuple(
                int.from_bytes(header[i : i + 3], "little") + 1 for i in (24, 27)
            )
        if header[12:16] == b"VP8 ":
            return tuple(n & 0x3FFF for n in struct.unpack_from("<HH", header, 26))
        if header[12:16] == b"VP8L":
            (bits,) = struct.unpack_from("<I", header, 21)
            return (bits & 0x3FFF) + 1, ((bits >> 14) & 0x3FFF) + 1
    raise ValueError(f"Invalid image header in {path.name}")


def dimensions(attrs):
    return int(attrs["width"]), int(attrs["height"])


class Page(HTMLParser):
    def __init__(self, url):
        super().__init__()
        self.url = url
        self.elements = []
        self.graph = []
        self.video = None
        self.videos = {}
        self.faq = []
        self.in_faq = False
        self.in_answer = False
        self.capture = None
        self.text = []

    def handle_starttag(self, tag, attrs):
        attrs = dict(attrs)
        self.elements.append((tag, attrs))
        if tag == "video":
            self.video = attrs
        if (
            tag == "source"
            and self.video is not None
            and attrs.get("type") == "video/mp4"
        ):
            self.videos[urljoin(self.url, attrs["src"])] = self.video
        if tag == "section":
            self.in_faq = attrs.get("id") == "faq"
        if tag == "script" and attrs.get("type") == "application/ld+json":
            self.capture = tag
        if self.in_faq and tag == "article":
            self.in_answer = True
        if self.in_answer and tag in ("p", "h3"):
            self.capture = tag

    def handle_data(self, data):
        if self.capture:
            self.text.append(data)

    def handle_endtag(self, tag):
        if tag == "video":
            self.video = None
        if tag == "section":
            self.in_faq = False
        if tag == "article":
            self.in_answer = False
        if tag == self.capture:
            content = "".join(self.text)
            if tag == "script":
                self.graph.extend(json.loads(content)["@graph"])
            else:
                self.faq.append(" ".join(content.split()))
            self.capture = None
            self.text.clear()

    def tags(self, tag):
        return [attrs for name, attrs in self.elements if name == tag]

    def require(self, condition, message):
        if not condition:
            sys.exit(f"{self.url} — {message}")

    def check_links(self):
        ids = [attrs["id"] for _, attrs in self.elements if "id" in attrs]
        self.require(len(ids) == len(set(ids)), "Duplicate HTML id")
        for _, attrs in self.elements:
            for key in ("href", "src", "poster", "srcset"):
                if key not in attrs:
                    continue
                targets = [attrs[key]]
                if key == "srcset":
                    targets = [
                        item.strip().split(" ")[0] for item in attrs[key].split(",")
                    ]
                for target in targets:
                    url = urlsplit(urljoin(self.url, target))
                    if url.netloc != urlsplit(ROOT).netloc:
                        continue
                    path = SITE / url.path.lstrip("/")
                    if path.is_dir():
                        path /= "index.html"
                    self.require(path.is_file(), f"Missing local file {url.path}")
                    if url.fragment and url.path == urlsplit(self.url).path:
                        self.require(
                            url.fragment in ids, f"Missing target #{url.fragment}"
                        )

    def check_videos(self, lang, sitemap, screenshots):
        objects = [v for v in self.graph if v["@type"] == "VideoObject"]
        records = sitemap.findall("{*}video")
        groups = (self.tags("video"), self.videos, objects, records)
        self.require(
            all(len(group) == 2 for group in groups),
            "Expected one editor and one terminal demo in HTML, JSON-LD and sitemap",
        )
        by_source = {v["contentUrl"]: v for v in objects}
        by_location = {v.findtext("{*}content_loc"): v for v in records}
        self.require(
            self.videos.keys() == by_source.keys() == by_location.keys(),
            "Inconsistent video sources in HTML, JSON-LD and sitemap",
        )
        stills = {urljoin(self.url, i["src"]): i for i in self.tags("img")}
        shots = {i["url"]: i for i in screenshots}
        for name, image, language in [
            (f"candy-demo-{lang}", f"candy-editor-{lang}", lang),
            ("candy-browse", "candy-browse", "en"),
        ]:
            source = f"{ROOT}assets/{name}.mp4"
            self.require(source in self.videos, f"Missing video source for {name}")
            video = self.videos[source]
            obj = by_source[source]
            record = by_location[source]
            poster = urljoin(self.url, video["poster"])
            thumbnail = obj["thumbnailUrl"]
            variants = {f"{ROOT}assets/{image}.{ext}" for ext in ("webp", "png")}
            self.require(
                {poster, thumbnail} <= variants
                and thumbnail in shots
                and thumbnail in stills
                and thumbnail == record.findtext("{*}thumbnail_loc"),
                f"Inconsistent poster or thumbnail for {name}",
            )
            self.require(
                obj["inLanguage"] == language
                and obj["description"] == video["aria-label"],
                f"Wrong language or description for {name}",
            )
            seconds, size = demo_metadata(SITE / "assets" / f"{name}.mp4")
            for url in {poster, thumbnail}:
                path = SITE / urlsplit(url).path.lstrip("/")
                self.require(image_size(path) == size, f"{path.name} should be {size}")
            declared = (video, obj, shots[thumbnail], stills[thumbnail])
            self.require(
                all(dimensions(i) == size for i in declared),
                f"Wrong dimensions for {name}, expected {size}",
            )
            duration = int(record.findtext("{*}duration", "0"))
            self.require(
                obj["duration"] == f"PT{duration}S" and abs(seconds - duration) <= 0.5,
                f"Wrong duration for {name}, actual length is {seconds:.3f} seconds",
            )
            uploaded = datetime.fromisoformat(obj["uploadDate"].replace("Z", "+00:00"))
            self.require(
                uploaded.date().isoformat() == record.findtext("{*}publication_date"),
                f"Inconsistent publication date for {name}",
            )

    def check_content(self, lang, sitemap):
        self.require(self.tags("html")[0]["lang"] == lang, "Wrong document language")
        links = self.tags("link")
        canonical = [a["href"] for a in links if a.get("rel") == "canonical"]
        self.require(canonical == [self.url], "Incorrect canonical URL")
        alternates = {a["hreflang"]: a["href"] for a in links if "hreflang" in a}
        self.require(
            alternates == {**PAGES, "x-default": ROOT}, "Incorrect language links"
        )
        graph = {entry["@type"]: entry for entry in self.graph}
        self.require(
            sitemap is not None
            and graph["WebPage"]["dateModified"] == sitemap.findtext("{*}lastmod"),
            "Stale sitemap date",
        )
        faq = graph["FAQPage"]["mainEntity"]
        expected = [s for q in faq for s in (q["name"], q["acceptedAnswer"]["text"])]
        self.require(
            expected and self.faq == expected, "Visible FAQ differs from JSON-LD"
        )
        app = graph["SoftwareApplication"]
        try:
            self.check_videos(lang, sitemap, app["screenshot"])
        except (LookupError, OSError, struct.error, TypeError, ValueError) as error:
            sys.exit(f"{self.url} — Invalid demo metadata — {error}")
        version = app["softwareVersion"]
        releases = "https://github.com/rath/candy/releases/"
        download = f"{releases}download/v{version}/Candy-{version}-macos-arm64.zip"
        self.require(app["downloadUrl"] == download, "Wrong download URL in JSON-LD")
        targets = [
            a["href"] for a in self.tags("a") if "/download/" in a.get("href", "")
        ]
        self.require(set(targets) == {download}, "Download links differ from JSON-LD")
        return version


def main():
    sitemap = ElementTree.parse(SITE / "sitemap.xml")
    entries = {e.findtext("{*}loc"): e for e in sitemap.getroot()}
    versions = set()
    for lang, url in PAGES.items():
        page = Page(url)
        path = SITE / urlsplit(url).path.lstrip("/") / "index.html"
        page.feed(path.read_text(encoding="utf-8"))
        page.close()
        page.check_links()
        versions.add(page.check_content(lang, entries.get(url)))
    if len(versions) != 1:
        sys.exit("The landing pages advertise different releases")
    missing = Page(ROOT + "404.html")
    missing.feed((SITE / "404.html").read_text(encoding="utf-8"))
    missing.close()
    missing.check_links()
    print(f"Checked {len(PAGES)} languages for Candy {versions.pop()}")


if __name__ == "__main__":
    main()
