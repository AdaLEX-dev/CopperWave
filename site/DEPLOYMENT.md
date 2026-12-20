# CopperWave site deployment

The site is a zero-JavaScript, zero-build static directory (`site/`). The live
GitHub Pages deployment is published from `main` by
`.github/workflows/pages.yml`:

- **Live site:** <https://adalex-dev.github.io/CopperWave/>
- **Repository:** <https://github.com/AdaLEX-dev/CopperWave>
- **Whitepaper PDF:** `site/assets/copperwave.pdf` (12 pages, 864,759 B)
- **Code budget:** `index.html` + `style.css` strictly under 20,000 bytes
  (current totals: 11,647 B + 8,237 B = 19,884 B, 116 B headroom).
- **Secondary pages (zero JS, share `pages.css`):** `studio.html` 17,671 B,
  `benchmarks.html` 22,095 B, `guide.html` 25,434 B and `pages.css` 5,876 B =
  71,076 B (90,960 B across all HTML/CSS).

`robots.txt`, `sitemap.xml` and the OpenGraph/Twitter image URLs point to the
GitHub Pages origin. If a custom domain such as `copperwave.dev` is added
later, update those URLs (and add a `CNAME` file for GitHub Pages).

## 1. Local build and validation

Run from the repository root on Windows:

```powershell
powershell -ExecutionPolicy Bypass -File paper\build.ps1
python paper\scripts\sync_metrics.py --check
python -m py_compile benchmarks\scripts\*.py paper\scripts\*.py
cargo test --workspace
python -m http.server 8787 -d site
```

Then open <http://127.0.0.1:8787/> and verify:

- `/`, `/studio.html`, `/benchmarks.html`, `/guide.html`, `/style.css`,
  `/pages.css`, `/favicon.svg`, `/assets/copperwave.pdf`,
  `/assets/wave-loop.webm`, `/assets/wave-loop.mp4`, `/assets/wave-loop.gif`,
  `/assets/wave-poster.png`, `/assets/ez-slice.png`, `/assets/gui-demo.webm`,
  `/assets/gui-demo.mp4`, `/assets/gui-demo-poster.png`,
  `/assets/gui-{library,sparam,field}.png`,
  `/assets/public-mifa-field.gif`, `/assets/public-mifa-poster.png`,
  `/assets/microstrip-sparams.png`, `/assets/meander-s11.png` and
  `/assets/render-3d.png` return HTTP 200 with valid MIME types.
- `site/index.html` + `site/style.css` is strictly under 20,000 bytes
  (currently 19,884 B); all four pages contain zero `<script>` tags and load no
  external stylesheets, fonts, images or analytics.
- Layout has no horizontal page overflow at 1280 px, 768 px and 390 px on any
  page; wide tables scroll inside `.table-wrap` and code blocks inside `pre`.
- `assets/copperwave.pdf` is the latest 12-page PDF (864,759 B) rebuilt by
  `paper/build.ps1`; `python paper/scripts/sync_metrics.py --check` passes
  (301 macros) and `cargo test --workspace` (94 Rust tests) plus
  `python benchmarks/scripts/test_benchmark_scripts.py` (13 tests) pass.
- `python benchmarks/scripts/record_gui_demo.py` regenerates the demo video
  from a running `copperwave-gui --port 7373 --no-open` server (needs Python
  Playwright + Edge/Chromium and ffmpeg).

## 2. GitHub Pages (live)

The repository already contains `.github/workflows/pages.yml`, which runs:

1. `actions/configure-pages@v5`
2. `actions/upload-pages-artifact@v3` with `path: site`
3. `actions/deploy-pages@v4`

Pushing to `main` triggers the workflow automatically; it can also be run
manually from **Actions → Deploy site to GitHub Pages → Run workflow** or with:

```powershell
gh workflow run pages.yml --repo AdaLEX-dev/CopperWave --ref main
```

The repository's Pages source must be **GitHub Actions** (Settings → Pages →
Build and deployment → Source: GitHub Actions). The deployment URL is
<https://adalex-dev.github.io/CopperWave/>.

### Custom domain and HTTPS (optional)

In **Settings → Pages → Custom domain**, enter the custom domain (for example
`copperwave.dev`), create the DNS `CNAME`/A records requested by GitHub, wait
for the certificate, then enable **Enforce HTTPS**. Update `site/robots.txt`,
`site/sitemap.xml`, the `og:image`/`twitter:image` URLs in `site/index.html`
and commit before the next deploy.

### Alternative branch deployment

If you prefer branch mode instead of Actions, enable **Deploy from a branch**
with branch `gh-pages` / folder `/`, then publish the static directory:

```powershell
git subtree push --prefix site origin gh-pages
```

`site/.nojekyll` is already present so Jekyll does not alter the static files.

## 3. Cloudflare Pages (optional alternative)

The host currently has Node.js, `gh` and Wrangler installed, but Wrangler is
not authenticated to a Cloudflare account. Authenticate and deploy with:

```powershell
wrangler login
wrangler pages project create copperwave --production-branch main
wrangler pages deploy site --project-name copperwave --branch main
```

For later uploads to an existing project, the short form is:

```powershell
wrangler pages deploy site
```

### Git integration

1. In the Cloudflare dashboard open **Workers & Pages → Create → Pages →
   Connect to Git** and select `AdaLEX-dev/CopperWave`, branch `main`.
2. Framework preset: **None**. Build command: leave **empty**. Build output
   directory: **`site`**.
3. Save and deploy. `site/_headers` supplies `X-Content-Type-Options: nosniff`,
   `Referrer-Policy: strict-origin-when-cross-origin`, `X-Frame-Options: DENY`,
   `Permissions-Policy`, no-cache HTML/CSS and 7-day media/PDF caching.
4. Add **Custom domains → Set up a custom domain** if a custom domain is
   desired, then update `robots.txt`/`sitemap.xml`/OG image URLs if it differs
   from the GitHub Pages origin.

### Cache purge and post-deploy checks

For Cloudflare, purge the cache for the custom domain (**Caching →
Configuration → Purge Everything**, or purge by URL) after updating the site
or PDF, then verify:

```powershell
curl.exe -I https://adalex-dev.github.io/CopperWave/
curl.exe -I https://adalex-dev.github.io/CopperWave/studio.html
curl.exe -I https://adalex-dev.github.io/CopperWave/benchmarks.html
curl.exe -I https://adalex-dev.github.io/CopperWave/guide.html
curl.exe -I https://adalex-dev.github.io/CopperWave/style.css
curl.exe -I https://adalex-dev.github.io/CopperWave/pages.css
curl.exe -I https://adalex-dev.github.io/CopperWave/assets/copperwave.pdf
curl.exe -I https://adalex-dev.github.io/CopperWave/assets/gui-demo.webm
curl.exe -I https://adalex-dev.github.io/CopperWave/assets/public-mifa-field.gif
curl.exe -I https://adalex-dev.github.io/CopperWave/robots.txt
curl.exe -I https://adalex-dev.github.io/CopperWave/sitemap.xml
```

Confirm `200 OK`, expected `Content-Type` values, `X-Content-Type-Options:
nosniff`, `Referrer-Policy`, cache headers (where the host applies `_headers`),
a 12-page PDF (864,759 B), byte-identical media assets and zero JavaScript on
the GitHub Pages live site.
