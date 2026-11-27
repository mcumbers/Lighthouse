# Settings UI (prototype)

A clickable preview of the Mix Create. Click any knob or button to open an editor and choose
what it should do. This is a layout sketch: **nothing is executed yet**. Mappings are saved
in the browser's `localStorage` until the daemon has a config API.

Plain HTML, CSS and JS, with no build step and no dependencies.

## Run

Serve the folder; opening it via `file://` doesn't reliably load the scripts:

```
python -m http.server 5173 --bind 127.0.0.1 --directory ui/settings
```

Then open <http://localhost:5173>. In Claude Code the same server is defined in
`.claude/launch.json` as `settings-ui`.

## Files

| File | What it holds |
|---|---|
| `index.html` | Page shell: top bar, device body, mapping list, editor and JSON dialogs |
| `actions.js` | **Data only**: the device's controls, their triggers, and every action type with its form fields |
| `app.js` | Rendering, the editor, and persistence |
| `styles.css` | Dark theme and device styling |

## Model

- **Controls** (`CONTROLS`): `dial1-4`, `mute1-4`, `mix`, `page_left`, `page_right`. Each one
  names the beacn-lib enum it comes from (for example `Buttons::Audience1` is `mute1`).
- **Triggers** (`TRIGGERS`): knobs have `turn` (continuous) and `press` (momentary). Buttons
  have `press`.
- **Actions** (`ACTIONS`): two families. *Momentary*: keystroke, launch program, open URL,
  OBS, HTTP, MIDI note, script. *Continuous*: volume, left/right keystrokes, OBS volume, MIDI
  CC, script (which receives `delta`).

To add an action, add an entry to `ACTIONS`. The editor builds its form from the `fields`
list. A field's `when` entry shows it only when another field has one of the listed values.

The saved shape, which the Rust config should mirror (View config shows it live):

```json
{
  "version": 1,
  "mode": "generic",
  "controls": {
    "dial1": {
      "label": "Music",
      "turn":  { "type": "volume", "target": "app", "app": "spotify.exe", "step": 2 },
      "press": { "type": "hotkey", "keys": "MediaPlayPause" }
    },
    "mute2": { "press": { "type": "obs", "request": "toggle_stream" } }
  }
}
```

## Placeholders and open questions

- **Device layout** (confirmed by the owner against the hardware): four knobs, each with a
  mute button under it. A mute button has no legend, only a thin slit the LED shines through.
  On the right, page left and page right form the two halves of one circle, with Mix beneath
  them. The screen spans only the four knobs, and that cluster sticks out to the right
  of it (see the grid areas on `.device`).
- **Screen.** The screen shows an HTML mock of a generic-mode layout. Later it will show the
  live JPEG feed from the daemon, per the brief.
- **Missing features.** Mackie Control mode is shown disabled. Pages (switching mappings
  with the page buttons), long-press, and per-page layouts aren't modelled yet.
- **Keystrokes** are free text. A "press to record" capture field would be better.
