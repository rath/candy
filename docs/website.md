# Website

The landing page lives in `site/`: English at `/`, Korean at `/ko/`, Japanese
at `/ja/`. All three pages are plain HTML sharing one stylesheet, each with a
recorded app demo in its own language and one shared recording of the terminal
browser. No JavaScript, package installation, analytics, or third-party font
request is required. The shared `assets/site.js` adds pause buttons and plays
each recording when at least a quarter is visible in the active tab. A manual
pause persists across scrolling and tab switches. With reduced motion or
without JavaScript, both demos stay on their still images. Localize the videos'
`data-play` and `data-pause` attributes in each page. The installation section uses the
same script for one-click copy when the Clipboard API is available. Keep
the button text, `data-copied` and `data-failed` localized, and leave the
command selectable without a script. Update
all three pages when changing product copy.

Preview locally:

```sh
python3 -m http.server 4180 --directory site
```

Visit http://localhost:4180, http://localhost:4180/ko/ and
http://localhost:4180/ja/.

Run `python3 scripts/check-site.py` for an offline check of local files, page
anchors, canonical and alternate URLs, sitemap dates, download versions and
visible FAQ text against the structured data. It also checks both demos,
including localized sources and posters, PNG and WebP sizes, and the duration
and dimensions in the headers of the single-track MP4 files. The Website workflow runs the
same check and `node --check site/assets/site.js` on relevant pull requests
and before deployment. Pull requests only run checks.

## Publish

Pushing `main` publishes the site. The `Website` workflow
(`.github/workflows/pages.yml`) runs when a push changes `site/` or the workflow
itself, uploads the committed `site/` directory as is, and deploys it to GitHub
Pages. There is no build step, so commit finished HTML, CSS and assets. Pushes
that change only source code or documentation leave the live site untouched. To
redeploy without a change, run `gh workflow run pages.yml`; follow runs with
`gh run list --workflow pages.yml`.

The repository's Pages source is **GitHub Actions**, and the `github-pages`
environment allows deployments from `main`. The `gh-pages` branch is no longer
published.

The custom domain `candy.told.me` is set in the repository's Pages settings.
`site/CNAME` also records it, but Actions deployments ignore that file. The
domain owner must configure this DNS record:

| Type | Name | Target |
| --- | --- | --- |
| CNAME | candy | rath.github.io |

The target has no protocol, repository suffix, or path. After DNS resolves and
GitHub provisions the certificate, enable **Enforce HTTPS** in Pages settings.
Check status with `gh api repos/rath/candy/pages`. Do not assume that publishing
files also provisions DNS.

Canonical URLs, language alternates, sitemap and social metadata use the custom
domain. See `site/assets/credits.txt` for the origin of the artwork and captures.

## Re-record the editor demo

Rebuild the demo when the editor changes visually. Use a Retina display for
native 2× controls, a release build, the `candy` browser session, Python 3.9+,
ImageMagick and FFmpeg with ffprobe and libx264.

```sh
scripts/build-app.sh
scripts/demo/record-demo.sh
python3 scripts/demo/build-video.py
scripts/build-og.sh
python3 scripts/check-site.py
```

`render-scenes.sh` renders `scenes/ferry.html` in English, Korean and Japanese
with the installed `agent-browser` CLI. It uses the same headed session as the
social cards. Keep this session separate from personal browsing. The ticket
uses the fictional coastline from `scripts/fixture-assets/`. At 2× the input
is 1640 × 1120 px. The text bounds in `targets.js` determine the mosaic box
and highlighter path, and a point in the water supplies the color sample.

`offscreen.sh` builds a background-only harness using the CandyKit sources,
the release Rust library and the app's translations. `offscreen.swift` loads
the ticket into a real editor, sends events directly to its canvas and draws
the AppKit window hierarchy into 1720 × 1480 bitmaps. The window stays hidden,
so macOS draws the inactive title-bar controls. No desktop capture, pointer
movement or accessibility access is needed. The harness leaves running Candy
instances alone.

Raw files stay under `.impeccable/review/demo/<lang>/`. Pass the same optional
work directory to both recording and encoding scripts to change that location.
For a single language, use `CANDY_DEMO_LANGS=ko scripts/demo/record-demo.sh`
and `python3 scripts/demo/build-video.py --langs ko`. To adjust timing without
rendering again, edit the holds in `build-video.py` and rerun the encoder.

Inspect each language at phone and desktop widths. Confirm that the full code
is pixelated, the time is readable and the loupe stays inside the image.
The finished edit should match the poster and both ends of the loop.
Refresh the dates, descriptions and duration in HTML, JSON-LD and
`site/sitemap.xml`, and record the build and artwork in `site/assets/credits.txt`.
Update image and video dimensions if the window size changes.

## Terminal browser recording

`site/assets/candy-browse.mp4` and its poster `candy-browse.webp` show
`candy browse` in a real terminal. The browser's interface is not translated, so
one recording serves all three pages; only the caption, the labels and the
alternative text differ. It loads on demand (`preload="none"`) and has no
`autoplay` attribute, so keep the poster a frame worth looking at on its own.

There is no script for it in the repository. To record it again:

- Build `candy` from the commit being shown and put that binary first on the
  recording shell's `PATH`; an installed older `candy` is easy to run by mistake.
- Use a separate Ghostty instance with its own config (light theme, 100 × 30
  cells) attached to an isolated tmux server (`tmux -L <name>`), and send the keys
  with `tmux send-keys` so the take is repeatable. Ghostty opens its first window
  only when activated, which takes focus once: agree on that first.
- Record the display with ScreenCaptureKit, every other window excluded as for
  the app demo, and with the pointer hidden. The capture has a variable frame
  rate; convert it to 30 fps and trim it before any compositing.
- Start and end on an empty prompt so the loop has no visible seam, and keep the
  folder's contents free of personal files. Record how the recording was made
  in `site/assets/credits.txt`.
- The CSS radius of `.window video` is the recorded window's corner radius as a
  share of the frame. Update it, and the `width`/`height` attributes, if the
  window size changes.

## Search and sharing

Every page has localized search titles and descriptions, self-referencing
canonical URLs, reciprocal `en` / `ko` / `ja` / `x-default` language
alternates, indexable robots metadata allowing large image, text, and video
previews, PNG/SVG favicon and Apple Touch Icon links, and a hero poster preload
for fast LCP. `robots.txt` explicitly permits search and AI retrieval crawlers
and advertises the trilingual sitemap (`sitemap.xml`), which includes language
alternates along with image and video sitemap entries. Update `lastmod` dates
after meaningful page changes. `site/404.html` provides a `noindex` recovery
page linking back to all three languages.

For generative engines (GEO), `site/llms.txt` provides a concise summary and
link directory at `/llms.txt` (also referenced via `<link rel="alternate"
type="text/plain">` in each page's `<head>`), and `site/llms-full.txt` provides
a complete, self-contained technical reference at `/llms-full.txt`. Keep both
files aligned with the latest version, CLI reference, formats, limits, and
release history.

Open Graph and Twitter large-image cards use absolute URLs to separate
`assets/og-en.png`, `assets/og-ko.png` and `assets/og-ja.png` images
(1200 × 630), with localized alt text, explicit dimensions, and alternate
locales. JSON-LD (`@graph`) connects the `Person` author, `WebSite`, localized
`WebPage`, `SoftwareApplication` (including `softwareVersion`, `releaseNotes`,
`featureList`, `sameAs`, icon, and screenshots), `SoftwareSourceCode`, both
demo `VideoObject`s, and the `FAQPage` matching each page's visible `#faq`
section verbatim. It intentionally contains no invented reviews or ratings.
Keep platform, pricing, version, and FAQ facts in sync with the visible page
when changing them.

### Rebuild the social cards

The editable layout is `scripts/og/index.html`, outside the published `site/`
tree. It combines real app imagery with HTML/CSS typography; text is not baked
by an image generator. On macOS with Python 3 and the installed `agent-browser`
CLI, run this one command (no image API credentials or font downloads needed):

```sh
scripts/build-og.sh
```

The script starts an isolated loopback server on a free port, uses a visible
browser with the `candy` session, waits for fonts and images, and captures only
the card. It validates all three 1200 × 630 PNGs before replacing any committed
asset, then cleans up its temporary files and server. Rendering is not
byte-for-byte deterministic, so restore cards whose language copy did not change
(`git checkout -- site/assets/og-en.png`) to keep the diff to the intended
ones. It leaves other preview
servers and the shared browser session running.

To reuse a running preview, set `CANDY_PREVIEW_URL` to a server that serves the
**repository root**, not `site/`. If size validation fails, use a browser session
with device scale 1. Inspect every language version after changing copy or the
app screenshot. Commit the regenerated cards; pushing `main` publishes them with
the rest of `site/`.
