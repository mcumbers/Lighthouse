# To verify

Committed before being checked on the hardware. Clear this list once it all passes.

## BEACN Mix (experimental)

Checked: a `--no-device --model mix` preview shows only the knobs, the Mix hint and the
Experimental tag. Not tried with a real Mix (the community tester has one).
- [ ] A Mix connects; the tray says "Mix connected" and the settings page shows the Mix layout.
- [ ] Knob turns and presses work; screen frames draw; brightness and dimming work.
- [ ] Note whether any light commands light anything (they're meant for the Mix Create's
      buttons).
- [ ] A knob press bound to "Next page" reaches columns 5-8.
- [ ] Unplugged and Lighthouse restarted: the page still shows the Mix layout (last-device).
- [ ] Linux: the udev rule lets the Mix open without root.
- [ ] A Mix Create still connects and shows its full layout.

## Linux Arm64

- [ ] The release workflow's "Linux (Arm)" build passes; the draft has `_arm64.deb`,
      `_aarch64.AppImage` and its `.sig`; `latest.json` has `linux-aarch64`.
- [ ] Both install and run in an Ubuntu Arm VM on the MacBook (the AppImage updates itself
      on the next release).

## Plugin catalog

Checked on Windows with a debug build and a local, test-signed catalog: listing (with "needs
a newer Lighthouse" and "not for this system"), install, switch off and on (actions come and
go), update 0.1.0 → 0.2.0, remove, refusing to remove OBS, refusing a download whose SHA-256
doesn't match, and refusing a catalog edited after signing.
- [ ] In `mcumbers/Lighthouse-Plugins`, add the two secrets and tag a release: the workflow
      (untested) builds and signs `catalog.json`.
- [ ] A release build lists it, installs a plugin, and runs it, on Windows, the Mac and Linux.
- [ ] The On switches in the Plugins panel (only checked through the API so far).
- [ ] A Rust plugin's download runs on the Mac (unsigned programs from a download).
- [ ] **Open plugins folder** (Plugins panel) and **Open themes folder** (Device panel) open them on
      macOS and Linux (checked on Windows).

## Keyboard macros

Checked without sending any real keys: tests of the order, the 1 ms gap and the timing at every
speed, of stopping, and of the key codes (against Windows); the panel in a browser; renders of
the idle and playing cards.
- [ ] Macro list on a whole knob, with a List card: turning scrolls, and pressing plays the
      highlighted macro into a text editor. The dot shows while it plays, and pressing again stops it.
- [ ] The highlight stays on that macro afterwards, so pressing again replays it.
- [ ] macOS: recording Cmd shortcuts (macOS doesn't report other keys' release while Cmd is
      down, so they end with it), and playing after allowing Accessibility.
- [ ] Linux: playing on Wayland and on X11.

## Plugins' own cards, and the weather plugin

Checked without the device: tests of the loading, the class names, the styles' order and the
pictures; live renders in both themes with real weather; restyling from a theme; the layout editor
and switching the plugin off and on in a browser.
- [ ] Try the weather plugin from its repo (its README says how): set a place in the Plugins
      panel, add Current weather and Forecast cards, and check them on the device's screen.
- [ ] In a copy of a theme, add `.weather-temp { color: red; }` to its styles, choose it, and the
      temperature turns red.
- [ ] Turn the network off and on: the weather stays for up to two hours, then the card says "No
      connection". It comes back by itself, also after the computer has slept.
- [ ] After the plugin's first release: install it from the catalog on Windows, macOS and Linux.
