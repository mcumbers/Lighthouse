# To verify on hardware

Things that were committed before they could be tested on the Mix Create, a DAW or the
MacBook. Check an item off (or note what went wrong) once it's been tried, and delete it once
it's settled.

## Mackie Control mode (2026-11-28)

Tested only against a simulated DAW: the development machine had no loopback MIDI ports.
Build everything first with `cargo build --release`.

**Setting up**
- **Windows:** in [loopMIDI](https://www.tobias-erichsen.de/software/loopmidi.html), create two
  ports, e.g. "Lighthouse to DAW" and "Lighthouse from DAW". In the settings UI switch the
  header to **Mackie Control** and choose them in the panel: "From the DAW" = Lighthouse from
  DAW, "To the DAW" = Lighthouse to DAW. In the DAW's Mackie Control surface, set its input to
  "Lighthouse to DAW" and its output to "Lighthouse from DAW".
- **MacBook:** switch to **Mackie Control** and leave both ports on "Lighthouse MCU". Pick
  Lighthouse MCU as the surface's input and output in the DAW.
- **Reaper:** Preferences → Control/OSC/Web → Add → Mackie Control Universal.
- **Ableton Live:** Settings → Link, Tempo & MIDI → Control Surface: MackieControl.
- **Logic Pro:** Control Surfaces → Setup → New → Install → Mackie Designs Mackie Control.

**Checks (in each DAW you use: Reaper, Live, Logic)**
- [ ] The panel's status turns green ("Connected to the DAW") once the DAW is set up.
- [ ] The first four tracks show with their names; strips without a track are dimmed.
- [ ] Meters move while playing and fall back when stopped; a clipping track shows the red cap.
- [ ] Turning a knob moves the track's fader in the DAW, and moving the fader in the DAW moves the card's fader. Writing automation while turning records the move (touch).
- [ ] Pressing a knob solos the track (S lights); the button under it mutes (M lights, button LED red).
- [ ] Arming a track in the DAW lights REC.
- [ ] Page right/left move four tracks at a time, and every track can be reached, including the last ones (fixed 2026-11-28: Logic left the last tracks on strips 5-8, which weren't shown).
- [ ] Turning a knob doesn't dim the card to its right or rename its own to "Volume", even a couple of seconds after you stop (fixed 2026-11-28, twice; Logic). The neighbour's value line stays put too, while the turned channel's own value keeps updating. Renaming a track still shows up within about 4 seconds. If it still does, run with `RUST_LOG=lighthouse_mackie=debug` and note what the display lines say.
- [ ] Holding Mix shows the (empty) Alternate panel.
- [ ] What the DAW shows on the value line under each strip makes sense (it varies by DAW).
- [ ] Track colours: none of these DAWs send them out of the box, so each column keeps its usual colour.
- [ ] Saving a device setting in Mackie mode keeps the names and connection.
- [ ] Switching back to Generic brings back your own columns and cards.
