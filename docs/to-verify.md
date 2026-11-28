# To verify on hardware

Things that were committed before they could be tested on the Mix Create, OBS or the
MacBook. Check an item off (or note what went wrong) once it's been tried, and delete it once
it's settled.

## Plugin host and OBS plugin (committed 2026-11-28)

Before testing on either machine, build everything with `cargo build --release`.
`cargo run -p lighthoused` alone doesn't rebuild the OBS plugin.

**Windows**
- [ ] With OBS's WebSocket server enabled (Tools → WebSocket Server Settings), the Plugins panel shows OBS Studio as connected (green).
- [ ] Entering the OBS password in the Plugins panel and saving makes it connect. The password isn't in `config.json`, and it appears in Credential Manager under "Lighthouse".
- [ ] **Forget** removes the stored password, and OBS then reports that it wants a password.
- [ ] The scene and audio-source dropdowns in the editor list your real OBS scenes and sources, in the same order as OBS.
- [ ] **Switch scene:** pressing it changes the live scene. The button lights while its scene is live, and follows scene changes made in OBS.
- [ ] **Record and Stream:** they start and stop, the button light turns red while active, and the screen text reads REC or LIVE.
- [ ] **Audio source volume knob:** turning it moves OBS's mixer fader. Check that it feels even across the range and matches the fader's position. The curve was worked out from how OBS's fader behaves but never compared against OBS.
- [ ] Pressing that knob (bound as a whole knob) mutes the source. Moving the fader in OBS updates the knob.
- [ ] **Audio source mute button:** it toggles mute and is red while muted. Muting in OBS updates it.
- [ ] Closing OBS shows "OBS offline" on the bound controls and turns their lights off. Reopening OBS reconnects within a few seconds.
- [ ] Saving a config from the settings UI doesn't make OBS disconnect or reconnect.
- [ ] Closing Lighthouse (Ctrl+C) leaves no `lighthouse-obs` process running.

**MacBook**
- [ ] It builds, and OBS connects.
- [ ] Saving the OBS password stores it in the login keychain. Note whether macOS asks to allow access, and whether it asks again after a rebuild.
- [ ] Spot-check scenes, record, and volume.
- [ ] Optional: the Python example plugin (`--plugins examples/plugins`) after changing `"python"` to `"python3"` in its `plugin.json`.
