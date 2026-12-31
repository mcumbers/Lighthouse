# Settings UI

The front end of the Lighthouse daemon. It shows a clickable Mix Create and the device's live
screen, and edits the daemon's real bindings config using the actions the daemon actually
has. It's plain HTML, CSS and JS, with no build step and no dependencies.

## Open it

The daemon serves this folder, so start it and open the address it prints:

```
cargo run --release -p lighthoused                # with the Mix Create
cargo run --release -p lighthoused -- --no-device # without it: preview only
```

Then open the link it prints at startup, `http://127.0.0.1:4747/?v=...#key=...` (change the port
with `--port`). The key is new each run, and the API refuses requests without it; the page
keeps it for the tab, so reloading works, but a new run needs the new link. Opening
`index.html` straight from disk doesn't work, because the page needs the daemon's API.

## What it does

- **Mode.** The header switches between **Generic** (your own columns and cards) and
  **DAW Control** (experimental: a Mackie Control surface with a fixed layout for a DAW). In
  DAW Control mode the column tools,
  the layout editor and the Alternate layer are hidden and the controls can't be remapped;
  the side panel instead shows the DAW connection, the MIDI ports (`GET /api/midi-ports`)
  and setup steps for Reaper, Live and Logic.
- **Columns.** The device shows four columns at a time. The navigation bar moves by a
  page (four, less any pinned) or by one, and moves the device's own view too, so the live screen matches what you're
  editing. Above the device, each visible column has a header. Click it to set the
  column's **group** (a heading shared with neighbouring columns of the same group; none
  means no heading), pin it in its place (`pin` in the config), move it, insert a column next to it, or delete it. **+ Column** adds
  one at the end. Mix and the page buttons are global, the same whatever's shown.
- **Screen layout.** **Edit Screen Layout** (shown while the pointer is over the screen
  preview) switches the preview to the screen's card grid, and the red &times; above its
  top-right corner switches back. The grid: two slots across and four down per column. Drag a card to move it
  (dropping it on other cards puts it in the nearest free spot) and drag its corner to resize
  it. A card can run on into the next columns. Arrow keys move the selected card, Shift+arrows
  resize it, and Delete removes it. The side panel adds cards (ring, compact knob, button,
  value, meter, status, media, text, clock) and edits the selected card: its type, what it shows
  (any column's knob or button, Mix and the page buttons, or, for value, meter and status
  cards, a value a plugin publishes, listed under the plugin's name), and its settings. The device shows the new layout
  as you make it. Moving, inserting or deleting columns keeps cards showing the same columns.
- **Whole knob.** An action for the whole knob does its own press unless **Pressing the knob** says
  otherwise (`press` beside `knob` in the config; `lighthouse.nothing` for none). A column's button
  bound to **Press knob** (`lighthouse.knob_press`) does the action's own press either way.
- **Normal / Alternate.** The Alternate layer edits each control's `alt` bindings, which are
  used while a button bound to **Alternate (hold)** is held. One can be pinned to its knob or
  button (`pinned_alt` in the config), covering the columns' own there. That button is tagged **ALT**.
- **Editor.** Click a control to choose its action:
  - Knobs can be bound as a **whole knob** (one action for turn, press and display) or as
    separate **Turn** and **Press** actions.
  - Action lists are grouped by module and only show actions that fit that control.
  - Each action's settings form comes from its manifest. Field types are text, number,
    select, checkbox, colour and secret. A text field's `suggestions` offers choices (such as MIDI ports) while still accepting anything, and a field's `when` shows it only for matching
    values of another field.
- **Plugins.** The **Plugins** panel lists each installed plugin with its state (running,
  connected, or why not) and its own settings form, such as OBS's address and password.
  **Save and restart** applies them to that plugin only. Passwords (`secret` fields) go to the
  OS keychain and are never shown again; **Forget** removes one. In the editor, a plugin
  action that isn't connected says so under the action picker, and `"options": "dynamic"`
  selects ask the plugin for their choices (e.g. OBS scenes), with **Reload** to ask again.
- **Macros.** The **Macros** panel records keyboard macros and shows each as a timeline with a
  named bar for each key press: in order along the top row, with rows below it only for keys
  pressed at the same time. A dropdown picks the macro or makes a new one. Drag a bar's ends to re-time the key going down or up, or its
  middle to move it; **Move everything after it too** shifts the rest along. The selected bar can
  also be moved with the arrow keys, or by typing times. Two events never share a millisecond, and
  a key can't be pressed again before it's released. Keys are recorded only while the panel is
  recording: it reads the page's own key events, so nothing typed in other apps is seen. The
  **Play macro** action's `"options": "macros"` select lists the config's macros.
- **Plugins' cards** are listed after Lighthouse's own in the layout editor, under the plugin's name.
- **Live screen.** The device's screen updates about three times a second (`/api/frame.jpg`).
- **Saving.** Every change is saved as you make it: the page sends the config to the daemon
  half a second after you stop changing things, and the daemon writes it to the config file
  and applies it at once, so the device follows along. The header says when it's saving, and
  shows the reason if a change couldn't be saved. Bindings the daemon had to skip are listed
  in the side panel.
- **Undo and Redo.** The header's **Undo** goes back through the last five saved changes,
  and **Redo** steps forward again (Ctrl+Z, and Ctrl+Y or Ctrl+Shift+Z, or Cmd on a Mac,
  outside text fields). A burst of changes saved together, such as typing a label or dragging a slider,
  is one step. Undoing a change that couldn't be saved just drops it.
- **Offline.** If the daemon stops, a banner says so and editing pauses. The page reconnects
  by itself.

## API

| Route | |
|---|---|
| `GET /api/status` | device, visible column offset and count, power state, skipped bindings, each plugin's state, config file path |
| `PUT /api/view` | scroll the device: `{ "offset": 4 }` |
| `GET /api/actions` | every module's manifest |
| `GET /api/config` / `PUT /api/config` | read, or save and apply, the bindings config |
| `GET /api/themes` | the screen themes (shipped and the user's), the one in use, whether `--theme` fixed it, and the user's themes folder; the Device panel's **Screen theme** list, saved as the config's `theme` |
| `POST /api/open-folder` | show the user's plugins or themes folder in the system's file manager: `{ "folder": "plugins" }` or `"themes"` |
| `GET /api/frame.jpg` | the latest screen image |
| `GET /api/cards` | card types for the screen: default and smallest sizes, what they show, settings form |
| `GET /api/midi-ports` | MIDI inputs and outputs, and the virtual port's name on macOS, for Mackie Control mode |
| `GET /api/plugins` | each plugin's settings form, saved values, which secrets are stored, and state |
| `PUT /api/plugins/{id}/settings` | save a plugin's settings and restart it: `{ "values": { ... } }`; a secret set to `null` is forgotten |
| `POST /api/options` | a dynamic select's choices: `{ module, action, field, settings }` |

The API only listens on 127.0.0.1 and only accepts this page's own requests. It checks the
`Host` header, rejects cross-origin changes, and requires JSON for changes, so other
websites can't rebind your buttons. Details are in `crates/lighthoused/src/api.rs`.

## Files

| File | What |
|---|---|
| `index.html` | Page shell: top bar, tabs, layer switch, device, mappings panel, dialogs |
| `app.js` | API calls, rendering, the editor, the live preview |
| `macros.js` | The Macros panel: recording, re-timing and the timeline |
| `styles.css` | Dark theme and the device drawing |

The device drawing follows the real hardware:
- four knobs, each with a mute button under it that has only a thin LED slit;
- page left and page right forming the two halves of one circle, with Mix beneath them;
- that cluster sticking out to the right of the screen.
