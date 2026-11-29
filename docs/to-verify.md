# To verify on hardware

Things that were committed before they could be tested on the Mix Create, OBS or the
MacBook. Check an item off (or note what went wrong) once it's been tried, and delete it once
it's settled.

## Media cards (2026-11-28)

Windows with the Mix Create: confirmed 2026-11-28 (pictures, GIFs, YouTube).

- [ ] A local video file plays and loops (needs ffmpeg).
- [ ] MacBook: the same, with `brew install ffmpeg yt-dlp`.

## Settings UI saves as you go (2026-11-28)

Tried in the browser against a daemon without the device.

- [ ] Changes reach the Mix Create about half a second after you make them, including dragging cards and the device settings sliders.
- [ ] Adding columns and then editing their knobs and buttons no longer jumps back to an earlier page.
- [ ] Undo and Redo (buttons, Ctrl+Z / Ctrl+Y) step through the last five changes; on the MacBook, Cmd+Z and Cmd+Shift+Z.

## Ring card without its bar, text sized to fit (2026-11-28)

Windows with the Mix Create: confirmed 2026-11-28, including text sized to fit the ring.

- [ ] MacBook: ring text fits the circle (fonts there are a little different).

## Plugin values on cards (2026-11-28)

Windows with OBS and the Mix Create: confirmed 2026-11-28.

- [ ] MacBook: OBS's values on Value, Meter and Status cards, and the example plugin's values with `--plugins examples/plugins` (after changing `python` to `python3`).

## Screen cards (2026-11-28)

Windows with the Mix Create: confirmed 2026-11-28.

- [ ] MacBook: the screen renders the same (fonts, the cards' positions), and the Screen layout editor works.

## Plugin host and OBS plugin (committed 2026-11-28)

Before testing on either machine, build everything with `cargo build --release`.
`cargo run -p lighthoused` alone doesn't rebuild the OBS plugin.

Windows: all confirmed 2026-11-28.

**MacBook**
Building, connecting, reconnecting, the controls, and saving and forgetting the password
(no keychain prompt): all confirmed 2026-11-28.
- [ ] After the next rebuild that changes the daemon (pull, then `cargo build --release`), OBS
  still connects with the saved password. Note whether macOS asks for keychain access.
- [ ] Optional: the Python example plugin (`--plugins examples/plugins`) after changing `"python"` to `"python3"` in its `plugin.json`.
