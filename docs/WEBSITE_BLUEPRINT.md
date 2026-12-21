# CopperWave website blueprint

A printed-lab-notebook research site with no JavaScript, no web fonts and no build
step. Stage 8 extends the original one-page site into **four zero-JS pages**:
a compact home page under 20,000 bytes (HTML + CSS), plus `studio.html`,
`benchmarks.html` and `guide.html` sharing `pages.css`. The site embeds the 28 s
live GUI demo, the wave-loop clip, the public MIT board field preview, all
benchmark tables and the compiled whitepaper PDF.

## 1. File structure

```text
site/
├── index.html                 # home: hero, stats, Studio demo, field solve, performance, architecture, reproduce (11,647 B)
├── style.css                  # shared tokens + home styles, minified (8,237 B)
├── pages.css                  # secondary-page components, shared (6,106 B)
├── studio.html                # CopperWave Studio tour, demo video, screenshots, public MIFA board report (17,671 B)
├── benchmarks.html            # full Stage 1/2/4/5/8 tables, openEMS comparison, figures, raw records (22,095 B)
├── guide.html                 # build/test, GUI, CLI cookbook, port maps, flags, KiCad notes, troubleshooting (25,682 B)
├── favicon.svg                # 265 B copper/cyan monogram
├── .nojekyll                  # GitHub Pages branch/static mode
├── _headers                   # Cloudflare Pages cache/security headers (all pages + pages.css + assets)
├── robots.txt, sitemap.xml    # crawler rules + 4-page sitemap on https://adalex-dev.github.io/CopperWave/
├── DEPLOYMENT.md              # exact local validation, GitHub Pages / Cloudflare Pages runbook
└── assets/
    ├── copperwave.pdf         # Stage 8 paper (12 pages, 864,763 B)
    ├── wave-loop.webm/.mp4/.gif + wave-poster.png   # Stage 5 wave clip (640x640)
    ├── ez-slice.png           # Stage 1 fallback slice
    ├── gui-demo.webm          # Stage 8 live GUI demo, VP9, 1366x900, 25 fps, 28.0 s, no audio (1,062,731 B)
    ├── gui-demo.mp4           # H.264 yuv420p faststart fallback (1,038,668 B)
    ├── gui-demo-poster.png    # 1366x900 PNG poster (302,690 B) + OpenGraph/Twitter image
    ├── gui-library.png        # GUI start screen screenshot (1366x900, 330,207 B)
    ├── gui-sparam.png         # GUI S-parameter result screenshot (1366x1252, 377,197 B)
    ├── gui-field.png          # GUI field-preview result screenshot (1366x1105, 372,522 B)
    ├── public-mifa-field.gif  # Public MIFA board 2D field preview, 16 frames, 480x480 (200,999 B)
    ├── public-mifa-poster.png # Peak-energy frame poster (217,338 B)
    ├── microstrip-sparams.png # Paper Fig.: CopperWave vs openEMS microstrip (1254x722)
    ├── meander-s11.png        # Paper Fig.: CopperWave vs openEMS meander (1254x722)
    └── render-3d.png          # Paper Fig.: 960x540 3D multi-slice still
```

Deployment roots:

- **GitHub Pages (live):** `.github/workflows/pages.yml` uploads `site/` as the
  Pages artifact and deploys with `actions/deploy-pages`. Source must be
  **GitHub Actions**.
- **Cloudflare Pages (optional):** root `site/`, build command empty, output
  directory `/`; `site/_headers` supplies security/cache headers.

### Byte budget (hard limit: 20 KB for home code)

| Asset | Stage 8 now | Rule |
|---|---:|---|
| `index.html` | 11,647 B | semantic HTML5, zero JS, minified between tags |
| `style.css` | 8,237 B | shared tokens, home + shared components, AA contrast |
| **Home HTML + CSS** | **19,884 B** | **< 20,000 B uncompressed (116 B headroom)** |
| Secondary pages + `pages.css` | 71,554 B | separate budget; loaded only by `studio/benchmarks/guide.html` |
| All HTML + CSS | 91,438 B | tracked by `SiteBytes` / `PagesBytes` / `SiteTotalBytes` macros |
| Media/PDF assets | loaded separately | sizes verified by `sync_metrics.py` and Python tests |

No npm, no framework, no analytics, no cookies, no external stylesheet/font/image
requests. `paper/scripts/sync_metrics.py` asserts `SiteBytes` and
`PagesBytes`; `benchmarks/scripts/test_benchmark_scripts.py` asserts the 20 KB
home budget and zero `<script>` tags on all four pages.

## 2. Visual language

- **Mood:** printed technical datasheet with editorial serif headlines; warmer
  paper gradient, hard offset figure frames, copper/cyan rules and restrained
  hover lifts on cards.
- **Palette:** paper `#f3f0e8`, panel `#eae6dc`, ink `#12120f`, muted `#5f5b52`,
  rule `#c7c2b4`, copper `#a84a12` (positive/hero accent, AA on paper), cyan
  `#00637a` (links/secondary accent), dim `#69645a`.
- **Type:** `Palatino Linotype`/Palatino/Georgia serif for display, Inter/Segoe
  UI/Arial sans for body, `ui-monospace`/Cascadia Mono/Consolas for labels,
  tables, code. No webfont downloads.
- **Geometry:** 1,120 px container, 150 px numbered section rail, 1 px ink
  rules, tabular numerals, 2 px copper focus outlines, skip links, AA contrast.
- **Imagery/colormap:** solver PPM/GIF/MP4 outputs share the copper/amber vs.
  cyan diverging colormap; GUI screenshots use the Studio dark palette, framed
  by the light editorial layout.
- **Motion:** none in CSS beyond hover shadows; native `<video>` only
  (`controls`/`autoplay muted loop playsinline`), posters for reduced-motion and
  slow connections. No JavaScript anywhere on the public site.

## 3. Page layouts

### `index.html` (home, 19,884 B code)

| # | Section | Contents |
|---|---|---|
| 0 | Masthead | Brand + sticky nav: Studio, Benchmarks, Guide, Paper, GitHub. |
| 1 | Hero | Kicker, serif H1 "$50,000 seat" wedge, lede, actions (Open Studio, Whitepaper, Benchmarks), build-status note (Stage 8 live). |
| 2 | Stats band | 6,120 / 3,002 MCells/s, 102× microstrip, 125× meander. |
| 3 | `#studio` (01) | Feature `<video>` of the 28 s GUI demo (WebM/MP4 + poster) with Fig. 1 caption; three cards: local workbench, public MIT MIFA board (`04479698`, ports P1/P2, open Pi caveat), live fields/exports (93.6 ms capture, 200,999 B GIF). |
| 4 | `#simulation` (02) | Fig. 2 wave-loop `<video>` + mechanism prose + spec list. |
| 5 | `#performance` (03) | Methodology lede, 5-row table (Stages 1, 2, 4 microstrip, 4 meander, 8 public MIFA), footnote linking to `benchmarks.html`. |
| 6 | `#architecture` (04) | Three component cards: core engine, KiCad front-end, CLI + Studio GUI. |
| 7 | `#reproduce` (05) | Short build/run/public-board/paper commands + link to `guide.html`; test counts 94 Rust / 13 Python. |
| 8 | Footer | License, GitHub, paper source/PDF, public-board attribution. |

### `studio.html`

- Page hero + "At a glance" side note with property pills.
- `#demo`: 28 s video (`gui-demo.webm/mp4/poster`), downloads list, five-step
  "What the demo just did" with real live-run numbers, and the S-parameter /
  field / library screenshots.
- `#public-board`: full upstream attribution (repo, file, commit `04479698`,
  author, MIT), upstream-vs-CopperWave authorship callout, honest as-routed
  open-circuit interpretation, animated field GIF, spec list, measured results
  table and links to raw JSON/`.s2p`/logs.
- `#workbench`: architecture cards, loopback endpoint table, "Run Studio
  locally" commands and terminal equivalents.
- Prev/next page navigation cards.

### `benchmarks.html`

- Page hero + "How to read the numbers" methodology note; stats band.
- `#kernels`: Stage 1/2 table, exact CPML memory table, verified solver checks.
- `#boards`: microstrip/meander table + openEMS overlay figures + voxel caveat.
- `#openems`: head-to-head table and protocol footnote.
- `#renders`: Stage 5 asset table + 3D render figure.
- `#public`: Stage 8 public MIFA summary, poster figure and table.
- `#raw`: saved-record index, download links and full reproduce commands.

### `guide.html`

- Page hero + "In a hurry?" quick start.
- `#build`, `#gui`, `#cli` (cookbook), `#ports` (`board.json` schema and rules),
  `#flags` (selected CLI reference), `#kicad` (supported/overfill/limits),
  `#faq` (troubleshooting definition grid), `#roadmap` (Stages 1–8 shipped + docs
  download links).

Heading order on every page: one `<h1>`, `<h2>` per numbered section, `<h3>`
inside cards/steps/prose. Every image has `alt` and explicit dimensions; videos
have poster fallbacks and descriptive `aria-label`s.

## 4. Responsive + accessibility

- Breakpoints: `900px` stacks hero, sections, split columns, cards and gallery;
  `600px` compacts masthead, stats, tables and download links. Secondary pages
  add `min-width: 0` on grid children so wide tables scroll inside `.table-wrap`
  and code blocks inside `pre` without page overflow.
- Verified with Playwright Chromium at 1280, 768 and 390 px across all four
  pages: zero horizontal overflow, zero console errors, zero failed requests,
  zero missing `alt` attributes, zero `<script>` tags.
- Focus visible outlines are 2 px copper; skip link targets `#main`; tables use
  `<caption>`, `<thead>` and `scope="col"`.

## 5. Deployment checklist (executed)

1. Rebuild the paper via `powershell -ExecutionPolicy Bypass -File paper/build.ps1`
   (syncs 301 macros, compiles 12-page PDF, copies to `site/assets/copperwave.pdf`).
2. Regenerate public-board data/assets via
   `python benchmarks/scripts/run_public_board.py`; regenerate demo video via
   `python benchmarks/scripts/record_gui_demo.py`.
3. Run local checks: `python paper/scripts/sync_metrics.py --check`,
   `python benchmarks/scripts/test_benchmark_scripts.py`,
   `cargo test --workspace`, `cargo fmt --all -- --check`,
   `cargo clippy --workspace --all-targets -- -D warnings`, and
   `python -m http.server 8787 -d site` + Playwright responsive checks.
4. Commit and push `main`; `.github/workflows/pages.yml` deploys `site/` to
   GitHub Pages. Verify the workflow succeeds and every page/asset returns HTTP
   200 and matches local bytes at `https://adalex-dev.github.io/CopperWave/`.
5. Optional custom domain (e.g., `copperwave.dev`): configure DNS + GitHub Pages
   custom domain, enforce HTTPS, then update `robots.txt`, `sitemap.xml` and OG
   image URLs. Cloudflare Pages remains an optional alternative via
   `wrangler pages deploy site` (requires Cloudflare authentication; not used
   for the live host).
