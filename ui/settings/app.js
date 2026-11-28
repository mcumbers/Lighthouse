// Lighthouse settings UI. Served by the daemon (lighthoused) on http://127.0.0.1:4747/ and
// talks to its API on the same origin:
//
//   GET /api/status     device, page, skipped bindings, config path
//   GET /api/actions    module manifests: every action, where it fits, and its settings form
//   GET /api/config     the bindings config (version 3: columns + global buttons, alt layers)
//   PUT /api/view       scroll the device: { offset }
//   PUT /api/config     save and apply; returns { problems }
//   GET /api/frame.jpg  the latest screen image
//   GET /api/plugins    plugins: settings forms, saved values, which secrets are set, state
//   PUT /api/plugins/:id/settings   save a plugin's settings (restarts it)
//   POST /api/options   a dynamic select's choices, from its plugin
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
    offset: 0, // leftmost visible column (follows the device)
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
    state.offset = status.offset || 0;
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

  const WINDOW = 4;
  const GLOBAL = ["mix", "page_left", "page_right"];
  const columns = () => (state.config.columns ??= []);
  const maxOffset = () => Math.max(1, Math.ceil(columns().length / WINDOW)) * WINDOW - WINDOW;

  /** Column index shown in a slot: dial3/mute3 -> offset + 2. Null for global controls. */
  function columnIndex(control) {
    const m = /^(dial|mute)(\d)$/.exec(control);
    return m ? state.offset + Number(m[2]) - 1 : null;
  }

  /** The config object holding a control's bindings (created on demand when `create`). */
  function home(control, create = false) {
    const i = columnIndex(control);
    if (i === null) {
      const g = (state.config.global ??= {});
      if (create) g[control] ??= {};
      return g[control];
    }
    if (create) while (columns().length <= i) columns().push({});
    const col = columns()[i];
    if (!col) return undefined;
    const part = control.startsWith("dial") ? "dial" : "button";
    if (create) col[part] ??= {};
    return col[part];
  }

  /** The control's config in the current layer (may be undefined). */
  function controlCfg(control, layer = state.layer) {
    const base = home(control);
    return layer === "alt" ? base?.alt : base;
  }

  function effective(control, layer = state.layer) {
    return { cfg: controlCfg(control, layer), inherited: false };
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
    const controls = [...Object.values(state.config.global || {}), ...columns().flatMap((c) => [c.dial, c.button])];
    return controls.some((c) => isAltButton(c));
  }

  const emptyControl = (c) => !c.label && !c.knob && !c.turn && !c.press && !c.alt;

  /** Remove empty objects so the saved config stays tidy (empty columns are kept). */
  function tidy(control) {
    const c = home(control);
    if (!c) return;
    if (c.alt && emptyControl(c.alt)) delete c.alt;
    if (!emptyControl(c)) return;
    const i = columnIndex(control);
    if (i === null) delete state.config.global[control];
    else delete columns()[i][control.startsWith("dial") ? "dial" : "button"];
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

  // ---------- columns: navigation and the column strip ----------

  /** Scroll the editor and the device to `offset` (clamped). */
  async function scrollTo(offset) {
    const next = Math.max(0, Math.min(offset, maxOffset()));
    state.offset = next;
    renderAll();
    if (state.online) {
      try {
        await api("/api/view", { method: "PUT", body: JSON.stringify({ offset: next }) });
      } catch {
        /* offline: the status poll will notice */
      }
    }
  }

  function renderTabs() {
    if (!state.config) return;
    const n = columns().length;
    const first = n ? state.offset + 1 : 0;
    const last = Math.min(state.offset + WINDOW, n);
    $("#nav-text").textContent = n ? `Columns ${first}–${Math.max(first, last)} of ${n}` : "No columns yet";
    $("#nav-page-prev").disabled = $("#nav-col-prev").disabled = state.offset === 0;
    $("#nav-page-next").disabled = $("#nav-col-next").disabled = state.offset >= maxOffset();

    const strip = $("#column-strip");
    strip.innerHTML = "";
    const slots = el("div", { class: "slots" });
    for (let s = 0; s < WINDOW; s++) {
      const i = state.offset + s;
      const col = columns()[i];
      if (col) {
        slots.append(
          el("button", { type: "button", class: "slot-head", title: "Edit column", onclick: () => openColumn(i) },
            el("span", { class: "slot-name", textContent: `Column ${i + 1}` }),
            el("span", { class: "slot-group", textContent: col.group || "" })),
        );
      } else {
        slots.append(el("button", { type: "button", class: "slot-head empty", textContent: "+ Add column", onclick: () => addColumn() }));
      }
    }
    strip.append(slots, el("span", { class: "spacer-cell" }));

    document.querySelectorAll(".layer").forEach((b) => {
      const on = b.dataset.layer === state.layer;
      b.classList.toggle("active", on);
      b.setAttribute("aria-checked", String(on));
    });
    $("#hint").textContent =
      state.layer === "alt"
        ? altBoundAnywhere()
          ? "Alternate actions: used while a button bound to “Alternate (hold)” is held."
          : "Alternate actions. To use them, bind “Alternate (hold)” to a button in the Normal layer."
        : "Click a knob or button to choose what it does. Mix and the page buttons are the same in every column.";
    document.body.classList.toggle("alt-layer", state.layer === "alt");
  }

  function addColumn() {
    columns().push({});
    scrollTo(Math.floor((columns().length - 1) / WINDOW) * WINDOW);
  }

  // Column editor: group, move, insert, delete.
  const columnDialog = $("#column-dialog");

  function openColumn(i) {
    columnDialog.dataset.index = String(i);
    $("#column-title").textContent = `Column ${i + 1}`;
    $("#column-group").value = columns()[i].group || "";
    const groups = [...new Set(columns().map((c) => c.group).filter(Boolean))];
    $("#group-names").replaceChildren(...groups.map((g) => el("option", { value: g })));
    $("#column-move-left").disabled = i === 0;
    $("#column-move-right").disabled = i >= columns().length - 1;
    columnDialog.showModal();
  }

  function columnChange(fn) {
    const i = Number(columnDialog.dataset.index);
    const next = fn(i);
    columnDialog.close();
    if (next !== undefined && (next < state.offset || next >= state.offset + WINDOW)) {
      scrollTo(Math.max(0, next - (next % WINDOW)));
    } else {
      renderAll();
    }
  }

  $("#column-group").addEventListener("input", () => {
    const col = columns()[Number(columnDialog.dataset.index)];
    const g = $("#column-group").value.trim();
    if (g) col.group = g;
    else delete col.group;
    renderAll();
  });
  $("#column-move-left").addEventListener("click", () =>
    columnChange((i) => {
      const c = columns();
      [c[i - 1], c[i]] = [c[i], c[i - 1]];
      return i - 1;
    }),
  );
  $("#column-move-right").addEventListener("click", () =>
    columnChange((i) => {
      const c = columns();
      [c[i + 1], c[i]] = [c[i], c[i + 1]];
      return i + 1;
    }),
  );
  $("#column-insert-before").addEventListener("click", () =>
    columnChange((i) => {
      columns().splice(i, 0, { ...(columns()[i].group ? { group: columns()[i].group } : {}) });
      return i;
    }),
  );
  $("#column-insert-after").addEventListener("click", () =>
    columnChange((i) => {
      columns().splice(i + 1, 0, { ...(columns()[i].group ? { group: columns()[i].group } : {}) });
      return i + 1;
    }),
  );
  $("#column-delete").addEventListener("click", () => {
    const i = Number(columnDialog.dataset.index);
    if (!confirm(`Delete column ${i + 1} and its bindings?`)) return;
    columnChange(() => {
      columns().splice(i, 1);
      state.offset = Math.min(state.offset, maxOffset());
      return undefined;
    });
    scrollTo(state.offset);
  });
  $("#column-close").addEventListener("click", () => columnDialog.close());
  columnDialog.addEventListener("click", (e) => {
    if (e.target === columnDialog) columnDialog.close();
  });

  $("#nav-page-prev").addEventListener("click", () => scrollTo(state.offset - WINDOW));
  $("#nav-page-next").addEventListener("click", () => scrollTo(state.offset + WINDOW));
  $("#nav-col-prev").addEventListener("click", () => scrollTo(state.offset - 1));
  $("#nav-col-next").addEventListener("click", () => scrollTo(state.offset + 1));
  $("#add-column").addEventListener("click", addColumn);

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
    // "c4.button.alt.press" -> "Column 5 · button · alternate press"; "g.mix.press" -> "Mix · press"
    const [scope, control, ...rest] = id.split(".");
    const slot = rest.join(" ").replace("alt", "alternate");
    if (scope === "g") return `${controlById[control]?.name || control} · ${slot}`;
    const i = Number(scope.slice(1));
    const group = columns()[i]?.group;
    return `Column ${i + 1}${group ? ` (${group})` : ""} · ${control === "dial" ? "knob" : "button"} · ${slot}`;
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
    const i = columnIndex(control);

    $("#editor-kind").textContent = `${c.kind === "knob" ? "Knob" : "Button"}${state.layer === "alt" ? " · alternate" : ""}`;
    $("#editor-title").textContent =
      i === null ? c.name : `Column ${i + 1}${columns()[i]?.group ? ` · ${columns()[i].group}` : ""} · ${c.kind === "knob" ? "knob" : "button"}`;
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
    const moduleNote = el("p", { class: "module-note" });
    const showModule = () => {
      const m = state.status?.modules?.[select.value.split(".")[0]];
      moduleNote.hidden = !m || m.connected;
      if (m) moduleNote.textContent = `${action(select.value)?.module.name}: ${m.message || "not connected"}`;
    };
    sec.append(moduleNote);
    showModule();
    const fields = el("div", { class: "field-row" });
    sec.append(fields);
    let settings = structuredClone(binding?.settings || {});
    select.addEventListener("change", () => {
      settings = {};
      showModule();
      renderFields(fields, select.value, settings);
    });
    renderFields(fields, select.value, settings);
    return sec;
  }

  /** Draw a settings form: an action's (by `fullId`), or `fieldList` (a plugin's own). */
  function renderFields(host, fullId, settings, fieldList) {
    host.innerHTML = "";
    const fields = fieldList || action(fullId)?.action.settings || [];
    for (const f of fields) {
      const wrap = el("label", { class: "field", dataset: { key: f.key } }, el("span", { textContent: f.label || f.key }));
      const value = settings[f.key];
      let input;
      switch (f.type) {
        case "select":
          input = el("select");
          if (f.options === "dynamic") {
            // The plugin supplies the choices (e.g. OBS's scenes), asked for when shown.
            const note = el("small", { class: "field-note" });
            const reload = el("button", { type: "button", class: "ghost small", textContent: "Reload", title: "Ask again" });
            wrap.append(el("span", { class: "dynamic-row" }, input, reload), note);
            loadDynamic(input, note, reload, fullId, f, value ?? f.default ?? "", () => readFields(host));
            break;
          }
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
          // Text fields can suggest values (e.g. MIDI ports found at startup) but accept anything.
          if (Array.isArray(f.suggestions) && f.suggestions.length) {
            const listId = `suggest-${f.key}-${Math.random().toString(36).slice(2, 8)}`;
            input.setAttribute("list", listId);
            wrap.append(el("datalist", { id: listId }, ...f.suggestions.map((v) => el("option", { value: v }))));
          }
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

  /** Fill a dynamic select with its plugin's choices, keeping the current value. */
  function loadDynamic(select, note, reload, fullId, f, current, getSettings) {
    const dot = fullId.indexOf(".");
    const fill = (items, error) => {
      select.innerHTML = "";
      select.append(el("option", { value: "", textContent: "Choose…" }));
      const seen = new Set();
      for (const it of items) {
        const o = typeof it === "string" ? { value: it, label: it } : it;
        seen.add(o.value);
        select.append(el("option", { value: o.value, textContent: o.label }));
      }
      if (current && !seen.has(current)) {
        select.append(el("option", { value: current, textContent: error ? current : `${current} (not found)` }));
      }
      select.value = current;
      note.textContent = error ? `Couldn't get the choices: ${error}` : items.length ? "" : "Nothing to choose from.";
    };
    const load = async () => {
      current = select.value || current;
      select.disabled = reload.disabled = true;
      note.textContent = "Loading…";
      try {
        const body = { module: fullId.slice(0, dot), action: fullId.slice(dot + 1), field: f.key, settings: getSettings() };
        fill(await api("/api/options", { method: "POST", body: JSON.stringify(body) }), null);
      } catch (e) {
        fill([], e.message);
      }
      select.disabled = reload.disabled = false;
    };
    reload.addEventListener("click", load);
    fill([], null);
    load();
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
    const base = home(control, true);
    if (state.layer === "alt") {
      if (Object.keys(value).length) base.alt = value;
      else delete base.alt;
    } else {
      const alt = base.alt;
      for (const k of Object.keys(base)) delete base[k];
      Object.assign(base, value, alt ? { alt } : {});
    }
    tidy(control);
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
      if (state.config && status.offset !== state.offset && !editor.open) {
        state.offset = status.offset;
        renderTabs();
        renderDevice();
        renderList();
      }
      if (wasOffline && !isDirty()) {
        await loadAll();
      } else {
        renderStatus();
        renderProblems();
      }
      refreshPluginStates();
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
    scrollTo(state.offset);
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

  // ---------- plugins ----------

  const pluginsDialog = $("#plugins-dialog");

  function stateText(st) {
    if (!st) return { cls: "", text: "Unknown" };
    if (!st.running) return { cls: "down", text: st.message || "Not running" };
    if (st.connected) return { cls: "connected", text: st.message || "Connected" };
    return { cls: "", text: st.message || "Running, not connected" };
  }

  function drawState(node, st) {
    const { cls, text } = stateText(st);
    node.className = `plugin-state ${cls}`;
    node.lastChild.textContent = text;
  }

  function pluginCard(p) {
    const stateNode = el("span", { class: "plugin-state" }, el("span", { class: "dot", "aria-hidden": "true" }), el("span"));
    drawState(stateNode, p.state);
    const card = el(
      "section",
      { class: "plugin-card", dataset: { plugin: p.id } },
      el("div", { class: "plugin-head" }, el("h3", { textContent: p.name }), el("span", { class: "version", textContent: p.version ? `v${p.version}` : "" })),
      stateNode,
    );
    const fields = el("div", { class: "field-row" });
    if (p.settings.length) {
      renderFields(fields, `${p.id}.`, p.values || {}, p.settings);
      // Secrets are never sent back: say whether one is stored, and offer to forget it.
      fields.querySelectorAll('input[data-type="secret"]').forEach((input) => {
        const stored = p.secrets?.[input.dataset.key];
        if (!stored) return;
        input.placeholder = "Saved · type to replace";
        const forget = el("button", {
          type: "button", class: "ghost small", textContent: "Forget",
          onclick: () => {
            input.value = "";
            input.dataset.clear = "1";
            input.placeholder = "Will be forgotten when you save";
          },
        });
        input.addEventListener("input", () => delete input.dataset.clear);
        input.after(forget);
      });
      card.append(fields);
    } else {
      card.append(el("p", { class: "section-note", textContent: "No settings." }));
    }
    const save = el("button", { type: "button", class: "primary small", textContent: "Save and restart" });
    save.addEventListener("click", async () => {
      const values = readFields(fields);
      fields.querySelectorAll('input[data-type="secret"]').forEach((i) => {
        if (i.dataset.clear) values[i.dataset.key] = null;
      });
      save.disabled = true;
      try {
        await api(`/api/plugins/${encodeURIComponent(p.id)}/settings`, { method: "PUT", body: JSON.stringify({ values }) });
        toast(`${p.name}: saved; restarting it.`);
        await drawPlugins();
      } catch (e) {
        toast(`Couldn't save ${p.name}'s settings: ${e.message}`, true);
        save.disabled = false;
      }
    });
    if (p.folder) card.append(el("p", { class: "footnote", textContent: p.folder }));
    card.append(el("div", { class: "plugin-foot" }, el("span", { class: "spacer" }), save));
    return card;
  }

  async function drawPlugins() {
    const body = $("#plugins-body");
    let data;
    try {
      data = await api("/api/plugins");
    } catch (e) {
      body.replaceChildren(el("p", { class: "section-note", textContent: `Couldn't load the plugins: ${e.message}` }));
      return;
    }
    body.replaceChildren();
    if (!data.plugins.length) body.append(el("p", { class: "section-note", textContent: "No plugins are installed." }));
    for (const p of data.plugins) body.append(pluginCard(p));
    if (data.problems.length) {
      body.append(el("div", { class: "problems" }, el("h3", { textContent: "Couldn't load" }), el("ul", {}, ...data.problems.map((t) => el("li", { textContent: t })))));
    }
    body.append(
      el("p", {
        class: "footnote",
        textContent: `A plugin is a folder with a plugin.json, found in: ${data.folders.join(" · ")}. Restart Lighthouse after adding one. Passwords are kept in your system's keychain, not in the config file.`,
      }),
    );
  }

  /** Keep the open dialog's state lines current (called from the status poll). */
  function refreshPluginStates() {
    if (!pluginsDialog.open) return;
    for (const card of pluginsDialog.querySelectorAll(".plugin-card")) {
      drawState(card.querySelector(".plugin-state"), state.status?.modules?.[card.dataset.plugin]);
    }
  }

  $("#open-plugins").addEventListener("click", () => {
    $("#plugins-body").replaceChildren(el("p", { class: "section-note", textContent: "Loading…" }));
    pluginsDialog.showModal();
    drawPlugins();
  });
  pluginsDialog.addEventListener("click", (e) => {
    if (e.target === pluginsDialog) pluginsDialog.close();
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
