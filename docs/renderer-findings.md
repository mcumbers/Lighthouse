# Renderer spike findings

Spike code: [`spikes/renderer`](https://github.com/mcumbers/Lighthouse/tree/5e259e2/spikes/renderer) (removed from the repo after the spikes; that link is the last commit that had it). It ran on Windows 11 against the Mix Create on 2026-11-27.

The question from the brief: how should HTML/CSS themes become 800x480 JPEG frames? The options are CEF (full Chromium, with JavaScript) and Blitz (a Rust HTML/CSS engine, no JavaScript).

Both spikes render the same test theme, [`theme/index.html`](https://github.com/mcumbers/Lighthouse/tree/5e259e2/spikes/renderer/theme/index.html). It's a realistic generic-mode screen using grid, flex, CSS custom properties inside `calc()`, conic and linear gradients, shadows, rounded corners, a `::after` badge, and text that changes every frame. The knob values and mute states animate every frame.

![Blitz and CEF rendering the same frame](images/renderer-compare.png)

## Results

| | Blitz `0.3.0-beta.6` | CEF `158.0.6` (Chromium 158) |
|---|---|---|
| How a frame updates | Re-fill template, re-parse, layout, paint (CPU) | Page loaded once; JS `setState()` then wait for repaint |
| Time per frame, before encoding | **~6.8 ms** (parse 0.6 + layout 3.0 + paint 3.1) | **~8–10 ms** from the JS call to pixels delivered (bounded by CEF's 60 fps frame clock) |
| JPEG encode, q80 | ~6.5 ms, ~43 KB | ~7 ms, ~42 KB |
| End to end on the Mix Create | **12.7 fps** | **12.7 fps** |
| Startup | instant (first frame ~27 ms) | 0.7 s warm, 1.7 s cold, to first paint |
| Memory | **~26 MB**, 1 process | **~280–355 MB**, 6–7 processes |
| What ships | one 19 MB executable | 1.4 MB executable + **~415 MB CEF runtime** (`libcef.dll` alone is 288 MB; 51 MB of it is locales, mostly removable) |
| JavaScript | none (an experimental Boa-based `blitz-vibey-script` exists, unpublished) | full V8 |
| Rendering fidelity on the test theme | two defects, see below | exactly as authored |
| Build requirements | plain `cargo build` | CMake + Ninja (bundled with VS Build Tools) and a ~430 MB download on first build |
| macOS | same crate, no extra steps expected (not yet run) | needs a proper `.app` bundle with helper apps (cef-rs ships `bundle-cef-app`); not yet run |

**Speed doesn't decide this.** Both renderers produce a frame in under 10 ms, while the device takes about 63 ms to accept a full frame, so both hit the same 12.7 fps ceiling the device spike measured. Rendering is only about 10–15% of each frame's time budget either way.

## Blitz fidelity gaps found

1. **The hard-stop gradient shorthand is not supported.** In CSS, a colour stop positioned at `0` (or anywhere before the previous stop) is clamped to the previous stop's position, giving a hard edge. Blitz uses the value literally, so `conic-gradient(red 30%, #444 0)` paints solid red, as does the `linear-gradient` equivalent. This is why every Blitz ring above reads as full. The workaround is to repeat the position (`red 30%, #444 30%`); conic gradients themselves work. Isolated with a test page during the spike.
2. **Horizontal margins on inline elements are ignored.** Both the `MUTED` badge (`::after`, `margin-left: 8px`) and the `<small>` subtitle (`margin-left: 10px`) sit flush against the preceding text.

Everything else in the theme matched Chromium: fonts and weights, `tabular-nums`, grid and flex layout, `var()` inside `calc()`, linear and conic gradients, `box-shadow` including `inset`, `border-radius`, `overflow: hidden`, and `::after` content.

These are the kinds of gaps theme authors would hit. They'll write themes in a normal browser, so every gap shows up as "it looks right in Chrome but wrong on the device".

## Decision

**Blitz, with declarative themes (owner decision, 2026-11-27).** The reasoning is below.

## Recommendation

**Put the renderer behind the `Renderer` trait (as the brief proposes) and start with Blitz. Keep CEF as a second backend to add if themes turn out to need JavaScript.**

- The daemon runs all the time in the background. A 26 MB single binary versus about 300 MB of RAM and a 415 MB runtime is a large difference for a controller utility. That runtime also needs Chromium security updates and a more complex macOS bundle.
- Neither renderer is faster on the device, so CEF's extra cost buys only fidelity and JavaScript.
- Fidelity gaps can be handled by documenting known-unsupported CSS in the theme guide, and possibly by linting themes. Blitz is in active development; the gaps found were small and have workarounds.
- **This settles the brief's open JavaScript question in favour of declarative themes**: HTML/CSS plus data bindings (`{{value}}`, CSS custom properties, state classes like `muted`), rendered from daemon state. Custom components become reusable HTML/CSS snippets with bindings, not scripts. If users later need real scripting, the CEF backend is proven and can be added behind the same trait.
- The settings window's live preview should show the **actual JPEG frames sent to the device** (the brief already says this), not a separate browser rendering. The preview then always matches the hardware, whichever renderer is used.

### What CEF would still be best for

- Themes with real logic or animation in JavaScript.
- Pixel-exact parity with what authors see in Chrome.
- A future "load any web page onto the device" feature.

## Next steps this suggests

- Turn the binding approach into a minimal theme format: a template plus a CSS custom-property contract. The spike's `{{state_css}}` / `{{v1}}` scheme is a starting point.
- Re-parsing every frame costs under 1 ms, so it's fine for now. Patching the Blitz DOM in place is an optimisation for later.
- **Dirty rectangles:** compare each rendered frame against the previous one and send only changed regions as partial JPEGs. The device spike showed partial updates cost about 12 ms against about 63 ms for a full frame. This gain is much bigger than any difference between the renderers.
- Run the Blitz spike on macOS to confirm it needs nothing extra.

## Reproducing

See [`spikes/renderer/README.md`](https://github.com/mcumbers/Lighthouse/tree/5e259e2/spikes/renderer/README.md). The CEF build needs CMake and Ninja on PATH; VS Build Tools ships both under `Common7/IDE/CommonExtensions/Microsoft/CMake`.
