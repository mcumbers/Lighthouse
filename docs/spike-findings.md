# Device spike findings

Spike code: [`spikes/device`](https://github.com/mcumbers/Lighthouse/tree/5e259e2/spikes/device) (removed from the repo after the spikes; that link is the last commit that had it). It ran against real hardware on 2026-11-27, on Windows and macOS.

| Platform | Enumerate + open | Input events | JPEG to screen | Status |
|---|---|---|---|---|
| Windows 11 Pro (26300) | ✅ | ✅ | ✅ | **Passed** (exclusive with the BEACN App, see below) |
| macOS | ✅ | ✅ | ✅ | **Passed**, with no code or driver changes |

## Setup

- Device: BEACN Mix Create, USB `33AE:0007`, serial `0071230500083`, firmware `1.2.1.84`.
- Library: `beacn-lib` **v0.4.4**, git tag `v0.4.4`. It is not published on crates.io, so it is pulled as a git dependency. MIT licence, by Craig McLure. Built on `nusb 0.2.7`.
- Toolchain: Rust 1.100 stable, MSVC target, VS 2022 Build Tools (C++ workload).

## macOS result

The owner ran the same spike unchanged on a MacBook, using the stable Rust toolchain and Xcode Command Line Tools. It enumerated and opened the Mix Create, all buttons and dials reported events, and the test card and level meters drew correctly. It needed no setup beyond the toolchain. On macOS `nusb` goes through IOKit, and as on Windows, no other software holds the control interface.

**The spike's goal is met on both target platforms.** beacn-lib can be the device layer as planned in the brief.

## Answers to the brief's unknowns

**Library support.** beacn-lib explicitly supports the Mix Create: it has `BeacnMixCreate` and `get_beacn_mix_create_device()`. It has no OS-specific code and is built on `nusb`, so it works unchanged on both Windows and macOS. It also supports async (`tokio` feature) and hot-plug (`spawn_hotplug_handler`, `watch_hotplug_devices`).

**Driver.** On Windows the official BEACN driver package already binds interface 0 (`MI_00`) to **WinUSB**. Audio sits on `MI_01` and uses BEACN's own TUSB audio driver. No Zadig, INF, or driver swap is needed, and audio keeps working while we hold interface 0.

**Display API.** `Message::Image(x, y, Arc<Vec<u8>>)` takes a baseline JPEG, which the `image` crate's encoder produces. The library validates the bounds, splits the image into 1024-byte chunks, and supports **partial updates** at any (x, y) offset. Other messages: `DisplayBrightness(1..=100)`, `DisplayDimTime(30..=300s)`, `ButtonBrightness(0..=10)`, `ButtonColour(ButtonLighting, RGBA)`, `Enabled(bool)`, `KeepAlive`. Note that `ButtonLighting::Dial1`–`Dial4` light the **mute buttons** under the knobs, because the knobs have no LEDs; `Mix`, `Left` and `Right` light the buttons they name (verified on hardware later).

**Input.** Input events arrive over a `flume` channel as `Interactions::ButtonPress(Buttons, Press|Release)` and `Interactions::DialChanged(Dials, i8)`. The library polls every 50 ms, which suits firmware ≥ 1.2.0.81.
- 138 events arrived in 60 s, with none lost or misreported.
- Every control reported: `Dial1-4` (turn and press), `PageLeft`, `PageRight`, `AudienceMix`, **and `Audience1-4`**. That makes 11 buttons, more than the brief's "left/right buttons". The mapping UI has to account for all of them.
- Dial deltas are **accelerated**: each event carries the movement accumulated over one poll, from ±1 up to ±15 on a fast spin. Treat the value as a delta, not a step count.

## Coexistence with the official BEACN App (Windows)

Tested with `C:\Program Files\BEACN\BEACN App\BEACN.exe`. **The two can't share the device. Whoever opens it first keeps it.**

| Scenario | Result |
|---|---|
| App running, then spike starts | Spike fails to open: `failed to open device (error 5)`, which is `ERROR_ACCESS_DENIED`. beacn-lib reports it as `Usb(Other)`. |
| Spike running, then app starts | Spike keeps the device and keeps working: 157 events, no errors. The app shows "connect your device". |
| Spike exits while the app is running | The app does **not** take the device back, even after 70 s. It only claims the device at startup, and probably on USB plug-in. |
| App restarted after the spike exits | The app takes the device back. |

WinUSB gives one process exclusive access to the interface, so sharing isn't possible on Windows.

Implications:
- When the device is busy, the daemon should detect error 5 and say "the BEACN App is using the Mix Create, close it to continue", not report a generic USB error. It should retry automatically once the app exits.
- On shutdown, the daemon could tell the user that the BEACN App needs restarting to get the device back. Auto-launching it is an option.
- Audio is unaffected either way, because it runs on a separate interface and driver. What isn't known yet is what audio routing *features* stop working while the app doesn't have the device. That's worth checking if users want both.

## Display performance (USB, release build)

| Operation | Size | Time |
|---|---|---|
| First full frame after open | 16–36 KB (q50–q100) | ~365 ms, regardless of size (one-off) |
| Sustained full frames 800x480 | ~19 KB (q80) | ~74 ms each, ~13 fps (q50 is no faster) |
| Partial update 120x300 | ~4 KB | median 12 ms (94 sends, max 34 ms) |

Implications for the frame loop:
- Full-screen redraws cap out at about 13 fps. The limit is the device, not USB bandwidth: smaller files aren't faster. That's fine for UI, too slow for smooth animation.
- **Dirty-rect partial updates are cheap and should be a first-class part of the `Renderer` design.** Diff the rendered bitmap, then encode and send only the changed regions. Meters and knob rings fit this model well.
- Quality 80 looks like a sensible default. Size has little effect on speed, so quality can be chosen for looks.
- Each `handle_message(...).wait()` returns only after the send completes, so the device applies backpressure naturally. Keep it to one in-flight frame and drop stale frames.

## Gotchas

- **Shut down cleanly.** Killing the process mid-image can lock the firmware until the device is power cycled (per the beacn-lib README). The spike traps Ctrl+C, finishes the current transfer, sends `Enabled(false)`, and drops the handle. The daemon needs the same handling on every OS, including Windows service stop and console close events.
- The library sends `KeepAlive` while idle. The spike sends one every second; it's unclear whether that's required.
- **Windows toolchain.** The rustup GNU toolchain alone fails to build `windows-sys` because its bundled `dlltool` can't create import libraries. Use MSVC, which CEF needs anyway.

## Not yet verified

- **macOS display speed.** The macOS run confirmed that every button and dial works and that the test card and meters draw correctly. Timings and `--bench` numbers weren't recorded, so the performance table is Windows-only.
- Hot-plug and reconnect behaviour, and behaviour across sleep/wake.
- Progressive JPEG support. Not tested, because the encoder only emits baseline JPEG.
