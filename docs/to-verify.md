# To verify on hardware

Things that were committed before they could be tested on the Mix Create, OBS or the
MacBook. Check an item off (or note what went wrong) once it's been tried, and delete it once
it's settled.

## Plugin host and OBS plugin (committed 2026-11-28)

Before testing on either machine, build everything with `cargo build --release`.
`cargo run -p lighthoused` alone doesn't rebuild the OBS plugin.

Windows: all confirmed 2026-11-28.

**MacBook**
- [ ] It builds, and OBS connects.
- [ ] Saving the OBS password stores it in the login keychain. Note whether macOS asks to allow access, and whether it asks again after a rebuild.
- [ ] Spot-check scenes, record, and volume.
- [ ] Optional: the Python example plugin (`--plugins examples/plugins`) after changing `"python"` to `"python3"` in its `plugin.json`.
