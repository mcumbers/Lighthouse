# Lighthouse

A custom utility for the BEACN Mix Create: map its knobs and buttons to actions, and drive
its 800x480 screen from HTML/CSS themes. Targets Windows and macOS.

Status: early. The daemon connects to the device, routes knob and button input to **action
modules** through a bindings config with pages, and renders their feedback to the screen
(through a theme) and the button LEDs. Built-in modules: `system` (volume and mute with live
levels, keystrokes, scrolling, media keys, launching apps; volume is Windows-only so far) and `local`.
The settings UI connection and plugins are next. See [`docs/BEACN_PROJECT_BRIEF.md`](docs/BEACN_PROJECT_BRIEF.md) for the
plan and [`docs/actions-design.md`](docs/actions-design.md) for how actions work.

## Run the daemon

Close the official BEACN App first (it holds the device exclusively), then:

```
cargo run --release -p lighthoused
```

- `--config path/to/bindings.json` uses different bindings (default: `config/default.json`).
- `--theme path/to/index.html` renders a different theme (default: `themes/default/index.html`).
- `--quality 1-100` sets the JPEG quality (default 80).
- `--exit-after SECONDS` shuts down cleanly after a while; useful for testing.
- `RUST_LOG=lighthoused=debug` logs every frame with its render and send times.

**Stop it with Ctrl+C or by closing its window, never by killing the process.** Killing it
while an image is being sent can freeze the Mix Create until it is unplugged.

Windows builds need the MSVC toolchain (Visual Studio Build Tools, C++ workload).

## Layout

| Path | What |
|---|---|
| `crates/lighthouse-core` | Input events, `Controller` and `Renderer` traits, theme binding, frame diffing |
| `crates/lighthouse-actions` | Action modules: the module contract, bindings config, feedback, and the built-in `local` module |
| `crates/lighthouse-system` | The `system` module: volume, mute, keystrokes, scrolling, media keys, launch, open |
| `crates/lighthouse-beacn` | Mix Create backend on [beacn-lib](https://github.com/beacn-on-linux/beacn-lib) |
| `crates/lighthouse-render-blitz` | Renderer using [Blitz](https://github.com/DioxusLabs/blitz) |
| `crates/lighthoused` | The daemon |
| `config/default.json` | Default bindings: a Desk page (real system audio and media keys) and three `local` demo pages |
| `themes/default` | Default theme. Its header comment documents the state a theme can use |
| `ui/settings` | Settings UI prototype (not yet connected to the daemon) |
| `spikes/` | Throwaway experiments that answered the early questions |
| `docs/` | Brief and findings: [device](docs/spike-findings.md), [renderer](docs/renderer-findings.md), [core loop](docs/core-findings.md) |
