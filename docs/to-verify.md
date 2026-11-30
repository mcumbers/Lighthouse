# To verify on hardware

Things that were committed before they could be tested on the Mix Create, a DAW or the
MacBook. Check an item off (or note what went wrong) once it's been tried, and delete it once
it's settled.

## Before the first release (2026-11-30)

- [ ] **Windows icon:** after reinstalling, `lighthouse.exe`, the Start menu entry and the
      desktop shortcut show the orange lighthouse icon, not the default one.
- [ ] **Alternate (hold) button:** on the Alternate layer, the button bound to Alternate (hold)
      (Mix, by default) is dimmed; clicking it explains why instead of opening the editor.
      Making a button with alternate actions the hold button removes them (with a message),
      and a config that has some anyway lists them under problems, while holding still works.
- [ ] **New default config:** with no `config.json` yet (move yours aside), Lighthouse starts
      with the new default: Volume group, scroll and play/pause with the OBS streaming light,
      brightness and next/previous with the clock, Mix as Alternate (hold). No problems listed.
