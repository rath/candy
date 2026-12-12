---
name: Candy website
description: A simple trilingual introduction to Candy, using native-inspired typography and a coral image stage.
colors:
  ink: "#242b35"
  muted: "#555c65"
  coral: "#f2a28e"
  paper: "#fff"
  soft: "#f4f5f6"
  line: "#dce0e3"
  accent: "#923e2c"
  get-background: "#f8e9e3"
  selection: "#f5baa9"
typography:
  display:
    fontFamily: '-apple-system, BlinkMacSystemFont, "Segoe UI", sans-serif'
    fontSize: "clamp(48px, 5.4vw, 76px)"
    fontWeight: 750
    lineHeight: 1.04
    letterSpacing: "-.04em"
  display-ko:
    fontFamily: '-apple-system, BlinkMacSystemFont, "Segoe UI", sans-serif'
    fontSize: "clamp(44px, 4.7vw, 66px)"
    fontWeight: 750
    lineHeight: 1.16
    letterSpacing: "-.04em"
  display-ja:
    fontFamily: '-apple-system, BlinkMacSystemFont, "Segoe UI", sans-serif'
    fontSize: "clamp(42px, 4.5vw, 64px)"
    fontWeight: 750
    lineHeight: 1.2
    letterSpacing: "-.04em"
  headline:
    fontSize: "clamp(28px, 3vw, 40px)"
    lineHeight: 1.15
    letterSpacing: "-.03em"
  title:
    fontSize: "18px"
    letterSpacing: "-.02em"
  intro:
    fontSize: "19px"
    lineHeight: 1.65
  body:
    fontSize: "15px"
    lineHeight: 1.7
  label:
    fontSize: "15px"
    fontWeight: 650
  command:
    fontFamily: "ui-monospace, SFMono-Regular, Consolas, monospace"
    fontSize: "14px"
    lineHeight: 1.6
rounded:
  control: "10px"
  build: "12px"
  stage: "20px"
spacing:
  small: "18px"
  medium: "24px"
  large: "28px"
  section-gap: "42px"
components:
  button-primary:
    backgroundColor: "{colors.ink}"
    textColor: "{colors.paper}"
    typography: "{typography.label}"
    rounded: "{rounded.control}"
    padding: "13px 22px"
  button-primary-hover:
    backgroundColor: "{colors.accent}"
    textColor: "{colors.paper}"
  image-stage:
    backgroundColor: "{colors.coral}"
    rounded: "{rounded.stage}"
    padding: "38px 24px"
  build-block:
    backgroundColor: "{colors.paper}"
    rounded: "{rounded.build}"
    padding: "14px 16px 14px 22px"
---

# Design System: Candy website

## Overview

This document describes the implemented marketing surface in `site/`, shared by English `/`, Korean `/ko/` and Japanese `/ja/`. It extends Candy's familiar native presentation with a white page, ink typography and a coral stage around a real editor capture. It does not replace the AppKit conventions in root `DESIGN.md` or the native tokens in `.impeccable/design.json`.

The authoritative implementation is `site/assets/style.css`; the surface purpose and content contract live in `docs/website-brief.md`. All three languages use the same structure, assets and stylesheet. The site is complete without JavaScript.

## Colors

Coral gives the editor screenshot its main visual emphasis. The deeper accent colors the second headline line, hovered links, primary-button hover and keyboard focus. Ink carries headings and primary actions; muted text carries descriptions and supporting facts. White is the default canvas, soft gray groups terminal content, and a pale warm background groups installation instructions. Fine neutral rules separate features and file-format information.

The site explicitly uses a light color scheme, independently of the native app's appearance.

## Typography

Use the platform sans-serif stack without downloaded or bundled fonts, including for the header name, so the pages make no font request. Command examples use the platform monospace stack. Headings have tight tracking and balanced wrapping; paragraphs have generous leading. Introductory copy is limited to 38 characters per line, feature copy to 35, and other prose generally to 45–50.

Korean headings and paragraphs keep words together, including feature titles and installation notes. Korean and Japanese intros use 18px text. Display type scales with viewport width at intermediate and phone sizes. On phones it tops out at 56px in English, 52px in Korean and 44px in Japanese. Mobile English introductory copy becomes 17px and feature copy 14px.

## Layout

The centered content width is capped at 1200px with 40px side gutters. At 950px viewport width the gutters become 24px; at 700px they become 20px. The desktop hero uses a `.86fr / 1.14fr` split with a 56px gap. The terminal examples get the wider column of a 1 to 1.15 split with a 64px gap. Installation uses equal columns with a 72px gap. Features use three columns and top rules rather than enclosing cards.

At 950px the hero gap becomes 32px and terminal/build gaps become 40px. At 700px the hero, terminal and build sections stack; features become two columns, file-format rows stack, and the footer becomes vertical. Below 370px features become a single column. Action links wrap naturally. Command examples wrap under the start of the command, leaving the shell prompt in its own gutter.

Desktop hero padding is 64px above and 90px below, increasing to 90px and 110px at 1500px. Other major sections use 50–88px vertical padding. Mobile section padding reduces to 36–54px. The desktop header links directly to the tools, terminal guide, FAQ and changelog. At 700px and below, the brand, language choices and GitHub corner remain visible.

## Elevation & Depth

Most content is flat. The real editor demo is the single raised object, using `0 18px 36px #57231335`. Its coral stage rotates −2 degrees and the image rotates back 2 degrees, keeping the application upright. The image arrives once over 0.7 seconds with `cubic-bezier(.16,1,.3,1)`, moving up from 12px and clearing a 2px blur. Reduced-motion preference disables this animation and smooth anchor scrolling.

## Shapes

Rounded corners identify the primary action, image, coral stage and build block. Feature articles remain open text columns with thin top borders. Do not turn the feature list into an unrelated collection of elevated cards.

## Components

- **Brand mark:** `assets/mark.svg`, a coral spiral disc with a white band and coral rim, sits at 30px beside the product name set as live text in the system font: “Candy” in English and Japanese and “캔디” in Korean, 25px bold (23px on mobile) with −0.02em tracking, in ink. The text names the link. The favicon `assets/favicon.svg` sets a cream and coral spiral on a deep rust (`#6b2a1e`) rounded square so it stays legible in light and dark tab bars. The mark and favicon reuse the app icon's lollipop spiral from `scripts/icon/`; social cards rebuild with `scripts/build-og.sh` after the mark or name changes.
- **Primary action:** an anchor styled as an ink button, with a minimum height of 48px. It downloads the signed Mac ZIP. The underlined Homebrew link jumps to the installation section.
- **Language navigation:** visible English, Korean and Japanese links, each declaring its language. The current page is bold and marked with `aria-current="page"`.
- **Editor demo:** a muted, looping, inline H.264 video per language (1280 × 1100, about 26 s, under 0.8 MB) of the real Candy window, in the light appearance and the page's language, editing three made-up screenshots in turn: a group chat, a spreadsheet and an order page. Each scene mosaics personal details and highlights the line that matters; the chat scene ends with the eyedropper reading an avatar's color. The loop opens and closes on the finished order page, which is also the poster, so the seam is invisible. Corners are clipped at 12 px to match the recorded window. A 34 px pause button beside each caption has a 44 px hit area. Both demos start only while visible and honor manual pauses. Without JavaScript or if a video fails, its poster or still remains visible. With reduced motion, a still of the finished order page replaces the video and the button. Asset provenance is recorded in `site/assets/credits.txt`.
- **Social cards:** separate English, Korean and Japanese PNGs at 1200 × 630, rendered from `scripts/og/index.html`. Warm paper carries the mark and localized name, large localized headline, short product description and domain; an angled coral panel carries the language's finished order-page still, platform requirements and the download size, matching the hero. The system font stack, ink and accent colors extend the landing page. These static export layouts do not affect the responsive website.
- **Terminal example:** selectable command text, with decorative shell prompts excluded from selection and the accessibility tree. The Homebrew command is selectable as one line in a white block. The Copy button appears where the browser supports writing to the clipboard. It announces success or selects the command and gives manual copy instructions when access is denied.
- **Page structure:** one main heading, labeled sections, native links, header, main and footer landmarks. A localized skip link appears on keyboard focus. Links receive a 3px accent focus outline offset by 5px.

## Do's and Don'ts

- **Do** preserve equivalent content and navigation in all three languages, including localized alternative text and document language.
- **Do** preserve visible keyboard focus, reduced-motion handling and readable code overflow when adjusting layouts.
- **Do** show real native application imagery and retain its provenance.
- **Do** distinguish notarized public downloads from local source builds; state the Apple Silicon and macOS requirements beside installation instructions.
- **Don't** apply these website tokens to native AppKit controls or replace the native design documents.

## Korean copy

Write natural Korean descriptions of actions rather than translating English slogans literally. The hero names the reader’s dilemma: “미리보기론 안 되고, 포토샵은 과하고.” The Korean social card sets the same two lines without end punctuation. Use “형광펜” for the highlight tool, “모자이크” for pixelation and “문자 인식” for OCR in visitor-facing explanations. Use consistent polite instructions and keep the Korean search descriptions and social card aligned with the page.

## Japanese copy

Write the Japanese page as its own copy, not a gloss of the English. The hero keeps the same dilemma in plain spoken Japanese: “プレビューじゃ足りない。Photoshopじゃ大げさ。” The social card sets the same two lines without end punctuation. Body text is polite です・ます form; headlines may be clipped. Use macOS's own terms where Preview has them (プレビュー, 切り取り, サイズ調整, 回転, ウインドウ, 取り消し), “蛍光ペン” for the highlight tool, “モザイク” for pixelation and “文字認識” for OCR. Keep the product name as “Candy” in Latin letters, as Japanese sites do for app names. Do not insert spaces between Japanese and Latin text (“macOS 14以降”, “Candyなら”), and keep each Japanese paragraph on one source line: Chrome preserves the space a wrapped source line leaves between two Japanese characters. Only the hero headline uses `word-break: keep-all`, with `<wbr>` marking the phrase boundaries; paragraphs keep normal Japanese line breaking because Japanese has no spaces to break at.
