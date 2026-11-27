# Core loop findings

The first version of the daemon (`crates/`) ran against the Mix Create on Windows on 2026-11-27.

## What's built

```
crates/
  lighthouse-core          input events, Controller + Renderer traits, theme binding, frame diffing
  lighthouse-beacn         Controller for the Mix Create (beacn-lib v0.4.4)
  lighthouse-render-blitz  Renderer using Blitz, headless on the CPU
  lighthoused              the daemon: connect, input -> state -> theme -> render -> diff -> device
themes/default/            the default generic-mode theme
```

The flow for each change:

1. **Device input.** beacn-lib reports a button or knob event. `lighthouse-beacn` maps it to `lighthouse_core::input::InputEvent`, using the same control ids as the settings UI (`dial1`, `mute1`, `mix`, `page_left`, ...).
2. **State update.** The daemon's main task applies the event to `AppState`. If anything visible changed, it publishes a flat key/value snapshot on a `watch` channel and updates only the LEDs whose colour changed.
3. **Rendering.** The display thread owns the Blitz renderer. It binds the snapshot into the theme (`{{dial1.value}}` placeholders, plus `--dial1-value` CSS properties), renders 800x480, and compares the result with what the device already shows.
4. **Sending.** It sends one JPEG covering the changed area, or a full frame if that area exceeds half the screen. Because of the `watch` channel, a fast knob spin coalesces to the newest state; stale frames are never queued.

**Lifecycle.** If the device is missing, or the BEACN App holds it, the daemon logs the reason once and retries every 2 s. If the device is unplugged, it waits for it to return. On Ctrl+C, a console window close (Windows), or `--exit-after N`, it finishes the in-flight image, blanks the device, and releases it.

## Measurements

The daemon is driven by real knob and button input. Render times use the default theme; sends are measured until the device accepts the image.

| | First version (separate regions) | Final (one bounding box) |
|---|---|---|
| Render (bind + Blitz) | ~7.0 ms | ~7.0 ms |
| Partial update send | 41 ms average | **13.2 ms** average (median 13.1, max 16.9) |
| Full frame send (after the first) | ~28 ms | ~27 ms |
| First frame after connecting | ~357 ms | ~357 ms |

**The key finding: every image message costs about 12 ms, however small.** One knob turn changes the number, the ring and the bar, which are three or four separate strips in one column. Sending them as separate images cost about 12 ms each (measured: 1 region 12.5 ms, 2 regions 24.4 ms, 3 regions 36.3 ms, 4 regions 49.1 ms). Merging them into their bounding box (about 128x320 px) sends one image in about 13 ms. The device spike's "~12 ms for a partial update" was really this per-message cost.

Full-frame cost depends on load. An isolated full frame takes about 27 ms. Back-to-back full frames in the device spike's benchmark settled at 63–74 ms, presumably while the device decodes. The planner therefore sends one image and only switches to a full frame for large changes (`DiffSettings` in `lighthouse-core/src/frame.rs`).

End to end, a knob turn reaches the screen in about 20 ms: roughly 7 ms rendering plus 13 ms sending, so about 50 updates per second.

## Known limits and next steps

- `AppState` is a stand-in: three pages of four channels with placeholder labels. Real mappings and actions come next, from the config format the settings UI already writes.
- The theme is loaded once at startup. Hot reload (`notify`) is a natural next step for theme authors.
- **Button lighting:** beacn-lib's `ButtonLighting::Dial1`–`Dial4` light the **mute buttons** under the knobs, not the knobs, which have no LEDs (verified with `cargo run --release -p lighthoused --example light_test`). Lighthouse calls them `Light::Mute(n)`. A mute button glows red when its channel is muted and in the channel's colour otherwise.
- Not yet run on macOS; nothing in it is Windows-specific apart from the console-close handler.
- The settings UI doesn't talk to the daemon yet. The local HTTP/WebSocket API from the brief is still to come.
