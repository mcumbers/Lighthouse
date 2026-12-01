# To verify

Committed before being checked on the hardware. Clear this list once it all passes.

## Updates

Already checked on Windows, with a throwaway key, a local server and a stand-in "installer":
the automatic check, the banner, the Updates dialog (notes shown as plain text), the
auto-check checkbox saving to the config, a tampered file being refused, and a good one
stopping Lighthouse cleanly and starting the installer.

Setup (once, see docs/building.md, "The update key"):
- [x] Make the key pair; commit `assets/update-key.pub`; add `UPDATE_KEY` and
      `UPDATE_KEY_PASSWORD` to the repo's Actions secrets.
- [ ] Back up the private key and its password somewhere safe (a password manager).

The release workflow (the first real run):
- [ ] Bump to 1.1.0, push the tag: all three builds pass, and a draft release appears with the
      installer, both `.dmg`s, both `.app.tar.gz`s, the `.sig`s and `latest.json`.
- [ ] The draft's description has the notes from `docs/releases/1.1.0.md`, the downloads
      table, and working links (once published).
- [ ] `latest.json` has `windows-x86_64`, `macos-aarch64` and `macos-x86_64`, each with a URL
      that downloads and a one-line signature.
- [ ] The workflow's installer and disk images install and run like the hand-built ones.

The app (1.1.0 installed from the release):
- [ ] Windows and Mac: the tray menu has "Check for Updates"; clicking it says "Lighthouse Is
      Up to Date" for a few seconds.
- [ ] The version next to the logo opens the Updates dialog, showing 1.1.0 as the latest.
- [ ] `lighthoused` and `cargo run` copies: no version button for `lighthoused`; a dev build
      of the app checks, but says it can't install.
- [ ] Mac: a copy opened from the disk image says to move it into Applications first.

A real update (after releasing a 1.1.1, or with a local test as in docs/building.md):
- [ ] The banner, the highlighted version, the tray item "Update to Lighthouse 1.1.1", and the
      notes all appear (on its own after ~30 s, or from Check Now).
- [ ] Windows: updating shows only a progress bar, then the new version starts by itself,
      with the Mix Create, the config, logs and start at login all fine.
- [ ] Mac (Apple Silicon and Intel): updating replaces the app in Applications and opens the
      new one, with no Gatekeeper prompt; note whether the keychain asks again for the OBS
      password.
- [ ] Updating from the tray menu works the same as from the settings window.
