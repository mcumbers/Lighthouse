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

## Linux (preview)

Already checked in Docker, without a Mix Create or a real desktop:
- the workspace builds and its tests pass on Ubuntu 22.04;
- volume, mute and per-app volume, against a real PulseAudio server;
- the `.deb` installs with apt on Ubuntu 26.04 and draws the settings page;
- the AppImage runs on a bare Ubuntu 26.04 with no WebKitGTK and draws the page (after the
  Wayland-library fix in `scripts/package-linux.sh`);
- the start-at-login entry (quoted path, `--background`);
- an AppImage updating itself from a local server: verified, replaced, started again;
- keystroke letters looked up in the US and German layouts (Z, +, @); the DDC/CI messages.
  Not the virtual keyboard itself (Docker can't load uinput here), nor brightness (no
  displays in a container).

On the Ubuntu 26.04 VM (Wayland, GNOME), with the Mix Create passed through:
- [ ] The `.deb`: installs from the Files app or `sudo apt install ./lighthouse_*.deb`, appears
      in the applications menu, opens the settings window, and the tray icon shows.
- [ ] The Mix Create connects without any permission step (systemd 257.7+); its screen, knobs,
      buttons and lights all work.
- [ ] On Ubuntu 24.04 (systemd 255), without the rule: the tray says "No permission to open
      the Mix Create" until the rule is in place and the device is replugged.
- [ ] With the Beacn Utility running first: "The Beacn Utility is using the Mix Create";
      after quitting the Utility, Lighthouse connects by itself.
- [ ] Volume and mute: output, microphone, and an app (`firefox` or `spotify`), and the rings
      follow changes made from GNOME's own volume controls.
- [ ] MIDI: the "Lighthouse" port appears in a DAW or `aconnect -l`; DAW Control with
      "Lighthouse MCU" (Reaper or Bitwig on Linux).
- [ ] The OBS plugin's password is kept (GNOME Keyring) across a restart.
- [ ] Start at Login: log out and in, Lighthouse starts with no window; the tray toggle
      removes `~/.config/autostart/Lighthouse.desktop`.
- [ ] Starting Lighthouse again from the applications menu brings up the window.
- [ ] After installing the .deb and restarting: `ls -l /dev/uinput` shows a `+` (an ACL) and
      `getfacl /dev/uinput` lists you.
- [ ] Wayland keystrokes reach native apps (GNOME Text Editor, Settings, Firefox): Ctrl+Z,
      Ctrl+Plus, F-keys, Super; scrolling both ways; media keys play/pause and skip in a
      player (the log says "keyboard layout for keystrokes: us").
- [ ] With a second layout (German) first in GNOME's input sources and Lighthouse restarted,
      Ctrl+Z still undoes.
- [ ] Without the rule (AppImage, before installing it): a keystroke says it needs access to
      /dev/uinput.
- [ ] On an X11 session ("Ubuntu on Xorg" at the login screen), keystrokes still work (enigo).
- [ ] Brightness: in the VM there's likely no backlight or DDC/CI; the knob should say "no
      display answered a brightness request". On a laptop or a DDC/CI monitor: it follows and
      sets the level; with several, they move together.
- [ ] The AppImage: runs after `chmod +x` (FUSE), starts at login from where it was put, and
      the Updates dialog offers updates; the `.deb` copy says to install the new `.deb`.
- [ ] If the window is blank in the VM, `WEBKIT_DISABLE_DMABUF_RENDERER=1` fixes it (and
      tell me, since then Lighthouse should set it itself).
- [ ] The release workflow's Linux build passes, and the draft has the `.deb`, the AppImage,
      its `.sig`, and `linux-x86_64` in `latest.json`.
