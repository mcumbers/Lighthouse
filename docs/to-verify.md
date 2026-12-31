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

## Linux Arm64

- [ ] The release workflow's "Linux (Arm)" build passes; the draft has `_arm64.deb`,
      `_aarch64.AppImage` and its `.sig`; `latest.json` has `linux-aarch64`.
- [ ] Both install and run in an Ubuntu Arm VM on the MacBook (the AppImage updates itself
      on the next release).
