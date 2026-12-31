// Lighthouse settings UI. Served by the daemon (lighthoused) on http://127.0.0.1:4747/ and
// talks to its API on the same origin. Every API call carries the session key (header
// X-Lighthouse-Key), which Lighthouse puts in the page address's fragment (#key=...): the
// page keeps it for this tab and takes it out of the address.
//
//   GET /api/status     device, page, skipped bindings, config path
//   GET /api/themes     screen themes (shipped and the user's) and which is in use
//   GET /api/actions    module manifests: every action, where it fits, and its settings form
//   GET /api/cards      card types for the screen: sizes, what they show, settings form
//   GET /api/midi-ports MIDI inputs and outputs, for Mackie Control mode
//   GET /api/config     the bindings config (version 3: columns + global buttons, alt layers)
//   PUT /api/view       scroll the device: { offset }, counting only columns that aren't pinned
//   PUT /api/config     save and apply; returns { problems }
//   GET /api/frame.jpg  the latest screen image
//   GET /api/plugins    plugins: settings forms, saved values, which secrets are set, state
//   PUT /api/plugins/:id/settings   save a plugin's settings (restarts it)
//   POST /api/options   a dynamic select's choices, from its plugin
//   POST /api/update    the app's updater: { action: "check" | "install" } (its state is in the status)
//
// Edits happen on a working copy of the config, which is saved to the daemon half a second
// after the last change; the daemon applies it immediately. The last five saved changes can be
// undone.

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
  // The connected (or last connected) device: a BEACN Mix has only the knobs.
  const isMix = () => state.status?.model === "mix";
  const modelName = () => (isMix() ? "BEACN Mix" : "BEACN Mix Create");
  const presentControls = () => CONTROLS.filter((c) => !isMix() || c.kind === "knob");
  const KNOB_COLOURS = ["#00c8ff", "#78ff78", "#ffc800", "#ff50a0"];

  // Manifest slot names for each config key.
  const SLOT = { knob: "knob", turn: "knob_turn", knobPress: "knob_press", button: "button" };

  const state = {
    manifests: [], // from /api/actions
    config: null, // working copy
    saved: "", // JSON of the config the daemon has
    status: null,
    online: false,
    offset: 0, // how far the columns that aren't pinned are scrolled (follows the device)
    layer: "normal", // "normal" or "alt"
    editing: null, // control id open in the editor
    cardTypes: [], // from /api/cards
    layoutMode: false, // arranging the screen's cards
    selectedCard: null, // { col, k }: column index and position in its cards list
    ports: null, // { inputs, outputs, virtual } from /api/midi-ports
    undo: [], // configs (JSON) before each saved change, newest last
    redo: [], // configs (JSON) undone, newest last
    saving: false, // a save is in flight
    saveError: null, // why the last save failed
    failed: null, // the config (JSON) that failed to save, so it isn't sent again unchanged
  };

  const isDirty = () => !!state.config && JSON.stringify(state.config) !== state.saved;

  // ---------- API ----------

  // The session key: from the address (#key=...) when Lighthouse opens this page, then kept
  // for this tab, so reloading works. A new Lighthouse session needs the new link.
  const KEY_STORE = "lighthouse-key";
  {
    const fromAddress = new URLSearchParams(location.hash.slice(1)).get("key");
    if (fromAddress) {
      sessionStorage.setItem(KEY_STORE, fromAddress);
      history.replaceState(null, "", location.pathname + location.search);
    }
  }
  const keyHeader = () => ({ "X-Lighthouse-Key": sessionStorage.getItem(KEY_STORE) || "" });

  async function api(path, options = {}) {
    const res = await fetch(path, {
      ...options,
      headers: { "Content-Type": "application/json", ...keyHeader(), ...(options.headers || {}) },
    });
    const body = res.headers.get("content-type")?.includes("json") ? await res.json() : null;
    if (res.status === 401) setLocked(true);
    if (!res.ok) throw new Error(body?.error || `${res.status} ${res.statusText}`);
    setLocked(false);
    return body;
  }

  /** Lighthouse is running, but this page doesn't have its current key. */
  function setLocked(locked) {
    $("#locked").hidden = !locked;
    if (locked) $("#offline").hidden = true;
  }

  async function loadAll() {
    const [manifests, config, status, cardTypes] = await Promise.all([
      api("/api/actions"), api("/api/config"), api("/api/status"), api("/api/cards").catch(() => []),
    ]);
    state.manifests = manifests;
    state.cardTypes = cardTypes;
    renderPalette();
    state.config = config;
    state.saved = JSON.stringify(config);
    state.status = status;
    state.offset = status.offset || 0;
    setOnline(true);
    renderAll();
    macroPanel.refresh();
  }

  // ---------- saving, undo and redo ----------

  const HISTORY = 5; // undo steps kept
  const SAVE_DELAY = 500; // ms after the last change
  let saveTimer = null;
  let saveAgain = false;

  /** Save soon, once changes stop for a moment (so typing or dragging is one change). */
  function scheduleSave(delay = SAVE_DELAY) {
    clearTimeout(saveTimer);
    saveTimer = null;
    if (isDirty() && state.online) saveTimer = setTimeout(() => save(), delay);
    renderSaveState();
  }

  /** Send the config to the daemon. `record`: whether it can be undone (not for undo/redo). */
  async function save(record = true) {
    clearTimeout(saveTimer);
    saveTimer = null;
    if (state.saving) {
      saveAgain = true;
      return;
    }
    if (!isDirty() || !state.online) return renderSaveState();
    state.saving = true;
    const body = JSON.stringify(state.config);
    const before = state.saved;
    renderSaveState();
    try {
      const result = await api("/api/config", { method: "PUT", body });
      state.saved = body;
      state.saveError = null;
      state.failed = null;
      if (record) {
        state.undo.push(before);
        if (state.undo.length > HISTORY) state.undo.shift();
        state.redo = [];
      }
      if (result.problems.length) toast(`Saved, but ${result.problems.length} binding(s) were skipped.`);
      state.status = await api("/api/status");
      // The daemon keeps its own view of the columns. While the change was unsaved it couldn't
      // show columns it didn't have yet, so bring it to the ones being edited.
      if (state.status.offset !== state.offset) await api("/api/view", { method: "PUT", body: JSON.stringify({ offset: state.offset }) });
    } catch (e) {
      state.saveError = e.message;
      state.failed = body;
      toast(`Couldn't save: ${e.message}`, true);
    }
    state.saving = false;
    renderAll();
    if (saveAgain) {
      saveAgain = false;
      scheduleSave(0);
    }
  }

  /** Go back one saved change. A change that's waiting to be saved (or couldn't be) is
   *  simply dropped. */
  function undo() {
    if (state.saving) return;
    if (isDirty()) {
      state.config = JSON.parse(state.saved);
      state.saveError = null;
      state.failed = null;
      afterHistory();
      return;
    }
    const prev = state.undo.pop();
    if (prev === undefined) return;
    state.redo.push(state.saved);
    state.config = JSON.parse(prev);
    afterHistory(true);
  }

  function redo() {
    if (state.saving || isDirty()) return;
    const next = state.redo.pop();
    if (next === undefined) return;
    state.undo.push(state.saved);
    state.config = JSON.parse(next);
    afterHistory(true);
  }

  function afterHistory(send = false) {
    clearTimeout(saveTimer);
    saveTimer = null;
    state.offset = Math.min(state.offset, maxOffset());
    if (send) save(false);
    renderAll();
    macroPanel.refresh();
  }

  function renderSaveState() {
    const node = $("#save-state");
    const pending = isDirty();
    const failed = pending && state.failed === JSON.stringify(state.config);
    node.classList.toggle("pending", pending && !failed);
    node.classList.toggle("error", failed);
    node.textContent = !state.config
      ? ""
      : !state.online
        ? pending ? "Not saved: Lighthouse isn't running" : ""
        : state.saving
          ? "Saving…"
          : failed
            ? `Not saved: ${state.saveError}`
            : pending
              ? "Unsaved changes"
              : "All changes saved";
    node.title = node.textContent;
    $("#undo").disabled = $("#macro-undo").disabled = state.saving || !state.online || (!pending && !state.undo.length);
    $("#redo").disabled = $("#macro-redo").disabled = state.saving || !state.online || pending || !state.redo.length;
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

  /** Which columns are pinned and how the rest scroll, as the daemon works it out: `pins` is each
   *  column's pinned place (0-3) or null, `scrolling` the other columns, `free` the places they
   *  scroll through (always at least one). */
  function strip() {
    const free = [0, 1, 2, 3];
    const pins = columns().map((c) => {
      const at = free.indexOf(c.pin - 1);
      return at < 0 || free.length === 1 ? null : free.splice(at, 1)[0];
    });
    return { pins, free, scrolling: pins.flatMap((p, i) => (p === null ? [i] : [])) };
  }
  const isPinned = (i) => (strip().pins[i] ?? null) !== null;
  const pageSize = () => strip().free.length;
  const maxOffset = () => {
    const { free, scrolling } = strip();
    return (Math.max(1, Math.ceil(scrolling.length / free.length)) - 1) * free.length;
  };

  /** The column in each of the four places. An empty place has the index a new column would get. */
  function places() {
    const { pins, free, scrolling } = strip();
    const out = [];
    pins.forEach((p, i) => p !== null && (out[p] = i));
    free.forEach((p, k) => {
      const at = state.offset + k;
      out[p] = scrolling[at] ?? columns().length + at - scrolling.length;
    });
    return out;
  }

  /** Whether a column and the next are always side by side when both show, so a card can cover both. */
  function joined(i) {
    const { pins } = strip();
    if (i + 1 >= pins.length) return false;
    return pins[i] === null ? pins[i + 1] === null : pins[i + 1] === pins[i] + 1;
  }

  /** Column index shown in a control's place (dial3/mute3: the third). Null for global controls. */
  function columnIndex(control) {
    const m = /^(dial|mute)(\d)$/.exec(control);
    return m ? places()[Number(m[2]) - 1] : null;
  }

  /** A knob or button's name in `pinned_alt`. Null for global controls, which never move. */
  const pinKey = (control) => (columnIndex(control) === null ? null : control.replace("mute", "button"));
  const pinnedAlt = (control) => state.config.pinned_alt?.[pinKey(control)];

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
    if (layer !== "alt") return base;
    return isAltButton(base) ? undefined : pinnedAlt(control) ?? base?.alt;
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
  /** On the Alternate layer: the control is the Alternate (hold) button, which can't have
   *  alternate actions (holding it switches to them, so its own release would go there). */
  const isHoldOnAltLayer = (control) => state.layer === "alt" && isAltButton(effective(control, "normal").cfg);
  const HOLD_NOTE = "This is the Alternate (hold) button, so it can't have alternate actions: holding it is what switches to them.";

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
      const opt = choices(field).find((o) => o.value === v);
      return `${a.name} · ${opt ? opt.label : String(v)}`;
    }
    return a.name;
  }

  /** A select's fixed choices. `"options": "macros"` is the config's own macros. */
  function choices(field) {
    if (field.options === "macros") return (state.config.macros || []).map((m) => ({ value: m.id, label: m.name || "Unnamed" }));
    return Array.isArray(field.options) ? field.options : [];
  }

  // ---------- rendering ----------

  const drawnAs = new WeakMap();
  /** Whether `host` would look different if drawn again, noting that it's now up to date. Saving
   *  redraws everything, and replacing a field or button that's in use would take the focus (and
   *  the rest of what's being typed) with it. `extra`: what it shows besides the config. */
  function needsDrawing(host, ...extra) {
    const now = [JSON.stringify([state.config, state.status?.model, ...extra]), state.manifests, state.cardTypes];
    const was = drawnAs.get(host);
    drawnAs.set(host, now);
    return !was || now.some((v, i) => v !== was[i]);
  }

  function renderAll() {
    renderStatus();
    renderTabs();
    renderDevice();
    renderList();
    renderLayout();
    renderMode();
    renderProblems();
    // Every change ends up here, so this is where saving starts. A failed save waits for the
    // next change (or Undo) rather than retrying the same thing.
    if (isDirty() && !saveTimer && !state.saving && JSON.stringify(state.config) !== state.failed) scheduleSave();
    else renderSaveState();
  }

  function renderStatus() {
    const box = $("#device-status");
    const text = $("#device-status-text");
    const d = state.status?.device;
    box.classList.toggle("connected", state.online && !!d && !d.preview_only);
    box.classList.toggle("preview", state.online && !!d?.preview_only);
    if (!$("#locked").hidden) text.textContent = "Needs the link from Lighthouse";
    else if (!state.online) text.textContent = "Lighthouse isn't running";
    else if (!d) text.textContent = state.status?.device_problem?.message || `Waiting for the ${modelName()}…`;
    else if (d.preview_only) text.textContent = "Preview only (no device)";
    else text.textContent = `${d.name} connected · firmware ${d.firmware}`;
    document.body.classList.toggle("model-mix", isMix());
    $("#model-experimental").hidden = !isMix();
    $("#device-model").textContent = modelName();
    renderUpdate();
  }

  // ---------- columns: navigation and the column strip ----------

  /** Scroll the editor and the device to `offset` (clamped). */
  /** Scroll as little as possible to show column `i`: not at all, or to the page it's on. */
  function showColumn(i) {
    const { free, scrolling } = strip();
    const at = scrolling.indexOf(i);
    const showing = at < 0 || (at >= state.offset && at < state.offset + free.length);
    scrollTo(showing ? state.offset : at - (at % free.length));
  }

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
    const pinned = n - strip().scrolling.length;
    const showing = strip().scrolling.slice(state.offset, state.offset + pageSize());
    const range = showing.length ? `${showing.length > 1 ? `Columns ${showing[0] + 1}–${showing.at(-1) + 1}` : `Column ${showing[0] + 1}`} of ${n}` : `${n} columns`;
    $("#nav-text").textContent = n ? range + (pinned ? ` · ${pinned} pinned` : "") : "No columns yet";
    $("#nav-page-prev").disabled = $("#nav-col-prev").disabled = state.offset === 0;
    $("#nav-page-next").disabled = $("#nav-col-next").disabled = state.offset >= maxOffset();

    const heads = $("#column-strip");
    if (needsDrawing(heads, state.offset)) drawStrip(heads);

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
        : isMix()
          ? "Click a knob to choose what it does. The Mix has no page buttons: bind a knob press to “Next page” to reach more columns."
          : "Click a knob or button to choose what it does. Mix and the page buttons are the same in every column.";
    document.body.classList.toggle("alt-layer", state.layer === "alt");
  }

  function drawStrip(heads) {
    heads.innerHTML = "";
    const slots = el("div", { class: "slots" });
    for (const i of places()) {
      const col = columns()[i];
      if (col) {
        const pinned = isPinned(i);
        slots.append(
          el("button", { type: "button", class: `slot-head${pinned ? " pinned" : ""}`, title: pinned ? "Edit column (pinned here)" : "Edit column", onclick: () => openColumn(i) },
            el("span", { class: "slot-name", textContent: `Column ${i + 1}` }),
            el("span", { class: "slot-group", textContent: col.group || "" })),
        );
      } else {
        slots.append(el("button", { type: "button", class: "slot-head empty", textContent: "+ Add column", onclick: () => addColumn() }));
      }
    }
    heads.append(slots, el("span", { class: "spacer-cell" }));
  }

  function addColumn() {
    columns().push({});
    showColumn(columns().length - 1);
  }

  // Column editor: group, move, insert, delete.
  const columnDialog = $("#column-dialog");

  function openColumn(i) {
    columnDialog.dataset.index = String(i);
    $("#column-title").textContent = `Column ${i + 1}`;
    $("#column-group").value = columns()[i].group || "";
    const groups = [...new Set(columns().map((c) => c.group).filter(Boolean))];
    $("#group-names").replaceChildren(...groups.map((g) => el("option", { value: g })));
    drawColumnActions(i);
    columnDialog.showModal();
  }

  function drawColumnActions(i) {
    const { pins, free, scrolling } = strip();
    const pinned = pins[i] !== null;
    const at = scrolling.indexOf(i);
    $("#column-pin").checked = pinned;
    $("#column-pin").disabled = !pinned && free.length === 1;
    $("#column-pin-note").textContent = pinned
      ? `Always in place ${pins[i] + 1}. The other columns page and scroll through the places left.`
      : free.length === 1
        ? "Three columns are pinned already. One place has to be left for the others."
        : "It stays in this place while the other columns page and scroll.";
    $("#column-move-left").disabled = pinned ? pins[i] === 0 : at === 0;
    $("#column-move-right").disabled = pinned ? pins[i] === WINDOW - 1 : at === scrolling.length - 1;
    // Next to a pinned column on the device isn't next to it in the order.
    $("#column-insert-before").disabled = $("#column-insert-after").disabled = pinned;
  }

  $("#column-pin").addEventListener("change", (e) => {
    const i = Number(columnDialog.dataset.index);
    const place = places().indexOf(i);
    if (e.target.checked) {
      if (place < 0) return;
      columns()[i].pin = place + 1;
      // The others stay where they are.
      scrollTo(state.offset);
    } else {
      delete columns()[i].pin;
      showColumn(i);
    }
    drawColumnActions(i);
  });

  function columnChange(fn) {
    const i = Number(columnDialog.dataset.index);
    const next = fn(i);
    columnDialog.close();
    if (next !== undefined) showColumn(next);
    else renderAll();
  }

  $("#column-group").addEventListener("input", () => {
    const col = columns()[Number(columnDialog.dataset.index)];
    const g = $("#column-group").value.trim();
    if (g) col.group = g;
    else delete col.group;
    renderAll();
  });
  /** Move column `i` one place: a pinned one on the device, any other among those that scroll. */
  function moveColumn(i, by) {
    const c = columns();
    const { pins, scrolling } = strip();
    if (pins[i] !== null) {
      const place = pins[i] + by;
      const other = pins.indexOf(place);
      if (other >= 0) c[other].pin = pins[i] + 1;
      c[i].pin = place + 1;
      return i;
    }
    const to = scrolling[scrolling.indexOf(i) + by];
    [c[to], c[i]] = [c[i], c[to]];
    remapCardColumns((j) => (j === i ? to : j === to ? i : j));
    return to;
  }
  $("#column-move-left").addEventListener("click", () => columnChange((i) => moveColumn(i, -1)));
  $("#column-move-right").addEventListener("click", () => columnChange((i) => moveColumn(i, 1)));
  $("#column-insert-before").addEventListener("click", () =>
    columnChange((i) => {
      columns().splice(i, 0, { ...(columns()[i].group ? { group: columns()[i].group } : {}) });
      remapCardColumns((j) => (j >= i ? j + 1 : j));
      return i;
    }),
  );
  $("#column-insert-after").addEventListener("click", () =>
    columnChange((i) => {
      columns().splice(i + 1, 0, { ...(columns()[i].group ? { group: columns()[i].group } : {}) });
      remapCardColumns((j) => (j > i ? j + 1 : j));
      return i + 1;
    }),
  );
  $("#column-delete").addEventListener("click", () => {
    const i = Number(columnDialog.dataset.index);
    if (!confirm(`Delete column ${i + 1} and its bindings?`)) return;
    columnChange(() => {
      columns().splice(i, 1);
      remapCardColumns((j) => (j === i ? null : j > i ? j - 1 : j));
      state.offset = Math.min(state.offset, maxOffset());
      return undefined;
    });
    scrollTo(state.offset);
  });
  $("#column-close").addEventListener("click", () => columnDialog.close());
  columnDialog.addEventListener("click", (e) => {
    if (e.target === columnDialog) columnDialog.close();
  });

  $("#nav-page-prev").addEventListener("click", () => scrollTo(state.offset - pageSize()));
  $("#nav-page-next").addEventListener("click", () => scrollTo(state.offset + pageSize()));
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
      node.classList.toggle("alt-hold", isHoldOnAltLayer(id));
      const tag = node.querySelector(".tag");
      if (tag) tag.textContent = isAltButton(normal) ? "ALT" : "";
      const label = cfg?.label || bindings(cfg, id).map(([, b]) => summary(b)).join(", ") || "Not mapped";
      node.title = isHoldOnAltLayer(id) ? `${controlById[id].name}: ${HOLD_NOTE}` : `${controlById[id].name}: ${label}`;
    });
  }

  function renderList() {
    const list = $("#mapping-list");
    if (!state.config) return;
    $("#panel-title").textContent = state.layer === "alt" ? "Alternate actions" : "Mappings";
    if (!needsDrawing(list, state.offset, state.layer)) return;
    list.innerHTML = "";
    for (const control of presentControls()) {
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
      if (isHoldOnAltLayer(control.id)) detail.append(el("div", { class: "m-inherited", textContent: "Alternate (hold) button: no alternate actions" }));
      else if (!rows.length) detail.append(el("div", { textContent: state.layer === "alt" ? "No alternate" : "Not mapped" }));
      if (inherited && rows.length) detail.append(el("div", { class: "m-inherited", textContent: "From All pages" }));
      if (state.layer === "alt" && cfg && cfg === pinnedAlt(control.id)) detail.append(el("div", { class: "m-inherited", textContent: "Pinned: the same in every column" }));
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
    // Card problems already read as words: "column 1, card 3" -> "Column 1 · card 3".
    const card = /^column (\d+), card (\d+)$/.exec(id);
    if (card) return `Column ${card[1]} · card ${card[2]}`;
    if (/^column \d+$/.test(id)) return id.replace("c", "C");
    // "p1.button.alt.press": pinned to the second button.
    const pin = /^p(\d)\.(dial|button)\.alt\.(\w+)$/.exec(id);
    if (pin) return `${pin[2] === "dial" ? "Knob" : "Button"} ${Number(pin[1]) + 1} · pinned alternate ${pin[3]}`;
    if (!/^(c\d+|g)\./.test(id)) return id;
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
    state.editing = editor.dataset.control = control;
    const c = controlById[control];
    const { cfg, inherited } = effective(control);
    const own = controlCfg(control);
    const i = columnIndex(control);

    $("#editor-kind").textContent = `${c.kind === "knob" ? "Knob" : "Button"}${state.layer === "alt" ? " · alternate" : ""}`;
    // Alternate actions can stay on a knob or button. (A pinned column's stay there anyway.)
    const pinned = state.layer === "alt" && i !== null && !!pinnedAlt(control);
    $("#editor-pin").checked = pinned;
    $("#editor-pin-row").hidden = state.layer !== "alt" || i === null || (isPinned(i) && !pinned);
    $("#editor-pin-text").textContent = `Pin to ${c.name.toLowerCase()}, whichever column is there`;
    drawEditorTitle();
    const note = $("#editor-inherited");
    note.hidden = !(inherited && !own);
    if (!note.hidden) {
      const what = bindings(cfg, control).map(([, b]) => summary(b)).join(", ");
      note.textContent = `This page currently uses the All pages binding (${what}). Setting it here overrides that on this page only.`;
    }
    $("#knob-mode").hidden = c.kind !== "knob";
    fillEditor(own || {});
    renderDevice();
    editor.showModal();
  }

  function fillEditor(cfg) {
    const working = structuredClone(cfg);
    $("#editor-label").value = working.label || "";
    $(`#knob-mode input[value="${working.knob ? "knob" : "separate"}"]`).checked = true;
    drawSections(working);
  }

  function drawEditorTitle() {
    const c = controlById[editor.dataset.control];
    const i = columnIndex(c.id);
    $("#editor-title").textContent =
      i === null || $("#editor-pin").checked
        ? c.name
        : `Column ${i + 1}${columns()[i]?.group ? ` · ${columns()[i].group}` : ""} · ${c.kind === "knob" ? "knob" : "button"}`;
  }

  $("#editor-pin").addEventListener("change", (e) => {
    drawEditorTitle();
    // Unpinned: this column's own alternate comes back, if it has one. If not, it gets this one.
    const own = home(editor.dataset.control)?.alt;
    if (!e.target.checked && own && pinnedAlt(editor.dataset.control)) fillEditor(own);
  });

  function drawSections(working) {
    const c = controlById[editor.dataset.control];
    sectionsHost.innerHTML = "";
    if (c.kind === "knob") {
      if ($('#knob-mode input[value="knob"]').checked) {
        sectionsHost.append(slotSection("knob", "Whole knob", SLOT.knob, working.knob, "Turning and what the screen shows come from one action. So does pressing, unless you choose something else below."));
        sectionsHost.append(slotSection("press", "Pressing the knob", SLOT.knobPress, working.press,
          "To press it with the button below instead, bind that button to “Press knob”.", KNOB_PRESS_CHOICES));
      } else {
        sectionsHost.append(slotSection("turn", "Turn", SLOT.turn, working.turn));
        sectionsHost.append(slotSection("press", "Press", SLOT.knobPress, working.press));
      }
    } else {
      sectionsHost.append(slotSection("press", "Press", SLOT.button, working.press));
    }
    // Mix and the page buttons have no knob above them.
    if (pinKey(c.id) === null) sectionsHost.querySelectorAll('option[value="lighthouse.knob_press"]').forEach((o) => o.remove());
    // "Alternate (hold)" can't be an alternate action itself.
    if (state.layer === "alt") sectionsHost.querySelectorAll('option[value="lighthouse.alt"]').forEach((o) => o.remove());
  }

  /** Besides the usual press actions, for a knob with a whole-knob action. */
  const KNOB_PRESS_CHOICES = [["", "Does the action's own press"], ["lighthouse.nothing", "Does nothing"]];

  function slotSection(key, title, slot, binding, note, first = [["", "Nothing"]]) {
    const sec = el("section", { class: "trigger-section", dataset: { key } }, el("h3", { textContent: title }));
    if (note) sec.append(el("p", { class: "section-note", textContent: note }));
    const select = el("select", { class: "action-select", "aria-label": `${title} action` }, ...first.map(([value, textContent]) => el("option", { value, textContent })));
    for (const group of actionsFor(slot)) {
      const og = el("optgroup", { label: group.module.name });
      for (const a of group.actions) og.append(el("option", { value: `${group.module.id}.${a.id}`, textContent: a.name }));
      select.append(og);
    }
    select.value = binding?.action && action(binding.action) ? binding.action : "";
    if (select.selectedIndex < 0) select.value = "";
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
          for (const o of choices(f)) input.append(el("option", { value: o.value, textContent: o.label }));
          input.value = value ?? f.default ?? choices(f)[0]?.value ?? "";
          wrap.append(input);
          if (f.options === "macros") {
            if (value && input.value !== value) {
              input.prepend(el("option", { value, textContent: "(deleted)" }));
              input.value = value;
            }
            if (!input.options.length) wrap.append(el("small", { class: "field-note", textContent: "There are no macros yet. Record one in the Macros panel first." }));
          }
          break;
        case "checkbox":
          input = el("input", { type: "checkbox", role: "switch" });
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
              input.dispatchEvent(new Event("change", { bubbles: true }));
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
    if (state.layer === "alt" && pinKey(control)) {
      const pins = (state.config.pinned_alt ??= {});
      const pin = $("#editor-pin").checked;
      const was = pins[pinKey(control)];
      if (pin && Object.keys(value).length) pins[pinKey(control)] = value;
      else delete pins[pinKey(control)];
      if (!Object.keys(pins).length) delete state.config.pinned_alt;
      if (pin) {
        // Newly pinned, it moves there from this column. Other columns' own are only covered.
        const own = home(control);
        if (own && !was) delete own.alt;
        return tidy(control);
      }
    }
    const base = home(control, true);
    if (state.layer === "alt") {
      if (Object.keys(value).length) base.alt = value;
      else delete base.alt;
    } else {
      let alt = base.alt;
      // Made the Alternate (hold) button: its alternate actions could never run.
      if (alt && isAltButton(value)) {
        alt = undefined;
        toast("Removed this control's alternate actions: the Alternate (hold) button can't have any.");
      }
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
  editor.addEventListener("click", (e) => {
    if (e.target === editor) editor.close();
  });

  // ---------- screen layout: cards ----------
  //
  // Each column's screen area is a grid of slots, two across and four down. Cards sit on one
  // grid across all the columns (two slots per column), so a card can run on into the next
  // columns; the config stores each card in the column its left edge is in. A column without
  // `cards` shows one ring filling it.

  // The default theme's grid (themes/default/index.html), in screen pixels.
  const GRID = { left: 18, col: 194.5, half: 94.25, slot: 86.25, gap: 8, top: 52, tallTop: 14, bottom: 464 };
  const SLOTS_ACROSS = 2;
  const SLOTS_DOWN = 4;

  const cardType = (id) => state.cardTypes.find((t) => t.id === id);
  const defaultCard = () => ({ type: "ring", x: 0, y: 0, w: 2, h: 4 });
  const cardsOf = (i) => columns()[i]?.cards ?? [defaultCard()];
  const isDefaultList = (list) =>
    list.length === 1 && list[0].type === "ring" && !list[0].x && !list[0].y && list[0].w === 2 && list[0].h === 4 &&
    !list[0].shows && !Object.keys(list[0].settings || {}).length;

  /** Change column i's cards (starting from the default if it has none). */
  function editCards(i, fn) {
    const col = columns()[i];
    col.cards ??= [defaultCard()];
    fn(col.cards);
    if (isDefaultList(col.cards)) delete col.cards;
  }

  /** Every card on the grid, as the daemon places them: cards that overlap an earlier one or
   *  have an unknown type are skipped, and cards past the last column are cut to fit. */
  function placedCards() {
    const across = columns().length * SLOTS_ACROSS;
    const taken = new Set();
    const out = [];
    columns().forEach((_, col) =>
      cardsOf(col).forEach((card, k) => {
        const ax = col * SLOTS_ACROSS + (card.x || 0);
        const y = card.y || 0;
        // Columns that can be apart on the device can't share a card.
        let last = col;
        while (joined(last)) last++;
        const w = Math.min(card.w, across - ax, (last + 1) * SLOTS_ACROSS - ax);
        const cells = [];
        for (let x = ax; x < ax + w; x++) for (let yy = y; yy < y + card.h; yy++) cells.push(x * 8 + yy);
        const skipped = !cardType(card.type) ? (card.type.includes(".") ? "its plugin is off or not installed" : "unknown type") : cells.some((c) => taken.has(c)) ? "overlaps another card" : null;
        if (!skipped) cells.forEach((c) => taken.add(c));
        out.push({ col, k, card, ax, y, w, h: card.h, skipped });
      }),
    );
    return out;
  }

  function isFree(placed, ax, y, w, h, ignore) {
    if (ax < 0 || y < 0 || ax + w > columns().length * SLOTS_ACROSS || y + h > SLOTS_DOWN) return false;
    for (let c = Math.floor(ax / SLOTS_ACROSS); c < Math.floor((ax + w - 1) / SLOTS_ACROSS); c++) if (!joined(c)) return false;
    return !placed.some(
      (p) => !p.skipped && !(ignore && p.col === ignore.col && p.k === ignore.k) &&
        p.ax < ax + w && ax < p.ax + p.w && p.y < y + h && y < p.y + p.h,
    );
  }

  /** The free position nearest (ax, y) that's at least partly on screen, or null. */
  function nearestFree(placed, ax, y, w, h, ignore) {
    if (isFree(placed, ax, y, w, h, ignore)) return { ax, y };
    const want = onScreen(ax, w)?.x ?? 0;
    let best = null;
    let bestD = Infinity;
    for (let x = 0; x + w <= columns().length * SLOTS_ACROSS; x++) {
      const at = onScreen(x, w);
      if (!at) continue;
      for (let yy = 0; yy + h <= SLOTS_DOWN; yy++) {
        const d = Math.abs(at.x - want) + Math.abs(yy - y);
        if (d < bestD && isFree(placed, x, yy, w, h, ignore)) [best, bestD] = [{ ax: x, y: yy }, d];
      }
    }
    return best;
  }

  /** Where a card at `ax` shows, as the daemon works it out: `x` in slots from the screen's left
   *  edge and its width there, or null. It can run off the screen's edges but not under a pinned column: one
   *  that would split it leaves the widest part. `from` is the card's slot at `x`. */
  function onScreen(ax, w) {
    const at = places();
    const [first, last] = [Math.floor(ax / SLOTS_ACROSS), Math.floor((ax + w - 1) / SLOTS_ACROSS)];
    const covers = (c) => c >= first && c <= last;
    let best = null;
    for (let s = 0; s < WINDOW; s++) {
      if (!covers(at[s])) continue;
      const start = s;
      while (s + 1 < WINDOW && at[s + 1] === at[s] + 1 && covers(at[s + 1])) s++;
      const from = start === 0 ? ax : Math.max(ax, at[start] * SLOTS_ACROSS);
      const to = s === WINDOW - 1 ? ax + w : Math.min(ax + w, (at[s] + 1) * SLOTS_ACROSS);
      const part = { x: start * SLOTS_ACROSS + from - at[start] * SLOTS_ACROSS, w: to - from, from };
      part.shown = Math.min(part.x + part.w, WINDOW * SLOTS_ACROSS) - Math.max(0, part.x);
      if (part.shown > 0 && part.shown > (best?.shown ?? 0)) best = part;
    }
    return best;
  }

  const groupOf = (i) => columns()[i]?.group || null;

  /** A card can use the heading's space too when every column it covers is ungrouped. */
  function isTall(ax, w) {
    for (let c = Math.floor(ax / SLOTS_ACROSS); c <= Math.floor((ax + w - 1) / SLOTS_ACROSS); c++) if (groupOf(c)) return false;
    return true;
  }

  /** A box on the 800x480 screen, in pixels; relX counts slots from the window's left edge. */
  function cardRect(relX, y, w, h, tall) {
    const edge = (s) => GRID.left + Math.floor(s / SLOTS_ACROSS) * GRID.col + (((s % SLOTS_ACROSS) + SLOTS_ACROSS) % SLOTS_ACROSS) * GRID.half;
    const top = tall ? GRID.tallTop : GRID.top;
    const row = (GRID.bottom - top - (SLOTS_DOWN - 1) * GRID.gap) / SLOTS_DOWN;
    return {
      left: edge(relX),
      width: edge(relX + w - 1) + GRID.slot - edge(relX),
      top: top + y * (row + GRID.gap),
      height: h * row + (h - 1) * GRID.gap,
    };
  }
  const placeStyle = (r) => `left:${r.left / 8}%;top:${r.top / 4.8}%;width:${r.width / 8}%;height:${r.height / 4.8}%`;

  /** The slot under a pointer event: `relX` from the screen's left edge, and `ax` among all the
   *  columns'. */
  function slotAt(e) {
    const box = $("#card-layout").getBoundingClientRect();
    const px = ((e.clientX - box.left) / box.width) * 800;
    const py = ((e.clientY - box.top) / box.height) * 480;
    const c = Math.floor((px - GRID.left) / GRID.col);
    const within = px - GRID.left - c * GRID.col;
    const relX = c * SLOTS_ACROSS + (within >= GRID.slot + GRID.gap / 2 ? 1 : 0);
    const near = Math.max(0, Math.min(WINDOW - 1, c));
    const col = places()[near];
    const past = relX - near * SLOTS_ACROSS;
    const ax = col * SLOTS_ACROSS + (isPinned(col) ? Math.max(0, Math.min(SLOTS_ACROSS - 1, past)) : past);
    const top = groupOf(col) ? GRID.top : GRID.tallTop;
    const row = (GRID.bottom - top - (SLOTS_DOWN - 1) * GRID.gap) / SLOTS_DOWN;
    const y = Math.max(0, Math.min(SLOTS_DOWN - 1, Math.floor((py - top) / (row + GRID.gap))));
    return { relX, ax, y };
  }

  /** What a card shows: { control, column (index, for dial/button), own } or null. */
  function cardShows(col, card) {
    if (cardType(card.type)?.picks === "nothing") return null;
    if (card.shows?.data) return { data: card.shows.data };
    const control = card.shows?.control || cardType(card.type)?.shows;
    if (!control) return null;
    if (GLOBAL.includes(control)) return { control };
    const c = card.shows?.column;
    return { control, column: c && c <= columns().length ? c - 1 : col, own: !c };
  }

  /** A published value's module and declaration, from its full key (`obs.scene.current`). */
  function dataSpec(full) {
    const dot = full.indexOf(".");
    const module = state.manifests.find((m) => m.id === full.slice(0, dot));
    return { module, spec: module?.data?.find((d) => d.key === full.slice(dot + 1)) };
  }

  function describeShows(s) {
    if (!s) return "";
    if (s.data) {
      const { module, spec } = dataSpec(s.data);
      return `${module?.name || s.data.split(".")[0]} · ${spec?.label || s.data}`;
    }
    if (GLOBAL.includes(s.control)) {
      const cfg = state.config.global?.[s.control];
      const what = cfg?.label || bindings(cfg, s.control).map(([, b]) => summary(b))[0];
      return `${controlById[s.control].name}${what ? ` · ${what}` : ""}`;
    }
    const knob = s.control === "dial";
    const cfg = columns()[s.column]?.[knob ? "dial" : "button"];
    const what = cfg?.label || bindings(cfg, knob ? "dial1" : "mute1").map(([, b]) => summary(b))[0] || "not mapped";
    return `Column ${s.column + 1} ${knob ? "knob" : "button"} · ${what}`;
  }

  function selectedCard() {
    const sel = state.selectedCard;
    if (!sel || !columns()[sel.col] || sel.k >= cardsOf(sel.col).length) return (state.selectedCard = null);
    return { ...sel, card: cardsOf(sel.col)[sel.k] };
  }

  /** Move or resize a card, re-homing it in the column its left edge is now in. */
  function placeCard(sel, ax, y, w, h) {
    const card = { ...cardsOf(sel.col)[sel.k] };
    editCards(sel.col, (list) => list.splice(sel.k, 1));
    const col = Math.floor(ax / SLOTS_ACROSS);
    Object.assign(card, { x: ax % SLOTS_ACROSS, y, w, h });
    let k = 0;
    editCards(col, (list) => {
      list.push(card);
      k = list.length - 1;
    });
    state.selectedCard = { col, k };
  }

  function renderLayout() {
    const on = state.layoutMode;
    document.body.classList.toggle("layout-mode", on);
    $("#card-layout").hidden = !on;
    $("#mapping-view").hidden = on;
    $("#layout-view").hidden = !on;
    if (!on || !state.config) return;
    $("#panel-title").textContent = "Screen layout";
    $("#hint").textContent = "Arrange the screen's cards. Changes show on the device as you make them.";

    drawGrid($("#card-layout"));
    renderInspector();
  }

  let dragging = false;
  function drawGrid(grid) {
    if (dragging || !needsDrawing(grid, state.offset, state.selectedCard)) return;
    grid.replaceChildren();
    for (const [s, i] of places().entries()) {
      if (i >= columns().length) continue;
      const tall = !groupOf(i);
      if (!tall) {
        grid.append(el("div", { class: "slot-group", textContent: groupOf(i), style: placeStyle({ left: GRID.left + s * GRID.col, top: 14, width: GRID.col - 14, height: 30 }) }));
      }
      for (let x = 0; x < SLOTS_ACROSS; x++) {
        for (let y = 0; y < SLOTS_DOWN; y++) grid.append(el("div", { class: "slot", style: placeStyle(cardRect(s * SLOTS_ACROSS + x, y, 1, 1, tall)) }));
      }
    }

    const sel = selectedCard();
    for (const p of placedCards()) {
      const at = onScreen(p.ax, p.w);
      if (!at) continue;
      const type = cardType(p.card.type);
      const shows = describeShows(cardShows(p.col, p.card));
      const selected = sel && sel.col === p.col && sel.k === p.k;
      const node = el("div", {
        class: `lay-card${selected ? " selected" : ""}${p.skipped ? " skipped" : ""}`,
        style: placeStyle(cardRect(at.x, p.y, at.w, p.h, isTall(p.ax, p.w))),
        tabIndex: 0,
        role: "button",
        "aria-label": `${type?.name || p.card.type} card, ${p.w} by ${p.h} slots${shows ? `, shows ${shows}` : ""}${p.skipped ? `, not shown: ${p.skipped}` : ""}`,
        title: p.skipped ? `Not shown: ${p.skipped}` : shows || type?.description || "",
      },
        el("strong", { textContent: type?.name || `Unknown: ${p.card.type}` }),
        el("span", { textContent: p.skipped ? `Not shown: ${p.skipped}` : cardNote(p.card, shows, type) }),
        el("span", { class: "resize", "aria-hidden": "true" }),
      );
      node.addEventListener("pointerdown", (e) => startDrag(e, node, p));
      node.addEventListener("keydown", (e) => cardKey(e, p));
      grid.append(node);
    }
  }

  /** The small print on a card in the layout editor. */
  function cardNote(card, shows, type) {
    if (card.type === "text") return card.settings?.text || "";
    // A media card: the file's name, or the link.
    if (card.type === "media") {
      const source = (card.settings?.source || "").trim().replace(/^"|"$/g, "");
      return source ? (/^https?:/i.test(source) ? source : source.split(/[\\/]/).pop()) : "Choose a picture or video";
    }
    return shows || (type?.picks === "anything" ? "Choose what it shows" : "");
  }

  /** Drag to move (or by the corner, to resize). Snaps to slots; a move that lands on other
   *  cards goes to the nearest free spot, and a resize stops at the last size that fits. */
  function startDrag(e, node, p) {
    if (e.button !== 0) return;
    e.preventDefault();
    dragging = true; // first: leaving a field that was being typed in redraws the cards
    node.focus();
    const resizing = e.target.classList.contains("resize");
    const sel = { col: p.col, k: p.k };
    const placed = placedCards();
    const at = onScreen(p.ax, p.w);
    // Resizing stops at the last place that stays next to the card.
    let end = Math.floor(Math.max(0, at.x) / SLOTS_ACROSS);
    while (end + 1 < WINDOW && places()[end + 1] === places()[end] + 1 && joined(places()[end])) end++;
    const type = cardType(p.card.type);
    const [minW, minH] = type?.min_size || [1, 1];
    const start = slotAt(e);
    const grab = { dx: start.ax - p.ax, dy: start.y - p.y };
    let target = { ax: p.ax, y: p.y, w: p.w, h: p.h };
    let moved = false;

    const show = (t, ok) => {
      const at = onScreen(t.ax, t.w);
      if (at) node.style.cssText = placeStyle(cardRect(at.x, t.y, at.w, t.h, isTall(t.ax, t.w)));
      node.classList.toggle("invalid", !ok);
    };
    const onMove = (ev) => {
      const to = slotAt(ev);
      if (resizing) {
        const maxW = Math.min(SLOTS_ACROSS * WINDOW, columns().length * SLOTS_ACROSS - p.ax);
        const w = Math.max(minW, Math.min(maxW, Math.min(to.relX, end * SLOTS_ACROSS + SLOTS_ACROSS - 1) - at.x + 1 + at.from - p.ax));
        const h = Math.max(minH, Math.min(SLOTS_DOWN - p.y, to.y - p.y + 1));
        if (isFree(placed, p.ax, p.y, w, h, sel)) target = { ax: p.ax, y: p.y, w, h };
      } else {
        const ax = Math.max(0, Math.min(columns().length * SLOTS_ACROSS - p.w, to.ax - grab.dx));
        const y = Math.max(0, Math.min(SLOTS_DOWN - p.h, to.y - grab.dy));
        const spot = nearestFree(placed, ax, y, p.w, p.h, sel);
        if (spot) target = { ...spot, w: p.w, h: p.h };
      }
      moved = moved || target.ax !== p.ax || target.y !== p.y || target.w !== p.w || target.h !== p.h;
      node.classList.add("dragging");
      show(target, true);
    };
    const onUp = () => {
      node.removeEventListener("pointermove", onMove);
      node.removeEventListener("pointerup", onUp);
      node.removeEventListener("pointercancel", onUp);
      node.classList.remove("dragging");
      dragging = false;
      if (moved && !p.skipped) placeCard(sel, target.ax, target.y, target.w, target.h);
      else state.selectedCard = sel;
      renderAll();
      // Keep keyboard focus on the card that was dragged.
      $("#card-layout .lay-card.selected")?.focus();
    };
    node.setPointerCapture(e.pointerId);
    node.addEventListener("pointermove", onMove);
    node.addEventListener("pointerup", onUp);
    node.addEventListener("pointercancel", onUp);
    state.selectedCard = sel;
    $("#card-layout").querySelectorAll(".lay-card.selected").forEach((n) => n.classList.remove("selected"));
    node.classList.add("selected");
    renderInspector();
  }

  /** Arrow keys move the focused card a slot; with Shift they resize it. Delete removes it. */
  function cardKey(e, p) {
    const dirs = { ArrowLeft: [-1, 0], ArrowRight: [1, 0], ArrowUp: [0, -1], ArrowDown: [0, 1] };
    const sel = { col: p.col, k: p.k };
    if (e.key === "Delete" || e.key === "Backspace") {
      e.preventDefault();
      deleteCard(sel);
      return;
    }
    if (e.key === "Enter" || e.key === " ") {
      e.preventDefault();
      state.selectedCard = sel;
      renderAll();
      $("#card-inspector select, #card-inspector input")?.focus();
      return;
    }
    const d = dirs[e.key];
    if (!d || p.skipped) return;
    e.preventDefault();
    const placed = placedCards();
    const [minW, minH] = cardType(p.card.type)?.min_size || [1, 1];
    const tries = e.shiftKey
      ? [{ ax: p.ax, y: p.y, w: Math.max(minW, p.w + d[0]), h: Math.max(minH, p.h + d[1]) }]
      : steps(p, d[0]).map((ax) => ({ ax, y: p.y + d[1], w: p.w, h: p.h }));
    const t = tries.find((t) => t.w <= SLOTS_ACROSS * WINDOW && isFree(placed, t.ax, t.y, t.w, t.h, sel));
    if (!t) return;
    placeCard(sel, t.ax, t.y, t.w, t.h);
    // Follow a card moved off screen.
    const { pins, scrolling } = strip();
    const col = Math.floor(t.ax / SLOTS_ACROSS);
    if (pins[col] !== null || places().includes(col)) renderAll();
    else scrollTo(state.offset + (scrolling.indexOf(col) < state.offset ? -1 : 1));
    $("#card-layout .lay-card.selected")?.focus();
  }

  /** Where a card's left edge goes for a step left (-1) or right (1): the next slot on the device, or
   *  if the card can't be across those two columns, the same slot of the next column. */
  function steps(p, by) {
    const col = Math.floor(p.ax / SLOTS_ACROSS);
    const half = p.ax % SLOTS_ACROSS;
    const place = places().indexOf(col);
    const { scrolling, pins } = strip();
    const beside = places()[place + by];
    // Off the edge of the screen is the next column that scrolls. Nothing's past a pinned one.
    const next = place < 0 || pins[col] === null && beside === undefined ? scrolling[scrolling.indexOf(col) + by] : beside;
    if (!by || (half + by >= 0 && half + by < SLOTS_ACROSS)) {
      const spans = p.w > SLOTS_ACROSS - (half + by) && by;
      return [p.ax + by, ...(spans && next !== undefined && !joined(col) ? [next * SLOTS_ACROSS] : [])];
    }
    if (next === undefined) return [];
    return [next * SLOTS_ACROSS + (by > 0 ? 0 : SLOTS_ACROSS - 1), next * SLOTS_ACROSS];
  }

  function deleteCard(sel) {
    editCards(sel.col, (list) => list.splice(sel.k, 1));
    state.selectedCard = null;
    renderAll();
  }

  /** Add a card in the first free spot on screen, at its default size or else its smallest. */
  function addCard(typeId) {
    const t = cardType(typeId);
    const placed = placedCards();
    const slots = places().flatMap((c) => (c < columns().length ? [c * SLOTS_ACROSS, c * SLOTS_ACROSS + 1] : []));
    for (const [w, h] of [t.default_size, t.min_size]) {
      for (const ax of slots) {
        if (onScreen(ax, w)?.shown !== w) continue;
        for (let y = 0; y + h <= SLOTS_DOWN; y++) {
          if (!isFree(placed, ax, y, w, h)) continue;
          const col = Math.floor(ax / SLOTS_ACROSS);
          let k = 0;
          editCards(col, (list) => {
            list.push({ type: typeId, x: ax % SLOTS_ACROSS, y, w, h });
            k = list.length - 1;
          });
          state.selectedCard = { col, k };
          renderAll();
          return;
        }
      }
    }
    toast(`There's no room on screen for a ${t.name.toLowerCase()} card (${t.min_size[0]}×${t.min_size[1]} slots). Make some, or scroll to other columns.`, true);
  }

  /** The card types to choose from: [plugin name, types] for each plugin, after Lighthouse's own
   *  (whose name is ""). */
  function cardGroups(also) {
    const groups = new Map([["", []]]);
    for (const t of state.cardTypes) {
      if (t.internal && t.id !== also) continue;
      const plugin = t.plugin || "";
      if (!groups.has(plugin)) groups.set(plugin, []);
      groups.get(plugin).push(t);
    }
    return [...groups];
  }

  function renderPalette() {
    const host = $("#card-palette");
    const add = (t) =>
      el("button", { type: "button", class: "ghost small", title: `${t.description} (${t.default_size[0]}×${t.default_size[1]} slots)`, textContent: `+ ${t.name}`, onclick: () => addCard(t.id) });
    host.replaceChildren(
      ...cardGroups().flatMap(([plugin, types]) => [plugin && el("span", { class: "palette-plugin", textContent: plugin }), ...types.map(add)].filter(Boolean)),
    );
  }

  function renderInspector() {
    const host = $("#card-inspector");
    const sel = selectedCard();
    const isDrawn = () => !needsDrawing(host, state.selectedCard);
    if (isDrawn()) return;
    host.replaceChildren();
    if (!sel) {
      host.append(el("p", { class: "section-note", textContent: "Select a card to change it." }));
      return;
    }
    const { card } = sel;
    const type = cardType(card.type);
    const p = placedCards().find((x) => x.col === sel.col && x.k === sel.k);
    const commit = (fn) => {
      editCards(sel.col, (list) => fn(list[sel.k]));
      // This draws the form again: put the focus back on the same field.
      const inputs = () => [...host.querySelectorAll("select, input")];
      const at = inputs().indexOf(document.activeElement);
      renderAll();
      inputs()[at]?.focus({ preventScroll: true });
    };

    host.append(
      el("h3", { textContent: `${type?.name || card.type} card` }),
      el("p", { class: "section-note", textContent: `${p.w}×${p.h} slots, starting in column ${sel.col + 1}${p.skipped ? `. Not shown: ${p.skipped}.` : ""}` }),
    );

    // Type: keeps the position, growing the card to the new type's smallest size if needed.
    const typeSelect = el("select", {}, ...cardGroups(card.type).flatMap(([plugin, types]) => {
      const options = types.map((t) => el("option", { value: t.id, textContent: t.name }));
      return plugin ? [el("optgroup", { label: plugin }, ...options)] : options;
    }));
    typeSelect.value = card.type;
    typeSelect.addEventListener("change", () => {
      const next = cardType(typeSelect.value);
      const w = Math.max(card.w, next.min_size[0]);
      const h = Math.max(card.h, next.min_size[1]);
      if ((w !== card.w || h !== card.h) && !isFree(placedCards(), p.ax, p.y, w, h, sel)) {
        toast(`A ${next.name.toLowerCase()} card needs at least ${next.min_size[0]}×${next.min_size[1]} slots, and there isn't room here.`, true);
        typeSelect.value = card.type;
        return;
      }
      commit((c) => {
        Object.assign(c, { type: next.id, w, h });
        delete c.settings;
        // Keep what it shows if the new type can show it.
        if (next.picks === "nothing" || (c.shows?.data && next.picks !== "anything")) delete c.shows;
      });
    });
    host.append(el("label", { class: "field" }, el("span", { textContent: "Type" }), typeSelect));

    // What it shows.
    const shows = cardShows(sel.col, card);
    if (type && type.picks !== "nothing") {
      const select = el("select");
      if (!shows) select.append(el("option", { value: "", textContent: "Choose what it shows…" }));
      const ownGroup = el("optgroup", { label: "Under this card" });
      for (const c of ["dial", "button"]) {
        const o = el("option", { value: `own:${c}`, textContent: `This column's ${c === "dial" ? "knob" : "button"} · ${describeShows({ control: c, column: sel.col }).split(" · ")[1]}` });
        ownGroup.append(o);
      }
      select.append(ownGroup);
      for (const c of ["dial", "button"]) {
        const group = el("optgroup", { label: c === "dial" ? "Knobs" : "Buttons" });
        columns().forEach((_, j) =>
          group.append(el("option", { value: `col:${j}:${c}`, textContent: describeShows({ control: c, column: j }) })),
        );
        select.append(group);
      }
      const globals = el("optgroup", { label: "Other buttons" });
      for (const g of GLOBAL) globals.append(el("option", { value: g, textContent: describeShows({ control: g }) }));
      select.append(globals);
      // Values modules publish (OBS's scene, timers, stats...), for the cards that take them.
      if (type.picks === "anything") {
        for (const m of state.manifests) {
          const values = (m.data || []).filter((d) => d.type !== "list"); // lists are for the plugin's own cards
          if (!values.length) continue;
          const group = el("optgroup", { label: m.name });
          for (const d of values) group.append(el("option", { value: `data:${m.id}.${d.key}`, textContent: d.label }));
          select.append(group);
        }
        // A value from a module that isn't loaded: keep it selectable.
        if (shows?.data && !dataSpec(shows.data).spec) select.append(el("option", { value: `data:${shows.data}`, textContent: `${shows.data} (not available)` }));
      }
      select.value = !shows
        ? ""
        : shows.data
          ? `data:${shows.data}`
          : GLOBAL.includes(shows.control)
            ? shows.control
            : shows.own
              ? `own:${shows.control}`
              : `col:${shows.column}:${shows.control}`;
      select.addEventListener("change", () =>
        commit((c) => {
          const v = select.value;
          if (v === "") {
            delete c.shows;
          } else if (v.startsWith("data:")) {
            c.shows = { data: v.slice(5) };
          } else if (v.startsWith("own:")) {
            const control = v.slice(4);
            if (control === type?.shows) delete c.shows;
            else c.shows = { control };
          } else if (v.startsWith("col:")) {
            const [, j, control] = v.split(":");
            c.shows = { control, column: Number(j) + 1 };
          } else {
            c.shows = { control: v };
          }
        }),
      );
      host.append(el("label", { class: "field" }, el("span", { textContent: "Shows" }), select));
    }

    // The type's own settings.
    if (type?.settings?.length) {
      const fields = el("div", { class: "field-row" });
      renderFields(fields, "", card.settings || {}, type.settings);
      const keep = () => {
        editCards(sel.col, (list) => {
          const values = readFields(fields);
          if (Object.keys(values).length) list[sel.k].settings = values;
          else delete list[sel.k].settings;
        });
        isDrawn(); // the form already shows it, so it mustn't be drawn again while in use
      };
      fields.addEventListener("change", () => {
        keep();
        renderAll();
      });
      fields.addEventListener("input", (e) => {
        if (e.target.type !== "text") return;
        keep();
        scheduleSave();
      });
      host.append(fields);
    }

    host.append(
      el("div", { class: "inspector-foot" },
        el("span", { class: "field-note", textContent: "Arrow keys move it; Shift+arrows resize." }),
        el("button", { type: "button", class: "ghost danger small", textContent: "Delete card", onclick: () => deleteCard(sel) })),
    );
  }

  /** After columns move, are inserted or deleted, keep cards showing the same columns.
   *  `map(oldIndex)` gives the new index, or null for a deleted column. */
  function remapCardColumns(map) {
    for (const col of columns()) {
      for (const card of col.cards || []) {
        const c = card.shows?.column;
        if (!c) continue;
        const n = map(c - 1);
        if (n !== null) {
          card.shows.column = n + 1;
          continue;
        }
        delete card.shows.column;
        if (card.shows.control === cardType(card.type)?.shows) delete card.shows;
      }
    }
  }

  function setLayoutMode(on) {
    state.layoutMode = on;
    if (!on) state.selectedCard = null;
    renderAll();
    $(on ? "#layout-close" : "#layout-open").focus({ preventScroll: true });
  }
  $("#layout-open").addEventListener("click", () => setLayoutMode(true));
  $("#layout-close").addEventListener("click", () => setLayoutMode(false));

  // ---------- live preview ----------

  let previewBusy = false;
  async function refreshPreview() {
    if (previewBusy || document.hidden || !state.online || !state.status?.device) return;
    previewBusy = true;
    try {
      const res = await fetch(`/api/frame.jpg?t=${Date.now()}`, { cache: "no-store", headers: keyHeader() });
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
    $("#offline").hidden = online || !$("#locked").hidden;
    document.body.classList.toggle("offline-mode", !online);
  }

  async function pollStatus() {
    try {
      const status = await api("/api/status");
      const wasOffline = !state.online;
      const modelChanged = state.status?.model !== status.model;
      state.status = status;
      // A different device (a Mix plugged in) has different controls: redraw them.
      if (modelChanged && state.config) {
        renderTabs();
        renderList();
      }
      setOnline(true);
      // Follow the device's view (e.g. the page buttons), except while a change is on its way:
      // the daemon can't show columns it doesn't have yet.
      const settled = !isDirty() && !state.saving && !saveTimer;
      if (state.config && status.offset !== state.offset && !editor.open && settled) {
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
        if (isMackie()) renderMackieState();
      }
      refreshPluginStates();
      if (!status.device) {
        $("#live").hidden = true;
        $("#screen-empty").hidden = false;
        $("#screen-empty").textContent = `Waiting for the ${modelName()}…`;
      }
    } catch {
      setOnline(false);
      renderAll();
    }
  }

  let toastTimer;
  function toast(message, error = false) {
    let t = $("#toast");
    t ??= el("div", { id: "toast", role: "status" });
    // An open dialog covers the rest of the page, so the message goes in it.
    const host = document.querySelector("dialog[open]") || document.body;
    if (t.parentNode !== host) host.append(t);
    t.textContent = message;
    t.className = error ? "error show" : "show";
    clearTimeout(toastTimer);
    toastTimer = setTimeout(() => (t.className = ""), 4000);
  }

  // ---------- wiring ----------

  document.addEventListener("click", (e) => {
    const node = e.target.closest("[data-control]");
    if (!node || editor.open || node.closest("dialog")) return;
    if (isMackie()) {
      toast("In DAW Control mode the controls are fixed: knobs are volume (press to solo), buttons mute.");
      return;
    }
    if (isHoldOnAltLayer(node.dataset.control)) {
      toast(HOLD_NOTE);
      return;
    }
    openEditor(node.dataset.control);
  });

  // ---------- Mackie Control mode ----------

  const isMackie = () => state.config?.mode === "mackie";

  function renderMode() {
    const mackie = isMackie();
    document.body.classList.toggle("mackie-mode", mackie);
    document.querySelectorAll(".mode").forEach((b) => {
      const on = (b.dataset.mode === "mackie") === mackie;
      b.classList.toggle("active", on);
      b.setAttribute("aria-checked", String(on));
    });
    $("#mackie-view").hidden = !mackie;
    if (!mackie) return;
    if (state.layoutMode) {
      state.layoutMode = false;
      renderLayout();
    }
    $("#mapping-view").hidden = true;
    $("#layout-view").hidden = true;
    $("#panel-title").textContent = "DAW Control";
    $("#hint").textContent = "DAW Control mode (experimental; Mackie Control): the screen shows your DAW's tracks. The layout and controls are fixed.";
    if (!state.ports) loadPorts();
    renderPorts();
    renderMackieState();
  }

  function renderMackieState() {
    const st = state.status?.mackie;
    const box = $("#mackie-state");
    box.classList.toggle("connected", !!st?.connected);
    box.classList.toggle("down", !!st && !st.connected && !/^Waiting|^Opening/.test(st.message));
    $("#mackie-state-text").textContent = !state.online ? "Lighthouse isn't running" : st ? st.message : "Starting…";
  }

  async function loadPorts() {
    try {
      state.ports = await api("/api/midi-ports");
    } catch {
      state.ports = { inputs: [], outputs: [], virtual: null };
    }
    renderPorts();
  }

  function renderPorts() {
    const p = state.ports;
    const m = state.config.mackie || {};
    const fill = (select, names, current) => {
      const options = [el("option", { value: "", textContent: p?.virtual ? `${p.virtual} (made by Lighthouse)` : "Choose a port…" })];
      for (const n of names || []) options.push(el("option", { value: n, textContent: n }));
      if (current && !(names || []).includes(current)) options.push(el("option", { value: current, textContent: `${current} (not found)` }));
      // Not while it's the same: that would close it if it's open.
      const same = options.length === select.options.length && options.every((o, i) => o.value === select.options[i].value && o.textContent === select.options[i].textContent);
      if (!same) select.replaceChildren(...options);
      select.value = current || "";
    };
    fill($("#mackie-from"), p?.inputs, m.from_daw);
    fill($("#mackie-to"), p?.outputs, m.to_daw);
    $("#mackie-ports-note").textContent = !p
      ? "Looking for MIDI ports…"
      : p.virtual
        ? `Leave both on ${p.virtual} and pick that in your DAW, or choose other ports.`
        : "Windows can't make MIDI ports for apps, so create two in loopMIDI (for example \u201cLighthouse to DAW\u201d and \u201cLighthouse from DAW\u201d), then choose them here.";
  }

  function setPorts() {
    const to_daw = $("#mackie-to").value;
    const from_daw = $("#mackie-from").value;
    if (to_daw || from_daw) state.config.mackie = { to_daw, from_daw };
    else delete state.config.mackie;
    renderAll();
  }

  $("#mackie-to").addEventListener("change", setPorts);
  $("#mackie-from").addEventListener("change", setPorts);
  $("#mackie-reload").addEventListener("click", () => {
    state.ports = null;
    renderPorts();
    loadPorts();
  });
  document.querySelectorAll(".mode").forEach((b) =>
    b.addEventListener("click", () => {
      if (!state.config) return;
      if (b.dataset.mode === "mackie") state.config.mode = "mackie";
      else delete state.config.mode;
      state.selectedCard = null;
      renderAll();
    }),
  );

  document.querySelectorAll(".layer").forEach((b) =>
    b.addEventListener("click", () => {
      state.layer = b.dataset.layer;
      renderAll();
    }),
  );

  $("#undo").addEventListener("click", undo);
  $("#redo").addEventListener("click", redo);
  document.addEventListener("keydown", (e) => {
    if (!(e.ctrlKey || e.metaKey) || e.altKey) return;
    // Text fields keep their own undo.
    if (e.target.closest("input, textarea, select, [contenteditable]")) return;
    if (document.querySelector("dialog[open]") && !macroPanel.takesUndo()) return;
    const key = e.key.toLowerCase();
    if (key === "z" && !e.shiftKey) undo();
    else if (key === "y" || (key === "z" && e.shiftKey)) redo();
    else return;
    e.preventDefault();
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
    drawThemes();
    deviceDialog.showModal();
  });

  /** The theme list, fetched each time the dialog opens (themes can be added any time). */
  async function drawThemes() {
    const select = $("#device-theme");
    const note = $("#theme-note");
    let info;
    try {
      info = await api("/api/themes");
    } catch (e) {
      select.replaceChildren(el("option", { textContent: "Couldn't load the themes" }));
      select.disabled = true;
      return;
    }
    const chosen = state.config.theme || "default";
    const options = info.themes.map((t) => el("option", { value: t.id, textContent: t.user ? `${t.name} (yours)` : t.name }));
    if (!info.themes.some((t) => t.id === chosen)) {
      options.push(el("option", { value: chosen, textContent: `${chosen} (not found: showing the default)` }));
    }
    select.replaceChildren(...options);
    select.value = chosen;
    select.disabled = info.fixed;
    note.textContent = info.fixed
      ? "Lighthouse was started with --theme, which picks the theme instead."
      : "A theme is a folder with an index.html. To add your own, put it in the themes folder, then reopen this panel.";
    const open = $("#open-themes-folder");
    open.hidden = info.fixed || !info.user_folder;
    open.title = info.user_folder || "";
  }
  $("#open-themes-folder").addEventListener("click", () => openFolder("themes"));

  /** Show the user's "plugins" or "themes" folder in the system's file manager. */
  async function openFolder(folder) {
    try {
      await api("/api/open-folder", { method: "POST", body: JSON.stringify({ folder }) });
    } catch (e) {
      toast(`Couldn't open the ${folder} folder: ${e.message}`, true);
    }
  }

  $("#device-theme").addEventListener("change", (e) => {
    const id = e.target.value;
    if (id === "default") delete state.config.theme;
    else state.config.theme = id;
    renderAll();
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

  // ---------- updates ----------
  // The Lighthouse app checks for and installs updates; their state comes with the status.

  const updatesDialog = $("#updates-dialog");
  /** The version "Later" was clicked for, so its banner stays away this session. */
  const LATER_STORE = "lighthouse-update-later";

  function renderUpdate() {
    const u = state.online ? state.status?.update : null;
    const button = $("#open-updates");
    button.hidden = !u?.current;
    if (u?.current) button.textContent = `v${u.current}`;
    const available = u?.state === "available";
    button.classList.toggle("has-update", available);
    button.title = available ? `Lighthouse ${u.available} is available` : "Updates";
    const banner = $("#update-banner");
    banner.hidden = !available || sessionStorage.getItem(LATER_STORE) === u.available;
    if (!banner.hidden) $("#update-banner-text").textContent = `Lighthouse ${u.available} is available. You have ${u.current}.`;
    if (updatesDialog.open) drawUpdates();
  }

  function drawUpdates() {
    const u = state.status?.update || {};
    const busy = ["checking", "downloading", "installing"].includes(u.state);
    const checked = u.checked_at ? ` Last checked ${new Date(u.checked_at * 1000).toLocaleString()}.` : "";
    const text = {
      checking: "Checking for updates…",
      up_to_date: `Lighthouse ${u.current} is the latest version.${checked}`,
      available: `Lighthouse ${u.available} is available. You have ${u.current}.`,
      downloading: `Downloading Lighthouse ${u.available}…${u.progress != null ? ` ${u.progress}%` : ""}`,
      installing: "Installing the update. Lighthouse will restart in a moment.",
      failed: `You have Lighthouse ${u.current}.${checked}`,
    }[u.state] || `You have Lighthouse ${u.current}.${checked}`;
    $("#updates-current").textContent = u.current ? `Lighthouse ${u.current}` : "Lighthouse";
    $("#updates-state").textContent = u.supported ? text : `You have Lighthouse ${u.current}. This build doesn't check for updates.`;

    const progress = $("#updates-progress");
    progress.hidden = u.state !== "downloading";
    progress.firstElementChild.style.width = `${u.progress ?? 0}%`;

    $("#updates-error").hidden = !u.error;
    $("#updates-error").textContent = u.error || "";

    const showNotes = !!u.available && !!u.notes;
    $("#updates-notes-box").hidden = !showNotes;
    $("#updates-notes-title").textContent = `What's new in ${u.available || ""}`;
    $("#updates-notes").textContent = showNotes ? u.notes : "";

    $("#updates-cant").hidden = !(u.available && u.cant_install);
    $("#updates-cant").textContent = u.cant_install || "";

    $("#updates-auto").checked = state.config?.check_for_updates !== false;
    $("#updates-auto").disabled = !u.supported || !state.config;
    $("#updates-check").disabled = !u.supported || busy;
    const install = $("#updates-install");
    install.hidden = !u.available;
    install.disabled = !!u.cant_install || busy;
  }

  async function updateAction(action) {
    try {
      await api("/api/update", { method: "POST", body: JSON.stringify({ action }) });
      state.status = await api("/api/status");
      renderUpdate();
    } catch (e) {
      toast(`Couldn't ${action === "check" ? "check for updates" : "start the update"}: ${e.message}`, true);
    }
  }

  function openUpdates() {
    drawUpdates();
    updatesDialog.showModal();
  }

  $("#open-updates").addEventListener("click", openUpdates);
  $("#update-banner-open").addEventListener("click", openUpdates);
  $("#update-banner-later").addEventListener("click", () => {
    sessionStorage.setItem(LATER_STORE, state.status?.update?.available || "");
    renderUpdate();
  });
  $("#updates-check").addEventListener("click", () => updateAction("check"));
  $("#updates-install").addEventListener("click", () => updateAction("install"));
  $("#updates-auto").addEventListener("change", (e) => {
    if (!state.config) return;
    if (e.target.checked) delete state.config.check_for_updates;
    else state.config.check_for_updates = false;
    renderAll();
  });
  updatesDialog.addEventListener("click", (e) => {
    if (e.target === updatesDialog) updatesDialog.close();
  });

  // ---------- macros (macros.js) ----------

  const macroPanel = LighthouseMacros.init({ $, el, config: () => state.config, changed: renderAll, toast, undo, redo });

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

  /** Switch a plugin on or off: it's the config's `disabled_plugins`, saved right away
   *  (the daemon starts or stops it). */
  async function setPluginEnabled(p, on) {
    const off = new Set(state.config.disabled_plugins || []);
    if (on) off.delete(p.id);
    else off.add(p.id);
    if (off.size) state.config.disabled_plugins = [...off].sort();
    else delete state.config.disabled_plugins;
    renderAll();
    await save();
    toast(`${p.name} ${on ? "switched on" : "switched off"}.`);
    await reloadActions();
    await drawPlugins();
  }

  async function removePlugin(p) {
    if (!confirm(`Remove ${p.name}? Its bindings stay in the config, but do nothing until it's installed again.`)) return;
    try {
      await api(`/api/plugins/${encodeURIComponent(p.id)}`, { method: "DELETE" });
      toast(`${p.name} removed.`);
    } catch (e) {
      toast(`Couldn't remove ${p.name}: ${e.message}`, true);
    }
    await reloadActions();
    await drawPlugins();
  }

  /** The actions and card types change when plugins come and go. */
  async function reloadActions() {
    try {
      [state.manifests, state.cardTypes] = await Promise.all([api("/api/actions"), api("/api/cards")]);
      renderPalette();
      renderAll();
    } catch {
      /* the next load will catch up */
    }
  }

  function pluginCard(p) {
    const stateNode = el("span", { class: "plugin-state" }, el("span", { class: "dot", "aria-hidden": "true" }), el("span"));
    if (p.enabled) drawState(stateNode, p.state);
    else {
      stateNode.classList.add("off");
      stateNode.lastChild.textContent = "Switched off: not running";
    }
    const toggle = el("input", { type: "checkbox", role: "switch", checked: p.enabled, "aria-label": `${p.name} on` });
    toggle.addEventListener("change", () => {
      toggle.disabled = true;
      setPluginEnabled(p, toggle.checked);
    });
    const card = el(
      "section",
      { class: `plugin-card${p.enabled ? "" : " off"}`, dataset: { plugin: p.id } },
      el("div", { class: "plugin-head" },
        el("h3", { textContent: p.name }),
        el("span", { class: "version", textContent: p.version ? `v${p.version}` : "" }),
        el("span", { class: "spacer" }),
        el("label", { class: "switch", title: "Switch the plugin on or off. When off, it doesn't run at all." }, toggle, el("span", { textContent: "On" }))),
      stateNode,
    );
    if (!p.enabled) {
      if (p.folder) card.append(el("p", { class: "footnote", textContent: p.folder }));
      if (p.removable) {
        card.append(el("div", { class: "plugin-foot" }, el("span", { class: "spacer" }),
          el("button", { type: "button", class: "ghost small", textContent: "Remove", onclick: () => removePlugin(p) })));
      }
      return card;
    }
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
            card.dataset.edited = "1";
          },
        });
        input.addEventListener("input", () => delete input.dataset.clear);
        input.after(forget);
      });
      card.append(fields);
    } else {
      card.append(el("p", { class: "section-note", textContent: "No settings." }));
    }
    for (const type of ["input", "change"]) fields.addEventListener(type, () => (card.dataset.edited = "1"));
    const save = el("button", { type: "button", class: "primary small", textContent: "Save and restart" });
    save.addEventListener("click", async () => {
      const values = readFields(fields);
      delete card.dataset.edited;
      fields.querySelectorAll('input[data-type="secret"]').forEach((i) => {
        if (i.dataset.clear) values[i.dataset.key] = null;
      });
      save.disabled = true;
      try {
        await api(`/api/plugins/${encodeURIComponent(p.id)}/settings`, { method: "PUT", body: JSON.stringify({ values }) });
        toast(`${p.name}: saved; restarting it.`);
        await drawPlugins();
      } catch (e) {
        card.dataset.edited = "1";
        toast(`Couldn't save ${p.name}'s settings: ${e.message}`, true);
      }
      save.disabled = false;
    });
    if (p.folder) card.append(el("p", { class: "footnote", textContent: p.folder }));
    const remove = p.removable ? el("button", { type: "button", class: "ghost small", textContent: "Remove", onclick: () => removePlugin(p) }) : "";
    card.append(el("div", { class: "plugin-foot" }, remove, el("span", { class: "spacer" }), save));
    return card;
  }

  /** The catalog: plugins published for Lighthouse, to install or update. */
  async function drawCatalog(host) {
    host.replaceChildren(el("p", { class: "section-note", textContent: "Loading the catalog…" }));
    let data;
    try {
      data = await api("/api/catalog");
    } catch (e) {
      host.replaceChildren(el("p", { class: "section-note", textContent: `Couldn't load the catalog: ${e.message}` }));
      return;
    }
    host.replaceChildren();
    if (!data.plugins.length) host.append(el("p", { class: "section-note", textContent: "The catalog is empty for now." }));
    for (const e of data.plugins) {
      let label = "Install";
      let disabled = false;
      let note = "";
      if (!e.available) [label, disabled, note] = ["Install", true, "Not available for this system"];
      else if (!e.compatible) [label, disabled, note] = ["Install", true, `Needs Lighthouse ${e.min_lighthouse} or later`];
      else if (e.update) [label, note] = [`Update to v${e.version}`, `v${e.installed} installed`];
      else if (e.installed) [label, disabled] = ["Installed", true];
      const button = el("button", { type: "button", class: disabled ? "ghost small" : "primary small", textContent: label, disabled });
      button.addEventListener("click", async () => {
        button.disabled = true;
        button.textContent = e.installed ? "Updating…" : "Installing…";
        try {
          await api(`/api/plugins/${encodeURIComponent(e.id)}/install`, { method: "POST", body: "{}" });
          toast(`${e.name} v${e.version} installed.`);
        } catch (err) {
          toast(`Couldn't install ${e.name}: ${err.message}`, true);
        }
        await reloadActions();
        await drawPlugins();
      });
      host.append(
        el("section", { class: "catalog-entry" },
          el("div", { class: "plugin-head" },
            el("h3", { textContent: e.name }),
            el("span", { class: "version", textContent: `v${e.version}${e.author ? ` · ${e.author}` : ""}` }),
            el("span", { class: "spacer" }),
            note ? el("span", { class: "catalog-note", textContent: note }) : "",
            button),
          e.description ? el("p", { class: "section-note", textContent: e.description }) : "",
          e.homepage ? el("a", { href: e.homepage, target: "_blank", rel: "noopener", class: "footnote", textContent: e.homepage }) : ""),
      );
    }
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
    // Settings being changed but not saved yet stay as they are, with the focus.
    const edited = new Map([...body.querySelectorAll(".plugin-card[data-edited]")].map((c) => [c.dataset.plugin, c]));
    const focused = document.activeElement;
    body.replaceChildren(el("h3", { class: "dialog-section", textContent: "Installed" }));
    if (!data.plugins.length) body.append(el("p", { class: "section-note", textContent: "No plugins are installed." }));
    for (const p of data.plugins) body.append((p.enabled && edited.get(p.id)) || pluginCard(p));
    if (body.contains(focused)) focused.focus({ preventScroll: true });
    if (data.problems.length) {
      body.append(el("div", { class: "problems" }, el("h3", { textContent: "Couldn't load" }), el("ul", {}, ...data.problems.map((t) => el("li", { textContent: t })))));
    }
    body.append(
      el("div", { class: "folder-note" },
        el("p", { class: "section-note", textContent: "A plugin is a folder with a plugin.json. To add one by hand, put it in the plugins folder, then switch any plugin off and on (or restart Lighthouse)." }),
        data.folder ? el("button", { type: "button", class: "ghost small", title: data.folder, textContent: "Open plugins folder", onclick: () => openFolder("plugins") }) : ""),
    );
    const catalog = el("div", { class: "catalog" });
    body.append(
      el("h3", { class: "dialog-section", textContent: "Get more plugins" }),
      el("p", { class: "section-note", textContent: "Plugins published for Lighthouse by its developer. Each download is checked against the signed catalog before it's installed." }),
      catalog,
    );
    drawCatalog(catalog);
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

  window.addEventListener("beforeunload", (e) => {
    if (isDirty() || state.saving) e.preventDefault();
  });

  buildChannels();
  loadAll().catch(() => {
    setOnline(false);
    renderStatus();
  });
  setInterval(pollStatus, 1500);
  setInterval(refreshPreview, 300);
})();
