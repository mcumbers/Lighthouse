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

## Screen updates and DAW Control meters

Checked without the device: the frame planner's tests, and a benchmark of DAW Control mode
with four meters moving at ~30 fps: no full frames, ~30 ms of estimated device time per frame
(it was mostly full frames, ~70 ms each).
- [ ] DAW Control mode with a playing session: the meters move smoothly (rising quickly,
      falling gently) and keep up; compare with 1.2.0.
- [ ] Turn on `RUST_LOG=lighthoused=debug` and note a few "frame: N region(s)" lines while
      meters move: the send times should be well under the ~70 ms of a full frame. If
      several small regions turn out slower than one box, `DiffSettings` (message_us,
      pixel_us) in `lighthouse-core/src/frame.rs` needs tuning.
- [ ] Generic mode: knob turns are as quick as before; a GIF or video card playing while
      a knob turns elsewhere looks smoother.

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

## List card and OBS scene list

Checked without the device or OBS: tests of the scrolling and picking, renders of both themes,
and the OBS plugin against a stand-in OBS server.
- [ ] OBS plugin → Scene list on a whole knob, with a List card showing it: turning scrolls
      smoothly, pressing makes the scene live, and the dot moves to it.
- [ ] Changing scene in OBS moves the dot; adding, renaming, reordering or removing a scene,
      and switching scene collection, update the list.
- [ ] Scrolling away and waiting 10 seconds brings the highlight back to the live scene.
- [ ] Closing OBS shows "OBS offline" on the card.

## Select cards

Checked without the device: tests of selecting, taking over, the timeout and the hold, and
renders of both themes.
- [ ] Bind a whole knob to Lighthouse → Select cards: turning moves the outline between all
      the cards on screen. Pressing on one with nothing to operate (text, clock, media, values)
      does nothing.
- [ ] Pressing on a button's card does its press, and holding the knob holds it.
- [ ] Pressing on a knob's card turns the violet outline orange; turning and short presses then work
      that card's control. The outline is easy to see, and the two colours easy to tell apart.
- [ ] It goes back to selecting after 10 seconds without input (or the time you set), and
      after holding the knob in for a second, without the hold pressing anything.
- [ ] Changing page: the outline goes with the knob; on a page without it, there's none.
- [ ] As a knob's alternate action, the outline shows only while Alternate is held.
- [ ] Pressing a knob with Alternate held doesn't light up the border of that column's own card.

## Keyboard macros

Checked without sending any real keys: tests of the order, the 1 ms gap and the timing at every
speed, of stopping, and of the key codes (against Windows); the panel in a browser; renders of
the idle and playing cards.
- [ ] Record a macro in the Lighthouse window (not a browser), including Shift, Ctrl, Enter and
      the arrow keys. The timeline matches what you pressed.
- [ ] Bind a button to Play macro and play it into a text editor: the text is right at 1x, and at
      10x nothing is missing or out of order. Also try it in a game, if you have one handy.
- [ ] While it plays: the card says "Playing" with a bar filling up, and the button's light is
      green. Both go back when it ends.
- [ ] Pressing the button during a long macro stops it, with no key left held down.
- [ ] A knob press can play a macro too, and Select cards can press its card.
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

## Pinned columns and pinned alternate actions

Checked without the device: tests of the scrolling, card fitting and routing; the settings window
in a browser, with its live picture of the screen.
- [ ] Click a column's header, click **Pin column**, and page with the device's buttons: it stays,
      with its knob, button and cards, while the others move past in threes.
- [ ] Next column and Scroll columns move the others by one around it.
- [ ] A card across two columns narrows to one while the pinned column is between them, and goes
      back to full width when they're side by side.
- [ ] On the Alternate layer, open a knob and click **Pin to knob N**: holding Alternate gives the same
      action on every page, and the panel on the screen shows it. The same for a button and its light.
- [ ] Unpinning brings each column's own alternate back.

## Switches and push pins in the settings window

Checked in a Chromium browser only.
- [ ] In the app's own window on macOS and Linux (WebKit), yes/no settings show as switches, and
      **Pin column** as a push pin: an outline when off, filled when on.

## Press knob, and pressing whole knobs

Checked without the device: tests with lists, Select cards, the Alternate layer and pinned
alternates; the editor in a browser.
- [ ] Scene list on a whole knob with **Pressing the knob** set to **Does nothing**, and **Press knob** on
      the button below: the knob only scrolls, and the button switches to the highlighted scene.
- [ ] A Button card for that button shows the highlighted scene.
- [ ] The same with Select cards: the button picks a card, and holding it for a second leaves it.
- [ ] With **Pressing the knob** left alone, both the knob and the button press it.
