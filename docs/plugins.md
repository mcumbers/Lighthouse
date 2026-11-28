# Plugins

A plugin adds actions to Lighthouse from a separate program: an integration with OBS, Home
Assistant, or anything else. Plugins can be written in any language. Lighthouse runs each one
as a child process and talks to it over its stdin and stdout.

Plugins appear in the settings UI next to the built-in actions, and they work the same way:
- a plugin receives presses, releases and knob turns for its bindings;
- it reports **feedback** (a value, label, text, on/off state, LED colour), which Lighthouse
  shows on the screen and the button lights.

See [`actions-design.md`](actions-design.md) for the concepts (modules, actions, bindings,
feedback).

## Installing

A plugin is a folder holding a `plugin.json`. Lighthouse looks for plugin folders in:

1. the `plugins` folder shipped with Lighthouse (in this repo: `plugins/`);
2. `plugins` in your Lighthouse config folder: `%APPDATA%\Lighthouse\plugins` on Windows,
   `~/Library/Application Support/Lighthouse/plugins` on macOS;
3. each folder given with `--plugins FOLDER` (repeatable).

If two folders have a plugin with the same id, the later one wins, so your own copy replaces a
shipped one. Restart Lighthouse after adding or removing a plugin.

Plugins run with your permissions, like Stream Deck plugins. Only install ones you trust.

## Settings and secrets

A plugin declares its own settings form, such as a server address and a password. Edit it
in the settings UI's **Plugins** panel.

- **Saving restarts that plugin** with the new settings. Nothing else restarts.
- Ordinary values are saved in the config file under `modules.<id>`.
- **Fields of type `secret`** (passwords, tokens) are kept in the OS keychain: Credential
  Manager on Windows, the login keychain on macOS. They are never written to the config file
  and never sent back to the settings page. The keychain entry's service is `Lighthouse` and
  its account is `<plugin id>.<field>`.
  - On macOS, saving, reading and forgetting a secret worked without a keychain prompt when
    tested. A rebuilt program could still be asked once for access, because macOS ties a
    keychain entry to the program that created it.

## Lifecycle

**Plugin processes outlive config saves.** Saving a config doesn't restart plugins. The new
bindings are sent to the running process, so connections such as OBS's stay up.

| Event | What happens |
|---|---|
| Lighthouse starts | Each plugin starts and gets `initialize`, then a `binding.added` for each of its bindings |
| A config is saved | The plugin gets `binding.added` for the new bindings and `binding.removed` for the ones that are gone. An id it already had may be added again, which is a replace |
| It crashes or exits | It is restarted after 1 s, then 2, 4, up to 30 s between tries. The delay resets after it has run for a minute. Each restart replays every binding. Meanwhile the module shows as disconnected, with the reason, and its published values are cleared |
| Its settings are saved | It gets `shutdown` and is started again at once with the new settings |
| Lighthouse stops | It gets `shutdown`. Two seconds later its stdin is closed, and it is ended if it's still running |

**Exit when stdin closes.** If Lighthouse is killed, no `shutdown` arrives, so treat end of
input as the signal to exit.

Logs go to **stderr**. Each line lands in Lighthouse's log, tagged with the plugin's id.

## plugin.json

```json
{
  "id": "obs",
  "name": "OBS Studio",
  "version": "0.1.0",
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
  ]
}
```

| Field | |
|---|---|
| `id` | Letters, digits, `-` and `_`. Actions are bound as `<id>.<action>`. `lighthouse`, `local` and `system` are taken |
| `protocol` | Must be `1` |
| `run` | The program and its arguments, started in the plugin's folder. A path (`./run.sh`, `bin/tool`) is relative to the folder. A bare name is looked for in the folder, then next to the Lighthouse executable (where plugins built with Lighthouse end up), then on the PATH. `["python", "main.py"]` works too |
| `settings` | The plugin's own settings form; its values arrive in `initialize` |
| `actions` | What can be bound, in the same format as built-in modules' manifests ([`actions-design.md`](actions-design.md), "What a module declares") |
| `data` | Optional: values the plugin publishes for cards to show, not tied to any knob or button (see below) |

**Form fields** (`settings` of the plugin and of each action):
- **Types:** `text`, `number`, `select`, `checkbox`, `colour`, `secret`.
- **Optional keys:** `label`, `default`, `placeholder`, `min`/`max`/`step`, `when` (show
  only when another field has one of the listed values) and `suggestions` (a text field's
  hints).
- **Select options:** a select lists its choices in `options` (`[{ "value", "label" }]`).
  `"options": "dynamic"` asks the plugin instead (the `options` request), so it can list
  things such as OBS's scenes.

**Controls:**
- `button`: the mute, Mix and page buttons;
- `knob_turn`, `knob_press`: half a knob;
- `knob`: the whole knob, where one binding gets turns and presses and drives the knob's
  display.

**Feedback.** `feedback` says which fields an action reports. `value` gives a range:
`{ "min", "max", "optimistic", "per_tick", "per_tick_setting" }`. With `optimistic`, the
screen moves the value as soon as the knob turns, before the plugin answers.

**Published values.** `data` lists values the plugin knows about on its own, such as OBS's
current scene or how long it's been streaming. Screen cards (Value, Meter and Status) can show
any of them; the settings UI lists them under the plugin's name.

```json
"data": [
  { "key": "scene.current", "label": "Current scene", "type": "text" },
  { "key": "stream.active", "label": "Streaming", "type": "bool" },
  { "key": "stream.duration", "label": "Stream time", "type": "duration" },
  { "key": "stats.cpu", "label": "OBS CPU", "type": "number", "unit": "%", "min": 0, "max": 100, "decimals": 1 }
]
```

- **`key`:** letters, digits, `.`, `_` and `-`. A card refers to it as `<plugin id>.<key>`,
  e.g. `obs.stream.duration`.
- **`type`:** `text` (the default), `number`, `bool` or `duration` (seconds, shown as
  `1:02:05` or `4:05`).
- **Numbers:** `unit` is shown after the value, `decimals` sets the decimal places (default
  0), and `min`/`max` give the range a Meter card fills (default 0-100).

Send values with the `data` notification below, whenever they change. Send `null` for a value
that no longer means anything, such as when the plugin loses its service: cards then show a
dash. Lighthouse keeps the latest of each, so a value sent once stays shown.

## Protocol

JSON-RPC 2.0, one JSON object per line, UTF-8. Requests carry an `id` and need a response;
notifications don't. Binding ids are opaque strings, such as `c3.dial.knob`; keep them only to
report feedback.

**Lighthouse to the plugin:**

| Method | Kind | Params | Reply |
|---|---|---|---|
| `initialize` | request | `{ lighthouse, protocol, settings }` | `{}`, or an error to give up (prefer reporting a `status` and carrying on) |
| `binding.added` | notification | `{ binding, action, control, settings }` | Report the binding's current state with `feedback` |
| `binding.removed` | notification | `{ binding }` | |
| `binding.visible` / `binding.hidden` | notification | `{ binding }` | Its column scrolled onto or off the screen. Optional to use |
| `press` / `release` | notification | `{ binding }` | |
| `turn` | request | `{ binding, delta }` | `{}` once handled. Turns that happen meanwhile are added together and sent as one, so a slow network call never builds a backlog. Positive is clockwise |
| `options` | request | `{ action, field, settings }` | `[{ "value", "label" }]` for a dynamic select. `settings` holds the binding's fields as entered so far |
| `shutdown` | request | `{}` | `{}`, then exit |

**The plugin to Lighthouse** (all notifications):

| Method | Params | |
|---|---|---|
| `feedback` | `{ binding, value?, label?, text?, active?, colour?, data? }` | Only the fields given change. `colour` is `"#rrggbb"`, for the light of the button the binding is on. `data` holds anything else for themes, e.g. `{ "muted": true }` |
| `status` | `{ connected, message? }` | The plugin's own connection (to OBS, a server, ...), shown in the settings UI and to themes as `module.<id>.connected` / `.message` |
| `wake` | `{}` | Wake the device from dimming or screen-off |
| `keep_awake` | `{ reason, on }` | Hold or release a request that stops the device dimming or turning its screen off. Released automatically if the plugin stops |
| `data` | `{ values: { key: value } }` | New values for keys declared in `data` (only the ones that changed are needed). `null` clears one. All of them are cleared if the plugin stops. The screen always shows the latest, so more than about 15 updates a second is wasted |

A session, abridged:

```jsonc
// Lighthouse -> plugin
{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"lighthouse":"0.1.0","protocol":1,"settings":{"url":"ws://127.0.0.1:4455"}}}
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

## Writing one

- **Rust:** use the [`lighthouse-plugin`](../crates/lighthouse-plugin) crate. Implement its
  `Plugin` trait and call `lighthouse_plugin::run` from `main`. The OBS plugin
  ([`plugins/obs`](../plugins/obs)) is a complete example. Workspace plugins build with
  `cargo build --release` and land next to `lighthoused`, where `run` finds them by name.
- **Any other language:** read lines from stdin, write lines to stdout, and flush after each
  one. [`examples/plugins/counter`](../examples/plugins/counter) is a whole plugin in about
  sixty lines of standard-library Python. Try it with
  `cargo run --release -p lighthoused -- --plugins examples/plugins`, then bind
  "Counter (example) > Count" to a knob.

The protocol is tested end to end in `crates/lighthouse-plugin/tests/host.rs`: turns and
feedback through a real host, a new host taking over without a restart, crash recovery and
settings changes.
