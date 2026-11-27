// Settings UI: device preview, mapping overview and the mapping editor.
//
// State lives in localStorage under STORAGE_KEY until the daemon exposes a config API.
// Shape (meant to mirror the future serde config):
//
// {
//   "version": 1,
//   "mode": "generic",
//   "controls": {
//     "dial1": { "label": "Music", "turn": { "type": "volume", "target": "app", ... },
//                "press": { "type": "hotkey", "keys": "MediaPlayPause" } },
//     "mute1": { "label": "", "press": { "type": "obs", ... } }
//   }
// }

(() => {
  "use strict";

  const STORAGE_KEY = "lighthouse.settings.v1";
  const KNOB_COLOURS = ["#00c8ff", "#78ff78", "#ffc800", "#ff50a0"]; // same as the spike's meters

  const $ = (sel, root = document) => root.querySelector(sel);
  const controlById = Object.fromEntries(CONTROLS.map((c) => [c.id, c]));

  let state = load();
  let editing = null; // control id currently open in the editor

  // ---------- persistence ----------

  function emptyState() {
    return { version: 1, mode: "generic", controls: {} };
  }

  function load() {
    try {
      const raw = localStorage.getItem(STORAGE_KEY);
      if (!raw) return emptyState();
      const parsed = JSON.parse(raw);
      if (parsed && parsed.version === 1 && parsed.controls) return parsed;
    } catch (e) {
      console.warn("Ignoring unreadable saved settings", e);
    }
    return emptyState();
  }

  function save() {
    localStorage.setItem(STORAGE_KEY, JSON.stringify(state));
  }

  // ---------- lookups ----------

  function actionDef(family, type) {
    return ACTIONS[family].find((a) => a.type === type) || ACTIONS[family][0];
  }

  function mappingFor(id) {
    return state.controls[id] || {};
  }

  function isMapped(id) {
    const m = mappingFor(id);
    const control = controlById[id];
    return TRIGGERS[control.kind].some((t) => m[t.id] && m[t.id].type !== "none");
  }

  function summarise(family, action) {
    if (!action || action.type === "none") return null;
    const def = actionDef(family, action.type);
    const detail = def.summary ? def.summary(action) : "";
    return detail ? `${def.name}: ${detail}` : def.name;
  }

  // ---------- device preview ----------

  function buildChannels() {
    const host = $("#channels");
    host.innerHTML = "";
    for (let i = 1; i <= 4; i++) {
      const ch = document.createElement("div");
      ch.className = "channel";
      ch.innerHTML = `
        <button type="button" class="hw knob" data-control="dial${i}" aria-label="Knob ${i}"
                style="--ring:${KNOB_COLOURS[i - 1]}">
          <span class="ring"></span><span class="indicator"></span>
        </button>
        <button type="button" class="hw hw-button mute" data-control="mute${i}" aria-label="Mute button ${i}"><span class="slit"></span></button>
      `;
      host.appendChild(ch);
    }
  }

  function renderDevice() {
    document.querySelectorAll("[data-control]").forEach((el) => {
      const id = el.dataset.control;
      if (!controlById[id] || el.closest(".mapping-list")) return;
      el.classList.toggle("mapped", isMapped(id));
      el.classList.toggle("selected", id === editing);
      const label = mappingFor(id).label;
      el.title = `${controlById[id].name}${label ? ` (${label})` : ""}`;
    });

    // Mock screen: one column per knob, showing its label and turn action.
    const screen = $("#screen-inner");
    screen.innerHTML = "";
    for (let i = 1; i <= 4; i++) {
      const id = `dial${i}`;
      const m = mappingFor(id);
      const turn = summarise("continuous", m.turn);
      const col = document.createElement("div");
      col.className = "screen-col" + (isMapped(id) ? "" : " unmapped");
      col.style.setProperty("--col", KNOB_COLOURS[i - 1]);
      col.style.setProperty("--level", `${30 + i * 12}%`);
      col.innerHTML = `<div class="s-label"></div><div class="s-meter"></div><div class="s-action"></div>`;
      col.querySelector(".s-label").textContent = m.label || `Knob ${i}`;
      col.querySelector(".s-action").textContent = turn || "Not mapped";
      screen.appendChild(col);
    }
  }

  // ---------- overview list ----------

  function renderList() {
    const list = $("#mapping-list");
    list.innerHTML = "";
    for (const control of CONTROLS) {
      const m = mappingFor(control.id);
      const li = document.createElement("li");
      const btn = document.createElement("button");
      btn.type = "button";
      btn.dataset.control = control.id;

      const name = document.createElement("span");
      name.className = "m-name";
      name.textContent = control.name;

      const detail = document.createElement("span");
      detail.className = "m-detail";
      const spoken = [];
      for (const trig of TRIGGERS[control.kind]) {
        const s = summarise(trig.family, m[trig.id]);
        if (!s) continue;
        spoken.push(control.kind === "dial" ? `${trig.name}: ${s}` : s);
        const row = document.createElement("div");
        row.className = "set";
        if (control.kind === "dial") {
          const t = document.createElement("span");
          t.className = "m-trigger";
          t.textContent = trig.name;
          row.appendChild(t);
        }
        row.appendChild(document.createTextNode(s));
        detail.appendChild(row);
      }
      if (!spoken.length) {
        const row = document.createElement("div");
        row.textContent = "Not mapped";
        detail.appendChild(row);
      }

      btn.append(name, detail);
      btn.setAttribute("aria-label", `${control.name}: ${spoken.join("; ") || "Not mapped"}`);
      li.appendChild(btn);
      list.appendChild(li);
    }
  }

  function renderAll() {
    renderDevice();
    renderList();
  }

  // ---------- editor ----------

  const editor = $("#editor");
  const sectionsHost = $("#editor-sections");

  function openEditor(id) {
    const control = controlById[id];
    if (!control) return;
    editing = id;
    const m = mappingFor(id);

    $("#editor-kind").textContent = control.kind === "dial" ? "Knob" : "Button";
    $("#editor-title").textContent = control.name;
    $("#editor-label").value = m.label || "";

    sectionsHost.innerHTML = "";
    for (const trig of TRIGGERS[control.kind]) {
      sectionsHost.appendChild(buildSection(trig, m[trig.id]));
    }

    renderDevice();
    editor.showModal();
  }

  function closeEditor() {
    editor.close();
  }

  editor.addEventListener("close", () => {
    editing = null;
    renderDevice();
  });

  // A section = one trigger (Turn or Press): an action picker plus that action's fields.
  function buildSection(trig, current) {
    const section = document.createElement("section");
    section.className = "trigger-section";
    section.dataset.trigger = trig.id;
    section.dataset.family = trig.family;

    const title = document.createElement("h3");
    title.textContent = trig.name;
    section.appendChild(title);

    const pick = document.createElement("label");
    pick.className = "field";
    pick.innerHTML = `<span>Action</span>`;
    const select = document.createElement("select");
    select.name = `${trig.id}.type`;
    for (const def of ACTIONS[trig.family]) {
      const o = document.createElement("option");
      o.value = def.type;
      o.textContent = def.name;
      select.appendChild(o);
    }
    select.value = current ? current.type : "none";
    pick.appendChild(select);
    section.appendChild(pick);

    const fieldsHost = document.createElement("div");
    fieldsHost.className = "field-row";
    section.appendChild(fieldsHost);

    const note = document.createElement("p");
    note.className = "not-wired";
    note.textContent = "Not wired up yet: this is saved to the config but won't run until the daemon exists.";
    section.appendChild(note);

    const draw = () => {
      const def = actionDef(trig.family, select.value);
      // Keep values when re-drawing for the same type; start fresh when the type changes.
      const values = current && current.type === def.type ? current : {};
      renderFields(fieldsHost, def, values);
      note.hidden = def.type === "none";
    };
    select.addEventListener("change", () => {
      current = null;
      draw();
    });
    draw();
    return section;
  }

  function renderFields(host, def, values) {
    host.innerHTML = "";
    for (const f of def.fields) {
      const wrap = document.createElement("label");
      wrap.className = "field";
      wrap.dataset.key = f.key;
      if (f.type === "textarea") wrap.style.gridColumn = "1 / -1";
      const span = document.createElement("span");
      span.textContent = f.label;
      wrap.appendChild(span);

      let input;
      if (f.type === "select") {
        input = document.createElement("select");
        for (const opt of f.options) {
          const o = document.createElement("option");
          o.value = opt.value;
          o.textContent = opt.label;
          input.appendChild(o);
        }
      } else if (f.type === "textarea") {
        input = document.createElement("textarea");
        if (f.mono) input.classList.add("mono");
      } else {
        input = document.createElement("input");
        input.type = f.type === "number" ? "number" : "text";
        for (const attr of ["min", "max", "step"]) if (f[attr] !== undefined) input[attr] = f[attr];
      }
      if (f.placeholder) input.placeholder = f.placeholder;
      input.dataset.key = f.key;

      const v = values[f.key] ?? f.default;
      if (v !== undefined) input.value = v;
      else if (f.type === "select") input.value = f.options[0].value;

      input.addEventListener("input", () => applyWhen(host, def));
      wrap.appendChild(input);
      host.appendChild(wrap);
    }
    applyWhen(host, def);
  }

  // Show or hide fields that only apply for certain values of another field.
  function applyWhen(host, def) {
    for (const f of def.fields) {
      if (!f.when) continue;
      const ok = Object.entries(f.when).every(([key, allowed]) => {
        const other = host.querySelector(`[data-key="${key}"]:is(input,select,textarea)`);
        return other && allowed.includes(other.value);
      });
      host.querySelector(`label[data-key="${f.key}"]`).hidden = !ok;
    }
  }

  function readEditor() {
    const result = {};
    const label = $("#editor-label").value.trim();
    if (label) result.label = label;

    for (const section of sectionsHost.querySelectorAll(".trigger-section")) {
      const family = section.dataset.family;
      const type = section.querySelector("select").value;
      if (type === "none") continue;
      const def = actionDef(family, type);
      const action = { type };
      for (const f of def.fields) {
        const wrap = section.querySelector(`label[data-key="${f.key}"]`);
        if (!wrap || wrap.hidden) continue;
        const input = wrap.querySelector("[data-key]");
        const raw = input.value.trim();
        if (raw === "") continue;
        action[f.key] = f.type === "number" ? Number(raw) : raw;
      }
      result[section.dataset.trigger] = action;
    }
    return result;
  }

  $("#editor-form").addEventListener("submit", (e) => {
    // Only the Save button submits; it carries value="save".
    if (e.submitter && e.submitter.value !== "save") return;
    const mapping = readEditor();
    if (Object.keys(mapping).length) state.controls[editing] = mapping;
    else delete state.controls[editing];
    save();
    renderAll();
  });

  $("#editor-cancel").addEventListener("click", closeEditor);
  $("#editor-close").addEventListener("click", closeEditor);

  $("#editor-clear").addEventListener("click", () => {
    delete state.controls[editing];
    save();
    closeEditor();
    renderAll();
  });

  // Click on the backdrop closes the dialog.
  for (const dlg of [editor, $("#json-view")]) {
    dlg.addEventListener("click", (e) => {
      if (e.target === dlg) dlg.close();
    });
  }

  // ---------- page-level wiring ----------

  document.addEventListener("click", (e) => {
    const el = e.target.closest("[data-control]");
    if (el && !editor.open) openEditor(el.dataset.control);
  });

  $("#view-json").addEventListener("click", () => {
    $("#json-output").textContent = JSON.stringify(state, null, 2);
    $("#json-view").showModal();
  });

  $("#reset-all").addEventListener("click", () => {
    if (!confirm("Clear every mapping?")) return;
    state = emptyState();
    save();
    renderAll();
  });

  buildChannels();
  renderAll();
})();
