// The Macros panel: records keyboard macros and re-times them on a timeline.
//
// A macro is { id, name, keys: [{ key, label?, down, up }] } in the config's `macros`. `key` is
// the physical key (KeyboardEvent.code), `label` what it types if that isn't its usual name, and
// `down` and `up` are milliseconds from the macro's start. app.js calls LighthouseMacros.init()
// with what the panel needs from it; changes go through its working copy of the config, so they
// save themselves and can be undone like any other.

const LighthouseMacros = (() => {
  "use strict";

  // Every key a macro can hold, with its name. Lighthouse plays the same ones
  // (crates/lighthouse-system/src/macros.rs; a test there compares the two).
  const KEYS = {
    KeyA: "A", KeyB: "B", KeyC: "C", KeyD: "D", KeyE: "E", KeyF: "F", KeyG: "G", KeyH: "H", KeyI: "I",
    KeyJ: "J", KeyK: "K", KeyL: "L", KeyM: "M", KeyN: "N", KeyO: "O", KeyP: "P", KeyQ: "Q", KeyR: "R",
    KeyS: "S", KeyT: "T", KeyU: "U", KeyV: "V", KeyW: "W", KeyX: "X", KeyY: "Y", KeyZ: "Z",
    Digit0: "0", Digit1: "1", Digit2: "2", Digit3: "3", Digit4: "4",
    Digit5: "5", Digit6: "6", Digit7: "7", Digit8: "8", Digit9: "9",
    Space: "Space", Enter: "Enter", Tab: "Tab", Backspace: "Backspace", Escape: "Esc", CapsLock: "Caps Lock",
    ShiftLeft: "Shift", ShiftRight: "Right Shift", ControlLeft: "Ctrl", ControlRight: "Right Ctrl",
    AltLeft: "Alt", AltRight: "Right Alt", MetaLeft: "Win / Cmd", MetaRight: "Right Win / Cmd", ContextMenu: "Menu",
    ArrowUp: "Up", ArrowDown: "Down", ArrowLeft: "Left", ArrowRight: "Right",
    Insert: "Insert", Delete: "Delete", Home: "Home", End: "End", PageUp: "Page Up", PageDown: "Page Down",
    Minus: "-", Equal: "=", BracketLeft: "[", BracketRight: "]", Backslash: "\\", Semicolon: ";", Quote: "'",
    Backquote: "`", Comma: "comma", Period: ".", Slash: "/", IntlBackslash: "Extra \\", IntlRo: "Ro", IntlYen: "Yen",
    F1: "F1", F2: "F2", F3: "F3", F4: "F4", F5: "F5", F6: "F6", F7: "F7", F8: "F8", F9: "F9", F10: "F10", F11: "F11", F12: "F12",
    F13: "F13", F14: "F14", F15: "F15", F16: "F16", F17: "F17", F18: "F18", F19: "F19", F20: "F20", F21: "F21", F22: "F22", F23: "F23", F24: "F24",
    PrintScreen: "Print Screen", ScrollLock: "Scroll Lock", NumLock: "Num Lock",
    Numpad0: "Num 0", Numpad1: "Num 1", Numpad2: "Num 2", Numpad3: "Num 3", Numpad4: "Num 4",
    Numpad5: "Num 5", Numpad6: "Num 6", Numpad7: "Num 7", Numpad8: "Num 8", Numpad9: "Num 9",
    NumpadDecimal: "Num .", NumpadAdd: "Num +", NumpadSubtract: "Num -", NumpadMultiply: "Num *", NumpadDivide: "Num /",
    NumpadEnter: "Num Enter", NumpadEqual: "Num =",
    MediaPlayPause: "Play / Pause", MediaTrackNext: "Next Track", MediaTrackPrevious: "Previous Track", MediaStop: "Stop",
    AudioVolumeUp: "Volume Up", AudioVolumeDown: "Volume Down", AudioVolumeMute: "Mute",
  };
  const MODIFIERS = /^(Shift|Control|Alt|Meta)(Left|Right)$/;
  /** The longest a macro can be, in milliseconds (the daemon's limit too). */
  const MAX_MS = 600000;

  const keyName = (k) => k.label || KEYS[k.key] || k.key;
  const lengthOf = (keys) => keys.reduce((m, k) => Math.max(m, k.up), 0);
  const inOrder = (keys) => [...keys].sort((a, b) => a.down - b.down);

  // ---------- recording ----------

  /** Turns key events into a macro's keys. Times are any clock in milliseconds; the first key
   *  is the macro's start, and every event gets a millisecond of its own. */
  class Recording {
    constructor() {
      this.keys = [];
      this.held = new Map();
      this.start = null;
      this.last = -1;
    }
    stamp(time) {
      this.start ??= time;
      this.last = Math.max(Math.round(time - this.start), this.last + 1);
      return this.last;
    }
    down(code, label, time) {
      if (this.held.has(code)) return; // the keyboard repeating a held key
      const k = { key: code, ...(label ? { label } : {}), down: this.stamp(time), up: null };
      this.keys.push(k);
      this.held.set(code, k);
    }
    up(code, time) {
      const k = this.held.get(code);
      if (!k) return; // it was already down when recording started
      this.held.delete(code);
      k.up = this.stamp(time);
    }
    /** Keys still down are released now. */
    finish(time) {
      for (const code of [...this.held.keys()].reverse()) this.up(code, time);
      return this.keys;
    }
  }

  // ---------- re-timing ----------

  /** Move key press `i`'s `part` ("down", "up", or "both") by `delta` ms, as far as it can go: a
   *  key is released after it's pressed, and before it's pressed again. No two events end up on
   *  the same millisecond. With `ripple`, everything later moves along, keeping its order.
   *  Returns new keys, in the same order as given. */
  function retime(keys, i, part, delta, ripple) {
    const me = keys[i];
    const out = keys.map((k) => ({ ...k }));
    delta = Math.round(delta);
    if (ripple) {
      const from = part === "up" ? me.up : me.down;
      const before = keys.flatMap((k) => [k.down, k.up]).filter((t) => t < from);
      const least = before.length ? Math.max(...before) + 1 - from : -from;
      const d = Math.max(least, Math.min(delta, MAX_MS - lengthOf(keys)));
      for (const k of out) {
        if (k.down >= from) k.down += d;
        if (k.up >= from) k.up += d;
      }
      return out;
    }
    const same = keys.filter((k, j) => j !== i && k.key === me.key);
    const lowest = Math.max(-1, ...same.filter((k) => k.up <= me.down).map((k) => k.up)) + 1;
    const highest = Math.min(MAX_MS + 1, ...same.filter((k) => k.down >= me.up).map((k) => k.down)) - 1;
    const min = part === "up" ? me.down + 1 - me.up : lowest - me.down;
    const max = part === "down" ? me.up - 1 - me.down : highest - me.up;
    const taken = new Set(keys.flatMap((k, j) => (j === i ? [] : [k.down, k.up])));
    const fits = (d) =>
      d >= min && d <= max && !(part !== "up" && taken.has(me.down + d)) && !(part !== "down" && taken.has(me.up + d));
    const wanted = Math.max(min, Math.min(delta, max));
    for (let away = 0; away <= max - min; away++) {
      const d = [wanted + away, wanted - away].find(fits);
      if (d === undefined) continue;
      if (part !== "up") out[i].down += d;
      if (part !== "down") out[i].up += d;
      break;
    }
    return out;
  }

  /** Whether `code` could be the key pressed from `down` to `up` (ignoring key press `i`). */
  const keyIsFree = (keys, i, code, down, up) => !keys.some((k, j) => j !== i && k.key === code && k.down <= up && k.up >= down);

  /** Which row each key press is drawn in: the first one that's free while it's down. So the top
   *  row has them in order, and the others only what's pressed at the same time. */
  function rowsFor(keys) {
    const ends = [];
    const rows = new Array(keys.length);
    const order = keys.map((_, i) => i).sort((a, b) => keys[a].down - keys[b].down);
    for (const i of order) {
      let row = ends.findIndex((end) => end < keys[i].down);
      if (row < 0) row = ends.length;
      ends[row] = keys[i].up;
      rows[i] = row;
    }
    return rows;
  }

  // ---------- the panel ----------

  function init({ $, el, config, changed, toast, undo, redo }) {
    const dialog = $("#macros-dialog");
    const macros = () => config().macros || [];
    let currentId = null;
    let selected = -1; // index into the macro's keys
    let recording = null; // { recording: Recording } while recording
    let renaming = false;
    let ripple = false;
    let zoom = null; // pixels per millisecond; null: chosen for the macro
    let view = null; // the drawn timeline

    const current = () => macros().find((m) => m.id === currentId);
    const ms = (t) => (t >= 1000 ? `${(t / 1000).toFixed(t >= 10000 ? 1 : 2)} s` : `${t} ms`);

    /** How many controls play a macro. */
    function uses(id) {
      const count = (c) => (!c ? 0 : (c.press?.action === "macro.play" && c.press.settings?.macro === id ? 1 : 0) + count(c.alt));
      const controls = [...Object.values(config().global || {}), ...Object.values(config().pinned_alt || {}), ...(config().columns || []).flatMap((c) => [c.dial, c.button])];
      return controls.reduce((n, c) => n + count(c), 0);
    }

    function setKeys(keys, select = null) {
      const m = current();
      if (!m) return;
      m.keys = inOrder(keys);
      selected = select ? m.keys.indexOf(select) : -1;
      changed();
    }

    /** Show another macro (null: none). */
    function show(id) {
      [currentId, selected, zoom, renaming] = [id, -1, null, false];
      draw();
    }

    function draw() {
      if (!config()) return;
      if (!current()) [currentId, selected, zoom, renaming] = [macros()[0]?.id ?? null, -1, null, false];
      const host = $("#macro-editor");
      const m = current();
      view = null;
      host.replaceChildren(renaming ? renameRow(m) : pickRow(m));
      if (!m) {
        host.append(el("p", { class: "macro-empty", textContent: "Make a macro and record some keys, then bind a button (or a knob press) to “Play macro” to play it." }));
        return;
      }
      if (recording) {
        host.append(
          el("div", { class: "macro-live" },
            el("p", { textContent: "Recording. Press the keys, then click Stop." }),
            el("p", { class: "macro-live-keys", id: "macro-live-keys", "aria-live": "off" })));
        drawLive();
        return;
      }
      if (!m.keys.length) {
        host.append(el("p", { class: "macro-empty", textContent: "Click Record and press some keys. Their timing is recorded too, and you can change it afterwards." }));
      } else {
        host.append(timeline(m));
      }
      host.append(inspector(m));
      layoutTimeline();
    }

    const NEW = "+"; // the dropdown's "+ New Macro"; ids never look like this

    /** The macros' dropdown, and what can be done with the chosen one. */
    function pickRow(m) {
      const pick = el("select", { id: "macro-pick", "aria-label": "Macro", disabled: !!recording },
        ...(m ? [] : [el("option", { value: "", textContent: "No macros yet", disabled: true })]),
        ...macros().map((x) => el("option", { value: x.id, textContent: x.name || "Unnamed" })),
        el("option", { value: NEW, textContent: "+ New Macro" }));
      pick.value = m?.id ?? "";
      pick.addEventListener("change", () => {
        if (pick.value === NEW) create();
        else show(pick.value);
        $("#macro-pick").focus();
      });
      if (!m) return el("div", { class: "macro-head" }, pick);
      const record = el("button", { type: "button", class: `macro-record${recording ? " on" : ""}`, id: "macro-record", onclick: () => (recording ? stop() : start()) },
        el("span", { class: "rec-dot", "aria-hidden": "true" }),
        el("span", { textContent: recording ? "Stop" : m.keys.length ? "Record Again" : "Record" }));
      return el("div", { class: "macro-head" }, pick, record,
        el("button", { type: "button", class: "ghost", id: "macro-rename", textContent: "Rename", disabled: !!recording, onclick: () => rename(true) }),
        el("button", { type: "button", class: "ghost danger", textContent: "Delete", disabled: !!recording, onclick: () => remove(m) }));
    }

    /** In its place while renaming: the name to edit. */
    function renameRow(m) {
      const name = el("input", { type: "text", id: "macro-name", maxLength: 24, value: m.name || "", placeholder: "Name", "aria-label": "Macro name" });
      const save = () => {
        const typed = name.value.trim();
        if (typed && typed !== m.name) {
          m.name = typed;
          changed();
        }
        rename(false);
      };
      name.addEventListener("keydown", (e) => {
        if (e.key !== "Enter" && e.key !== "Escape") return;
        e.preventDefault(); // Escape would close the panel
        if (e.key === "Enter") save();
        else rename(false);
      });
      return el("div", { class: "macro-head" }, name,
        el("button", { type: "button", class: "primary", textContent: "Save", onclick: save }),
        el("button", { type: "button", class: "ghost", textContent: "Cancel", onclick: () => rename(false) }));
    }

    function rename(on) {
      renaming = on;
      draw();
      if (on) $("#macro-name").select();
      else $("#macro-rename").focus();
    }

    function remove(m) {
      const n = uses(m.id);
      if (n && !confirm(`${n} control${n === 1 ? " plays" : "s play"} “${m.name || "Unnamed"}”. Delete it anyway?`)) return;
      const list = macros().filter((x) => x !== m);
      if (list.length) config().macros = list;
      else delete config().macros;
      changed();
      draw();
    }

    function create() {
      const names = new Set(macros().map((m) => m.name));
      let n = macros().length + 1;
      while (names.has(`Macro ${n}`)) n++;
      const m = { id: `m${Date.now().toString(36)}${Math.random().toString(36).slice(2, 6)}`, name: `Macro ${n}`, keys: [] };
      (config().macros ??= []).push(m);
      changed();
      show(m.id);
    }

    // ---------- recording ----------

    const isMac = /Mac/.test(navigator.platform);

    /** What a key types, if this layout's name for it isn't the usual one. */
    function typedLabel(e) {
      if (e.shiftKey || e.altKey || e.ctrlKey || e.metaKey || !/^(Key|Digit|Minus|Equal|Bracket|Back(quote|slash)|Semicolon|Quote|Comma|Period|Slash|Intl)/.test(e.code)) return null;
      if (e.key.length !== 1 || e.getModifierState("CapsLock")) return null;
      const typed = e.key.toUpperCase();
      const usual = e.code === "Comma" ? "," : KEYS[e.code];
      return typed === usual ? null : typed;
    }

    function onKey(e) {
      // Nothing on the page (or the browser, where it lets us) reacts to keys being recorded.
      e.preventDefault();
      e.stopImmediatePropagation();
      const rec = recording.recording;
      const known = Object.hasOwn(KEYS, e.code);
      if (e.type === "keydown") {
        if (e.repeat) return;
        if (!known) return toast(`That key can't be recorded${e.code ? ` (${e.code})` : ""}.`, true);
        rec.down(e.code, typedLabel(e), e.timeStamp);
      } else if (e.code === "PrintScreen" && !rec.held.has(e.code)) {
        // Windows only reports this one being released.
        rec.down(e.code, null, e.timeStamp);
        rec.up(e.code, e.timeStamp + 50);
      } else {
        rec.up(e.code, e.timeStamp);
        // macOS doesn't report keys released while Cmd is down.
        if (isMac && e.code.startsWith("Meta")) {
          for (const code of [...rec.held.keys()]) if (!MODIFIERS.test(code)) rec.up(code, e.timeStamp);
        }
      }
      drawLive();
      if (rec.last >= MAX_MS - 1000) stop();
    }

    function drawLive() {
      const host = $("#macro-live-keys");
      if (!host || !recording) return;
      const { keys, held } = recording.recording;
      host.replaceChildren(...keys.slice(-24).map((k) => el("kbd", { class: held.get(k.key) === k ? "held" : "", textContent: keyName(k) })));
      if (!keys.length) host.textContent = "Waiting for the first key…";
    }

    // Switching to another window ends the recording: keys pressed there don't come here.
    const onBlur = () => stop();

    function start() {
      recording = { recording: new Recording() };
      document.activeElement?.blur();
      window.addEventListener("keydown", onKey, true);
      window.addEventListener("keyup", onKey, true);
      window.addEventListener("blur", onBlur);
      draw();
    }

    function stop() {
      if (!recording) return;
      const rec = recording.recording;
      recording = null;
      window.removeEventListener("keydown", onKey, true);
      window.removeEventListener("keyup", onKey, true);
      window.removeEventListener("blur", onBlur);
      const keys = rec.finish(performance.now()).filter((k) => k.up <= MAX_MS);
      if (keys.length) {
        zoom = null;
        setKeys(keys);
      }
      draw();
    }

    // ---------- the timeline ----------

    const PAD = 14; // before the start, so the first key's handle can be grabbed
    const ROW = 34; // a row's height, in pixels

    const textWidth = (() => {
      const pen = document.createElement("canvas").getContext("2d");
      return (text) => {
        pen.font = `600 12px ${getComputedStyle(document.body).fontFamily}`;
        return pen.measureText(text).width;
      };
    })();

    function timeline(m) {
      const ruler = el("div", { class: "tl-ruler" });
      const guide = el("div", { class: "tl-guide", hidden: true }, el("span"));
      const bars = m.keys.map((k, i) => {
        const bar = el("div", { class: "tl-bar", tabIndex: 0, role: "button" },
          el("span", { class: "tl-label", textContent: keyName(k) }),
          el("span", { class: "edge down", "aria-hidden": "true" }), el("span", { class: "edge up", "aria-hidden": "true" }));
        bar.addEventListener("pointerdown", (e) => drag(e, i));
        bar.addEventListener("keydown", (e) => barKey(e, i));
        bar.addEventListener("focus", () => selected !== i && select(i));
        return bar;
      });
      const rows = el("div", { class: "tl-rows", onpointerdown: (e) => e.target === e.currentTarget && select(-1) }, ...bars, guide);
      const scroll = el("div", { class: "tl-scroll", tabIndex: -1 }, ruler, rows);
      const range = el("input", { type: "range", min: 0, max: 100, step: 1, "aria-label": "Zoom" });
      const box = el("div", { class: "tl" }, scroll,
        el("div", { class: "tl-tools" },
          el("label", { class: "check" }, el("input", { type: "checkbox", role: "switch", checked: ripple, onchange: (e) => (ripple = e.target.checked) }),
            el("span", { textContent: "Move everything after it too" })),
          el("span", { class: "spacer" }),
          el("span", { textContent: `${m.keys.length} key${m.keys.length === 1 ? "" : "s"} · ${ms(lengthOf(m.keys))}` }),
          el("button", { type: "button", class: "ghost small", textContent: "Fit", onclick: () => setZoom(fit()) }),
          el("label", { class: "tl-zoom" }, el("span", { textContent: "Zoom" }), range)));
      range.addEventListener("input", () => setZoom(fit() * (maxZoom() / fit()) ** (range.value / 100), false));
      scroll.addEventListener("scroll", drawRuler);
      const names = m.keys.map((k) => textWidth(keyName(k)));
      view = { m, box, scroll, ruler, rows, guide, range, bars, names };
      return box;
    }

    const room = () => Math.max(200, view.scroll.clientWidth - 2 * PAD);
    /** Space the last bar's name needs after it, if it doesn't fit on it. */
    function tail(keys, zoom) {
      const i = keys.reduce((a, k, j) => (k.up > keys[a].up ? j : a), 0);
      return (keys[i].up - keys[i].down) * zoom < view.names[i] + 8 ? view.names[i] + 6 : 0;
    }
    function fit() {
      const length = Math.max(50, lengthOf(view.m.keys));
      const px = room() / length;
      return Math.min(maxZoom(), (room() - tail(view.m.keys, px)) / length);
    }
    // Close enough to place single milliseconds, without making the page enormously wide.
    const maxZoom = () => Math.max(0.02, Math.min(10, 300000 / Math.max(1, lengthOf(view.m.keys))));

    function setZoom(px, moveSlider = true) {
      // Keep what's in the middle where it is.
      const middle = (view.scroll.scrollLeft + room() / 2) / zoom;
      zoom = Math.max(fit(), Math.min(px, maxZoom()));
      if (moveSlider) placeSlider();
      place(view.m.keys);
      view.scroll.scrollLeft = middle * zoom - room() / 2;
      drawRuler();
    }

    function placeSlider() {
      const span = Math.log(maxZoom() / fit());
      view.range.value = span > 0 ? (Math.log(zoom / fit()) / span) * 100 : 0;
    }

    /** Size the timeline once it's on the page. */
    function layoutTimeline() {
      if (!view) return;
      // At first, the whole macro if its keys are still wide enough to read and grab.
      zoom = zoom === null ? Math.min(maxZoom(), Math.max(fit(), 0.5)) : Math.max(fit(), Math.min(zoom, maxZoom()));
      placeSlider();
      place(view.m.keys);
      drawRuler();
    }

    /** Put the bars where `keys` says, which while dragging isn't saved yet. */
    function place(keys) {
      const width = Math.max(view.scroll.clientWidth, Math.floor(lengthOf(keys) * zoom + 2 * PAD + tail(keys, zoom)));
      view.scroll.style.setProperty("--tl-width", `${width}px`);
      const rows = rowsFor(keys);
      view.rows.style.height = `${Math.max(3, ...rows.map((r) => r + 1)) * ROW}px`;
      // Where the next bar in the same row starts: a name can run on until there.
      const next = new Array(keys.length).fill(Infinity);
      const latest = [];
      for (const i of keys.map((_, i) => i).sort((a, b) => keys[a].down - keys[b].down)) {
        if (latest[rows[i]] !== undefined) next[latest[rows[i]]] = keys[i].down * zoom;
        latest[rows[i]] = i;
      }
      keys.forEach((k, i) => {
        const bar = view.bars[i];
        const w = Math.max(3, (k.up - k.down) * zoom);
        bar.style.left = `${PAD + k.down * zoom}px`;
        bar.style.top = `${rows[i] * ROW + 5}px`;
        bar.style.width = `${w}px`;
        bar.classList.toggle("narrow", w < 22);
        bar.classList.toggle("selected", i === selected);
        // The name goes on the bar, or just after it if the bar is too small and there's room.
        const label = bar.firstChild;
        const beside = w < view.names[i] + 8;
        const space = next[i] - k.down * zoom - w - 12;
        label.classList.toggle("beside", beside && space >= Math.min(view.names[i], 14));
        label.hidden = w < 14 && !label.classList.contains("beside"); // its tooltip still has it
        label.style.maxWidth = label.classList.contains("beside") ? `${Math.min(space, 200)}px` : "";
        bar.setAttribute("aria-label", `${keyName(k)}: pressed at ${k.down} ms, released at ${k.up} ms`);
        bar.title = `${keyName(k)} · down ${k.down} ms · up ${k.up} ms`;
      });
    }

    function drawRuler() {
      const step = [1, 2, 5, 10, 20, 50, 100, 200, 500, 1000, 2000, 5000, 10000, 20000, 60000].find((s) => s * zoom >= 64) || 120000;
      const first = Math.floor(Math.max(0, view.scroll.scrollLeft - PAD) / zoom / step);
      const count = Math.ceil(view.scroll.clientWidth / zoom / step) + 1;
      view.ruler.replaceChildren(
        ...Array.from({ length: count }, (_, i) => (first + i) * step).map((t) =>
          el("span", { style: `left:${PAD + t * zoom}px`, textContent: step >= 1000 ? `${t / 1000} s` : t >= 1000 ? `${+(t / 1000).toFixed(3)} s` : `${t} ms` })));
    }

    function select(i) {
      selected = i;
      place(view.m.keys);
      $("#macro-inspector").replaceWith(inspector(view.m));
    }

    function drag(e, i) {
      if (e.button !== 0) return;
      e.preventDefault();
      const bar = view.bars[i];
      const part = e.target.classList.contains("edge") ? (e.target.classList.contains("down") ? "down" : "up") : "both";
      select(i);
      bar.focus({ preventScroll: true });
      const from = view.m.keys;
      const x0 = e.clientX + view.scroll.scrollLeft;
      let keys = from;
      bar.setPointerCapture(e.pointerId);
      bar.classList.add("dragging");
      const x = (ev) => ev.clientX + view.scroll.scrollLeft;
      const move = (ev) => {
        keys = retime(from, i, part, (x(ev) - x0) / zoom, ripple);
        place(keys);
        const t = part === "up" ? keys[i].up : keys[i].down;
        view.guide.hidden = false;
        view.guide.style.left = `${PAD + t * zoom}px`;
        view.guide.firstChild.textContent = part === "up" ? `Up ${t} ms` : `Down ${t} ms`;
        showTimes(keys[i]);
      };
      const end = (ev) => {
        bar.removeEventListener("pointermove", move);
        bar.removeEventListener("pointerup", end);
        bar.removeEventListener("pointercancel", end);
        if (!view) return;
        bar.classList.remove("dragging");
        view.guide.hidden = true;
        if (ev.type === "pointerup" && JSON.stringify(keys) !== JSON.stringify(from)) apply(keys, i);
        else {
          place(from);
          showTimes(from[i]);
        }
      };
      bar.addEventListener("pointermove", move);
      bar.addEventListener("pointerup", end);
      bar.addEventListener("pointercancel", end);
    }

    /** Keep new timing, redrawing with key press `i` still selected and in view. */
    function apply(keys, i, focus = true) {
      const at = [view.scroll.scrollLeft, view.scroll.scrollTop];
      setKeys(keys, keys[i]);
      if (focus) {
        draw();
      } else {
        // From a field below: leave the fields in place, so moving on to the next one works.
        const { m, box } = view;
        box.replaceWith(timeline(m));
        layoutTimeline();
        showTimes(m.keys[selected]);
      }
      [view.scroll.scrollLeft, view.scroll.scrollTop] = at;
      if (focus) view.bars[selected]?.focus({ preventScroll: true });
    }

    function barKey(e, i) {
      const step = (e.shiftKey ? 10 : 1) * { ArrowLeft: -1, ArrowRight: 1 }[e.key];
      if (e.key === "Delete" || e.key === "Backspace") removeKey(i);
      else if (step && !e.ctrlKey && !e.metaKey) apply(retime(view.m.keys, i, e.altKey ? "up" : "both", step, ripple), i);
      else return;
      e.preventDefault();
    }

    function removeKey(i) {
      setKeys(view.m.keys.filter((_, j) => j !== i));
      draw();
    }

    // ---------- the selected key press ----------

    const keyOptions = () => Object.entries(KEYS).map(([code, name]) => el("option", { value: code, textContent: name }));

    function showTimes(k) {
      const host = $("#macro-inspector");
      for (const [part, v] of [["down", k.down], ["up", k.up], ["held", k.up - k.down]]) {
        const input = $(`[data-time="${part}"]`, host);
        if (input) input.value = v;
      }
    }

    function inspector(m) {
      const k = m.keys[selected];
      const box = el("div", { class: "macro-inspector", id: "macro-inspector" });
      if (k) {
        const now = () => m.keys[selected]; // `k` is replaced as it's changed
        const which = el("select", {}, ...keyOptions());
        which.value = k.key;
        which.addEventListener("change", () => {
          if (!keyIsFree(m.keys, selected, which.value, now().down, now().up)) {
            which.value = now().key;
            return toast("That key is already down at that moment.", true);
          }
          const keys = m.keys.map((x) => ({ ...x }));
          keys[selected].key = which.value;
          delete keys[selected].label;
          apply(keys, selected, false);
        });
        const time = (part, label) => {
          const input = el("input", { type: "number", min: 0, max: MAX_MS, step: 1, value: { down: k.down, up: k.up, held: k.up - k.down }[part], dataset: { time: part } });
          input.addEventListener("change", () => {
            const v = Number(input.value);
            if (input.value === "" || !Number.isFinite(v)) return showTimes(now());
            const { down, up } = now();
            const [move, was] = part === "down" ? ["down", down] : ["up", part === "up" ? up : up - down];
            apply(retime(m.keys, selected, move, v - was, ripple), selected, false);
          });
          return el("label", { class: "field" }, el("span", { textContent: label }), input);
        };
        box.append(
          el("div", { class: "macro-fields" },
            el("label", { class: "field" }, el("span", { textContent: "Key" }), which),
            time("down", "Down at (ms)"), time("up", "Up at (ms)"), time("held", "Held for (ms)"),
            el("button", { type: "button", class: "ghost danger", textContent: "Delete Key", onclick: () => removeKey(selected) })),
          el("p", { class: "field-note", textContent: "Arrow keys move it by 1 ms (Shift: 10 ms); with Alt they move only its release." }));
        return box;
      }
      if (m.keys.length) box.append(el("p", { class: "field-note", textContent: "Each bar is a key held down. Drag its ends to change when the key goes down or up, or its middle to move it." }));
      const pick = el("select", { "aria-label": "Key to add" }, ...keyOptions());
      box.append(
        el("div", { class: "macro-add" }, pick,
          el("button", {
            type: "button", class: "ghost", textContent: "Add Key", title: "Adds it at the end",
            onclick: () => {
              const at = m.keys.length ? lengthOf(m.keys) + 100 : 0;
              if (at + 80 > MAX_MS) return toast("The macro is as long as it can be.", true);
              const added = { key: pick.value, down: at, up: at + 80 };
              zoom = null; // so the others stay in view as it grows
              setKeys([...m.keys, added], added);
              draw();
              view.scroll.scrollLeft = view.scroll.scrollWidth;
            },
          })));
      return box;
    }

    // ---------- the dialog ----------

    $("#open-macros").addEventListener("click", () => {
      if (!config()) return;
      dialog.showModal();
      draw();
    });
    dialog.addEventListener("cancel", (e) => recording && e.preventDefault());
    dialog.addEventListener("close", () => {
      renaming = false;
      stop();
    });
    dialog.addEventListener("click", (e) => {
      if (e.target === dialog && !recording) dialog.close();
    });
    // Not a submit: Enter in a field mustn't close the panel.
    $("form", dialog).addEventListener("submit", (e) => e.preventDefault());
    for (const id of ["#macros-close", "#macros-done"]) $(id).addEventListener("click", () => dialog.close());
    $("#macro-undo").addEventListener("click", () => recording || undo());
    $("#macro-redo").addEventListener("click", () => recording || redo());
    window.addEventListener("resize", () => dialog.open && layoutTimeline());

    return {
      /** Whether Ctrl+Z and the like are the panel's to use now. */
      takesUndo: () => dialog.open && !recording,
      /** The config was replaced (undo, or loaded again). */
      refresh() {
        if (!dialog.open || recording) return;
        selected = -1;
        renaming = false;
        draw();
      },
    };
  }

  return { init, KEYS, MAX_MS, Recording, retime, rowsFor };
})();
