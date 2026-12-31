# Plugins

A plugin adds actions to Lighthouse: things a knob or button can do, such as switching OBS
scenes or dimming a smart light. It's a separate program, written in any language, that
Lighthouse starts and talks to over its standard input and output. Plugin actions appear in the
settings window next to the built-in ones and behave the same way.

This document is the reference for writing one. For the screen side (showing a plugin's
values), see [`themes.md`](themes.md).

## What a plugin can do

- **Offer actions** for knobs (turn, press, or the whole knob) and buttons, each with its own
  settings form.
- **Receive input:** presses, releases and knob turns for every place its actions are bound.
- **Report feedback** for each binding: a value, label, text, on/off state, a button light
  colour, and extra data for themes. Lighthouse shows it on the screen and the button lights.
- **Publish values** of its own, such as a stream's duration or the current scene, for screen
  cards to show.
- **Bring its own screen cards**, with their own look, pictures and settings.
- **Offer a list** to choose from, such as OBS's scenes: a knob scrolls it on the screen, and
  pressing picks.
- **Report its connection** to whatever it controls (connected or not, with a message).
- **Fill in choices** for a settings dropdown at runtime, such as the scenes OBS has.
- **Keep the device awake**, or wake it, when something important happens.
- **Have its own settings**, including passwords, which Lighthouse keeps in the system keychain.

## Quick start

A plugin is a folder with a `plugin.json` and a program:

```
counter/
  plugin.json
  counter.py
```

```json
{
  "id": "counter",
  "name": "Counter",
  "protocol": 1,
  "run": ["python", "counter.py"],
  "actions": [
    { "id": "count", "name": "Count", "controls": ["knob", "knob_turn"],
      "feedback": { "value": { "min": 0, "max": 100 }, "text": true } }
  ]
}
```

The program reads one JSON message per line from stdin, and writes one per line to stdout.
[`examples/plugins/counter`](../examples/plugins/counter) is a complete plugin in plain
Python with no dependencies. To try it from the repo:

```
cargo run --release -p lighthoused -- --plugins examples/plugins
```

Then bind **Counter (example) → Count** to a knob in the settings window.

## Where plugins live

Lighthouse looks for plugin folders, each holding a `plugin.json`, in:

1. the `plugins` folder that ships with Lighthouse (`plugins/` in this repo);
2. `plugins` next to the config: `%APPDATA%\Lighthouse\plugins` on Windows,
   `~/Library/Application Support/Lighthouse/plugins` on macOS, `~/.config/Lighthouse/plugins`
   on Linux. The Plugins panel's **Open plugins folder** shows it. Plugins installed from
   [the catalog](#the-plugin-catalog) go here too;
3. each folder given with `--plugins FOLDER` (it can be repeated).

When two folders have a plugin with the same `id`, the later one wins, so your own copy
replaces a shipped one. Plugins are found when Lighthouse starts, and again whenever the
config is saved, so a plugin dropped into a folder appears the next time anything changes
(switching any plugin off and on is enough). Folders that can't be loaded are listed in the
settings window's Plugins panel, with the reason.

**Switching plugins off.** Each plugin in the Plugins panel has an **On** switch. A plugin
that's off isn't started at all, so it uses no memory or CPU; its bindings stay in the config
and do nothing until it's back on. The config keeps the list as `"disabled_plugins": ["obs"]`.

**Plugins run with your permissions.** Only install ones you trust.

## The plugin catalog

The Plugins panel's **Get more plugins** lists the catalog: plugins published by Lighthouse's
developer in the [Lighthouse-Plugins](https://github.com/mcumbers/Lighthouse-Plugins) repo.
One click installs a plugin (or its update) and starts it; **Remove** takes it out again.
The plugins Lighthouse ships with can't be removed, only switched off.

Each release there carries `catalog.json` (every plugin: name, description, version, the
oldest Lighthouse it works with, and a download per platform with its SHA-256) and
`catalog.json.sig`, signed with the same key as Lighthouse's updates:

- Lighthouse only uses a catalog whose signature matches the key built into it;
- it only unpacks a download whose SHA-256 matches the signed catalog's;
- a download is the plugin's folder as a `.tar.gz` (`plugin.json` at the top, with the
  catalog's id). It's unpacked next to the installed copy and swapped in, so a failed
  install leaves the old one as it was.

Platforms are named as for updates: `windows-x86_64`, `macos-aarch64`, `macos-x86_64`,
`linux-x86_64`, `linux-aarch64`, or `any` for scripts. The
[Lighthouse-Plugins](https://github.com/mcumbers/Lighthouse-Plugins) repo explains adding a
plugin to the catalog and releasing it.

To try a catalog without publishing it, a development build reads `LIGHTHOUSE_PLUGIN_CATALOG`
(the catalog's address, such as `http://127.0.0.1:8000/catalog.json`) and
`LIGHTHOUSE_CATALOG_KEY` (the public key to check it with: a throwaway pair from
`cargo packager signer generate`, signed with `cargo packager signer sign`).

## plugin.json

```json
{
  "id": "obs",
  "name": "OBS Studio",
  "version": "1.0.0",
  "protocol": 1,
  "run": ["lighthouse-obs"],
  "settings": [
    { "key": "url", "label": "WebSocket address", "type": "text", "default": "ws://127.0.0.1:4455" },
    { "key": "password", "label": "WebSocket password", "type": "secret" }
  ],
  "actions": [
    {
      "id": "scene",
      "name": "Switch scene",
      "controls": ["button", "knob_press"],
      "settings": [{ "key": "scene", "label": "Scene", "type": "select", "options": "dynamic" }],
      "feedback": { "label": true, "text": true, "active": true }
    }
  ],
  "data": [
    { "key": "stream.duration", "label": "Stream time", "type": "duration" }
  ]
}
```

| Field | Required | |
|---|---|---|
| `id` | yes | Letters, digits, `-` and `_`. Actions are referred to as `<id>.<action>`. `lighthouse`, `local` and `system` are taken; avoid `mackie` and `media` too, which Lighthouse uses internally |
| `name` | yes | Shown in the settings window |
| `version` | no | Shown in the Plugins panel |
| `protocol` | yes | `1`. A plugin with any other number isn't loaded |
| `run` | yes | The program and its arguments, run in the plugin's folder (see below) |
| `settings` | no | The plugin's own settings form ([form fields](#form-fields)). The values arrive in `initialize` |
| `actions` | yes | What can be bound ([actions](#actions)). Can be empty for a plugin that only publishes values |
| `data` | no | Values the plugin publishes for cards ([published values](#published-values)) |
| `cards` | no | Card types of its own ([cards](#cards)) |

**`run`:** a path (`./run.sh`, `bin/tool`) is relative to the plugin's folder. A bare name
(`lighthouse-obs`) is looked for in the plugin's folder, then next to the Lighthouse
executable (where plugins built and shipped with Lighthouse are), then on the `PATH`.
Interpreters work too: `["python", "main.py"]`, `["node", "index.js"]`. On Windows the
program runs without a console window.

### Actions

```json
{
  "id": "volume",
  "name": "Audio source volume",
  "controls": ["knob", "knob_turn"],
  "settings": [
    { "key": "input", "label": "Audio source", "type": "select", "options": "dynamic" },
    { "key": "step", "label": "Step per tick", "type": "number", "default": 2, "min": 1, "max": 20 }
  ],
  "feedback": {
    "value": { "min": 0, "max": 100, "optimistic": true, "per_tick": 2, "per_tick_setting": "step" },
    "label": true, "text": true, "active": true
  }
}
```

| Field | |
|---|---|
| `id`, `name` | The action's id within the plugin, and its name in the settings window |
| `controls` | Where it can be bound (below) |
| `settings` | The form shown for each binding ([form fields](#form-fields)). The values arrive in `binding.added` |
| `feedback` | Which feedback fields the action reports (below) |

**Controls:**

| Control | Gets |
|---|---|
| `button` | Presses and releases of a button: the four mute buttons, Mix, page left and right |
| `knob_turn` | Turns of a knob, while something else can be bound to its press |
| `knob_press` | Presses and releases of a knob, while something else can be bound to its turn |
| `knob` | The whole knob: turns and presses go to one binding, and its value drives the knob's card. The user can move the press to the button below, or turn it off; your plugin gets the same messages either way |

**Feedback** lists what the action reports, so the settings window and cards know what to
expect: `label`, `text`, `active`, `colour` and `list` ([below](#lists)) are `true` or `false`
(the default), and `value` describes the action's value:

| `value` field | |
|---|---|
| `min`, `max` | The range of the values the plugin reports. The screen shows it as 0-100% |
| `optimistic` | Move the value on screen as soon as the knob turns, before the plugin answers. Keeps knobs responsive over slow connections; the plugin's next report corrects it |
| `per_tick` | How far one knob step moves an optimistic value (default 1) |
| `per_tick_setting` | A binding setting that overrides `per_tick`, such as a "step" field |

### Lists

An action can offer a list to scroll through and pick from, such as OBS's scenes, playlists or
smart home presets. Give it `"list": true` in `feedback`, and bind it to the whole `knob`:

```json
{ "id": "scenes", "name": "Scene list", "controls": ["knob"], "feedback": { "label": true, "list": true } }
```

Report the items with `feedback`, when the action is bound and whenever they change:

```json
{ "binding": "c0.dial.knob", "label": "Scenes",
  "list": { "items": [{ "value": "game", "label": "Gameplay" }, { "value": "brb", "label": "Be Right Back" }],
            "selected": "game" } }
```

- **`items`**, in the order to show them. `value` is yours to recognise an item by, and must be
  unique in the list; `label` is what's shown.
- **`selected`** (optional) is the `value` of the item in effect now, such as the live scene.
  It's marked in the list. Leave it out if picking an item just does something.

Each report replaces the whole list. Send an empty one when there's nothing to offer, with the
reason in `text` ("OBS offline").

Lighthouse does the scrolling: turning the knob moves a highlight at once, without asking the
plugin. Pressing it sends `select` with the highlighted item's `value`; do it, then report the
list again with the new `selected`. The action doesn't get `press`, `release` or `turn`. A
highlight that's left alone for 10 seconds goes back to the selected item, so a later press
can't pick something forgotten.

To see the list, add a **List** card showing that knob. Other cards show the highlighted item
as the knob's text. In Rust, set `Feedback::list` and implement `Plugin::select`. Lighthouse
1.4.0 and later support lists.

### Form fields

The plugin's `settings` and each action's `settings` are lists of fields:

```json
{ "key": "scene", "label": "Scene", "type": "select", "options": "dynamic" }
```

| Key | |
|---|---|
| `key` | The value's name in the settings object the plugin receives |
| `label` | The field's label |
| `type` | `text`, `number`, `select`, `checkbox`, `colour` (`"#rrggbb"`) or `secret` (plugin settings only; see [settings and secrets](#settings-and-secrets)) |
| `default` | The value until the user changes it |
| `placeholder` | Hint text in an empty text field |
| `min`, `max`, `step` | Limits for a number |
| `options` | A select's choices, `[{ "value": "...", "label": "..." }]`, or `"dynamic"` to ask the plugin (the `options` request); the form has a button to ask again |
| `suggestions` | A list of values a text field offers while typing |
| `when` | Show the field only when other fields have certain values: `{ "mode": ["app", "device"] }` |

### Published values

`data` lists values the plugin knows on its own, not tied to a knob or button, such as OBS's
current scene or how long it's been streaming. Value, Meter and Status cards can show any of
them; the settings window lists them under the plugin's name.

```json
"data": [
  { "key": "scene.current", "label": "Current scene", "type": "text" },
  { "key": "stream.active", "label": "Streaming", "type": "bool" },
  { "key": "stream.duration", "label": "Stream time", "type": "duration" },
  { "key": "stats.cpu", "label": "OBS CPU", "type": "number", "unit": "%", "min": 0, "max": 100, "decimals": 1 }
]
```

| Field | |
|---|---|
| `key` | Letters, digits, `.`, `_` and `-`. Cards and themes refer to it as `<plugin id>.<key>`, e.g. `obs.stream.duration` |
| `label` | Its name in the settings window, and a card's default label |
| `type` | `text` (the default), `number`, `bool` (shown as On / Off), `duration` (seconds, shown as `4:05` or `1:02:05`) or `list` (an array of objects, for the plugin's [own cards](#cards)) |
| `unit` | Shown after a number, such as `%` or `fps` |
| `decimals` | Decimal places for a number (default 0) |
| `min`, `max` | The range a Meter card fills (default 0-100) |

Send values with the `data` notification whenever they change.

### Cards

A plugin can add card types to the layout editor, drawn its own way. The `weather` plugin in
[Lighthouse-Plugins](https://github.com/mcumbers/Lighthouse-Plugins) is a complete example.
It needs Lighthouse 1.4.0 or later: earlier versions ignore `cards`, and don't load a plugin with a
`list` value.

List them in `plugin.json`:

```json
"data": [
  { "key": "temp", "label": "Temperature", "type": "number", "unit": "°" },
  { "key": "icon", "label": "Icon name" },
  { "key": "days", "label": "Next days", "type": "list" }
],
"cards": [
  { "id": "current", "name": "Current weather", "description": "The weather now.",
    "default_size": [2, 2], "min_size": [1, 1],
    "settings": [{ "key": "size", "label": "Size", "type": "text", "default": "big" }] }
]
```

| Field | |
|---|---|
| `id`, `name`, `description` | Its id within the plugin (letters, digits, `-` and `_`), and what the layout editor says about it |
| `default_size`, `min_size` | In slots, across then down: a column is two slots across, and the screen is four down. Default `[2, 2]` and `[1, 1]` |
| `settings` | A form for each card ([form fields](#form-fields)) |

Draw them in **`assets/cards.html`**, in the plugin's folder, with a template for each card and
a stylesheet for them all:

```html
<style>
  .temp { font-size: 42px; color: var(--lh-text); }
  .lh-card[data-w="1"] .temp { font-size: 24px; }
</style>

<template data-card="current">
  <img class="icon" src="lh-plugin://weather/icons/{{data.weather.icon}}.svg">
  <div class="temp" data-size="{{card.settings.size}}">{{data.weather.temp}}°</div>
</template>
```

It's the same HTML and CSS, with the same placeholders and limits, as a theme's cards: see
[`themes.md`](themes.md#cards). The differences:

- **Values** are the plugin's own published ones, as `data.<plugin id>.<key>`. One that hasn't been
  sent is empty.
- **Classes get the plugin's id in front**: `.temp` above becomes `.weather-temp`, in the markup and
  the styles. That keeps plugins and themes out of each other's way. Write them without it.
- **Styles only reach the plugin's own cards.** `.lh-card` in a selector is the card itself; use its
  `data-w` and `data-h` to fit each size.
- **Colours** should come from the theme, so the card suits it: `var(--lh-text)`,
  `var(--lh-muted)` (secondary text), `var(--lh-track)` (the empty part of a bar) and
  `var(--lh-accent)` (the column's colour).
- **Pictures** are files in the plugin's `assets` folder (SVG, PNG or JPEG), at
  `lh-plugin://<plugin id>/<path in assets>`.
- **Lists:** where a `list` value's placeholder is, the card's `<template data-rows="CARD">` is
  repeated for each item, with `{{row.<key>}}` for the item's keys and `{{row.number}}`.

Themes can restyle or replace a plugin's cards, so keep class names and values steady between
versions.

To see changes to `cards.html` or the pictures, change anything in the settings window, such as
moving a card. A plugin whose cards have
a mistake isn't loaded, and the Plugins panel says why.

## Protocol

[JSON-RPC 2.0](https://www.jsonrpc.org/specification), one JSON object per line in UTF-8, on
the plugin's stdin (from Lighthouse) and stdout (to Lighthouse). Flush after every line.
Requests carry an `id` and need a response; notifications don't. Anything the plugin writes to
**stderr** goes into Lighthouse's log, tagged with its id, so log there, never to stdout.

**Binding ids** are opaque strings that name one place an action is bound, such as
`c3.dial.knob` or `g.mix.press`. Keep them only to send feedback; don't parse them.

### Lighthouse to the plugin

| Method | Kind | Params | What to do |
|---|---|---|---|
| `initialize` | request | `{ lighthouse, protocol, settings }` | Reply `{}`. `settings` holds the plugin's settings form values, secrets included. Reply with an error only to give up entirely: prefer reporting a `status` and carrying on |
| `binding.added` | notification | `{ binding, action, control, settings }` | One of your actions was bound: `action` is its id, `control` one of the controls above, `settings` its form values. Report its current state with `feedback`. An id you already have may be added again, which replaces it |
| `binding.removed` | notification | `{ binding }` | Forget it |
| `binding.visible`, `binding.hidden` | notification | `{ binding }` | Its column scrolled onto or off the screen. Optional: useful to stop polling for something nobody can see |
| `press`, `release` | notification | `{ binding }` | A button or knob was pressed or let go |
| `turn` | request | `{ binding, delta }` | A knob turned `delta` steps (positive is clockwise; fast turns give bigger steps). Reply `{}` once handled. Turns that arrive meanwhile are added together and sent as one, so a slow network call never builds a backlog |
| `select` | notification | `{ binding, value }` | An item was picked from the binding's [list](#lists): put it into effect, then report the list with the new `selected` |
| `options` | request | `{ action, field, settings }` | Reply with `[{ "value", "label" }]` for a `"dynamic"` select. `settings` holds the binding's form as filled in so far, for choices that depend on another field |
| `shutdown` | request | `{}` | Reply `{}`, then exit |

### The plugin to Lighthouse

All notifications:

| Method | Params | |
|---|---|---|
| `feedback` | `{ binding, value?, label?, text?, active?, colour?, list?, data? }` | The binding's state. Only the fields given change; the rest keep their last values |
| `status` | `{ connected, message? }` | The plugin's own connection (to OBS, a server, ...). Shown in the Plugins panel, and to themes |
| `data` | `{ values: { key: value } }` | New values for keys declared in `data`; only the changed ones are needed. `null` clears one: cards then show a dash |
| `wake` | `{}` | Wake the device from dimming or screen-off |
| `keep_awake` | `{ reason, on }` | Ask the device not to turn its screen off (`on: true`) until released (`on: false`). It still dims after its dim timeout; `wake` brings it back. `reason` tells requests apart and shows in the log |

**Feedback fields:**

| Field | | Where it shows |
|---|---|---|
| `value` | A number in the action's `value` range | Rings, knobs and meters, as 0-100% |
| `label` | A short name, such as a scene or source name | The card's title. A label the user typed in the settings window wins |
| `text` | A status line, such as `-8.1 dB` or `Recording` | Under the value; inside a ring |
| `active` | On or off, such as recording or live | The card's highlight |
| `colour` | `"#rrggbb"` | The light of the button the binding is on |
| `list` | `{ items, selected? }`, for [list actions](#lists) | List cards |
| `data` | An object of anything else, such as `{ "muted": true }` | Themes, as `<control>.data.<key>`. `muted: true` marks the card as muted |

### Errors and timeouts

- Reply to a request you can't do with a JSON-RPC error, such as
  `{"code": -32000, "message": "OBS isn't running"}`. For `options`, the message shows in
  the settings window.
- Unknown methods should get `-32601` (method not found); Lighthouse ignores notifications it
  doesn't know, so newer plugins degrade gracefully.
- `initialize` must be answered within 10 seconds, other requests within 10. A `turn` that
  isn't answered within 5 seconds is treated as done, and the next one is sent.

### An example session

```jsonc
// Lighthouse -> plugin
{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"lighthouse":"1.0.0","protocol":1,"settings":{"url":"ws://127.0.0.1:4455"}}}
// plugin -> Lighthouse
{"jsonrpc":"2.0","method":"status","params":{"connected":true,"message":"Connected"}}
{"jsonrpc":"2.0","id":1,"result":{}}

{"jsonrpc":"2.0","method":"binding.added","params":{"binding":"c0.button.press","action":"record","control":"button","settings":{}}}
{"jsonrpc":"2.0","method":"feedback","params":{"binding":"c0.button.press","label":"Record","text":"Stopped","active":false}}
{"jsonrpc":"2.0","method":"data","params":{"values":{"scene.current":"Gaming","stream.active":false}}}

{"jsonrpc":"2.0","id":2,"method":"turn","params":{"binding":"c1.dial.knob","delta":3}}
{"jsonrpc":"2.0","method":"feedback","params":{"binding":"c1.dial.knob","value":62,"text":"-8.1 dB"}}
{"jsonrpc":"2.0","id":2,"result":{}}

{"jsonrpc":"2.0","id":3,"method":"shutdown","params":{}}
{"jsonrpc":"2.0","id":3,"result":{}}
```

## Lifecycle

**Plugins keep running across config changes.** Saving a layout in the settings window
doesn't restart them: the new bindings are sent to the running process, so connections stay
up.

| When | What happens |
|---|---|
| Lighthouse starts | Each plugin is started and gets `initialize`, then a `binding.added` for each of its bindings |
| The user saves a layout | `binding.added` for new and changed bindings, `binding.removed` for ones that are gone |
| The user saves the plugin's settings | It gets `shutdown` and is started again at once with the new settings. Nothing else restarts |
| The user switches it off, removes it, or installs a new version | It gets `shutdown` (and the new version is started). Other plugins keep running |
| It crashes or exits | It's restarted after 1 second, then 2, 4, and so on up to 30 seconds between tries; the delay resets once it has run for a minute. Each restart replays every binding. Meanwhile it shows as disconnected, with the reason, its published values are cleared and its `keep_awake` requests are released |
| Lighthouse stops | It gets `shutdown`. Two seconds later its stdin is closed, and it's ended if it's still running |

**Exit when stdin closes.** If Lighthouse is killed, no `shutdown` arrives; end of input is
the signal to exit.

**Send values when they change, not on a timer.** The screen always shows the latest, so
updates faster than about 15 a second are wasted.

## Settings and secrets

The plugin's `settings` form appears in the settings window's **Plugins** panel. Saving it
restarts the plugin with the new values, which arrive in `initialize`.

- Ordinary values are saved in Lighthouse's config file, under `modules.<plugin id>`.
- **`secret` fields** (passwords, tokens) are kept in the system keychain: Credential Manager
  on Windows, the login keychain on macOS, GNOME Keyring or KWallet on Linux. They're never
  written to the config file and never
  sent back to the settings window, which only shows whether one is set. The keychain entry's
  service is `Lighthouse` and its account `<plugin id>.<field key>`. The plugin receives the
  value in `initialize` like any other setting.

## What themes see

Everything a plugin reports is available to the screen's theme:

| | Theme state |
|---|---|
| A binding's feedback | `<control>.value`, `.label`, `.text`, `.active`, `.data.<key>` for the control it's bound to, and the same on any card showing that control |
| Published values | `data.<plugin id>.<key>`, and `card.display` on a card showing it |
| The plugin's cards | `<template data-card="<plugin id>.<card id>">`, and classes starting with `<plugin id>-` ([restyling them](themes.md#plugins-cards)) |
| Connection | `module.<plugin id>.connected` and `.message` |

See [`themes.md`](themes.md) for the full list.

## Writing a plugin in Rust

The [`lighthouse-plugin`](../crates/lighthouse-plugin) crate handles the protocol. Implement
its `Plugin` trait (every method has a default, so implement only what you need) and call
`lighthouse_plugin::run` from `main`:

```rust
use lighthouse_plugin::{Binding, Feedback, Host, Plugin, async_trait};

#[derive(Default)]
struct Counter { count: i64 }

#[async_trait]
impl Plugin for Counter {
    async fn binding_added(&mut self, b: Binding, host: &Host) {
        host.feedback(&b.id, Feedback { value: Some(self.count as f64), ..Default::default() });
    }
    async fn turn(&mut self, binding: &str, delta: i32, host: &Host) {
        self.count += delta as i64;
        host.feedback(binding, Feedback { value: Some(self.count as f64), ..Default::default() });
    }
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    lighthouse_plugin::run(Counter::default()).await
}
```

- **`Plugin` methods:** `initialize`, `binding_added`, `binding_removed`, `visible`,
  `hidden`, `press`, `release`, `turn`, `options` and `shutdown`, one per message above.
  They run one at a time; knob turns that arrive during a slow one are added together.
- **`Host`:** `feedback`, `status`, `data`, `wake` and `keep_awake`. It can be cloned into a
  task for things that happen on their own, such as events from a server.
- Log with `eprintln!` or any logger writing to stderr.

The OBS plugin ([`plugins/obs`](../plugins/obs)) is a complete example: a WebSocket
connection, dynamic options, optimistic volume knobs and published values. Plugins in the
workspace build with `cargo build --release`, which puts them next to Lighthouse where `run`
finds them by name.

## Writing a plugin in another language

Anything that can read and write lines works:

1. Read stdin line by line and parse each line as JSON.
2. For a message with both `method` and `id`, reply with
   `{"jsonrpc":"2.0","id":<the same id>,"result":{...}}` (or `"error"`).
3. For one with `method` only, act on it; there's no reply.
4. Write each message as one line, and **flush stdout after every line**. Many languages
   buffer stdout when it isn't a terminal, which would hold messages back.
5. Exit on `shutdown`, or when stdin ends.

[`examples/plugins/counter/counter.py`](../examples/plugins/counter/counter.py) does all of
this in under seventy lines.

## Testing

- Run Lighthouse from a terminal (`cargo run --release -p lighthoused -- --plugins FOLDER`)
  to watch its log, which includes your plugin's stderr. `RUST_LOG=lighthouse_actions=debug`
  adds detail, such as notifications Lighthouse ignored and feedback for unknown bindings.
- The installed app logs to `%LOCALAPPDATA%\Lighthouse\logs` on Windows and
  `~/Library/Application Support/Lighthouse/logs` on macOS (tray menu → Open Log Folder).
- The Plugins panel shows each plugin's state, its `status` message, and why one couldn't be
  loaded.
