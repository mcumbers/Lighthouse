# BEACN Mix Create Utility: Project Brief

Handoff from a planning conversation. Items marked **(decided)** came from the owner; items marked **(proposal)** are suggestions that still need validating. Source will be public on GitHub; the owner is the main user for now. Signing/notarization and public builds come later.

## Goal

A custom utility app for the BEACN Mix Create (USB audio controller: 4 knobs, left/right buttons, 5" 800x480 colour display). Target platforms: **Windows and macOS (decided)**. The owner currently develops on Windows.

## Required features (decided)

1. **Generic controller mode:** map knobs and buttons to macros, scripts, launching programs, and similar actions.
2. **Mock Mackie Control Protocol (MCU) mode:** the app presents itself to a DAW as a Mackie Control surface; the Mix Create controls it, and DAW feedback (track names, levels) is drawn on the device screen.
3. **Display output:** the app draws what appears on the device screen and sends MJPG frames from an internal canvas to the device.
4. **Themeable canvas:** the canvas is rendered from HTML/CSS so users can write their own themes and custom components for generic mode.
5. **Settings UI** with a **live preview** of the feed being sent to the hardware.

## Known building blocks

- **beacn-lib** (Rust, from the beacn-on-linux GitHub org) is expected to handle device communication. It uses `nusb` for USB. **Unverified:** Windows and macOS support, Mix Create support, and whether it exposes display/frame output. Check its README and examples first.
- The official BEACN App is Windows-only and may conflict with this app for device access. Test coexistence.

## Proposed architecture (proposal)

- **Core daemon** in Rust, `tokio` event bus, local HTTP/WebSocket API. The UI is a client of that API.
- **Device layer:** wrap beacn-lib behind a `Controller` trait (input events in, frames out).
- **Modes:** trait-based. A Generic mode and an MCU mode each handle input events and produce a state snapshot for rendering.
- **Config:** serde with TOML/JSON, hot reload via `notify`.
- **Generic actions:** `std::process::Command` (launch), `enigo` (keystrokes), `obws` (OBS), HTTP/OSC/MIDI senders. Embedded scripting via Lua (`mlua`) or JS (`rquickjs`).
- **MCU mode:** `midir` for MIDI ports, `midly` for parsing. The Mackie protocol (handshake sysex, pitch-bend faders, V-pot CCs, LCD text sysex, meters) is hand-written.
- **Rendering:** state -> HTML/CSS -> 800x480 bitmap -> JPEG (`jpeg-encoder` or `turbojpeg`) -> device. Re-render only on state change; encode off the main thread. Put the renderer behind a `Renderer` trait.
- **Renderer: Blitz (decided, 2026-11-27, after the renderer spike; see [renderer-findings.md](renderer-findings.md)).** Themes are declarative HTML/CSS with data bindings, no JavaScript in the renderer. Logic lives in the daemon and its embedded scripting (Lua is the likely choice, not yet decided). CEF stays a proven fallback behind the `Renderer` trait.
- ~~**Renderer choice (leaning CEF):** CEF offscreen rendering (`cef` crate from the Tauri org; verify maturity) gives full web compatibility and real JS for custom components, and lets the settings window use the same engine, so the preview matches the device exactly. Costs: roughly 200-300MB bundle, Chromium security updates, macOS bundle layout. Alternative for a lightweight prototype: Blitz (DioxusLabs), a Rust HTML/CSS engine with no JS.~~ *(superseded)*
- **Preview:** stream the same JPEG frames that go to the device to the settings window.
- **Platform traits from day one:** `VirtualMidi`, `InputInjector`, `Autostart`.

## Platform risks

- **Virtual MIDI on Windows:** apps can't create virtual MIDI ports natively. Options: loopMIDI (user-installed), teVirtualMIDI SDK, or Windows MIDI Services on Windows 11. macOS works directly via CoreMIDI.
- **macOS:** Accessibility permission for keystroke injection; CEF needs a proper `.app` bundle layout; signing/notarization needed only when publishing builds. Use a GitHub Actions macOS runner rather than cross-compiling.
- **Windows:** WinUSB driver binding for the device; input injection into elevated apps requires running elevated.

## First step: spike before building anything else

Prove on both Windows and macOS: (1) enumerate and open the device through beacn-lib, (2) read knob/button events, (3) push one static JPEG to the screen. This settles the biggest unknowns (library platform support, display API, driver conflicts) before the rest is built.

## Suggested order after the spike

1. Device trait + event bus + frame loop with a hard-coded JPEG.
2. Renderer spike: CEF offscreen -> JPEG at 800x480 (Blitz as fallback).
3. Generic mode with a minimal action set and config file.
4. Settings UI + live preview.
5. MCU mode (with per-OS virtual MIDI).
6. Theme/component format and docs.

## Open questions

- ~~Do custom components need JavaScript, or are declarative themes with data bindings enough? (Decides CEF vs Blitz.)~~ Answered: declarative themes with data bindings; renderer is Blitz.
- Which virtual MIDI route on Windows?
- ~~What JPEG parameters does the device accept (quality, baseline vs progressive, frame rate)?~~ Mostly answered in [spike-findings.md](spike-findings.md): baseline JPEG at any quality; ~13 fps full frames, ~12 ms partial updates. Progressive is untested.
