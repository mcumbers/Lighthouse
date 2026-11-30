# Actions and integrations: design proposal

Status: **accepted** (owner, 2026-11-27); the recommended answer to every decision below was taken. Written 2026-11-27.

## Goal

Owner's requirements:
- Knobs and buttons trigger actions that come from **modules**.
- Some modules are built in: keystrokes and macros, launching apps, system volume, and similar.
- Others are integrations that plug in through an **API**. An integration receives button presses and knob turns, and **sends state back** for Lighthouse to show on the screen and the LEDs.

The motivating example (context only, not to be built yet) is a Home Assistant integration. Turning a knob dims a chosen light, pressing the knob toggles it, and the screen shows the light's real brightness.

## Concepts

| Term | Meaning | Example |
|---|---|---|
| **Module** | A provider of actions. It is built in or a plugin, and has a stable id. | `system`, `obs`, `homeassistant` |
| **Action** | Something a control can be bound to. A module declares its actions with a name, the controls they suit, and a settings form. | `system.volume`, `homeassistant.light` |
| **Binding** | One action attached to one control (a column's knob or button, or a global button), with its settings. This is what the config file stores. | column 1's knob → `homeassistant.light` with `{ "entity": "light.office" }` |
| **Input** | What the host sends a binding: presses, releases and turns. | `turn { delta: +3 }` |
| **Feedback** | What a binding sends back: a value, a label, an on/off state, a colour. The host turns this into theme state and LED colours. | `{ "value": 63, "active": true, "label": "Office" }` |

Lighthouse (the host) owns the device, the columns and scrolling, rendering and config. Modules never touch the device directly. They receive inputs for their own bindings and publish feedback for them. This keeps every module simple and lets the host enforce timing, coalescing and safety in one place.

## One API, two kinds of module

**Every module implements the same contract.** It declares its actions, receives binding lifecycle events and inputs, and publishes feedback. Only the transport differs:

1. **Built-in modules** are Rust code inside the daemon, implementing an `ActionModule` trait. They cover everything that needs OS APIs: keystrokes, launching, volume, media keys, mic mute, URLs, HTTP. They have no IPC overhead and ship in the single binary.
2. **Plugin modules** are separate processes that the daemon starts and talks to over **JSON-RPC on stdin/stdout** (newline-delimited, the same pattern as LSP and MCP). Inside the daemon, one adapter wraps each plugin process as an `ActionModule`, so the rest of the host can't tell the two apart.

Why plugins run out of process:
- **Any language.** A Home Assistant integration is most natural in Python or TypeScript, which have mature HA client libraries and WebSocket support. Embedded Lua or WASM would need the host to supply networking, auth and a WebSocket client.
- **Isolation.** A plugin that crashes, hangs or leaks can't take down the device loop. The host restarts it and shows the integration as offline.
- **Proven model.** Elgato's Stream Deck SDK works the same way and has a large plugin ecosystem.
- **Stdio needs no ports or auth tokens.** Only the parent process can talk to a plugin.

**Lua** fits better as a built-in `script` action for small user glue: formatting values, multi-step macros, conditional logic. It isn't the way to build integrations. It can be added later without changing this API.

## What a module declares

A manifest, in the same shape the settings UI already renders forms from (`ui/settings/actions.js`):

```json
{
  "id": "homeassistant",
  "name": "Home Assistant",
  "version": "0.1.0",
  "settings": [
    { "key": "url", "label": "Server URL", "type": "text", "placeholder": "http://homeassistant.local:8123" },
    { "key": "token", "label": "Access token", "type": "secret" }
  ],
  "actions": [
    {
      "id": "light",
      "name": "Light",
      "controls": ["knob"],
      "settings": [
        { "key": "entity", "label": "Light", "type": "select", "options": "dynamic" },
        { "key": "step", "label": "Step per tick (%)", "type": "number", "default": 2, "min": 1, "max": 20 }
      ],
      "feedback": { "value": { "min": 0, "max": 100, "optimistic": true }, "active": true, "label": true }
    },
    {
      "id": "toggle",
      "name": "Toggle entity",
      "controls": ["button", "knob_press"],
      "settings": [{ "key": "entity", "label": "Entity", "type": "select", "options": "dynamic" }],
      "feedback": { "active": true }
    }
  ]
}
```

- **`controls`** says where an action fits:
  - `button` covers the mute, Mix and page buttons, and fires on press and release.
  - `knob_turn` and `knob_press` are the two halves of a knob.
  - `knob` claims the **whole knob**: turn, press and display. That suits the Home Assistant light: one entity setting, turning dims, pressing toggles, and one feedback stream drives the display. The settings UI's knob editor would offer a "whole knob" action as an alternative to separate Turn and Press actions.
- **`options: "dynamic"`** means the settings UI asks the module for the choices, such as the list of lights in Home Assistant, through the daemon.
- **`type: "secret"`** values are stored in the OS keychain (`keyring` crate), never in the config file.

## Inputs

The host sends a binding:

| Event | When | Notes |
|---|---|---|
| `binding.added` / `binding.removed` | Config loaded or changed | Carries the action id, settings and control. |
| `binding.visible` / `binding.hidden` | Its column scrolls onto or off the screen | Lets an integration subscribe to updates only for what's on screen. |
| `press` / `release` | Button or knob press | Gestures such as long press or double press can come later as host-detected events, so modules never time them. |
| `turn { delta }` | Knob turned | **Coalesced:** while a module hasn't acknowledged the previous turn, the host adds up the deltas and sends one. Knobs report every 50 ms with accelerated deltas, and a network integration shouldn't receive 20 service calls a second. |

## Feedback

A binding publishes any of these, and the host maps them onto existing theme keys and LEDs:

| Feedback | Theme state (knob N) | Device |
|---|---|---|
| `value` (within the declared min/max) | `dialN.value` (0–100) and `--dialN-value` | ring, bar, number |
| `label` | `dialN.label` | |
| `text` (free-form, e.g. "21.5°C") | `dialN.text` | |
| `active` (on/off) | `dialN.active` | |
| `colour` | `dialN.colour` | the LED of the button the binding is on (e.g. the mute button under the knob) |
| `data.*` (anything else) | `dialN.data.*` | for themes and custom components |

Buttons get the equivalent keys (`mute1.active`, `mix.active`, ...). A module's own health (`connected`, `error`) appears in the settings UI and as theme state, so a theme can grey out an offline integration.

**Optimistic display keeps knobs responsive.** The device loop reaches the screen in about 20 ms, but a Home Assistant round trip may take 50–200 ms. If an action declares `"optimistic": true` and a value range, the host applies turn deltas to the displayed value immediately, then accepts the module's authoritative value when feedback arrives. The ring follows your hand, and a failed change snaps back.

**Ownership** decides who drives each display field:
- The knob's value, label and text come from its `knob` action, or else from its `knob_turn` action.
- Each button's LED comes from that button's binding.
- If nothing provides a field, theme defaults apply.

## MIDI notes (added 2026-11-28)

- `system.midi_note` (button) sends note-on when pressed and note-off when released, with note, velocity, channel and output settings.
- `system.midi_note_pitch` (knob) moves a note by semitones. A note that's sounding moves immediately.
- `system.midi_note_velocity` (knob) sets the velocity for the next press.
- **Linking:** pitch and velocity knobs control the note in **their own column** by default. A "shared note name" links controls in different columns. Pressing a whole-knob pitch or velocity binding plays the note itself.
- **macOS:** an empty port creates a virtual "Lighthouse" output that any DAW sees.
- **Windows:** Lighthouse sends to an existing output, using the first one with "loopback" in its name when the port is empty. On Windows 11, the built-in MIDI service's own loopbacks are diagnostic endpoints that apps can't open. A user loopback has to be created with Microsoft's **Windows MIDI Services** tools (MIDI Settings), or with loopMIDI. Lighthouse can then send to it, and a DAW can listen on the other end.
- Every sounding note gets a note-off when Lighthouse stops.
- Example: `config/examples/midi.json`.

## Columns (config version 3, added 2026-11-28)

Lighthouse doesn't process audio, so it has no audience mix. Its unit of layout is the **column**: one of the device's four slots, made of the knob, the button under it, and the screen area above them. The config is a list of columns plus the global buttons:

```json
{
  "version": 3,
  "device": { "brightness": 40 },
  "global": { "mix": { "press": { "action": "lighthouse.alt" } } },
  "columns": [
    { "group": "Desk",
      "dial":   { "knob": { "action": "system.volume", "settings": { "target": "output" } } },
      "button": { "press": { "action": "system.mute", "settings": { "target": "output" } } } },
    { "dial": { "label": "Screen", "knob": { "action": "lighthouse.screen_brightness" } } }
  ]
}
```

- **The window.** The device shows four consecutive columns; knob N and button N belong to the Nth visible column.
  - Unbound page buttons scroll by four. Windows start at multiples of four when paging, so the last one may be partly empty.
  - The host actions `lighthouse.page_prev` / `page_next` (by four), `column_prev` / `column_next` (by one) and `scroll_columns` (a knob) scroll however you bind them. For example, bind them to the page buttons' alternates to nudge one column at a time.
  - Binding ids are `c<column>.dial.<slot>`, `c<column>.button.press` and `g.<control>.press`.
- **Groups.** A column's optional `group` is a heading. Themes get `colN.group`, `colN.grouped`, and `colN.group_start` / `colN.group_end` for where a run of the same group begins and ends on screen. The default theme draws one bar across such a run, with the name once. Ungrouped columns get no heading and use the full height.
- **Other theme values:**
  - `view.first` / `last` / `count` / `page` / `pages` / `start` / `size` / `scrollable` describe the window; the default theme shows a position bar.
  - `colN.tone` keeps a column's colour as it scrolls.
  - `<control>.muted` comes from an action's `data.muted`. "Active" no longer means muted.
- **Upgrading.** Version 2 configs are upgraded when loaded: each page becomes four columns grouped under the page's name, and the old default "audience mix" toggle on Mix is removed. The next save writes version 3.
- **Settings UI.** It navigates columns by four or by one, and edits each column's group, position, insertion and deletion. Scrolling in the settings UI scrolls the device too (`PUT /api/view`), so the live preview matches.

## Cards (added 2026-11-28)

The screen area above each column is a grid of **slots**, two across and four down, and a
column's `cards` place widgets on it. A card can be wider than its column and run on into the
next ones, so the whole config is one grid two slots per column wide.

```json
{ "group": "Desk",
  "dial": { "knob": { "action": "system.volume" } },
  "cards": [
    { "type": "knob", "x": 0, "y": 0, "w": 2, "h": 2 },
    { "type": "button", "x": 0, "y": 2, "w": 1, "h": 1 },
    { "type": "button", "x": 1, "y": 2, "w": 1, "h": 1, "shows": { "control": "button", "column": 2 } },
    { "type": "text", "x": 0, "y": 3, "w": 4, "h": 1, "settings": { "text": "Desk audio" } } ] }
```

- **Position.** `x` (0-1) and `y` (0-3) are the card's top-left slot in its column, and `w` and
  `h` its size in slots. `w` can be up to 8 (the whole screen).
- **What it shows.** `shows` picks a control: `dial` or `button`, of this column or another by
  its 1-based `column`, or a global button (`mix`, `page_left`, `page_right`). Without it, a
  card shows its own column's control of the kind its type expects, so a card moved to
  another column follows the knob under it. A knob card is also shown muted when that
  column's button reports `data.muted`, as the single card did before.
- **Defaults.** A column without `cards` gets one ring card filling it, showing its knob, so
  older configs look as they did. `"cards": []` leaves a column empty. The settings UI only
  writes `cards` for columns whose layout has changed.
- **Card types** (`crates/lighthouse-actions/src/cards.rs`, `GET /api/cards`): `ring` (2×4 by
  default, at least 2×2; the knob's text, or else its value, inside the ring), `knob` (compact, 2×2, at least 2×1), `button` (1×1), `value` (2×1),
  `meter` (2×2, a ring or a bar), `status` (1×1, on/off texts and colours), `media` (2×2,
  any size from 1×1 to 8×4; see below), `text` (2×1,
  settings `text` and `size`) and `clock` (2×1, settings `format` 12h/24h and `date`). Each
  type lists its default and smallest sizes, its settings form, and what it can show
  (`picks`: nothing, controls, or anything).
- **Published values** (added 2026-11-28). Modules can publish values that aren't tied to a
  binding, declared in their manifest's `data` (key, label, type text/number/bool/duration,
  unit, min/max, decimals) and sent with `ModuleCtx::data` (plugins: the `data`
  notification). The host keeps the latest of each. Value, meter and status cards show one
  with `"shows": { "data": "obs.stream.duration" }`, and themes also get every value as
  `data.<module>.<key>`. A plugin's values are cleared when it stops. Value, meter and status
  cards can show a control too: its text (or a knob's value), its 0-100 value, and whether
  it's active. See [`plugins.md`](plugins.md).
- **Media cards** (added 2026-11-28, for fun) play a picture, an animated GIF/WebP/PNG, a
  video file or a web or YouTube link, looping, filling the card (`"fit": "cover"`) or fitted
  inside it (`"contain"`). The daemon's players (`crates/lighthoused/src/media.rs`) decode
  pictures and animations themselves; videos and web links go through `ffmpeg`, and YouTube
  links through `yt-dlp` first, both found on the PATH (Windows: `winget install Gyan.FFmpeg`
  and `winget install yt-dlp.yt-dlp`; macOS: `brew install ffmpeg yt-dlp`). YouTube serves
  picture and sound separately, so only the picture stream is asked for (H.264 up to 480p
  where there is one). yt-dlp warns without a JavaScript runtime (it suggests deno), which
  can hide some videos' formats. Video runs at 12
  frames a second, scaled to the screen; the device shows what it can. The renderer loads
  each card's current frame as `lh-media://<key>` from memory, and each new frame redraws the
  screen. A card says what's wrong (no such file, a missing program) in place of the picture.
  Players keep running while their card is off screen.
- **Height.** Cards normally sit under the group heading strip. A card whose columns are all
  ungrouped also gets the heading's space, so its rows are a little taller. A card that
  touches a grouped column uses the grouped rows.
- **Scrolling.** Cards belong to the columns they cover and scroll with them. A card cut by
  the window's edge shows the part that's on screen. Bindings shown by a visible card count
  as visible (modules get `binding.visible`), even when their own column is off screen.
- **Problems.** The host places cards column by column and skips a card that overlaps an
  earlier one or has an unknown type, and cuts a card that runs past the last column. Each
  is listed with the skipped bindings. The settings UI never makes overlaps, but moving
  columns can.
- **Themes** get `cards.count` and `cardN.*` for each card on screen, and draw them from
  `<template data-card="TYPE">` elements at a `{{cards}}` placeholder; see the default theme's
  header comment. Clock cards are redrawn when the minute changes.
- **Settings UI.** **Edit Screen Layout** (over the screen preview) shows the slot grid over the live preview. Cards are
  dragged to move them (onto the nearest free spot if the drop point is taken) and by their
  corner to resize them; the arrow keys do the same. The side panel adds cards and edits the
  selected one: its type, what it shows, and its settings.

## Mackie Control mode (added 2026-11-28)

`"mode": "mackie"` in the config makes Lighthouse a Mackie Control surface
(`crates/lighthouse-mackie`). The host doesn't change: the daemon runs it on a generated
config (`mackie_config`) instead of the saved columns, which stay in the file for switching
back.

- **Layout:** four columns. Each knob's turn is `mackie.volume` (the strip's fader), its press
  `mackie.solo`, and the button under it `mackie.mute`. One internal `channel` card (2×4)
  per column. Mix is `lighthouse.alt`, with no alternates yet.
- **Paging:** the DAW sends eight strips and the screen shows four, strips 1-4 or 5-8. The
  page buttons (`mackie.bank_left` / `bank_right`) first switch between those halves, and
  only then move the DAW's tracks by four (four "channel" steps). DAWs stop moving once the
  last track is on strip 8 (Logic does), so the second half is what makes the last tracks
  reachable.
- **The link** (`Link`) owns the MIDI ports and what the DAW has said, and lives as long as
  the mode is on, like a plugin's supervisor: config saves give the new host a new thin
  `mackie` module, so the connection and track names survive. It answers the handshake
  (Logic needs it), keeps each strip's name and value text from the display messages,
  fader, meter (falling one step every 300 ms without updates, as on hardware), clip,
  record arm, solo, mute, select and colour (the X-Touch colour extension, if a DAW sends
  it). Knob turns touch the fader (so DAWs record automation), move it, and let go 500 ms
  after the last turn. The display is held until 4 s after the last turn (the track names,
  and the value text of every strip but the ones being turned), because DAWs write the
  value over it while a fader is touched and for a while after (Logic shows "Volume" and a
  blank for a couple of seconds, which renamed the strip and dimmed the next card); then
  whatever the DAW sent meanwhile is taken in. `RUST_LOG=lighthouse_mackie=debug`
  logs the display text the DAW sends.
- **Feedback:** the volume binding carries the strip for the card: label (name), value
  (fader), text (the DAW's value text, else the fader in percent), and data meter, clip,
  rec, solo, muted, select, colour, coloured, present (a track is on that strip) and
  connected. The mute button's light is red when muted, else the track's colour.
- **Ports:** `"mackie": { "to_daw", "from_daw" }`, each matched by part of a port's name.
  Empty on macOS: virtual "Lighthouse MCU" ports. Windows needs loopback ports (loopMIDI).
  The link retries every 3 s until the ports exist. `GET /api/midi-ports` lists them.
- **Settings UI:** the header's mode switch. In Mackie mode the column tools, layout editor
  and Alternate layer are hidden, controls can't be remapped, and the side panel has the
  ports, the connection state and setup steps for Reaper, Live and Logic.
- **Tested** against a simulated DAW (`Link::simulated`, `crates/lighthouse-mackie/tests`),
  not yet against a real one.

## Device settings and screen actions (added 2026-11-27)

- The config has a `device` section:

  | Setting | Values | Default |
  |---|---|---|
  | `brightness` | 1–100 | 40 |
  | `dim_after_secs` | 10–86400, or `null` for never | 180 |
  | `off_after_secs` | 10–86400, or `null` for never | 900 |
  | `lights_off_with_screen` | true / false | true |
  | `jpeg_quality` | 1–100 | 100 |

  The daemon applies it on connect and whenever a config is saved; a quality change redraws the whole screen. The settings UI edits it in its **Device** panel.
- **Idle timers** (`crates/lighthoused/src/power.rs`): Lighthouse runs dimming and screen-off itself, because the Mix Create's own dimming is limited to 30–300 s and can't be disabled. It keeps that built-in timer from ever firing by re-arming it every minute.
  - After `dim_after_secs` without input the screen drops to minimum brightness. After `off_after_secs` it turns off, and the button LEDs too if `lights_off_with_screen` is set.
  - Input while dimmed restores the screen and still acts. The first input while the screen is off only wakes it.
  - A screen turned off with the Screen on/off action stays off when the device wakes from idle.
- **Power requests from modules:**
  - `ctx.wake()` wakes the device and restarts the timers, for something worth seeing such as a notification.
  - `ctx.keep_awake(reason, on)` holds the timers while any request is held, like an OS "keep the display on" request. It doesn't wake a screen that's already off. Requests are per module, and are dropped when the module stops.

  Plugins will send these as the `wake` and `keep_awake` notifications (see the protocol sketch).
- The host provides two more actions of its own, since the daemon owns the device:
  - `lighthouse.screen_brightness` (knob): turning changes the Mix Create's brightness (1–100, `step` per tick). Turning up also wakes a screen that's off, and a whole-knob press turns the screen on or off.
  - `lighthouse.screen` (button): turns the screen on or off.

  They queue `DeviceCommand`s that the daemon carries out. While the screen is off, the display loop keeps rendering for the preview but stops sending, because drawing turns the Mix Create's screen back on. It redraws fully when the screen comes back. Brightness changed from a knob isn't saved to the config.
- `system.display_brightness` (knob) sets the **computer's** display brightness:
  - **Windows:** laptop panels through WMI, and external monitors over DDC/CI. Every display that answers is set together.
  - **macOS:** the built-in display, via DisplayServices.

  Displays that can't be controlled show "Not supported".

## Alternate layer (added 2026-11-27)

The host provides one action itself: **`lighthouse.alt`, "Alternate (hold)"**. It lives in the host because it changes routing, which modules can't do. It's offered like any other action and is bound to nothing by default.

- Any control can have an `alt` section in the config (a column's knob or button, or a global button), with the same shape as the control (`knob` / `turn` / `press`, `label`), but no nested `alt`. While any button bound to `lighthouse.alt` is held, those bindings replace the normal ones.
- Controls without an alternate do nothing while Alt is held, so the alternate layer is exactly what's shown. Unbound page buttons don't navigate.
- A release always goes to the binding that received its press, so letting go of Alt first never leaves a key held down.
- The button bound to `lighthouse.alt` can't have an `alt` section itself (holding it is what switches to the alternates): the host skips one with a problem, and the settings UI dims that button on the Alternate layer and drops its alternates when it's made the hold button.
- **Themes** get `alt.held`, plus `<control>.alt.label`, `.alt.bound`, and `dialN.alt.press` (a knob's separate alternate press). The default theme shows these in a panel along the bottom of the screen, laid out in the hardware's columns. The label shown is the config label, else the action's reported label, else the action's name. System press actions report labels such as "Play / pause" and "Ctrl+Z".
- **LEDs:** while Alt is held, the Alt button is lit, buttons with an alternate show its colour (or an "available" colour), and the rest go dark.

Example: `config/examples/alternate.json`.

## Protocol sketch (plugins)

The protocol as built is in [`plugins.md`](plugins.md). This sketch is the original proposal.

JSON-RPC 2.0, one message per line on stdio. Logs go to stderr. A Home Assistant session, abridged:

```jsonc
// host -> plugin
{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"lighthouse":"0.2.0","protocol":1,"settings":{"url":"http://ha.local:8123","token":"…"}}}
// plugin -> host (the result carries the manifest)
{"jsonrpc":"2.0","id":1,"result":{"manifest":{ "id":"homeassistant", "actions":[ … ] }}}

{"jsonrpc":"2.0","method":"binding.added","params":{"binding":"p1.dial1","action":"light","settings":{"entity":"light.office","step":2}}}
{"jsonrpc":"2.0","method":"binding.visible","params":{"binding":"p1.dial1"}}
// plugin -> host: current state, as soon as it knows it
{"jsonrpc":"2.0","method":"feedback","params":{"binding":"p1.dial1","value":40,"active":true,"label":"Office"}}

// user turns knob 1 clockwise
{"jsonrpc":"2.0","id":7,"method":"turn","params":{"binding":"p1.dial1","delta":3}}
{"jsonrpc":"2.0","id":7,"result":{}}            // ack: the host may send the next (coalesced) turn
// HA reports the new brightness via its event stream
{"jsonrpc":"2.0","method":"feedback","params":{"binding":"p1.dial1","value":46}}

// user presses knob 1
{"jsonrpc":"2.0","id":8,"method":"press","params":{"binding":"p1.dial1"}}
{"jsonrpc":"2.0","method":"feedback","params":{"binding":"p1.dial1","active":false}}

// settings UI wants the entity dropdown
{"jsonrpc":"2.0","id":9,"method":"options","params":{"action":"light","field":"entity"}}
{"jsonrpc":"2.0","id":9,"result":[{"value":"light.office","label":"Office"},{"value":"light.desk","label":"Desk lamp"}]}

{"jsonrpc":"2.0","method":"status","params":{"connected":false,"message":"Home Assistant unreachable"}}

// power requests: wake the device, or keep it from dimming/turning off while held
{"jsonrpc":"2.0","method":"wake","params":{}}
{"jsonrpc":"2.0","method":"keep_awake","params":{"reason":"doorbell camera","on":true}}
{"jsonrpc":"2.0","id":99,"method":"shutdown"}
```

Plugins are found in a `plugins/` folder in the Lighthouse config directory. Each one is a folder with a `plugin.json` that names the command to run (`"run": ["python", "main.py"]` or a native executable) and the protocol version. The host restarts crashed plugins with backoff.

## Config format

**Superseded by version 3 (columns); see "Columns" below.** Version 2, kept here for history, grouped controls into pages:

```json
{
  "version": 2,
  "pages": [
    {
      "name": "Main",
      "controls": {
        "dial1": { "knob": { "action": "homeassistant.light", "settings": { "entity": "light.office" } } },
        "dial2": {
          "turn":  { "action": "system.volume", "settings": { "target": "app", "app": "spotify.exe" } },
          "press": { "action": "system.media", "settings": { "key": "play_pause" } }
        },
        "mute1": { "press": { "action": "system.mic_mute" } }
      }
    }
  ]
}
```

Nothing has been saved in the old format beyond browser storage, so no migration is needed.

## Built-in `system` module (first set)

| Action | Controls | Windows | macOS |
|---|---|---|---|
| Keystroke / shortcut | button, knob_press, knob_turn (one per direction) | `SendInput` (via `enigo`); can't reach elevated apps unless Lighthouse is elevated | `CGEvent` (via `enigo`); needs Accessibility permission |
| Launch program / open file | button, knob_press | `std::process::Command` / `ShellExecute` | `open` |
| Open URL | button, knob_press | default browser | default browser |
| System output volume, mute | knob, knob_turn / button | Core Audio `IAudioEndpointVolume` | CoreAudio virtual main volume |
| Per-app volume | knob, knob_turn | Core Audio sessions (`IAudioSessionManager2`) | **not possible** without an audio driver (public APIs don't expose it); hide on macOS |
| Microphone mute | button | Core Audio (capture endpoint) | CoreAudio input device |
| Scroll (vertical or horizontal, notches per tick, invert) | knob, knob_turn | `SendInput` wheel events to the window under the pointer | `CGEvent` scroll events |
| Media keys (play/pause, next, previous) | button, knob_press | `SendInput` media virtual keys | media key events |
| HTTP request | button, knob_press | `reqwest` | `reqwest` |
| MIDI note (play while held), note pitch, note velocity | button, knob_press / knob | `midir` to a chosen output: a Windows MIDI Services loopback, loopMIDI, or hardware | `midir`; empty port = a virtual "Lighthouse" port |

Platform differences are handled inside the module behind the brief's planned `InputInjector`-style traits. Actions that can't work on a platform are left out of the manifest there, so the settings UI never offers them.

Volume actions give feedback (the current level and mute state), so a volume knob shows the real level even when it's changed elsewhere, for example from the taskbar.

## Build order

Progress: step 1 is done (`crates/lighthouse-actions`, 2026-11-27). The host routes input, combines turns, applies optimistic values and maps feedback, and is driven by the built-in `local` module through `config/default.json`. It was verified on the device. Config also gained a `global` section for bindings that apply on every page unless a page binds the same control.

Step 3 is done (2026-11-27). The daemon serves the settings UI and a local API on 127.0.0.1: the action catalogue, the config (saved configs apply immediately) and a live screen frame. The UI builds its action pickers and settings forms from the manifests. See `ui/settings/README.md`.

Steps 4 and 5 began 2026-11-28: the plugin host and the first integration, OBS Studio. See
[`plugins.md`](plugins.md). Two changes from the sketch below:
- **The manifest lives in `plugin.json`,** not in the `initialize` result. Lighthouse knows a
  plugin's actions even while it's down, so its bindings aren't skipped and the settings UI
  can still edit them.
- **Plugin processes outlive config saves.** A supervisor per plugin keeps the bindings and
  replays them after a restart. Each new host gets a thin adapter, so saving a config doesn't
  reconnect OBS.

Module settings are edited per plugin, stored under `modules` in the config, with secrets in
the OS keychain. Home Assistant is still to come.

Step 2 is done for Windows (`crates/lighthouse-system`, 2026-11-27): `volume` and `mute` (output, microphone, per app) with live feedback polled every 250 ms, plus `keystroke`, `keystroke_turn`, `scroll` (vertical or horizontal; as a whole knob, a press switches direction), `media`, `launch` and `open`. It was verified on the device; see the Desk page in `config/default.json`. macOS volume and mute for the output and microphone use CoreAudio (added 2026-11-27). The "Specific application" target is offered on Windows only, because macOS has no public API for per-app volume.


1. **Host side:**
   - the `ActionModule` trait and the binding registry;
   - config v2 loading, pages and feedback-to-theme mapping;
   - turn coalescing and optimistic values.

   Replace `AppState`'s placeholder behaviour with real bindings.
2. **Built-in `system` module,** first actions: system volume (with feedback), keystroke, launch, media keys. This proves that feedback works end to end with no plugin at all.
3. **Config from the settings UI.** The daemon serves the action catalogue (manifests) and saves config through the local API. `actions.js` then comes from the daemon instead of being hard-coded.
4. **Plugin host:** the stdio JSON-RPC adapter, the plugins folder, restarts and secrets. A tiny example plugin (e.g. a counter in Python) serves as the conformance test.
5. **Integrations as plugins:** Home Assistant, OBS and others.

## Decisions (accepted 2026-11-27)

1. **Plugins run as separate processes, talking JSON-RPC over stdio.** WASM and embedded Lua are not the integration mechanism.
2. **Whole-knob actions** (one action owns turn, press and display) exist alongside separate Turn and Press actions.
3. **Plugin trust:** plugins run with the user's permissions, like Stream Deck plugins. Installing means copying a folder into `plugins/`. Signing and permission prompts can come later.
4. **Lua** comes later, as a built-in `script` action for user glue.
