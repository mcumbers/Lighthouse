# Lighthouse on Linux

Lighthouse runs on Linux as a preview: the Mix Create, its screen, the settings window, volume
and mute, MIDI, DAW Control and plugins all work; a few actions are still to come (below).
It's built and tested on Ubuntu, and should work on any current distribution with a
freedesktop desktop (GNOME, KDE Plasma and the like) and PipeWire or PulseAudio.

## Install

Download one of these from the [latest release](https://github.com/mcumbers/Lighthouse/releases/latest):

| | For | Updates |
|---|---|---|
| `lighthouse_<version>_amd64.deb` | Debian, Ubuntu, Linux Mint, Pop!_OS and other Debian-based systems | Install the new `.deb` |
| `lighthouse_<version>_x86_64.AppImage` | Any distribution | Lighthouse updates itself |

**The .deb:** open it with your software installer, or run
`sudo apt install ./lighthouse_<version>_amd64.deb`. It installs what Lighthouse needs, and the
device permission below. Then unplug the Mix Create and plug it in again, and start
Lighthouse from your applications menu.

**The AppImage:** put it where you keep programs (such as `~/Applications`), make it
executable (in its Properties, or `chmod +x lighthouse_*.AppImage`), and open it. Leave it
where it is from then on: starting at login and updates use that file. If it says "Cannot
mount AppImage", install FUSE (`sudo apt install fuse3` on Ubuntu and Debian), which desktop
installs usually have already.

Lighthouse opens its settings window when you start it, and keeps running in the tray (on
GNOME, see below). It starts at login from then on, without the window; "Start at Login" in
the tray menu switches that off.

## Letting Lighthouse use the Mix Create

Linux only lets programs open a USB device when a rule says the person at the computer may.
**systemd 257.7 and later include that rule for BEACN devices**, so on a current distribution
there's nothing to do. Otherwise:

- the `.deb` installs the rule itself (unplug the Mix Create and plug it in again after
  installing);
- if you've installed [beacn-permissions](https://github.com/beacn-on-linux/beacn-permissions)
  for the Beacn Utility, it covers Lighthouse too;
- with the AppImage, install the rule once, from a terminal in the folder with the AppImage:

  ```
  ./lighthouse_*.AppImage --appimage-extract usr/lib/lighthouse/linux/70-lighthouse.rules
  sudo cp squashfs-root/usr/lib/lighthouse/linux/70-lighthouse.rules /etc/udev/rules.d/
  sudo udevadm control --reload-rules && sudo udevadm trigger
  rm -r squashfs-root
  ```

  then unplug the Mix Create and plug it in again.

Without the rule, Lighthouse's tray menu and settings window say "No permission to open the
Mix Create".

## The Beacn Utility

The [Beacn Utility](https://github.com/beacn-on-linux/beacn-utility), from the community that
also wrote the library Lighthouse uses to talk to the Mix Create, opens the Mix Create too.
Only one program can have it at a time: whichever starts first. If the Utility has it,
Lighthouse says so and keeps trying; quit the Utility (or start Lighthouse first) to switch.

## The tray icon

Lighthouse lives in the tray (the "status icons" area). KDE Plasma, Cinnamon, Xfce, MATE and
Ubuntu's GNOME show it. **Plain GNOME** (Fedora, Debian) shows no tray icons without the
[AppIndicator extension](https://extensions.gnome.org/extension/615/appindicator-support/);
without it, Lighthouse still runs: start it again from the applications menu to open its
settings window.

## What works

| | |
|---|---|
| The Mix Create: knobs, buttons, lights, screen, brightness, sleep | ✅ |
| Volume and mute: output, microphone and individual apps | ✅ PipeWire or PulseAudio. Apps are matched by program name, such as `spotify` or `firefox` |
| Launch a program, open a file or link | ✅ |
| MIDI notes, DAW Control | ✅ Lighthouse makes its own MIDI ports ("Lighthouse", "Lighthouse MCU"), as on macOS: pick them in your DAW |
| Plugins, OBS | ✅ Plugin passwords go to GNOME Keyring or KWallet (desktops with neither can't keep them) |
| Keyboard shortcuts, scrolling, media keys | ⚠️ X11 sessions only for now. On Wayland (the default on Ubuntu, Fedora and KDE) they only reach apps running through XWayland |
| Screen brightness | ❌ Not yet |

## Where things are

| | |
|---|---|
| Config | `~/.config/Lighthouse/config.json` |
| Your plugins and themes | `plugins` and `themes` next to the config |
| Logs | `~/.local/share/Lighthouse/logs` |
| Start at login | `~/.config/autostart/Lighthouse.desktop` |
| The .deb's files | `/usr/bin/lighthouse`, `/usr/lib/lighthouse`, `/usr/lib/udev/rules.d/70-lighthouse.rules` |

## Problems

- **A blank settings window**, usually in a virtual machine or with some graphics drivers:
  start Lighthouse with `WEBKIT_DISABLE_DMABUF_RENDERER=1` set.
- **"No permission to open the Mix Create"**: see [Letting Lighthouse use the Mix
  Create](#letting-lighthouse-use-the-mix-create), then plug it in again.
- **"Another program is using the Mix Create"**: see [The Beacn Utility](#the-beacn-utility).
