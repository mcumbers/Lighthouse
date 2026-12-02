# Lighthouse on Linux

Lighthouse runs on Linux as a preview: everything it does on Windows and macOS works, on X11
and Wayland. It's built and tested on Ubuntu, and should work on any current distribution
with a freedesktop desktop (GNOME, KDE Plasma and the like) and PipeWire or PulseAudio.

## Install

Download one of these from the [latest release](https://github.com/mcumbers/Lighthouse/releases/latest):

| | For | Updates |
|---|---|---|
| `lighthouse_<version>_amd64.deb` | Debian, Ubuntu, Linux Mint, Pop!_OS and other Debian-based systems | Install the new `.deb` |
| `lighthouse_<version>_x86_64.AppImage` | Any distribution | Lighthouse updates itself |

Both come for x64 (most PCs) and Arm64 (`_arm64.deb` and `_aarch64.AppImage`: Raspberry Pi 4
and 5 with a 64-bit system, Arm laptops, and Linux virtual machines on Apple Silicon Macs).
`uname -m` in a terminal says which you have: `x86_64` or `aarch64`.

**The .deb:** open it with your software installer, or run
`sudo apt install ./lighthouse_<version>_amd64.deb`. It installs what Lighthouse needs, and the
[device permissions](#device-permissions) below. **Restart the computer** so they apply, then
start Lighthouse from your applications menu.

**The AppImage:** put it where you keep programs (such as `~/Applications`), make it
executable (in its Properties, or `chmod +x lighthouse_*.AppImage`), and open it. Leave it
where it is from then on: starting at login and updates use that file. If it says "Cannot
mount AppImage", install FUSE (`sudo apt install fuse3` on Ubuntu and Debian), which desktop
installs usually have already.

Lighthouse opens its settings window when you start it, and keeps running in the tray (on
GNOME, see below). It starts at login from then on, without the window; "Start at Login" in
the tray menu switches that off.

## Device permissions

Linux only lets a program use a device when a rule says the person at the computer may.
Lighthouse's rules (`70-lighthouse.rules`) cover three things:

| | Without it |
|---|---|
| **The Mix Create.** systemd 257.7 and later allow BEACN devices on their own, as does [beacn-permissions](https://github.com/beacn-on-linux/beacn-permissions) (from the Beacn Utility) | "No permission to open the Mix Create" |
| **`/dev/uinput`**, for keyboard shortcuts, scrolling and media keys **on Wayland**: Lighthouse makes a virtual keyboard, as Steam does for controllers. On X11 it isn't needed | Those actions fail, saying so |
| **The monitors' I2C buses**, for external monitors' brightness (DDC/CI), as ddcutil does; also loads the `i2c-dev` driver (`70-lighthouse.conf`) | Laptop screens still work; monitors don't change |

The `.deb` installs them; restart the computer afterwards. With the AppImage, install them
once, from a terminal in the folder with the AppImage:

```
./lighthouse_*.AppImage --appimage-extract 'usr/lib/lighthouse/linux/*'
sudo cp squashfs-root/usr/lib/lighthouse/linux/70-lighthouse.rules /etc/udev/rules.d/
sudo cp squashfs-root/usr/lib/lighthouse/linux/70-lighthouse.conf /etc/modules-load.d/
rm -r squashfs-root
```

then restart the computer.

A virtual keyboard can type into any app, so the rule gives that to every program you run,
not just Lighthouse; it's the same trade-off Steam's rule makes. If you only use X11, or
don't bind keys, you can leave that line out of the rules file.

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
| Keyboard shortcuts, scrolling, media keys | ✅ On Wayland, through a virtual keyboard ([permissions](#device-permissions)). Letters follow your keyboard layout, read at start-up from GNOME's or KDE's settings; set `LIGHTHOUSE_KEYBOARD_LAYOUT` (such as `de` or `fr(azerty)`) if it guesses wrong |
| Screen brightness | ✅ Laptop screens, and external monitors with DDC/CI ([permissions](#device-permissions)); some monitors have DDC/CI off in their own menu |

## Where things are

| | |
|---|---|
| Config | `~/.config/Lighthouse/config.json` |
| Your plugins and themes | `plugins` and `themes` next to the config |
| Logs | `~/.local/share/Lighthouse/logs` |
| Start at login | `~/.config/autostart/Lighthouse.desktop` |
| The .deb's files | `/usr/bin/lighthouse`, `/usr/lib/lighthouse`, `/usr/lib/udev/rules.d/70-lighthouse.rules`, `/usr/lib/modules-load.d/70-lighthouse.conf` |

## Problems

- **A blank settings window**, usually in a virtual machine or with some graphics drivers:
  start Lighthouse with `WEBKIT_DISABLE_DMABUF_RENDERER=1` set.
- **"No permission to open the Mix Create"**, or keystrokes or brightness asking for
  permissions: see [Device permissions](#device-permissions).
- **Shortcuts type the wrong letters**: set `LIGHTHOUSE_KEYBOARD_LAYOUT` to your layout (the
  log says which one Lighthouse used, under "keyboard layout for keystrokes").
- **"Another program is using the Mix Create"**: see [The Beacn Utility](#the-beacn-utility).
