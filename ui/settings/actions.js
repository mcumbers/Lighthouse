// Catalogue of controls on the device and the actions they can be mapped to.
//
// Everything here is data, so the editor renders forms from it and adding an action is a
// matter of adding an entry. None of these actions do anything yet: the daemon will own
// execution. The shapes are meant to line up with the future serde config.

/* exported CONTROLS, TRIGGERS, ACTIONS */

// --- option lists and helpers (defined before ACTIONS, which reads them) ---

const OBS_REQUESTS = [
  { value: "switch_scene", label: "Switch scene" },
  { value: "toggle_source_mute", label: "Toggle source mute" },
  { value: "toggle_stream", label: "Start / stop stream" },
  { value: "toggle_record", label: "Start / stop recording" },
];

const VOLUME_TARGETS = [
  { value: "master", label: "System output" },
  { value: "mic", label: "Default microphone" },
  { value: "app", label: "Specific application" },
];

const SCRIPT_LANGS = [
  { value: "lua", label: "Lua" },
  { value: "js", label: "JavaScript" },
];

function opts(values) {
  return values.map((v) => ({ value: v, label: v }));
}

function labelFor(options, value) {
  const found = options.find((o) => o.value === value);
  return found ? found.label : options[0].label;
}

function basename(path) {
  if (!path) return "";
  return path.split(/[\\/]/).pop();
}

// One entry per physical control. `beacn` is the beacn-lib enum name it comes from.
const CONTROLS = [
  { id: "dial1", kind: "dial", name: "Knob 1", beacn: "Dials::Dial1 / Buttons::Dial1" },
  { id: "dial2", kind: "dial", name: "Knob 2", beacn: "Dials::Dial2 / Buttons::Dial2" },
  { id: "dial3", kind: "dial", name: "Knob 3", beacn: "Dials::Dial3 / Buttons::Dial3" },
  { id: "dial4", kind: "dial", name: "Knob 4", beacn: "Dials::Dial4 / Buttons::Dial4" },
  { id: "mute1", kind: "button", name: "Mute 1", beacn: "Buttons::Audience1" },
  { id: "mute2", kind: "button", name: "Mute 2", beacn: "Buttons::Audience2" },
  { id: "mute3", kind: "button", name: "Mute 3", beacn: "Buttons::Audience3" },
  { id: "mute4", kind: "button", name: "Mute 4", beacn: "Buttons::Audience4" },
  { id: "mix", kind: "button", name: "Mix switch", beacn: "Buttons::AudienceMix" },
  { id: "page_left", kind: "button", name: "Page left", beacn: "Buttons::PageLeft" },
  { id: "page_right", kind: "button", name: "Page right", beacn: "Buttons::PageRight" },
];

// Which triggers each kind of control has, and which action family each trigger uses.
const TRIGGERS = {
  dial: [
    { id: "turn", name: "Turn", family: "continuous" },
    { id: "press", name: "Press", family: "momentary" },
  ],
  button: [
    { id: "press", name: "Press", family: "momentary" },
  ],
};

// Field types: text, number, select, textarea. `when` shows a field only if another field
// in the same action has the given value.
const ACTIONS = {
  momentary: [
    { type: "none", name: "Do nothing", fields: [] },
    {
      type: "hotkey", name: "Send keystroke",
      summary: (p) => p.keys || "keystroke",
      fields: [
        { key: "keys", label: "Keys", type: "text", placeholder: "Ctrl+Shift+M" },
      ],
    },
    {
      type: "launch", name: "Launch program",
      summary: (p) => basename(p.path) || "program",
      fields: [
        { key: "path", label: "Program", type: "text", placeholder: "C:\\Program Files\\App\\app.exe" },
        { key: "args", label: "Arguments", type: "text", placeholder: "optional" },
      ],
    },
    {
      type: "open_url", name: "Open URL",
      summary: (p) => p.url || "URL",
      fields: [
        { key: "url", label: "URL", type: "text", placeholder: "https://" },
      ],
    },
    {
      type: "obs", name: "OBS",
      summary: (p) => labelFor(OBS_REQUESTS, p.request) + (p.target ? `: ${p.target}` : ""),
      fields: [
        { key: "request", label: "OBS action", type: "select", options: OBS_REQUESTS },
        {
          key: "target", label: "Scene or source", type: "text", placeholder: "Name in OBS",
          when: { request: ["switch_scene", "toggle_source_mute"] },
        },
      ],
    },
    {
      type: "http", name: "HTTP request",
      summary: (p) => `${p.method || "GET"} ${p.url || ""}`.trim(),
      fields: [
        { key: "method", label: "Method", type: "select", options: opts(["GET", "POST", "PUT", "DELETE"]) },
        { key: "url", label: "URL", type: "text", placeholder: "http://localhost:8080/hook" },
        { key: "body", label: "Body", type: "textarea", placeholder: "optional", when: { method: ["POST", "PUT"] } },
      ],
    },
    {
      type: "midi_note", name: "MIDI note",
      summary: (p) => `Note ${p.note ?? "?"} ch ${p.channel ?? 1}`,
      fields: [
        { key: "port", label: "MIDI port", type: "text", placeholder: "loopMIDI Port" },
        { key: "channel", label: "Channel", type: "number", min: 1, max: 16, default: 1 },
        { key: "note", label: "Note", type: "number", min: 0, max: 127, default: 60 },
      ],
    },
    {
      type: "script", name: "Run script",
      summary: (p) => `${labelFor(SCRIPT_LANGS, p.language)} script`,
      fields: [
        { key: "language", label: "Language", type: "select", options: SCRIPT_LANGS },
        { key: "source", label: "Script", type: "textarea", placeholder: "-- runs on press", mono: true },
      ],
    },
  ],

  continuous: [
    { type: "none", name: "Do nothing", fields: [] },
    {
      type: "volume", name: "Volume",
      summary: (p) => (p.target === "app" ? p.app || "application" : labelFor(VOLUME_TARGETS, p.target)),
      fields: [
        { key: "target", label: "Control", type: "select", options: VOLUME_TARGETS },
        { key: "app", label: "Application", type: "text", placeholder: "spotify.exe", when: { target: ["app"] } },
        { key: "step", label: "Step per tick (%)", type: "number", min: 1, max: 20, default: 2 },
      ],
    },
    {
      type: "hotkey_pair", name: "Keystrokes (left / right)",
      summary: (p) => `${p.ccw || "?"} / ${p.cw || "?"}`,
      fields: [
        { key: "ccw", label: "Turn left sends", type: "text", placeholder: "Ctrl+Minus" },
        { key: "cw", label: "Turn right sends", type: "text", placeholder: "Ctrl+Plus" },
      ],
    },
    {
      type: "obs_volume", name: "OBS source volume",
      summary: (p) => `OBS: ${p.source || "source"}`,
      fields: [
        { key: "source", label: "Source", type: "text", placeholder: "Mic/Aux" },
        { key: "step", label: "Step per tick (dB)", type: "number", min: 0.5, max: 6, step: 0.5, default: 1 },
      ],
    },
    {
      type: "midi_cc", name: "MIDI CC",
      summary: (p) => `CC ${p.cc ?? "?"} ch ${p.channel ?? 1}`,
      fields: [
        { key: "port", label: "MIDI port", type: "text", placeholder: "loopMIDI Port" },
        { key: "channel", label: "Channel", type: "number", min: 1, max: 16, default: 1 },
        { key: "cc", label: "CC number", type: "number", min: 0, max: 127, default: 7 },
        { key: "mode", label: "Mode", type: "select", options: opts(["absolute", "relative"]) },
      ],
    },
    {
      type: "script", name: "Run script",
      summary: (p) => `${labelFor(SCRIPT_LANGS, p.language)} script`,
      fields: [
        { key: "language", label: "Language", type: "select", options: SCRIPT_LANGS },
        { key: "source", label: "Script (gets `delta`)", type: "textarea", placeholder: "-- delta is -15..15", mono: true },
      ],
    },
  ],
};
