"""Check the published HTML, JSON-LD and sitemap offline with the standard library."""

import json
import sys
from html.parser import HTMLParser
from pathlib import Path
from urllib.parse import urljoin, urlsplit
from xml.etree import ElementTree

SITE = Path(__file__).resolve().parents[1] / "site"
ROOT = f"https://{(SITE / 'CNAME').read_text().strip()}/"
PAGES = {"en": ROOT, "ko": ROOT + "ko/", "ja": ROOT + "ja/"}


class Page(HTMLParser):
    def __init__(self, url):
        super().__init__()
        self.url = url
        self.elements = []
        self.graph = []
        self.faq = []
        self.in_faq = False
        self.in_answer = False
        self.capture = None
        self.text = []

    def handle_starttag(self, tag, attrs):
        attrs = dict(attrs)
        self.elements.append((tag, attrs))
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

    def check_content(self, lang, sitemap_date):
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
            graph["WebPage"]["dateModified"] == sitemap_date, "Stale sitemap date"
        )
        faq = graph["FAQPage"]["mainEntity"]
        expected = [s for q in faq for s in (q["name"], q["acceptedAnswer"]["text"])]
        self.require(
            expected and self.faq == expected, "Visible FAQ differs from JSON-LD"
        )
        app = graph["SoftwareApplication"]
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
    dates = {e.findtext("{*}loc"): e.findtext("{*}lastmod") for e in sitemap.getroot()}
    versions = set()
    for lang, url in PAGES.items():
        page = Page(url)
        path = SITE / urlsplit(url).path.lstrip("/") / "index.html"
        page.feed(path.read_text(encoding="utf-8"))
        page.close()
        page.check_links()
        versions.add(page.check_content(lang, dates.get(url)))
    if len(versions) != 1:
        sys.exit("The landing pages advertise different releases")
    missing = Page(ROOT + "404.html")
    missing.feed((SITE / "404.html").read_text(encoding="utf-8"))
    missing.close()
    missing.check_links()
    print(f"Checked {len(PAGES)} languages for Candy {versions.pop()}")


if __name__ == "__main__":
    main()
