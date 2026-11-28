// Lighthouse settings UI. Served by the daemon (lighthoused) on http://127.0.0.1:4747/ and
// talks to its API on the same origin:
//
//   GET /api/status     device, page, skipped bindings, config path
//   GET /api/actions    module manifests: every action, where it fits, and its settings form
//   GET /api/config     the bindings config (version 2: global + pages, alt layers)
//   PUT /api/config     save and apply; returns { problems }
//   GET /api/frame.jpg  the latest screen image
//
// Edits happen on a working copy of the config; Save sends it to the daemon, which applies it
// immediately. See docs/actions-design.md for the config format.

(() => {
  "use strict";

  const $ = (sel, root = document) => root.querySelector(sel);
  const el = (tag, props = {}, ...children) => {
    const e = document.createElement(tag);
    for (const [k, v] of Object.entries(props)) {
      if (k === "class") e.className = v;
      else if (k === "dataset") Object.assign(e.dataset, v);
      else if (k.startsWith("on") && typeof v === "function") e.addEventListener(k.slice(2), v);
      else if (k in e && !k.includes("-")) e[k] = v;
      else e.setAttribute(k, v);
    }
    for (const c of children) if (c != null) e.append(c);
    return e;
  };

  const CONTROLS = [
    { id: "dial1", kind: "knob", name: "Knob 1" },
    { id: "dial2", kind: "knob", name: "Knob 2" },
    { id: "dial3", kind: "knob", name: "Knob 3" },
    { id: "dial4", kind: "knob", name: "Knob 4" },
    { id: "mute1", kind: "button", name: "Button 1" },
    { id: "mute2", kind: "button", name: "Button 2" },
    { id: "mute3", kind: "button", name: "Button 3" },
    { id: "mute4", kind: "button", name: "Button 4" },
    { id: "mix", kind: "button", name: "Mix" },
    { id: "page_left", kind: "button", name: "Page left" },
    { id: "page_right", kind: "button", name: "Page right" },
  ];
  const controlById = Object.fromEntries(CONTROLS.map((c) => [c.id, c]));
  const KNOB_COLOURS = ["#00c8ff", "#78ff78", "#ffc800", "#ff50a0"];

  // Manifest slot names for each config key.
  const SLOT = { knob: "knob", turn: "knob_turn", knobPress: "knob_press", button: "button" };

  const state = {
    manifests: [], // from /api/actions
    config: null, // working copy
    saved: "", // JSON of the config the daemon has
    status: null,
    online: false,
    scope: 0, // "global" or a page index
    layer: "normal", // "normal" or "alt"
    editing: null, // control id open in the editor
  };

  const isDirty = () => !!state.config && JSON.stringify(state.config) !== state.saved;

  // ---------- API ----------

  async function api(path, options = {}) {
    const res = await fetch(path, {
      ...options,
      headers: { "Content-Type": "application/json", ...(options.headers || {}) },
    });
    const body = res.headers.get("content-type")?.includes("json") ? await res.json() : null;
    if (!res.ok) throw new Error(body?.error || `${res.status} ${res.statusText}`);
    return body;
  }

  async function loadAll() {
    const [manifests, config, status] = await Promise.all([api("/api/actions"), api("/api/config"), api("/api/status")]);
    state.manifests = manifests;
    state.config = config;
    state.saved = JSON.stringify(config);
    state.status = status;
    if (typeof state.scope === "number" && state.scope >= config.pages.length) state.scope = 0;
    setOnline(true);
    renderAll();
  }

  async function save() {
    $("#save").disabled = true;
    try {
      const result = await api("/api/config", { method: "PUT", body: JSON.stringify(state.config) });
      state.saved = JSON.stringify(state.config);
      state.status = await api("/api/status");
      toast(result.problems.length ? `Saved, but ${result.problems.length} binding(s) were skipped.` : "Saved and applied.");
    } catch (e) {
      toast(`Couldn't save: ${e.message}`, true);
    }
    renderAll();
  }

  // ---------- manifests ----------

  function action(fullId) {
    if (!fullId) return null;
    const dot = fullId.indexOf(".");
    const m = state.manifests.find((x) => x.id === fullId.slice(0, dot));
    const a = m?.actions.find((x) => x.id === fullId.slice(dot + 1));
    return a ? { module: m, action: a } : null;
  }

  function actionsFor(slot) {
    return state.manifests
      .map((m) => ({ module: m, actions: m.actions.filter((a) => a.controls.includes(slot)) }))
      .filter((g) => g.actions.length);
  }

  // ---------- config helpers ----------

  function section(scope) {
    if (scope === "global") return (state.config.global ??= {});
    return (state.config.pages[scope].controls ??= {});
  }

  /** The control's own config in the current scope and layer (may be undefined). */
  function controlCfg(control, scope = state.scope, layer = state.layer) {
    const base = section(scope)[control];
    return layer === "alt" ? base?.alt : base;
  }

  /** What applies on the current page: the page's own entry, else the All pages one. */
  function effective(control, layer = state.layer) {
    if (state.scope === "global") return { cfg: controlCfg(control, "global", layer), inherited: false };
    const own = section(state.scope)[control];
    if (own) return { cfg: layer === "alt" ? own.alt : own, inherited: false };
    const g = state.config.global?.[control];
    return { cfg: layer === "alt" ? g?.alt : g, inherited: !!g };
  }

  function bindings(cfg, control) {
    if (!cfg) return [];
    const knob = controlById[control].kind === "knob";
    const out = [];
    if (knob && cfg.knob) out.push(["Whole knob", cfg.knob]);
    if (knob && cfg.turn) out.push(["Turn", cfg.turn]);
    if (cfg.press) out.push(["Press", cfg.press]);
    return out;
  }

  const isBound = (cfg, control) => bindings(cfg, control).length > 0;
  const isAltButton = (cfg) => cfg?.press?.action === "lighthouse.alt" || cfg?.knob?.action === "lighthouse.alt";

  function altBoundAnywhere() {
    const sections = [state.config.global || {}, ...state.config.pages.map((p) => p.controls || {})];
    return sections.some((s) => Object.values(s).some((c) => isAltButton(c)));
  }

  /** Remove empty objects so the saved config stays tidy. */
  function tidy(control, scope) {
    const sec = section(scope);
    const c = sec[control];
    if (!c) return;
    if (c.alt && !c.alt.label && !c.alt.knob && !c.alt.turn && !c.alt.press) delete c.alt;
    if (!c.label && !c.knob && !c.turn && !c.press && !c.alt) delete sec[control];
  }

  /** "Volume · Specific application", using a select option's label where possible. */
  function summary(binding) {
    const found = action(binding.action);
    if (!found) return `Unknown action ${binding.action}`;
    const a = found.action;
    for (const field of a.settings || []) {
      const v = binding.settings?.[field.key];
      if (v === undefined || v === "" || typeof v === "boolean" || field.type === "colour" || field.type === "secret") continue;
      const opt = Array.isArray(field.options) ? field.options.find((o) => o.value === v) : null;
      return `${a.name} · ${opt ? opt.label : String(v)}`;
    }
    return a.name;
  }

  // ---------- rendering ----------

  function renderAll() {
    renderStatus();
    renderTabs();
    renderDevice();
    renderList();
    renderProblems();
    const dirty = isDirty();
    $("#save").disabled = !dirty || !state.online;
    $("#revert").disabled = !dirty || !state.online;
    $("#dirty-note").hidden = !dirty;
    $("#config-path").textContent = state.status?.config_path ? `Saved to ${state.status.config_path}` : "";
  }

  function renderStatus() {
    const box = $("#device-status");
    const text = $("#device-status-text");
    const d = state.status?.device;
    box.classList.toggle("connected", state.online && !!d && !d.preview_only);
    box.classList.toggle("preview", state.online && !!d?.preview_only);
    if (!state.online) text.textContent = "Lighthouse isn't running";
    else if (!d) text.textContent = "Waiting for the Mix Create…";
    else if (d.preview_only) text.textContent = "Preview only (no device)";
    else text.textContent = `${d.name} connected · firmware ${d.firmware}`;
  }

  function renderTabs() {
    const host = $("#page-tabs");
    host.innerHTML = "";
    if (!state.config) return;
    const tab = (label, scope, title) =>
      el("button", {
        type: "button",
        role: "tab",
        class: "tab" + (state.scope === scope ? " active" : "") + (scope === "global" ? " global" : ""),
        "aria-selected": String(state.scope === scope),
        "aria-label": label,
        textContent: label,
        title,
        onclick: () => {
          state.scope = scope;
          renderAll();
        },
      });
    host.append(tab("All pages", "global", "Bindings that apply on every page unless a page sets its own"));
    state.config.pages.forEach((p, i) => {
      const t = tab(p.name || `Page ${i + 1}`, i, "Double-click to rename");
      t.addEventListener("dblclick", () => renamePage(i));
      host.append(t);
    });
    host.append(el("button", { type: "button", class: "tab add", textContent: "+", title: "Add a page", "aria-label": "Add a page", onclick: addPage }));
    if (typeof state.scope === "number") {
      host.append(
        el("span", { class: "tab-actions" },
          el("button", { type: "button", class: "ghost small", textContent: "Rename", onclick: () => renamePage(state.scope) }),
          el("button", { type: "button", class: "ghost small", textContent: "◀", title: "Move page left", "aria-label": "Move page left", onclick: () => movePage(-1) }),
          el("button", { type: "button", class: "ghost small", textContent: "▶", title: "Move page right", "aria-label": "Move page right", onclick: () => movePage(1) }),
          el("button", { type: "button", class: "ghost small danger", textContent: "Delete", onclick: deletePage }),
        ),
      );
    }

    document.querySelectorAll(".layer").forEach((b) => {
      const on = b.dataset.layer === state.layer;
      b.classList.toggle("active", on);
      b.setAttribute("aria-checked", String(on));
    });
    const where = state.scope === "global" ? "every page" : `“${state.config.pages[state.scope].name || "this page"}”`;
    $("#hint").textContent =
      state.layer === "alt"
        ? altBoundAnywhere()
          ? `Alternate actions on ${where}: used while a button bound to “Alternate (hold)” is held.`
          : `Alternate actions on ${where}. To use them, bind “Alternate (hold)” to a button in the Normal layer.`
        : `Click a knob or button to choose what it does on ${where}.`;
    document.body.classList.toggle("alt-layer", state.layer === "alt");
  }

  function addPage() {
    state.config.pages.push({ name: `Page ${state.config.pages.length + 1}`, controls: {} });
    state.scope = state.config.pages.length - 1;
    renderAll();
  }

  function renamePage(i) {
    const name = prompt("Page name", state.config.pages[i].name || "");
    if (name === null) return;
    state.config.pages[i].name = name.trim();
    renderAll();
  }

  function movePage(dir) {
    const i = state.scope;
    const j = i + dir;
    if (j < 0 || j >= state.config.pages.length) return;
    const pages = state.config.pages;
    [pages[i], pages[j]] = [pages[j], pages[i]];
    state.scope = j;
    renderAll();
  }

  function deletePage() {
    if (state.config.pages.length <= 1) return toast("A config needs at least one page.", true);
    const p = state.config.pages[state.scope];
    if (!confirm(`Delete the page “${p.name || "untitled"}” and its bindings?`)) return;
    state.config.pages.splice(state.scope, 1);
    state.scope = Math.max(0, state.scope - 1);
    renderAll();
  }

  function buildChannels() {
    const host = $("#channels");
    host.innerHTML = "";
    for (let i = 1; i <= 4; i++) {
      host.append(
        el("div", { class: "channel" },
          el("button", { type: "button", class: "hw knob", dataset: { control: `dial${i}` }, "aria-label": `Knob ${i}`, style: `--ring:${KNOB_COLOURS[i - 1]}` },
            el("span", { class: "ring" }), el("span", { class: "indicator" })),
          el("button", { type: "button", class: "hw hw-button mute", dataset: { control: `mute${i}` }, "aria-label": `Button ${i}` },
            el("span", { class: "slit" }), el("span", { class: "tag" })),
        ),
      );
    }
    for (const b of document.querySelectorAll(".side-cluster .hw")) b.append(el("span", { class: "tag" }));
  }

  function renderDevice() {
    if (!state.config) return;
    document.querySelectorAll("#device [data-control]").forEach((node) => {
      const id = node.dataset.control;
      const { cfg, inherited } = effective(id);
      const normal = effective(id, "normal").cfg;
      node.classList.toggle("mapped", isBound(cfg, id));
      node.classList.toggle("inherited", inherited && isBound(cfg, id));
      node.classList.toggle("selected", id === state.editing);
      const tag = node.querySelector(".tag");
      if (tag) tag.textContent = isAltButton(normal) ? "ALT" : "";
      const label = cfg?.label || bindings(cfg, id).map(([, b]) => summary(b)).join(", ") || "Not mapped";
      node.title = `${controlById[id].name}: ${label}`;
    });
  }

  function renderList() {
    const list = $("#mapping-list");
    list.innerHTML = "";
    if (!state.config) return;
    $("#panel-title").textContent = state.layer === "alt" ? "Alternate actions" : "Mappings";
    for (const control of CONTROLS) {
      const { cfg, inherited } = effective(control.id);
      const rows = bindings(cfg, control.id);
      const detail = el("span", { class: "m-detail" });
      if (cfg?.label) detail.append(el("div", { class: "m-label", textContent: `“${cfg.label}”` }));
      for (const [slot, b] of rows) {
        const row = el("div", { class: "set" });
        if (control.kind === "knob") row.append(el("span", { class: "m-trigger", textContent: slot }));
        row.append(document.createTextNode(summary(b)));
        detail.append(row);
      }
      if (!rows.length) detail.append(el("div", { textContent: state.layer === "alt" ? "No alternate" : "Not mapped" }));
      if (inherited && rows.length) detail.append(el("div", { class: "m-inherited", textContent: "From All pages" }));
      const spoken = `${control.name}: ${rows.map(([s, b]) => `${s} ${summary(b)}`).join("; ") || "not mapped"}`;
      list.append(
        el("li", {},
          el("button", { type: "button", dataset: { control: control.id }, "aria-label": spoken },
            el("span", { class: "m-name", textContent: control.name }), detail)),
      );
    }
  }

  function describeBindingId(id) {
    // "0.mute1.alt.press" -> "Desk · Button 1 · alternate press"
    const [scope, control, ...rest] = id.split(".");
    const where = scope === "g" ? "All pages" : state.config?.pages[Number(scope)]?.name || `Page ${Number(scope) + 1}`;
    const slot = rest.join(" ").replace("alt", "alternate");
    return `${where} · ${controlById[control]?.name || control} · ${slot}`;
  }

  function renderProblems() {
    const problems = state.status?.problems || [];
    $("#problems").hidden = !problems.length;
    const list = $("#problem-list");
    list.innerHTML = "";
    for (const p of problems) {
      const [id, ...why] = p.split(": ");
      list.append(el("li", {}, el("b", { textContent: describeBindingId(id) }), document.createTextNode(` — ${why.join(": ")}`)));
    }
  }

  // ---------- editor ----------

  const editor = $("#editor");
  const sectionsHost = $("#editor-sections");

  function openEditor(control) {
    if (!state.config) return;
    state.editing = control;
    const c = controlById[control];
    const { cfg, inherited } = effective(control);
    const own = controlCfg(control);

    $("#editor-kind").textContent = `${c.kind === "knob" ? "Knob" : "Button"}${state.layer === "alt" ? " · alternate" : ""}`;
    $("#editor-title").textContent = c.name;
    const note = $("#editor-inherited");
    note.hidden = !(inherited && !own);
    if (!note.hidden) {
      const what = bindings(cfg, control).map(([, b]) => summary(b)).join(", ");
      note.textContent = `This page currently uses the All pages binding (${what}). Setting it here overrides that on this page only.`;
    }
    const working = structuredClone(own || {});
    $("#editor-label").value = working.label || "";
    $("#knob-mode").hidden = c.kind !== "knob";
    $(`#knob-mode input[value="${working.knob ? "knob" : "separate"}"]`).checked = true;
    editor.dataset.control = control;
    drawSections(working);
    renderDevice();
    editor.showModal();
  }

  function drawSections(working) {
    const c = controlById[editor.dataset.control];
    sectionsHost.innerHTML = "";
    if (c.kind === "knob") {
      if ($('#knob-mode input[value="knob"]').checked) {
        sectionsHost.append(slotSection("knob", "Whole knob", SLOT.knob, working.knob, "Turning, pressing and what the screen shows all come from one action."));
      } else {
        sectionsHost.append(slotSection("turn", "Turn", SLOT.turn, working.turn));
        sectionsHost.append(slotSection("press", "Press", SLOT.knobPress, working.press));
      }
    } else {
      sectionsHost.append(slotSection("press", "Press", SLOT.button, working.press));
    }
    // "Alternate (hold)" can't be an alternate action itself.
    if (state.layer === "alt") sectionsHost.querySelectorAll('option[value="lighthouse.alt"]').forEach((o) => o.remove());
  }

  function slotSection(key, title, slot, binding, note) {
    const sec = el("section", { class: "trigger-section", dataset: { key } }, el("h3", { textContent: title }));
    if (note) sec.append(el("p", { class: "section-note", textContent: note }));
    const select = el("select", { class: "action-select", "aria-label": `${title} action` }, el("option", { value: "", textContent: "Nothing" }));
    for (const group of actionsFor(slot)) {
      const og = el("optgroup", { label: group.module.name });
      for (const a of group.actions) og.append(el("option", { value: `${group.module.id}.${a.id}`, textContent: a.name }));
      select.append(og);
    }
    select.value = binding?.action && action(binding.action) ? binding.action : "";
    sec.append(el("label", { class: "field" }, el("span", { textContent: "Action" }), select));
    const fields = el("div", { class: "field-row" });
    sec.append(fields);
    let settings = structuredClone(binding?.settings || {});
    select.addEventListener("change", () => {
      settings = {};
      renderFields(fields, select.value, settings);
    });
    renderFields(fields, select.value, settings);
    return sec;
  }

  function renderFields(host, fullId, settings) {
    host.innerHTML = "";
    const fields = action(fullId)?.action.settings || [];
    for (const f of fields) {
      const wrap = el("label", { class: "field", dataset: { key: f.key } }, el("span", { textContent: f.label || f.key }));
      const value = settings[f.key];
      let input;
      switch (f.type) {
        case "select":
          input = el("select");
          for (const o of f.options || []) input.append(el("option", { value: o.value, textContent: o.label }));
          input.value = value ?? f.default ?? f.options?.[0]?.value ?? "";
          wrap.append(input);
          break;
        case "checkbox":
          input = el("input", { type: "checkbox" });
          input.checked = value ?? f.default ?? false;
          wrap.classList.add("check");
          wrap.append(input);
          break;
        case "colour": {
          input = el("input", { type: "color" });
          input.value = value ?? f.default ?? "#000000";
          input.dataset.set = value !== undefined ? "1" : "";
          input.addEventListener("input", () => (input.dataset.set = "1"));
          const reset = el("button", {
            type: "button", class: "ghost small", textContent: "Default", title: "Use the action's default colour",
            onclick: () => {
              input.dataset.set = "";
              input.value = f.default ?? "#000000";
            },
          });
          wrap.append(el("span", { class: "colour-row" }, input, reset));
          break;
        }
        case "number":
          input = el("input", { type: "number" });
          for (const a of ["min", "max", "step"]) if (f[a] !== undefined) input[a] = f[a];
          input.value = value ?? "";
          if (f.default !== undefined) input.placeholder = String(f.default);
          wrap.append(input);
          break;
        case "secret":
          input = el("input", { type: "password", autocomplete: "off" });
          input.value = value ?? "";
          wrap.append(input);
          break;
        default:
          input = el("input", { type: "text" });
          input.value = value ?? "";
          wrap.append(input);
      }
      if (f.placeholder && !input.placeholder && input.type !== "checkbox" && input.type !== "color") input.placeholder = f.placeholder;
      input.dataset.key = f.key;
      input.dataset.type = f.type || "text";
      input.addEventListener("input", () => applyWhen(host, fields));
      input.addEventListener("change", () => applyWhen(host, fields));
      host.append(wrap);
    }
    applyWhen(host, fields);
  }

  /** Show fields only when the field they depend on has a matching value. */
  function applyWhen(host, fields) {
    const values = {};
    host.querySelectorAll("[data-key]:is(input,select)").forEach((i) => (values[i.dataset.key] = i.type === "checkbox" ? i.checked : i.value));
    for (const f of fields) {
      if (!f.when) continue;
      const label = host.querySelector(`label[data-key="${f.key}"]`);
      if (label) label.hidden = !Object.entries(f.when).every(([k, allowed]) => allowed.includes(values[k]));
    }
  }

  function readFields(host) {
    const out = {};
    host.querySelectorAll("[data-key]:is(input,select)").forEach((input) => {
      if (input.closest("label").hidden) return;
      const key = input.dataset.key;
      switch (input.dataset.type) {
        case "checkbox":
          out[key] = input.checked;
          break;
        case "number":
          if (input.value !== "") out[key] = Number(input.value);
          break;
        case "colour":
          if (input.dataset.set) out[key] = input.value;
          break;
        default:
          if (input.value.trim() !== "") out[key] = input.value.trim();
      }
    });
    return out;
  }

  function readEditor() {
    const result = {};
    const label = $("#editor-label").value.trim();
    if (label) result.label = label;
    for (const sec of sectionsHost.querySelectorAll(".trigger-section")) {
      const actionId = sec.querySelector(".action-select").value;
      if (actionId) result[sec.dataset.key] = { action: actionId, settings: readFields(sec.querySelector(".field-row")) };
    }
    return result;
  }

  function commitEditor(value) {
    const control = editor.dataset.control;
    const sec = section(state.scope);
    if (state.layer === "alt") {
      const base = (sec[control] ??= {});
      if (Object.keys(value).length) base.alt = value;
      else delete base.alt;
    } else {
      const alt = sec[control]?.alt;
      sec[control] = { ...value, ...(alt ? { alt } : {}) };
    }
    tidy(control, state.scope);
  }

  $("#knob-mode").addEventListener("change", () => drawSections(readEditor()));
  $("#editor-form").addEventListener("submit", (e) => {
    if (e.submitter && e.submitter.value !== "save") return;
    commitEditor(readEditor());
    renderAll();
  });
  $("#editor-cancel").addEventListener("click", () => editor.close());
  $("#editor-close").addEventListener("click", () => editor.close());
  $("#editor-clear").addEventListener("click", () => {
    commitEditor({});
    editor.close();
    renderAll();
  });
  editor.addEventListener("close", () => {
    state.editing = null;
    renderDevice();
  });
  for (const dlg of [editor, $("#json-view")]) {
    dlg.addEventListener("click", (e) => {
      if (e.target === dlg) dlg.close();
    });
  }

  // ---------- live preview ----------

  let previewBusy = false;
  async function refreshPreview() {
    if (previewBusy || document.hidden || !state.online || !state.status?.device) return;
    previewBusy = true;
    try {
      const res = await fetch(`/api/frame.jpg?t=${Date.now()}`, { cache: "no-store" });
      if (res.ok) {
        const img = $("#live");
        const old = img.src;
        img.src = URL.createObjectURL(await res.blob());
        img.hidden = false;
        $("#screen-empty").hidden = true;
        if (old.startsWith("blob:")) URL.revokeObjectURL(old);
      }
    } catch {
      /* the status poll reports being offline */
    } finally {
      previewBusy = false;
    }
  }

  // ---------- status polling, offline handling, messages ----------

  function setOnline(online) {
    state.online = online;
    $("#offline").hidden = online;
    document.body.classList.toggle("offline-mode", !online);
  }

  async function pollStatus() {
    try {
      const status = await api("/api/status");
      const wasOffline = !state.online;
      state.status = status;
      setOnline(true);
      if (wasOffline && !isDirty()) {
        await loadAll();
      } else {
        renderStatus();
        renderProblems();
      }
      if (!status.device) {
        $("#live").hidden = true;
        $("#screen-empty").hidden = false;
        $("#screen-empty").textContent = "Waiting for the Mix Create…";
      }
    } catch {
      setOnline(false);
      renderAll();
    }
  }

  let toastTimer;
  function toast(message, error = false) {
    let t = $("#toast");
    if (!t) document.body.append((t = el("div", { id: "toast", role: "status" })));
    t.textContent = message;
    t.className = error ? "error show" : "show";
    clearTimeout(toastTimer);
    toastTimer = setTimeout(() => (t.className = ""), 4000);
  }

  // ---------- wiring ----------

  document.addEventListener("click", (e) => {
    const node = e.target.closest("[data-control]");
    if (node && !editor.open && !node.closest("dialog")) openEditor(node.dataset.control);
  });

  document.querySelectorAll(".layer").forEach((b) =>
    b.addEventListener("click", () => {
      state.layer = b.dataset.layer;
      renderAll();
    }),
  );

  $("#save").addEventListener("click", save);
  $("#revert").addEventListener("click", () => {
    state.config = JSON.parse(state.saved);
    if (typeof state.scope === "number" && state.scope >= state.config.pages.length) state.scope = 0;
    renderAll();
  });

  // ---------- device settings ----------

  const DEVICE_DEFAULTS = { brightness: 40, dim_after_secs: 180, off_after_secs: 900, lights_off_with_screen: true, jpeg_quality: 100 };

  /** Select a timer value, adding an option for a custom value from a hand-edited config. */
  function setTimer(select, secs) {
    const value = secs == null ? "" : String(secs);
    if (![...select.options].some((o) => o.value === value)) {
      select.append(el("option", { value, textContent: `${secs} seconds` }));
    }
    select.value = value;
  }
  const timerValue = (select) => (select.value === "" ? null : Number(select.value));
  const deviceDialog = $("#device-settings");

  function drawDevice() {
    const d = { ...DEVICE_DEFAULTS, ...(state.config.device || {}) };
    $("#device-brightness").value = d.brightness;
    $("#brightness-out").textContent = `${d.brightness}%`;
    setTimer($("#device-timeout"), d.dim_after_secs);
    setTimer($("#device-off"), d.off_after_secs);
    $("#device-lights-off").checked = d.lights_off_with_screen;
    $("#device-quality").value = d.jpeg_quality;
    $("#quality-out").textContent = String(d.jpeg_quality);
  }

  function readDevice() {
    state.config.device = {
      brightness: Number($("#device-brightness").value),
      dim_after_secs: timerValue($("#device-timeout")),
      off_after_secs: timerValue($("#device-off")),
      lights_off_with_screen: $("#device-lights-off").checked,
      jpeg_quality: Number($("#device-quality").value),
    };
    drawDevice();
    renderAll();
  }

  $("#open-device").addEventListener("click", () => {
    if (!state.config) return;
    drawDevice();
    deviceDialog.showModal();
  });
  for (const id of ["#device-brightness", "#device-timeout", "#device-off", "#device-lights-off", "#device-quality"]) {
    $(id).addEventListener("input", readDevice);
  }
  $("#device-defaults").addEventListener("click", () => {
    state.config.device = { ...DEVICE_DEFAULTS };
    drawDevice();
    renderAll();
  });
  $("#device-close").addEventListener("click", () => deviceDialog.close());
  deviceDialog.addEventListener("click", (e) => {
    if (e.target === deviceDialog) deviceDialog.close();
  });

  $("#view-json").addEventListener("click", () => {
    $("#json-output").textContent = JSON.stringify(state.config, null, 2);
    $("#json-path").textContent = state.status?.config_path || "Config";
    $("#json-view").showModal();
  });

  window.addEventListener("beforeunload", (e) => {
    if (isDirty()) e.preventDefault();
  });

  buildChannels();
  loadAll().catch(() => {
    setOnline(false);
    renderStatus();
  });
  setInterval(pollStatus, 1500);
  setInterval(refreshPreview, 300);
})();
