(() => {
  "use strict";

  const $ = (id) => document.getElementById(id);
  const state = {
    boards: [],
    active: null,
    mode: "sparam",
    ports: [],
    running: false,
    jobId: null,
    pollTimer: null,
    lastJob: null,
  };

  const fmtInt = (v) => Number(v).toLocaleString("en-US");
  const fmt = (v, d = 2) => Number(v).toFixed(d);
  const esc = (s) =>
    String(s ?? "")
      .replaceAll("&", "&amp;")
      .replaceAll("<", "&lt;")
      .replaceAll(">", "&gt;")
      .replaceAll('"', "&quot;");

  function toast(message) {
    const el = $("toast");
    el.textContent = message;
    el.classList.remove("hidden");
    clearTimeout(el._timer);
    el._timer = setTimeout(() => el.classList.add("hidden"), 6000);
  }

  async function api(path, options = {}) {
    const response = await fetch(path, {
      headers: { "Content-Type": "application/json", ...(options.headers || {}) },
      ...options,
    });
    let body = null;
    try {
      body = await response.json();
    } catch (_) {
      body = null;
    }
    if (!response.ok) {
      throw new Error(body?.error || `request failed (${response.status})`);
    }
    return body;
  }

  function renderBoardList() {
    const list = $("board-list");
    $("board-count").textContent = String(state.boards.length);
    list.innerHTML = state.boards
      .map((b) => {
        const isPublic = String(b.tag).startsWith("PUBLIC");
        const active = state.active && state.active.id === b.id ? " active" : "";
        return `<button type="button" class="board-card${isPublic ? " public" : ""}${active}" data-id="${esc(b.id)}">
          <span class="board-card-top"><span class="badge">${esc(b.tag)}</span><span class="arrow">→</span></span>
          <strong>${esc(b.name)}</strong>
          <small>${esc(b.subtitle)}</small>
        </button>`;
      })
      .join("");
    for (const card of list.querySelectorAll(".board-card")) {
      card.addEventListener("click", () => selectBoard(card.dataset.id));
    }
  }

  function setVal(id, value) {
    const el = $(id);
    if (!el || value === undefined || value === null) return;
    el.value = typeof value === "number" ? String(value) : value;
  }

  function getNum(id) {
    return Number($(id).value);
  }

  function getInt(id) {
    return Math.round(Number($(id).value));
  }

  function applyDefaults() {
    const b = state.active;
    if (!b) return;
    const d = b.defaults || {};
    const sw = d.sweep || {};
    setVal("cell-mm", d.cell_mm);
    setVal("steps", d.steps);
    setVal("cpml-cells", d.cpml_cells);
    setVal("board-margin", d.board_margin_cells);
    setVal("f0", d.frequency_ghz);
    setVal("tau", d.tau_steps);
    setVal("freq-start", sw.start_ghz);
    setVal("freq-stop", sw.stop_ghz);
    setVal("freq-points", sw.points);
    const f = d.field || {};
    setVal("field-cell-mm", f.cell_mm);
    setVal("field-margin", f.board_margin_cells);
    setVal("field-cpml", f.cpml_cells);
    setVal("field-steps", f.steps);
    setVal("field-width", f.width);
    setVal("field-height", f.height);
    setVal("field-slice-z", f.slice_z);
    setVal("field-source", f.source || "dipole");
    const sc = f.source_cell || [0, 0, 0];
    setVal("source-x", sc[0]);
    setVal("source-y", sc[1]);
    setVal("source-z", sc[2]);
    setVal("field-f0", f.frequency_ghz);
    setVal("field-tau", f.tau_steps);
    setVal("field-fps", f.fps);
    setVal("field-clip", f.clip_seconds);
    updateSourceLabels();
  }

  function updateSourceLabels() {
    const lumped = $("field-source").value === "lumped";
    const inputs = [$("source-x"), $("source-y"), $("source-z")];
    for (const input of inputs) {
      const label = input.parentElement;
      if (lumped) {
        label.childNodes[0].nodeValue = label.childNodes[0].nodeValue.replace(/Source|Port/g, "Port");
      } else {
        label.childNodes[0].nodeValue = label.childNodes[0].nodeValue.replace(/Source|Port/g, "Source");
      }
    }
  }

  function renderChips(info) {
    const chips = [];
    if (info.width_mm && info.height_mm) chips.push(["Outline", `${fmt(info.width_mm, 2)} × ${fmt(info.height_mm, 2)} mm`]);
    if (info.grid) chips.push(["Grid", info.grid.join("×")]);
    if (info.active_cells) chips.push(["Cells", fmtInt(info.active_cells)]);
    if (info.copper_layers) chips.push(["Copper", `${info.copper_layers} layers`]);
    if (info.copper_fill_pct !== undefined) chips.push(["PEC fill", `${fmt(info.copper_fill_pct, 2)}%`]);
    chips.push(["Warnings", String(info.warnings ?? 0)]);
    $("board-chips").innerHTML = chips
      .map(([k, v]) => `<span class="chip">${esc(k)} <b>${esc(v)}</b></span>`)
      .join("");
  }

  function renderPorts() {
    const host = $("ports-table");
    if (!state.ports.length) {
      host.innerHTML = `<div class="ports-empty">No test ports. Add one or use Field preview with a soft dipole source.</div>`;
      return;
    }
    const head = `<div class="port-row port-head"><span>Name</span><span>X mm</span><span>Y mm</span><span>Layer</span><span>Orient.</span><span>Z0 Ω</span><span></span></div>`;
    const rows = state.ports
      .map((p, i) => `<div class="port-row"><input data-i="${i}" data-f="name" value="${esc(p.name)}" aria-label="Port ${i + 1} name">
        <input data-i="${i}" data-f="x" type="number" step="0.01" value="${esc(p.x)}" aria-label="Port ${i + 1} X mm">
        <input data-i="${i}" data-f="y" type="number" step="0.01" value="${esc(p.y)}" aria-label="Port ${i + 1} Y mm">
        <input data-i="${i}" data-f="layer" value="${esc(p.layer)}" aria-label="Port ${i + 1} layer">
        <select data-i="${i}" data-f="orientation" aria-label="Port ${i + 1} orientation">${["+z", "-z", "+x", "-x", "+y", "-y"].map((o) => `<option value="${o}"${p.orientation === o ? " selected" : ""}>${o}</option>`).join("")}</select>
        <input data-i="${i}" data-f="z0_ohm" type="number" step="1" value="${esc(p.z0_ohm)}" aria-label="Port ${i + 1} impedance">
        <button type="button" class="del" data-del="${i}" aria-label="Remove port ${i + 1}">×</button></div>`).join("");
    host.innerHTML = head + rows;
    for (const el of host.querySelectorAll("input[data-i], select[data-i]")) {
      el.addEventListener("input", () => {
        const i = Number(el.dataset.i);
        const field = el.dataset.f;
        state.ports[i][field] = field === "name" || field === "layer" || field === "orientation" ? el.value : Number(el.value);
      });
    }
    for (const btn of host.querySelectorAll("button[data-del]")) {
      btn.addEventListener("click", () => {
        state.ports.splice(Number(btn.dataset.del), 1);
        renderPorts();
      });
    }
  }

  function addPort() {
    if (!state.active) return;
    const center = state.active.info?.center_xy_mm || [0, 0];
    const last = state.ports[state.ports.length - 1];
    state.ports.push({
      name: `P${state.ports.length + 1}`,
      x: Number(last ? last.x : center[0]),
      y: Number(last ? last.y : center[1]),
      layer: last ? last.layer : "dielectric 1",
      orientation: "+z",
      z0_ohm: 50.0,
      gap_cells: 1,
    });
    renderPorts();
  }

  function renderAttribution(b) {
    const parts = [];
    if (b.source_url) {
      parts.push(`<strong>Public third-party board.</strong> Upstream: <a href="${esc(b.source_url)}" target="_blank" rel="noopener">${esc(b.source_url.replace("https://github.com/", ""))}</a>`);
      const meta = [];
      if (b.author) meta.push(esc(b.author));
      if (b.license) meta.push(`${esc(b.license)} license`);
      if (b.source_commit) meta.push(`commit ${esc(b.source_commit.slice(0, 10))}`);
      if (meta.length) parts.push(`<span class="mono">${meta.join(" · ")}</span>`);
      parts.push(`<span class="mono">Port map board.json authored by CopperWave for this live test.</span>`);
    } else {
      parts.push(`<strong>CopperWave benchmark board.</strong> Geometry and companion port map ship with the repository.`);
      parts.push(`<span class="mono">${esc(b.board_path || "")}</span>`);
    }
    $("attribution").innerHTML = parts.join("");
  }

  function selectBoard(id) {
    const b = state.boards.find((x) => x.id === id);
    if (!b) return;
    state.active = b;
    state.ports = (b.ports || []).map((p) => ({ ...p, gap_cells: p.gap_cells || 1 }));
    renderBoardList();
    $("board-tag").textContent = b.tag || "BOARD";
    $("board-license").textContent = b.license ? `${b.license} · ${b.author || ""}` : "CopperWave";
    $("board-name").textContent = b.name;
    $("board-sub").textContent = b.subtitle;
    $("board-description").textContent = b.description || "";
    $("preview-label").textContent = `F.Cu voxel preview · ${fmt(b.preview_cell_mm || 0.25, 3)} mm cell`;
    const fileName = String(b.board_path || "").split(/[\\/]/).pop();
    $("preview-path").textContent = fileName || "";
    $("preview-path").title = b.board_path || "";
    renderChips(b.info || {});
    renderPorts();
    renderAttribution(b);
    applyDefaults();
    updateModeUI();
    clearResult();
    const img = $("board-preview");
    const loading = $("preview-loading");
    img.classList.remove("ready");
    loading.classList.remove("hidden");
    img.onload = () => {
      img.classList.add("ready");
      loading.classList.add("hidden");
    };
    img.onerror = () => {
      loading.textContent = "Preview unavailable";
    };
    img.src = `${b.preview_url}?t=${Date.now()}`;
  }

  function updateModeUI() {
    for (const btn of document.querySelectorAll(".mode-switch button")) {
      btn.classList.toggle("active", btn.dataset.mode === state.mode);
    }
    $("sparam-fields").classList.toggle("hidden", state.mode !== "sparam");
    $("field-fields").classList.toggle("hidden", state.mode !== "field");
    $("run-label").textContent = state.running
      ? state.mode === "sparam"
        ? "Solving S-parameters…"
        : "Capturing field frames…"
      : state.mode === "sparam"
        ? "Run S-parameter sweep"
        : "Run 2D field preview";
    $("mode-hint").textContent =
      state.mode === "sparam"
        ? "Exports a Touchstone file and draws |S11| / |S21| live from the parsed result. Ports use the editable table above."
        : "Captures the 2D x-y slice chunk-by-chunk on the GPU and returns a looping GIF plus PNG poster.";
  }

  function clearResult() {
    $("empty-state").classList.remove("hidden");
    $("sparam-result").classList.add("hidden");
    $("field-result").classList.add("hidden");
    $("files-row").innerHTML = "";
    $("result-status").className = "status-badge idle";
    $("result-status").textContent = "Idle";
    $("log-view").textContent = "Select a board and run a live test. Output streams here from copperwave.exe.";
    $("log-meta").textContent = "waiting for a run";
  }

  function classifyLogLine(line) {
    if (/^stderr:|^Error:|error:/i.test(line)) return "log-line-err";
    if (/Passivity/i.test(line)) return /PASS/i.test(line) && !/FAIL/i.test(line) ? "log-line-pass" : "log-line-fail";
    if (/Reciprocity/i.test(line)) return /PASS/i.test(line) ? "log-line-pass" : /FAIL/i.test(line) ? "log-line-fail" : "";
    if (/^(Wall-clock|Throughput|Effective bandwidth|S-parameters|Return-loss dip|GIF|Poster|Wrote|Touchstone)/.test(line)) return "log-line-result";
    if (/^(Grid|View|Colormap|Animation|Capture|Device memory|Excitation|Warm-up|Excitations|P[0-9]+ excited|Stackup|Voxelization)/.test(line)) return "log-line-info";
    if (/^\$|^CopperWave/.test(line)) return "log-line-command";
    return "";
  }

  function renderLog(lines) {
    const view = $("log-view");
    view.innerHTML = lines.map((line) => `<span class="${classifyLogLine(line)}">${esc(line)}</span>`).join("\n");
    view.scrollTop = view.scrollHeight;
  }

  function parsePassivity(text) {
    const s = String(text || "");
    const pass = /\bPASS\b/.test(s) && !/\bFAIL\b/.test(s);
    const fail = /\bFAIL\b/.test(s);
    const m = s.match(/max column power\s*=\s*([0-9.]+)/i);
    return { pass, fail, value: m ? Number(m[1]) : null };
  }

  function parseReciprocity(text) {
    const s = String(text || "");
    if (/n\/a/i.test(s)) return { pass: true, na: true, value: null };
    const m = s.match(/max \|S21-S12\|\s*=\s*([0-9.]+)/i);
    return { pass: /\bPASS\b/.test(s) && !/\bFAIL\b/.test(s), fail: /\bFAIL\b/.test(s), na: false, value: m ? Number(m[1]) : null };
  }

  function metricCard(label, value, tone = "") {
    return `<div class="metric ${tone}"><span>${esc(label)}</span><strong title="${esc(value)}">${esc(value)}</strong></div>`;
  }

  function renderSparamResult(job) {
    const sm = job.summary || {};
    const pas = parsePassivity(sm.passivity);
    const rec = parseReciprocity(sm.reciprocity);
    const failed = pas.fail || rec.fail || job.sparam?.port_count === 0;
    const badge = $("result-status");
    badge.className = `status-badge ${failed ? "fail" : "pass"}`;
    badge.textContent = failed ? "CHECK · FAIL" : "PASS · RECIPROCAL";
    const wall = sm.wall_s != null ? `${fmt(sm.wall_s * 1000, 0)} ms` : "—";
    const passText = pas.value != null ? `${pas.pass ? "PASS" : "FAIL"} · ${fmt(pas.value, 4)}` : (pas.pass ? "PASS" : "FAIL");
    const recText = rec.na ? "n/a (1-port)" : rec.value != null ? `${rec.pass ? "PASS" : "FAIL"} · ${fmt(rec.value, 5)}` : "—";
    const grid = sm.grid ? String(sm.grid).split("=")[0].trim().replaceAll(" x ", "×") : "—";
    const cards = [
      metricCard("Wall time", wall, "good"),
      metricCard("Throughput", sm.mcells_per_sec != null ? `${fmt(sm.mcells_per_sec, 1)} MCells/s` : "—"),
      metricCard("Passivity", passText, failed ? "bad" : "good"),
      metricCard("Reciprocity", recText, rec.fail ? "bad" : "good"),
      metricCard("Active grid", grid),
      metricCard("Device memory", sm.device_mib != null ? `${fmt(sm.device_mib, 2)} MiB` : "—"),
    ];
    $("sparam-metrics").innerHTML = cards.join("");
    $("sparam-extra").innerHTML = [
      sm.return_loss_dip ? `<span>${esc(sm.return_loss_dip)}</span>` : "",
      sm.s11_summary ? `<span>S11: ${esc(sm.s11_summary)}</span>` : "",
      sm.s21_summary ? `<span>S21: ${esc(sm.s21_summary)}</span>` : "",
    ].filter(Boolean).join("");
    drawChart(job.sparam);
    const images = (job.files || []).filter((f) => f.kind === "image");
    $("mini-previews").innerHTML = images.map((f) => `<figure><img src="${esc(f.url)}?t=${Date.now()}" alt="${esc(f.label)} from live job"><figcaption>${esc(f.label)}</figcaption></figure>`).join("");
    $("field-result").classList.add("hidden");
    $("empty-state").classList.add("hidden");
    $("sparam-result").classList.remove("hidden");
  }

  function drawChart(sp) {
    const svg = $("sparam-chart");
    if (!sp || !sp.freq_ghz || !sp.freq_ghz.length) {
      svg.innerHTML = `<text x="320" y="130" text-anchor="middle" fill="#62788b" font-family="monospace" font-size="12">No plottable S-parameter data</text>`;
      return;
    }
    const W = 640, H = 260, left = 46, right = 14, top = 14, bottom = 30;
    const freq = sp.freq_ghz;
    const series = [{ key: "s11_db", color: "#f08a3c", label: "S11" }];
    if (sp.s21_db) series.push({ key: "s21_db", color: "#4cc9f0", label: "S21" });
    if (sp.s22_db) series.push({ key: "s22_db", color: "#8fa4b5", label: "S22", dash: "3 4" });
    const values = [];
    for (const s of series) for (const v of sp[s.key] || []) if (Number.isFinite(v)) values.push(v);
    let min = Math.min(...values, -10), max = Math.max(...values, 0);
    min = Math.min(-5, min);
    max = Math.max(2, max);
    let span = Math.max(10, max - min);
    min = Math.floor((min - span * 0.06) / 5) * 5;
    max = Math.ceil((max + span * 0.08) / 5) * 5;
    if (max - min < 10) max = min + 10;
    const x0 = Math.min(...freq), x1 = Math.max(...freq);
    const px = (f) => left + ((f - x0) / Math.max(1e-9, x1 - x0)) * (W - left - right);
    const py = (v) => top + (1 - (v - min) / (max - min)) * (H - top - bottom);
    const pieces = [];
    pieces.push(`<rect x="0" y="0" width="${W}" height="${H}" fill="none"/>`);
    const ySteps = 5;
    for (let i = 0; i <= ySteps; i++) {
      const v = min + ((max - min) * i) / ySteps;
      const y = py(v);
      pieces.push(`<line x1="${left}" y1="${y.toFixed(1)}" x2="${W - right}" y2="${y.toFixed(1)}" stroke="#1b2c3c" stroke-width="1"/>`);
      pieces.push(`<text x="${left - 8}" y="${(y + 3.5).toFixed(1)}" text-anchor="end" fill="#7b93a6" font-family="monospace" font-size="10">${fmt(v, 0)}</text>`);
    }
    const xSteps = 5;
    for (let i = 0; i <= xSteps; i++) {
      const f = x0 + ((x1 - x0) * i) / xSteps;
      const x = px(f);
      pieces.push(`<line x1="${x.toFixed(1)}" y1="${top}" x2="${x.toFixed(1)}" y2="${H - bottom}" stroke="#142332" stroke-width="1"/>`);
      pieces.push(`<text x="${x.toFixed(1)}" y="${H - 10}" text-anchor="middle" fill="#7b93a6" font-family="monospace" font-size="10">${fmt(f, 2)}</text>`);
    }
    pieces.push(`<line x1="${left}" y1="${H - bottom}" x2="${W - right}" y2="${H - bottom}" stroke="#2b4358" stroke-width="1"/>`);
    for (const s of series) {
      const arr = sp[s.key] || [];
      const pts = [];
      for (let i = 0; i < arr.length; i++) {
        let v = arr[i];
        if (!Number.isFinite(v)) continue;
        v = Math.max(min, Math.min(max, v));
        pts.push(`${px(freq[i]).toFixed(1)},${py(v).toFixed(1)}`);
      }
      if (!pts.length) continue;
      const dash = s.dash ? ` stroke-dasharray="${s.dash}"` : "";
      pieces.push(`<polyline points="${pts.join(" ")}" fill="none" stroke="${s.color}" stroke-width="${s.key === "s22_db" ? 1.4 : 2.4}" stroke-linejoin="round" stroke-linecap="round"${dash} opacity="${s.key === "s22_db" ? 0.75 : 1}"/>`);
      const last = pts[pts.length - 1].split(",");
      pieces.push(`<circle cx="${last[0]}" cy="${last[1]}" r="3" fill="${s.color}" stroke="#081019" stroke-width="1.5"/>`);
    }
    svg.innerHTML = pieces.join("");
  }

  function renderFieldResult(job) {
    const sm = job.summary || {};
    const badge = $("result-status");
    badge.className = "status-badge done";
    badge.textContent = "RENDER COMPLETE";
    const gifUrl = job.field?.gif_url ? `${job.field.gif_url}?t=${Date.now()}` : null;
    const posterUrl = job.field?.poster_url ? `${job.field.poster_url}?t=${Date.now()}` : "";
    const img = $("field-gif");
    img.src = gifUrl || posterUrl;
    img.alt = "Looping 2D field preview on the selected board";
    const grid = sm.grid ? String(sm.grid).split("=")[0].trim().replaceAll(" x ", "×") : "—";
    const cards = [
      metricCard("Grid", grid, "good"),
      metricCard("Frames", sm.frames != null ? String(sm.frames) : "—"),
      metricCard("GPU capture", sm.capture_ms != null ? `${fmt(sm.capture_ms, 1)} ms` : "—", "good"),
      metricCard("CPU raster", sm.raster_ms != null ? `${fmt(sm.raster_ms, 1)} ms` : "—"),
      metricCard("Staging copy", sm.staging_mib != null ? `${fmt(sm.staging_mib, 1)} MiB` : "—"),
      metricCard("GIF size", sm.gif_bytes != null ? `${(sm.gif_bytes / 1024).toFixed(0)} KB` : "—"),
    ];
    $("field-metrics").innerHTML = cards.join("");
    $("sparam-result").classList.add("hidden");
    $("empty-state").classList.add("hidden");
    $("field-result").classList.remove("hidden");
  }

  function renderFiles(files) {
    $("files-row").innerHTML = (files || [])
      .map((f) => `<a href="${esc(f.url)}" download>${esc(f.label)}${f.bytes ? ` · ${(f.bytes / 1024).toFixed(1)} KB` : ""}</a>`)
      .join("");
  }

  function renderResult(job) {
    state.lastJob = job;
    renderLog(job.log || []);
    if (job.status === "error") {
      const badge = $("result-status");
      badge.className = "status-badge error";
      badge.textContent = "ERROR";
      $("empty-state").classList.remove("hidden");
      $("sparam-result").classList.add("hidden");
      $("field-result").classList.add("hidden");
      toast(job.error || "Live run failed");
      renderFiles(job.files || []);
      return;
    }
    if (job.summary?.adapter) {
      const adapter = String(job.summary.adapter)
        .replace(/^Intel\(R\)\s*/, "")
        .replace(/\(TM\)/g, "")
        .replace(/\s*Graphics.*$/, "")
        .replace(/\s+/g, " ")
        .trim();
      if (adapter) $("gpu-badge").textContent = adapter;
    }
    if (job.mode === "sparam") renderSparamResult(job);
    else renderFieldResult(job);
    renderFiles(job.files || []);
  }

  function collectSpec() {
    const b = state.active;
    const d = b.defaults || {};
    if (state.mode === "sparam") {
      return {
        board_id: b.id,
        mode: "sparam",
        cell_mm: getNum("cell-mm"),
        steps: getInt("steps"),
        warmup: Number.isFinite(Number(d.warmup_steps)) ? Number(d.warmup_steps) : 16,
        cpml_cells: getInt("cpml-cells"),
        board_margin_cells: getInt("board-margin"),
        courant: d.courant ?? 0.95,
        frequency_ghz: getNum("f0"),
        tau_steps: getNum("tau"),
        amplitude: d.amplitude ?? 1.0,
        ports: state.ports.map((p) => ({ ...p, x: Number(p.x), y: Number(p.y), z0_ohm: Number(p.z0_ohm) })),
        sweep: { start_ghz: getNum("freq-start"), stop_ghz: getNum("freq-stop"), points: getInt("freq-points") },
      };
    }
    const f = d.field || {};
    const xyz = [getInt("source-x"), getInt("source-y"), getInt("source-z")];
    const source = $("field-source").value;
    return {
      board_id: b.id,
      mode: "field",
      cell_mm: getNum("field-cell-mm"),
      cpml_cells: getInt("field-cpml"),
      board_margin_cells: getInt("field-margin"),
      steps: getInt("field-steps"),
      warmup: f.warmup ?? 16,
      frequency_ghz: getNum("field-f0"),
      tau_steps: getNum("field-tau"),
      width: getInt("field-width"),
      height: getInt("field-height"),
      slice_z: getInt("field-slice-z"),
      source,
      source_cell: xyz,
      port_cell: xyz,
      fps: getInt("field-fps"),
      clip_seconds: getNum("field-clip"),
    };
  }

  function validateSpec(spec) {
    if (state.mode === "sparam" && !spec.ports.length) {
      throw new Error("Add at least one test port before running an S-parameter sweep.");
    }
    for (const [k, v] of Object.entries(spec)) {
      if (typeof v === "number" && !Number.isFinite(v)) throw new Error(`Invalid numeric value for ${k}`);
    }
    if (spec.mode === "sparam" && spec.cell_mm <= 0) throw new Error("Cell size must be positive");
    if (spec.mode === "field" && (spec.width < 64 || spec.height < 64)) throw new Error("Field width/height must be at least 64 px");
  }

  async function startRun(event) {
    event.preventDefault();
    if (state.running || !state.active) return;
    let spec;
    try {
      spec = collectSpec();
      validateSpec(spec);
    } catch (error) {
      toast(error.message);
      return;
    }
    state.running = true;
    $("run-btn").disabled = true;
    $("run-btn").classList.add("running");
    updateModeUI();
    $("empty-state").classList.add("hidden");
    $("sparam-result").classList.add("hidden");
    $("field-result").classList.add("hidden");
    $("files-row").innerHTML = "";
    const badge = $("result-status");
    badge.className = "status-badge running";
    badge.textContent = "Running";
    $("log-view").textContent = "Launching copperwave.exe …";
    $("log-meta").textContent = "starting";
    try {
      const job = await api("/api/jobs", { method: "POST", body: JSON.stringify(spec) });
      state.jobId = job.id;
      pollJob(job);
    } catch (error) {
      finishRun();
      toast(error.message);
    }
  }

  async function pollJob(initial) {
    clearTimeout(state.pollTimer);
    let job = initial;
    if (job.status === "running") {
      try {
        job = await api(`/api/jobs/${job.id}`);
      } catch (error) {
        finishRun();
        const badge = $("result-status");
        badge.className = "status-badge error";
        badge.textContent = "ERROR";
        toast(error.message);
        return;
      }
    }
    renderLog(job.log || []);
    if (job.status === "running") {
      $("log-meta").textContent = `running · ${fmt(job.elapsed_s, 1)} s`;
      state.pollTimer = setTimeout(() => pollJob(job), 220);
      return;
    }
    finishRun();
    $("log-meta").textContent = `${job.status} · ${fmt(job.elapsed_s, 2)} s · exit ${job.exit_code}`;
    renderResult(job);
  }

  function finishRun() {
    state.running = false;
    $("run-btn").disabled = false;
    $("run-btn").classList.remove("running");
    updateModeUI();
  }

  async function openCustomBoard() {
    const path = $("custom-path").value.trim();
    if (!path) {
      toast("Enter a local .kicad_pcb path first.");
      return;
    }
    try {
      const board = await api("/api/boards/open", { method: "POST", body: JSON.stringify({ path }) });
      state.boards.push(board);
      renderBoardList();
      selectBoard(board.id);
    } catch (error) {
      toast(error.message);
    }
  }

  async function init() {
    for (const btn of document.querySelectorAll(".mode-switch button")) {
      btn.addEventListener("click", () => {
        if (state.running) return;
        state.mode = btn.dataset.mode;
        updateModeUI();
      });
    }
    $("run-form").addEventListener("submit", startRun);
    $("reset-btn").addEventListener("click", applyDefaults);
    $("add-port").addEventListener("click", addPort);
    $("open-board").addEventListener("click", openCustomBoard);
    $("field-source").addEventListener("change", updateSourceLabels);
    try {
      const data = await api("/api/boards");
      state.boards = data.boards || [];
      if (!state.boards.length) throw new Error("No boards returned by server");
      renderBoardList();
      selectBoard(state.boards[0].id);
    } catch (error) {
      toast(`Failed to load board library: ${error.message}`);
    }
  }

  document.addEventListener("DOMContentLoaded", init);
})();
