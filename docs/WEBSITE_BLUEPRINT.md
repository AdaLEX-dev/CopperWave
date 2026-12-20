# CopperWave website blueprint

A stark, zero-framework research-lab site with no JavaScript, no web fonts and no build
step. Stages 1–6 ship a deployable static page using measured Arc B580/openEMS data, the
looping wave render and the compiled whitepaper PDF; Stage 7 completes polish, social/favicon
metadata, validation and deployment scaffolding (go-live itself awaits credentials).

## 1. File structure

```text
site/
├── index.html                 # single page, semantic HTML5, no inline JS
├── style.css                  # single stylesheet, custom properties, responsive
├── favicon.svg                # Stage 7: 265 B square copper/cyan monogram
├── .nojekyll                  # GitHub Pages branch mode
├── _headers                   # Cloudflare Pages cache/security headers
├── robots.txt, sitemap.xml    # crawler + sitemap (live https://adalex-dev.github.io/CopperWave/)
├── DEPLOYMENT.md              # exact GitHub Pages / Cloudflare Pages runbook
└── assets/
    ├── ez-slice.png           # Stage 1 mid-plane Ez snapshot (kept as fallback)
    ├── wave-loop.webm         # Stage 5: looping 2D propagation render (VP9, no audio, 133 KB)
    ├── wave-loop.mp4          # Stage 5: H.264 fallback for Safari/iOS (175 KB)
    ├── wave-loop.gif          # Stage 5: pure-Rust fixed-palette fallback (2.06 MB, infinite loop)
    ├── wave-poster.png        # Stage 5: peak-energy 640x640 PNG poster (302 KB)
    └── copperwave.pdf         # Stage 6/7: compiled 10-page whitepaper (588,010 B)
```

Deployment roots:

- **Cloudflare Pages:** root directory `site/`, build command `(none)`, output directory `/`.
- **GitHub Pages:** publish the contents of `site/` to the `gh-pages` branch or configure
  Pages "Deploy from branch: `main` / `/site`". No Jekyll is required; add an empty
  `site/.nojekyll` if GitHub Pages is used, or use the Actions artifact deployment in the
  Stage 7 checklist.

### Byte budget (hard limit: 20 KB for code)

| Asset | Stage 7 now | Budget at Stage 7 |
|---|---:|---:|
| `index.html` | 11,111 B | includes favicon/OG/Twitter tags + GIF link |
| `style.css` | 8,594 B | AA-contrast colors + square video sizing |
| **HTML + CSS** | **19,705 B** | **< 20,000 B uncompressed (295 B headroom)** |
| Media/PDF assets | wave clip + 10-page PDF (588,010 B) | loaded separately; not counted in code budget |

No npm, no framework, no analytics, no cookies, no external requests. Stage 7 verifies
`index.html` + `style.css` ≤ 20,000 bytes and records the byte counts in the deployment log.

## 2. Visual language

- **Mood:** printed lab notebook / technical datasheet, not a SaaS landing page.
- **Palette:** paper `#f3f0e8`, panel `#eae6dc`, ink `#12120f`, muted `#5f5b52`, rule
  `#c7c2b4`, copper `#a84a12` (positive field / highlights; AA-contrast tuned),
  signal cyan `#00637a` (negative field / links), metadata dim `#69645a`.
- **Type:** system serif display (`Iowan Old Style`/Palatino/Georgia) for headings, system
  sans for body, monospace for labels, tables and code. No webfont downloads.
- **Geometry:** sharp corners, 1 px ink rules, numbered sections, 150 px label column,
  tabular numerals, generous whitespace, one inverted dark code block.
- **Imagery:** the field slice and later WebM loop use the same copper/amber vs. cyan
  diverging colormap as the PPM exporter, tying the site directly to the solver output.
- **Motion:** none in CSS; the only motion is the optional `<video autoplay muted loop
  playsinline>` added in Stage 5. Respect `prefers-reduced-motion` by keeping the static
  poster visible via `<picture>`/`poster` where practical.

## 3. `index.html` section layout (top to bottom)

| # | Element / id | Purpose | Stage 1 state | Final (Stage 7) additions |
|---|---|---|---|---|
| 0 | Skip link + `<header class="masthead">` | Brand mark, section anchors, GitHub link | Live | Final repo URL |
| 1 | `<section class="hero">` | Kicker, serif H1 wedge, subtitle, primary/secondary buttons, build-status note | Live | Primary button links to PDF; "View source" retained |
| 2 | `<section class="stats">` | Four headline numbers: MCells/s, effective GB/s, % of 456 GB/s, VRAM footprint | Live (6,120.2 / 295.3 / 64.8% / 28.65 MiB) | Regenerate from final `benchmarks/results/*.json` |
| 3 | `#simulation` | `Fig. 1` field visual + three short mechanism blocks + spec `<dl>` | Static `assets/ez-slice.png` | Swap in looping `<video>` with WebM + MP4 + poster and static `<img>` fallback |
| 4 | `#performance` | Lede methodology, benchmark `<table>` (Stage 1 B580), footnote with traffic model and links | Live | Add openEMS comparison table (`50 Ω microstrip`, `2.4 GHz meander`, speed-up, ΔS) or a compact two-table grid |
| 5 | `#architecture` | Three `.card` blocks: `copperwave-core`, `copperwave-kicad`, S-parameters/proof | Live; kicad/S-params marked planned | Update status labels as stages ship |
| 6 | `#roadmap` | Ordered list of Stages 01–07 with status tags | Live | Mark completed stages |
| 7 | `#reproduce` | Build/run/test commands in an inverted `<pre>` block | Live | Add openEMS + paper build commands if useful |
| 8 | `<footer class="footer">` | License, repo, whitepaper PDF, contact/citation | Live (whitepaper source link) | Link `assets/copperwave.pdf`, DOI/arXiv if assigned |

Heading order is strict: one `<h1>`, `<h2>` per numbered section, `<h3>` inside cards and
prose. Every image has descriptive `alt` text and explicit `width`/`height` to avoid layout
shift. Anchor ids stay stable so external links do not break.

### Stage 5 video block (drop-in shape)

```html
<figure class="figure">
  <video autoplay muted loop playsinline poster="assets/wave-poster.png"
         width="640" height="640" aria-label="Looping 2D Ez wave propagation from a center dipole">
    <source src="assets/wave-loop.webm" type="video/webm">
    <source src="assets/wave-loop.mp4" type="video/mp4">
    <img src="assets/wave-poster.png" width="640" height="640" alt="CPML-absorbed Ez wave rings">
  </video>
  <figcaption>...</figcaption>
</figure>
```

Budget the Stage 5 loop at ≤ 1.5 MB (WebM), ≤ 2.5 MB (MP4), 640×640, 30–60 fps, 6–10 s,
no audio track. Keep the Stage 1 static image as fallback for reduced-motion/offline cases.

### Stage 7 performance table shape

```html
<table>
  <caption>S-parameter &amp; runtime comparison — Arc B580 vs. openEMS (Ryzen 5 5600)</caption>
  <thead>
    <tr><th scope="col">Board</th><th scope="col">openEMS 1T</th><th scope="col">CopperWave B580</th><th scope="col">Speed-up</th><th scope="col">RMS ΔS</th></tr>
  </thead>
  <tbody><!-- populated from benchmarks/results/*.json, never hand-typed --></tbody>
</table>
```

## 4. `style.css` structure

Single file, custom properties at the top, sections in this order:

1. `:root` design tokens (`--paper`, `--panel`, `--ink`, `--muted`, `--dim`, `--rule`,
   `--copper`, `--cyan`, `--max`, font stacks).
2. Reset, base typography, `.wrap` container (`min(1120px, 100% − 48px)`), accessibility
   focus ring and skip link.
3. Masthead (`header`, `.brand`, `nav`).
4. Hero grid (1.55fr / 0.65fr), kicker, `h1`, `.lede`, `.btn` variants, `.note`.
5. Stats band (4 columns, 1 px rules, tabular numbers).
6. Section frame (`.section` 150 px label column + body), `.split` two-column layout.
7. Figure, caption, spec list.
8. Table wrapper (horizontal scroll on narrow screens), caption, numerals, footnote.
9. Architecture cards (3 columns, colored top rules, status line).
10. Roadmap list (number / copy / status).
11. Code block and footer.
12. Breakpoints at `900px` (stack hero/sections/cards, 2-column stats) and `560px`
    (compact masthead, roadmap, table padding), plus a minimal print stylesheet.

Keep class names as they are in Stage 1 so the page can be edited without a build step.
If the CSS is re-minified, preserve spaces inside `calc()` operators.

## 5. Cloudflare Pages / GitHub Pages deployment checklist (executed in Stage 7)

1. Update the repository URL (`https://github.com/AdaLEX-dev/CopperWave`)
   in `index.html`, `README.md`, `Cargo.toml` and `paper/copperwave.tex`.
2. Copy `paper/copperwave.pdf` to `site/assets/copperwave.pdf`; link it from the hero,
   footer, and README.
3. Add Stage 5 media to `site/assets/`, replace the static figure with the `<video>` block
   while retaining the `<img>` fallback, and verify no autoplay audio.
4. Update all numbers in `index.html` from `benchmarks/results/*.json` (do not hand-type
   derived values).
5. Confirm byte budget: `index.html` + `style.css` < 20 KB; media budgets as above.
6. Check `site/.nojekyll` exists if serving from GitHub Pages branch mode.
7. Cloudflare Pages: connect the repo → Framework preset **None** → Build command empty →
   Output directory `site` → Deploy; add custom domain and HTTPS; verify 200 responses for
   `/`, `/style.css`, `/assets/ez-slice.png`, `/assets/copperwave.pdf`.
8. GitHub Pages (alternative): repository Settings → Pages → Source **GitHub Actions**;
   upload `site/` as the Pages artifact (`actions/upload-pages-artifact`) and deploy with
   `actions/deploy-pages`. Branch mode: push `site/` to `gh-pages`.
9. Run mobile/desktop Lighthouse or manual checks: no JS, no console errors, all links 200,
   images have alt text, heading order valid, color contrast AA.
10. Tag the release (e.g. `v1.0.0`), attach the PDF and benchmark JSON/Markdown, and record
    the deployed URL + timestamp in `site/DEPLOYMENT.md`. Full copy-paste runbooks for
Cloudflare Pages (`wrangler pages deploy site` and Git integration), GitHub Pages
(Actions workflow and branch mode), custom domains/HTTPS, cache purge and post-deploy
checks live in [`site/DEPLOYMENT.md`](../site/DEPLOYMENT.md).
