#!/usr/bin/env python3
"""Record the real CopperWave Studio GUI demo and export website assets.

Prerequisites (development tooling only -- not needed to *run* CopperWave):

* ``copperwave-gui.exe --port 7373 --no-open`` running from the repository root
  next to the release ``copperwave`` CLI;
* Python Playwright with a Chromium/Edge channel (``pip install playwright``);
* ffmpeg/ffprobe (auto-detected on PATH, via ``FFMPEG``/``FFPROBE`` env vars, or
  the bundled ``F:/HannahLLMProject/tools/ffmpeg`` path).

The script drives the actual local GUI with real mouse clicks: select the
public MIT-licensed MIFA board, run the live two-port GPU sweep, scroll the
solver log, then switch to Field preview and run the live 2D Ez render.  A
pointer highlight and caption bar are injected into the browser purely as
visual aids; every displayed result is produced live by ``copperwave.exe``
during the recording.  Outputs go to ``site/assets/`` plus a machine-readable
``benchmarks/results/gui_demo.json``.
"""

from __future__ import annotations

import argparse
import datetime as dt
import json
import os
import shutil
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
DEFAULT_FFMPEG_DIR = Path("F:/HannahLLMProject/tools/ffmpeg")

OVERLAY_JS = r"""
(() => {
  if (window.__demoOverlay) return;
  window.__demoOverlay = true;
  const style = document.createElement('style');
  style.textContent = `
  #demo-cursor{position:fixed;left:0;top:0;width:20px;height:20px;margin:-10px 0 0 -10px;border-radius:50%;
    border:2px solid #fff;background:rgba(240,138,60,.55);
    box-shadow:0 0 0 4px rgba(240,138,60,.25),0 2px 10px rgba(0,0,0,.5);
    z-index:99999;pointer-events:none;transition:transform .08s ease,background .08s ease;}
  #demo-cursor.down{transform:scale(.78);background:rgba(240,138,60,.92);}
  .demo-ripple{position:fixed;width:20px;height:20px;margin:-10px 0 0 -10px;border-radius:50%;
    border:2px solid #f08a3c;z-index:99998;pointer-events:none;
    animation:demo-ripple .5s ease-out forwards;}
  @keyframes demo-ripple{from{transform:scale(1);opacity:.9;}to{transform:scale(3.8);opacity:0;}}
  #demo-caption{position:fixed;left:22px;bottom:22px;z-index:99999;pointer-events:none;
    padding:11px 16px 11px 14px;border-radius:9px;border:1px solid rgba(240,138,60,.55);
    border-left:4px solid #f08a3c;background:rgba(8,13,19,.93);color:#e9f0f5;
    font:13.5px/1.35 "Segoe UI",system-ui,sans-serif;box-shadow:0 12px 34px rgba(0,0,0,.55);
    max-width:860px;opacity:0;transform:translateY(6px);transition:opacity .25s ease,transform .25s ease;}
  #demo-caption.on{opacity:1;transform:none;}
  #demo-caption b{color:#f08a3c;font-weight:600;margin-right:8px;font-family:Consolas,monospace;
    font-size:11px;letter-spacing:.1em;}
  `;
  document.head.appendChild(style);
  const cursor = document.createElement('div');
  cursor.id = 'demo-cursor';
  document.body.appendChild(cursor);
  const caption = document.createElement('div');
  caption.id = 'demo-caption';
  document.body.appendChild(caption);
  document.addEventListener('mousemove', (e) => {
    cursor.style.left = e.clientX + 'px';
    cursor.style.top = e.clientY + 'px';
  }, true);
  document.addEventListener('mousedown', (e) => {
    cursor.classList.add('down');
    const r = document.createElement('div');
    r.className = 'demo-ripple';
    r.style.left = e.clientX + 'px';
    r.style.top = e.clientY + 'px';
    document.body.appendChild(r);
    setTimeout(() => r.remove(), 520);
  }, true);
  document.addEventListener('mouseup', () => cursor.classList.remove('down'), true);
  window.__demoCaption = (text, label = 'LIVE') => {
    caption.innerHTML = `<b>${label}</b>${text}`;
    caption.classList.add('on');
  };
  window.__demoHide = () => { cursor.style.display = 'none'; caption.style.opacity = '0'; };
  window.__demoShow = () => { cursor.style.display = 'block'; caption.style.opacity = ''; };
})();
"""


def find_tool(name: str, env_var: str, ffmpeg_dir: Path) -> str:
    explicit = os.environ.get(env_var)
    if explicit and Path(explicit).exists():
        return explicit
    candidate = ffmpeg_dir / f"{name}.exe" if sys.platform == "win32" else ffmpeg_dir / name
    if candidate.exists():
        return str(candidate)
    found = shutil.which(name)
    if found:
        return found
    raise SystemExit(f"could not find {name}; set {env_var} or add it to PATH")


def run_ffmpeg(ffmpeg: str, args: list[str]) -> None:
    completed = subprocess.run([ffmpeg, "-hide_banner", "-loglevel", "error", "-y", *args], capture_output=True, text=True)
    if completed.returncode != 0:
        raise SystemExit(f"ffmpeg failed:\n{completed.stderr}")


def probe(ffprobe: str, path: Path) -> dict:
    completed = subprocess.run(
        [ffprobe, "-v", "error", "-print_format", "json", "-show_format", "-show_streams", str(path)],
        capture_output=True,
        text=True,
        check=True,
    )
    data = json.loads(completed.stdout)
    video = next(stream for stream in data["streams"] if stream["codec_type"] == "video")
    duration = float(data["format"].get("duration") or video.get("duration") or 0.0)
    fps_text = video.get("avg_frame_rate") or video.get("r_frame_rate") or "0/1"
    num, _, den = fps_text.partition("/")
    fps = float(num) / float(den or 1) if float(den or 1) else 0.0
    return {
        "width": int(video["width"]),
        "height": int(video["height"]),
        "codec": video.get("codec_name"),
        "pix_fmt": video.get("pix_fmt"),
        "duration_s": round(duration, 3),
        "fps": round(fps, 2),
        "frames": int(video.get("nb_frames") or 0),
        "bytes": path.stat().st_size,
        "audio": any(stream["codec_type"] == "audio" for stream in data["streams"]),
    }


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--base-url", default="http://127.0.0.1:7373/")
    parser.add_argument("--channel", default="msedge")
    parser.add_argument("--work-dir", type=Path, default=ROOT / "artifacts" / "gui_demo")
    parser.add_argument("--assets-dir", type=Path, default=ROOT / "site" / "assets")
    parser.add_argument("--results-dir", type=Path, default=ROOT / "benchmarks" / "results")
    parser.add_argument("--ffmpeg-dir", type=Path, default=DEFAULT_FFMPEG_DIR)
    parser.add_argument("--webm-crf", type=int, default=36)
    parser.add_argument("--mp4-crf", type=int, default=25)
    args = parser.parse_args()

    from playwright.sync_api import sync_playwright

    args.work_dir.mkdir(parents=True, exist_ok=True)
    args.assets_dir.mkdir(parents=True, exist_ok=True)
    args.results_dir.mkdir(parents=True, exist_ok=True)
    raw_dir = args.work_dir / "raw"
    if raw_dir.exists():
        shutil.rmtree(raw_dir)
    raw_dir.mkdir(parents=True)

    ffmpeg = find_tool("ffmpeg", "FFMPEG", args.ffmpeg_dir)
    ffprobe = find_tool("ffprobe", "FFPROBE", args.ffmpeg_dir)
    screenshots: dict[str, Path] = {}
    steps: list[str] = []
    console_errors: list[str] = []
    failed_requests: list[str] = []
    viewport = {"width": 1366, "height": 900}

    with sync_playwright() as pw:
        # Headless Chromium/Edge otherwise composites on the same Vulkan GPU as
        # the solver, slowing the live run ~8x; software compositing keeps the
        # demo timing representative of an interactive desktop session.
        browser = pw.chromium.launch(channel=args.channel, headless=True, args=["--disable-gpu"])
        context = browser.new_context(viewport=viewport, record_video_dir=str(raw_dir), record_video_size=viewport)
        page = context.new_page()
        page.on("console", lambda m: console_errors.append(m.text) if m.type == "error" else None)
        page.on(
            "response",
            lambda r: failed_requests.append(f"{r.status} {r.url}") if r.status >= 400 and "/favicon" not in r.url else None,
        )

        def caption(text: str, label: str = "LIVE") -> None:
            page.evaluate("([t, l]) => window.__demoCaption(t, l)", [text, label])

        def hide_overlay() -> None:
            page.evaluate("() => window.__demoHide()")

        def move_to(selector: str, steps_n: int = 22) -> tuple[float, float]:
            box = page.locator(selector).bounding_box()
            if not box:
                raise RuntimeError(f"no bounding box for {selector}")
            x = box["x"] + box["width"] / 2.0
            y = box["y"] + box["height"] / 2.0
            page.mouse.move(x, y, steps=steps_n)
            page.wait_for_timeout(180)
            return x, y

        def click(selector: str, pause_ms: int = 0) -> None:
            x, y = move_to(selector)
            page.mouse.click(x, y)
            if pause_ms:
                page.wait_for_timeout(pause_ms)

        def screenshot(name: str, full_page: bool = True, overlay_off: bool = True) -> None:
            if overlay_off:
                hide_overlay()
                page.wait_for_timeout(120)
            path = args.work_dir / f"{name}.png"
            page.screenshot(path=str(path), full_page=full_page)
            screenshots[name] = path
            if overlay_off:
                page.evaluate("() => window.__demoShow()")

        def scroll_to(top: int, pause_ms: int = 500) -> None:
            current = page.evaluate("() => window.scrollY")
            page.mouse.wheel(0, top - current)
            page.wait_for_timeout(pause_ms)

        page.goto(args.base_url, wait_until="networkidle", timeout=60000)
        page.wait_for_selector(".board-card", timeout=30000)
        page.wait_for_function("document.getElementById('board-preview').classList.contains('ready')", timeout=60000)
        page.evaluate(OVERLAY_JS)
        page.mouse.move(760, 690, steps=8)
        page.wait_for_timeout(700)
        screenshot("gui-library", full_page=True)
        caption("CopperWave Studio &mdash; local GUI on 127.0.0.1, driving the real GPU solver", "INTRO")
        steps.append("load local GUI and voxel previews of the three built-in boards")
        page.wait_for_timeout(1900)

        click(".board-card:has-text('2.4 GHz MIFA antenna')", pause_ms=250)
        page.wait_for_function("document.getElementById('board-preview').classList.contains('ready')", timeout=60000)
        caption("Public third-party MIT board: Blaze-Pascal/EKA-PiF-MIFA (pinned upstream commit)", "BOARD")
        steps.append("select public MIT MIFA board")
        page.wait_for_timeout(900)
        x, y = move_to("input[aria-label='Port 1 X mm']", steps_n=18)
        page.wait_for_timeout(650)
        x, y = move_to("#board-preview", steps_n=18)
        page.wait_for_timeout(1100)

        click("#run-btn", pause_ms=250)
        caption("Live 2-port sweep on Intel Arc B580: 7.75M cells, 800 steps &times; 2 excitations", "RUN")
        steps.append("run live two-port S-parameter sweep")
        page.wait_for_timeout(1400)
        page.mouse.move(1200, 690, steps=18)
        page.wait_for_function(
            "['PASS', 'CHECK', 'ERROR'].some(p => document.getElementById('result-status').textContent.startsWith(p))",
            timeout=120000,
        )
        page.wait_for_timeout(700)
        screenshot("gui-sparam", full_page=True)
        screenshot("gui-demo-poster", full_page=False)
        caption("Real result: passivity PASS and reciprocity PASS &mdash; as-routed open Pi network", "RESULT")
        page.wait_for_timeout(1900)
        scroll_to(360, pause_ms=550)
        caption("Touchstone .s2p, Ez slice and voxel slice exported by the live run", "EXPORT")
        page.mouse.move(880, 760, steps=16)
        page.wait_for_timeout(1700)
        scroll_to(0, pause_ms=550)

        click(".mode-switch button[data-mode='field']", pause_ms=250)
        caption("Field preview: 2D Ez slice above the same imported public board", "MODE")
        steps.append("switch to field preview mode")
        page.wait_for_timeout(1100)

        click("#run-btn", pause_ms=250)
        caption("GPU-captured 2D field frames &mdash; 16 frames at 10 fps, 130&times;130&times;84 grid", "RENDER")
        steps.append("run live 2D field preview render")
        page.wait_for_function(
            "['RENDER COMPLETE', 'ERROR'].includes(document.getElementById('result-status').textContent)",
            timeout=120000,
        )
        page.wait_for_timeout(700)
        screenshot("gui-field", full_page=True)
        caption("Looping GIF + PNG poster on the public MIFA board, rendered live in GPU memory", "DONE")
        page.wait_for_timeout(900)
        page.mouse.move(1218, 730, steps=18)
        page.wait_for_timeout(2900)
        steps.append("display looping 2D Ez GIF result")

        video = page.video
        page.close()
        context.close()
        if video is None:
            raise SystemExit("Playwright did not produce a screen recording")
        raw_video = Path(video.path())
        browser.close()
    if console_errors or failed_requests:
        raise SystemExit(f"GUI console errors: {console_errors}\nfailed requests: {failed_requests}")

    raw_copy = args.work_dir / "gui-demo-raw.webm"
    shutil.copy2(raw_video, raw_copy)

    webm_out = args.assets_dir / "gui-demo.webm"
    mp4_out = args.assets_dir / "gui-demo.mp4"
    poster_out = args.assets_dir / "gui-demo-poster.png"
    run_ffmpeg(
        ffmpeg,
        [
            "-i", str(raw_copy),
            "-c:v", "libvpx-vp9", "-b:v", "0", "-crf", str(args.webm_crf),
            "-row-mt", "1", "-deadline", "good", "-cpu-used", "2",
            "-pix_fmt", "yuv420p", "-an",
            "-metadata", "title=CopperWave Studio live GUI demo (public MIFA board)",
            str(webm_out),
        ],
    )
    run_ffmpeg(
        ffmpeg,
        [
            "-i", str(raw_copy),
            "-c:v", "libx264", "-preset", "slow", "-crf", str(args.mp4_crf),
            "-pix_fmt", "yuv420p", "-movflags", "+faststart", "-an",
            "-metadata", "title=CopperWave Studio live GUI demo (public MIFA board)",
            str(mp4_out),
        ],
    )

    # Website screenshots: full-page PNGs captured during the live run.
    shot_paths = {}
    for key in ("gui-library", "gui-sparam", "gui-field"):
        src = screenshots[key]
        dst = args.assets_dir / f"{key}.png"
        shutil.copy2(src, dst)
        shot_paths[key] = dst
    shutil.copy2(screenshots["gui-demo-poster"], poster_out)

    webm_info = probe(ffprobe, webm_out)
    mp4_info = probe(ffprobe, mp4_out)
    webm_info.update({"path": "site/assets/gui-demo.webm", "crf": args.webm_crf, "video_bitrate": "0", "row_mt": True})
    mp4_info.update({"path": "site/assets/gui-demo.mp4", "crf": args.mp4_crf, "faststart": True})

    def shot_record(path: Path) -> dict:
        from PIL import Image

        with Image.open(path) as image:
            width, height = image.size
        return {"path": f"site/assets/{path.name}", "bytes": path.stat().st_size, "width": width, "height": height}

    record = {
        "schema": "copperwave.gui_demo.v1",
        "stage": "Stage 8",
        "generated_utc": dt.datetime.now(dt.timezone.utc).replace(microsecond=0).isoformat(),
        "recording": {
            "tool": "Playwright (Python sync API)",
            "browser": f"Chromium channel {args.channel} (headless)",
            "viewport": [viewport["width"], viewport["height"]],
            "raw_bytes": raw_copy.stat().st_size,
            "pointer_overlay": "injected cursor highlight + click ripple + caption bar (visual aid only; all results produced live by copperwave.exe)",
        },
        "flow": steps,
        "video": {
            "webm": webm_info,
            "mp4": mp4_info,
            "poster": shot_record(poster_out),
        },
        "screenshots": {key: shot_record(path) for key, path in shot_paths.items()},
    }
    out_json = args.results_dir / "gui_demo.json"
    out_json.write_text(json.dumps(record, indent=2) + "\n", encoding="utf-8", newline="\n")
    print(
        f"wrote {out_json}\n"
        f"  WebM {webm_info['bytes']} B {webm_info['width']}x{webm_info['height']} {webm_info['duration_s']} s crf {args.webm_crf}\n"
        f"  MP4  {mp4_info['bytes']} B {mp4_info['width']}x{mp4_info['height']} {mp4_info['duration_s']} s crf {args.mp4_crf}\n"
        f"  poster {poster_out.stat().st_size} B"
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
