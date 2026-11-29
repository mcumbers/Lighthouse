# Lighthouse

A custom utility for the BEACN Mix Create: map its knobs and buttons to actions, and drive
its 800x480 screen from HTML/CSS themes. Targets Windows and macOS.

Status: early. The daemon connects to the device, routes knob and button input to **action
modules** through a bindings config of columns, and renders their feedback to the screen
(through a theme) and the button LEDs. Built-in modules: `system` (volume and mute with live
levels, keystrokes, scrolling, media keys, launching apps; per-app volume is Windows-only) and `local`.
**Plugins** add more actions from separate programs in any language. The first is OBS Studio
(scenes, recording, streaming, audio). The settings UI is served by the daemon and edits the
live config, including the screen's layout: cards (rings, compact knobs, buttons, values,
meters, status lights, pictures and videos, text, a clock) placed on a grid of slots, which
can span columns.
Cards can show values plugins publish, such as OBS's stream time or current scene. See [`docs/BEACN_PROJECT_BRIEF.md`](docs/BEACN_PROJECT_BRIEF.md) for the
plan and [`docs/actions-design.md`](docs/actions-design.md) for how actions work.

## Run the daemon

Close the official BEACN App first (it holds the device exclusively), then:

```
cargo build --release
cargo run --release -p lighthoused
```

and open the settings UI at <http://127.0.0.1:4747/> to map the knobs and buttons.

`cargo build --release` builds everything, including the plugins in `plugins/` (such as OBS's).
`cargo run -p lighthoused` only rebuilds the daemon, so run the full build again after
changing or pulling plugin code.

- Your bindings live in `%APPDATA%\Lighthouse\config.json` (macOS:
  `~/Library/Application Support/Lighthouse/config.json`). The file is created from
  `config/default.json` on first run, and the settings UI saves to it.
- `--config path/to/bindings.json` uses (and saves to) a different file.
- `--no-device` runs without the Mix Create. The screen is rendered for the settings UI's
  preview only, which is handy for UI and theme work.
- `--port N` changes the settings UI port, and `--no-api` turns it off.
- `--theme path/to/index.html` renders a different theme (default: `themes/default/index.html`).
- `--plugins FOLDER` loads plugins from another folder too, e.g. `--plugins examples/plugins`
  for the example Python plugin. See [`docs/plugins.md`](docs/plugins.md).
- Screen brightness, dimming, screen-off, button lights and picture (JPEG) quality are **device settings**. Set them in the settings UI's **Device** panel, or in the config's `device` section (defaults: brightness 40, dim after 3 min, screen off after 15 min with the lights, quality 100; either timer can be "never").
- `--exit-after SECONDS` shuts down cleanly after a while; useful for testing.
- `RUST_LOG=lighthoused=debug` logs every frame with its render and send times.

**Stop it with Ctrl+C or by closing its window, never by killing the process.** Killing it
while an image is being sent can freeze the Mix Create until it is unplugged.

Windows builds need the MSVC toolchain (Visual Studio Build Tools, C++ workload).

## Layout

| Path | What |
|---|---|
| `crates/lighthouse-core` | Input events, `Controller` and `Renderer` traits, theme binding, frame diffing |
| `crates/lighthouse-actions` | Action modules: the module contract, bindings config, feedback, the plugin host, and the built-in `local` module |
| `crates/lighthouse-plugin` | SDK for writing plugins in Rust |
| `crates/lighthouse-system` | The `system` module: volume, mute, keystrokes, scrolling, media keys, launch, open |
| `crates/lighthouse-beacn` | Mix Create backend on [beacn-lib](https://github.com/beacn-on-linux/beacn-lib) |
| `crates/lighthouse-render-blitz` | Renderer using [Blitz](https://github.com/DioxusLabs/blitz) |
| `crates/lighthoused` | The daemon |
| `plugins/obs` | OBS Studio plugin ([setup](plugins/obs/README.md)) |
| `examples/plugins/counter` | A whole plugin in plain Python, for writing your own |
| `config/examples/` | Example configs, e.g. `alternate.json` for the Alternate (hold) layer and `cards.json` for a screen layout |
| `config/default.json` | Default bindings: a Desk group (system audio, scrolling, media keys), a Demo group of `local` knobs, and screen and display brightness columns |
| `themes/default` | Default theme. Its header comment documents the state a theme can use |
| `ui/settings` | Settings UI, served by the daemon |
| `docs/plugins.md` | Installing and writing plugins: `plugin.json`, the protocol, lifecycle, secrets |
| `docs/` | Brief and findings: [device](docs/spike-findings.md), [renderer](docs/renderer-findings.md), [core loop](docs/core-findings.md) |
