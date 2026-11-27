# Renderer spike

Answers the brief's renderer question: can HTML/CSS themes be turned into 800x480 JPEG
frames for the Mix Create fast and faithfully enough, and should that be CEF (full Chromium,
with JavaScript) or Blitz (a Rust HTML/CSS engine, no JS)?

Both spikes render the same test theme, [`theme/index.html`](theme/index.html), animate the
four knob values and the mute states every frame, and report per-stage timings. With
`--device` they also push every frame to a connected Mix Create (close the BEACN App first).
Sample frames are written to each spike's `out/` folder, which git ignores.

Results are in [`docs/renderer-findings.md`](../../docs/renderer-findings.md).

## Blitz

```
cd spikes/renderer/blitz
cargo run --release -- [--frames N] [--quality Q] [--device] [--theme file.html]
```

This is headless and CPU-only: no window, no GPU, and no runtime files to ship. Every frame
re-fills the template and re-parses the whole document, which is the worst case.

## CEF

```powershell
$env:CEF_PATH = "$env:USERPROFILE/.local/share/cef"
# CMake and Ninja ship with VS Build Tools:
$vs = "${env:ProgramFiles(x86)}/Microsoft Visual Studio/2022/BuildTools/Common7/IDE/CommonExtensions/Microsoft/CMake"
$env:PATH = "$env:PATH;$vs/CMake/bin;$vs/Ninja"
cd spikes/renderer/cef
cargo build --release
$env:PATH = "$env:PATH;$env:CEF_PATH/158.0.6/cef_windows_x86_64"   # libcef.dll etc.
./target/release/renderer-cef-spike.exe [--frames N] [--quality Q] [--device]
```

The first build downloads the CEF binaries (Chromium 158) into `CEF_PATH`. The page loads
once, and every frame calls the theme's own `setState()` in JavaScript. The spike measures
the time from that JS call until CEF hands back the repainted pixels. CEF re-launches the
same executable for its renderer, GPU and utility subprocesses.

Windows only for now. macOS needs the `.app` bundle layout from cef-rs's `bundle-cef-app`.
