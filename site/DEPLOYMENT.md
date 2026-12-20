# CopperWave site deployment

The site is a zero-JavaScript, zero-build static directory (`site/`). The live
GitHub Pages deployment is published from `main` by
`.github/workflows/pages.yml`:

- **Live site:** <https://adalex-dev.github.io/CopperWave/>
- **Repository:** <https://github.com/AdaLEX-dev/CopperWave>
- **Whitepaper PDF:** `site/assets/copperwave.pdf` (10 pages)
- **Code budget:** `index.html` + `style.css` strictly under 20,000 bytes
  (current totals are recorded in the release verification notes).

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

- `/`, `/style.css`, `/favicon.svg`, `/assets/copperwave.pdf`,
  `/assets/wave-loop.webm`, `/assets/wave-loop.mp4`, `/assets/wave-loop.gif`,
  `/assets/wave-poster.png` and `/assets/ez-slice.png` return HTTP 200 with
  valid MIME types.
- `site/index.html` + `site/style.css` is strictly under 20,000 bytes; there is
  zero JavaScript and no external stylesheet/font/image requests.
- Layout has no horizontal page overflow at 1280 px, 768 px and 390 px; the
  comparison table scrolls inside `.table-wrap` on narrow screens.
- `assets/copperwave.pdf` is the latest 10-page PDF rebuilt by `paper/build.ps1`.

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
curl.exe -I https://<domain>/
curl.exe -I https://<domain>/style.css
curl.exe -I https://<domain>/favicon.svg
curl.exe -I https://<domain>/assets/copperwave.pdf
curl.exe -I https://<domain>/assets/wave-loop.webm
curl.exe -I https://<domain>/robots.txt
```

Confirm `200 OK`, expected `Content-Type` values, `X-Content-Type-Options:
nosniff`, `Referrer-Policy`, cache headers, a 10-page PDF and zero JavaScript.
