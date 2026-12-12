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
visible FAQ text against the structured data. The Website workflow runs the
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
domain. The demo edits made-up scenes from `scripts/demo/scenes/`; provenance
is recorded in `site/assets/credits.txt`.

## Re-record the demo

The demo videos, their posters and the social cards show the real app, so a release that changes
what the editor looks like needs a new recording. `scripts/demo/` holds everything:

```sh
scripts/build-app.sh                                   # the release build is what gets recorded
CANDY_DEMO_DRY_RUN=1 scripts/demo/record-demo.sh       # every scene, without touching the mouse
scripts/demo/record-demo.sh                            # takes over the mouse for about four minutes
python3 scripts/demo/build-video.py                    # writes site/assets/candy-demo-*.mp4 and candy-editor-*
scripts/build-og.sh                                    # the social cards use the new stills
```

`render-scenes.sh` renders the scenes at 2x in a headless browser and records, through
`targets.js`, where each mosaic, highlight and eyedropper pick goes. `record.swift` opens each
scene in a new Candy instance with the page's language, sets the highlighter to 40 px at 45 % and
the mosaic to 14 px blocks through accessibility, then moves the real pointer through the edits
while ScreenCaptureKit records the display with every other window excluded. Capture the display,
not Candy's windows: a filter that names the window makes macOS draw a sharing badge over the
window buttons. Raw movies and stills stay in `.impeccable/review/demo/` (ignored), so
`build-video.py` can be tuned without recording again.

The recording moves the pointer and brings Candy to the front, which the native UI rules
otherwise forbid: run it only after the user has agreed to leave the Mac alone, and check each
language in the output before committing. Update `site/assets/credits.txt` with the version and
date, and the `width`/`height` of the video and images if the window size changes.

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
