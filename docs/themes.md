# Themes

A theme decides how the Mix Create's 800×480 screen looks. It's a single HTML file with CSS:
Lighthouse fills in the current state (labels, values, what's on or off), renders the page
itself with [Blitz](https://github.com/DioxusLabs/blitz), and sends the result to the device.
Two themes ship with Lighthouse: **Dark** (`themes/default`) and **Light** (`themes/light`).

This document is the reference for making one. Themes decide how things look; which cards are
on the screen, and where, is set in the settings window's layout editor.

## Quick start

1. Copy `themes/default` into the `themes` folder in Lighthouse's config folder:
   `%APPDATA%\Lighthouse\themes` on Windows, `~/Library/Application
   Support/Lighthouse/themes` on macOS. **Open themes folder**, in the settings window's
   **Device** panel, shows it. Name the copy something new, such as `my-theme`.
2. Change the `<title>` in its `index.html`: that's the name the settings window shows.
3. In the settings window, open **Device** and pick it under **Screen theme**.
4. Edit `index.html`. To see a change, pick another theme and then yours again, or restart
   Lighthouse.

The comment at the top of `themes/default/index.html` is a compact copy of the reference
below.

## Where themes live

A theme is a folder holding an `index.html`. Lighthouse looks in:

1. the `themes` folder that ships with Lighthouse;
2. `themes` in the config folder (above).

The folder's name is the theme's id, saved in the config as `"theme"`. A folder in the config
folder with the same name as a shipped one replaces it. The list is read each time the Device
panel opens, so new themes show up without a restart. If the config names a theme that isn't
there, Lighthouse uses `default`.

`--theme path/to/index.html` on the command line always uses that file instead, whatever the
config says; the settings window's picker is disabled then.

## How a theme is rendered

Whenever something on the device changes, Lighthouse fills the current state into the theme,
renders the page, and sends only the parts of the screen that changed.

**Placeholders.** `{{key}}` anywhere in the file is replaced by that state value, HTML-escaped
(spaces inside the braces are allowed). Numbers are written plainly (`42`, `62.5`), and
booleans as `true` or `false`, which suits attributes:

```html
<div class="card" data-active="{{dial1.active}}">{{dial1.label}}</div>
```

```css
.card[data-active="true"] { border-color: orange; }
```

A key that has no value is replaced by nothing, and noted once in Lighthouse's log.

**CSS custom properties.** Every number and boolean in the state is also a custom property on
`:root`, named after its key with dots turned into dashes: `dial1.value` is
`var(--dial1-value)`. Booleans are `1` or `0`. They're in a `<style>` that Lighthouse adds just
before `</head>`. They make values usable in `calc()`:

```css
.bar > div { width: calc(var(--dial1-value) * 1%); }
.panel { opacity: calc(0.4 + 0.6 * var(--alt-held)); }
```

Text values aren't custom properties; use placeholders for those.

## State reference

Controls are `dial1`-`dial4` (the knobs), `mute1`-`mute4` (the buttons under them), `mix`,
`page_left` and `page_right`. Knob N and button N belong to the Nth column on screen.

### The window onto the columns

The screen shows four columns at a time, out of however many the layout has. The user can pin up
to three of them in place; the others then scroll through the places left.

| Key | |
|---|---|
| `view.first`, `view.last`, `view.count` | The first and last columns showing (1-based), leaving out pinned ones, and how many there are in all |
| `view.page`, `view.pages` | Which page is showing, and how many there are. A page is four columns, less any pinned |
| `view.start`, `view.size` | The window's position and width as percentages of the columns that scroll, for a scrollbar |
| `view.scrollable` | There are more columns than fit |
| `colN.exists` | A column is in place N (1-4); the last window can be partly empty |
| `colN.index` | That column's number (1-based; 0 when there's none) |
| `colN.pinned` | It's pinned there |
| `colN.tone` | A colour slot, 1-4, that stays with the column as it scrolls |
| `colN.group`, `colN.grouped` | The column's group heading, if it has one |
| `colN.group_start`, `colN.group_end` | A run of columns in the same group starts or ends at place N |

### Controls

| Key | |
|---|---|
| `<control>.label` | What it's called: the user's label, else what its action reports, else the action's name. Unbound knobs are "Knob N" |
| `<control>.text` | Its action's status text, such as `-8.1 dB` |
| `<control>.value` | Knobs: 0-100 |
| `<control>.active` | Its action reports it's on |
| `<control>.bound` | Something is bound to it |
| `<control>.muted` | Its action reports it's muted |
| `<control>.pressed` | Knobs: held down |
| `<control>.data.<key>` | Anything else its action reports |
| `<control>.is_alt` | It's the Alternate (hold) button |

### The Alternate layer

| Key | |
|---|---|
| `alt.held` | An Alternate (hold) button is held |
| `<control>.alt.label`, `<control>.alt.bound` | What the control does while it's held |
| `dialN.alt.press` | A knob's separate alternate press action, if any |

### Modules and published values

| Key | |
|---|---|
| `module.<id>.connected`, `module.<id>.message` | A plugin's connection, such as OBS's |
| `data.<module>.<key>` | A value a plugin publishes, such as `data.obs.stream.duration` |

## Cards

Cards are the boxes the user places on the screen's grid in the layout editor. The theme says
how each type looks; Lighthouse says which cards there are and where.

Put `{{cards}}` where the cards go. Lighthouse replaces it with one wrapper per card on screen:

```html
<div class="lh-card" data-card="ring" data-x="0" data-y="1" data-w="2" data-h="2" ...
     style="--card-x:0; --card-y:1; --card-value:62; ...">
  ...the ring template, filled in...
</div>
```

and fills each wrapper from a template for its type:

```html
<template data-card="ring">
  <div class="ring-card">
    <div class="label">{{card.label}}</div>
    <div class="value">{{card.display}}<small>{{card.unit}}</small></div>
  </div>
</template>
```

Inside a template, `card.<key>` is that card's state. A theme needs a template for every card
type: `ring`, `knob`, `list`, `button`, `value`, `meter`, `status`, `media`, `text`, `clock`, and
`channel` (DAW Control mode). A card without a template is left empty and logged.

**The wrapper** gets:
- `data-card` (the type) and `data-x`, `data-y`, `data-w`, `data-h`, `data-tall`,
  `data-tone`, `data-bound`, `data-active`, `data-muted`, `data-pressed`,
  `data-has-control`, `data-has-data`, `data-on`, `data-available`, `data-highlighted` and
  `data-controlled`, for CSS selectors;
- every number and boolean of the card's state as a custom property named `--card-<key>`,
  with dots and underscores turned into dashes: `card.display_chars` is
  `var(--card-display-chars)`.

### Placing cards

Each column has a grid of slots two across and four down. Lighthouse gives each card its
position in slots; the theme turns that into pixels, which lets a theme choose its own
margins, gaps and heading space.

| Key | |
|---|---|
| `card.col0`, `card.half0` | The column (0-3) and half (0-1) its left edge is in. Can be negative for a card that starts off the left edge of the screen |
| `card.col1`, `card.half1` | The same for its right edge |
| `card.y`, `card.h` | Its first row (0-3) and height in rows |
| `card.x`, `card.w` | Its position and width in slots, relative to the window. A card that a pinned column would split is only as wide as its widest part |
| `card.tall` | Every column it covers has no group heading, so it can use the heading's space too |

The default theme places cards like this (columns 180.5px wide with 14px gaps, slots 86.25px
with 8px gaps, rows starting under the 52px heading strip, or at 14px for tall cards):

```css
.lh-card {
  position: absolute;
  --col: 194.5px; --half: 94.25px; --slot: 86.25px;
  --top: calc(52px - 38px * var(--card-tall));
  --row: calc((388px + 38px * var(--card-tall)) / 4);
  left: calc(18px + var(--card-col0) * var(--col) + var(--card-half0) * var(--half));
  width: calc((var(--card-col1) - var(--card-col0)) * var(--col) + (var(--card-half1) - var(--card-half0)) * var(--half) + var(--slot));
  top: calc(var(--top) + var(--card-y) * (var(--row) + 8px));
  height: calc(var(--card-h) * var(--row) + (var(--card-h) - 1) * 8px);
}
```

Cards that run off the right edge are cut by the screen, so `overflow: hidden` on the page
keeps them tidy.

### Card state

| Key | |
|---|---|
| `card.type` | Its type |
| `card.tone` | The colour slot (1-4) of the column it shows, or sits in |
| `card.label`, `.text`, `.value`, `.active`, `.bound`, `.muted`, `.pressed`, `.data.<key>` | The control it shows, as for controls above. A knob's card is also muted when its column's button is, and isn't pressed by a press on the Alternate layer |
| `card.highlighted`, `card.controlled` | A knob bound to **Select cards** is on this card; and that knob controls it for now. Show the two differently: the shipped themes outline the card in violet, and in orange while it's controlled |
| `card.colour` | `"#rrggbb"`, the light colour of the button it shows |
| `card.value` on a button card | How far along its action is, 0-100, if it takes a while (a macro playing). The shipped themes draw it as a bar along the bottom while the card is active |
| `card.has_control`, `card.has_data` | It shows a control, or a published value |
| `card.display`, `card.unit` | What it shows, as text: a published value formatted by its type, a control's text, or a knob's value; and its unit |
| `card.value` | 0-100: a knob's value, or a number within its range |
| `card.on`, `card.available` | On, active or non-empty; and whether there's a value at all (when there isn't, `display` is a dash) |
| `card.display_chars`, `card.display_fit` | The length of `display` and `unit` together, in characters, on one line and on the longer line when split between words onto two. Themes can't measure text, so these let CSS choose a font size that fits; see the ring card in the default theme |
| `card.settings.<key>` | The card's settings, with defaults filled in (below) |

Card settings:

| Type | Settings |
|---|---|
| `list`, `value`, `meter`, `status` | `label` |
| `meter` | `style`: `ring` or `bar` |
| `status` | `on_text`, `off_text`, `on_colour`, `off_colour` |
| `media` | `source` (a file, URL or YouTube link), `fit`: `cover` or `contain` |
| `text` | `text`, `size` (`small`, `medium` or `large`) |
| `clock` | `format` (`24h` or `12h`), `date` (show the date) |

Type-specific state:

| Type | Keys |
|---|---|
| `clock` | `card.time`, `card.ampm`, `card.date` |
| `list` | `card.rows` (below); `card.count`: how many items; `card.highlight` and `card.position`: the highlighted one, counting from 0 and from 1; `card.message`: what to say when there are none |
| `media` | `card.media`: the picture to show, as an `lh-media://` URL to use as an `<img src>`; `card.media_status`: what's wrong, or "Loading…" (empty while playing); `card.frame`: the frame number |
| `channel` | `card.data.meter` (0-100), `.clip`, `.rec`, `.solo`, `.muted`, `.select`, `.colour` (`"#rrggbb"` or empty) and `.coloured`, `.present` (the DAW shows a track there), `.connected` (the DAW is talking). `card.label` is the track name, `card.value` the fader and `card.text` the DAW's value text |

### List rows

A list card has any number of items, so the theme gives the markup for one in a second
template, and `{{card.rows}}` repeats it for each:

```html
<template data-card="list">
  <div class="rows">{{card.rows}}</div>
</template>

<template data-rows="list">
  <div class="row" data-highlighted="{{row.highlighted}}" data-selected="{{row.selected}}">{{row.label}}</div>
</template>
```

| Key | |
|---|---|
| `row.label` | The item's name |
| `row.number` | Its place in the list, from 1 |
| `row.highlighted` | The knob is on it: pressing picks it |
| `row.selected` | It's in effect now, such as the live scene |

These are placeholders only, not custom properties. Every item is there, so use
`--card-highlight` and `--card-count` to scroll the highlighted one into view. The default theme
shows a fixed number of rows for each card height, and moves them with `top`.

### Plugins' cards

Plugins can bring cards of their own, such as the weather plugin's. They have a type of
`<plugin id>.<card id>`, such as `weather.current`, and come with their own look, so a theme works
with them without doing anything. A few colours help them match it:

```css
:root { --lh-text: #eceaf5; --lh-muted: #8f88aa; --lh-track: #2a2638; }
.lh-card { --lh-accent: var(--c); }
```

These are the main text, secondary text, the empty part of a bar, and the column's colour.
Without them, plugins' cards use the card's text colour.

**To restyle one**, write CSS for it in the theme's own `<style>`, like any other card. Its classes
all start with the plugin's id:

```css
.weather-temp { color: #ffb020; }
.lh-card[data-card="weather.forecast"] .weather-name { text-transform: uppercase; }
```

The theme's styles come after the plugin's, so with the same selector the theme's win. If one
doesn't take, the plugin has a more specific rule, such as one for a card size: start yours with
`.lh-card[data-card="weather.current"]`, or copy the plugin's selector. The classes are in the
plugin's `assets/cards.html`, there without the `weather-`. Its wrapper also has
`data-plugin="weather"`, for styling all of a plugin's cards.

**To redraw one**, add a template with its type. It replaces the plugin's:

```html
<template data-card="weather.current">
  <div class="my-weather">{{data.weather.temp}}° {{data.weather.conditions}}</div>
</template>
```

The plugin's values and pictures (`lh-plugin://weather/icons/sun.svg`) work in it too. If the plugin
isn't installed the card isn't on the screen, so this is safe to leave in.

## What the renderer supports

Blitz renders modern HTML and CSS (flexbox, grid, `calc()`, custom properties, gradients,
rounded corners, shadows), with some limits:

- **No JavaScript.** Everything is HTML and CSS.
- **One self-contained file.** External stylesheets, fonts and images aren't loaded; the only
  images are media cards' `lh-media://` URLs and plugins' `lh-plugin://` ones. Put the CSS in a `<style>` in the file.
- **Fonts** come from the computer Lighthouse runs on, so list fallbacks
  (`"Segoe UI", "Helvetica Neue", Arial, sans-serif`).
- **No animations or transitions.** The screen is redrawn only when the state changes.
- **Gradients with hard stops** need the position repeated: `red 30%, #444 30%`.
- **Horizontal spacing** between inline elements works with flex gaps or padding, not
  margins.

## Developing a theme

- **Live preview:** the settings window shows the screen as rendered. Run Lighthouse with
  `--no-device` to work without the Mix Create.
- **Reload:** a theme is read when it's chosen. After editing, pick another theme and then
  yours again, or restart Lighthouse (with `--theme`, restart).
- **Render to a file** from the repo, with any config:

  ```
  cargo run --release -p lighthoused --example render_theme -- --theme themes/my-theme/index.html --out frame.png
  ```

  `--config`, `--page N` and `--hold mix` (to show the Alternate layer) pick what's shown.
- **Missing state** is logged once, as "theme uses state the app doesn't provide".
- **Keep it fast:** only the changed parts of the screen are sent, so a theme updates fastest
  when a change stays small, such as a ring moving inside its card. A background that depends
  on a value redraws the whole screen each time that value changes.
