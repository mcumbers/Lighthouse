# <img width="32" height="32" src="./assets/icon/app-512.png"> Lighthouse

**A custom companion app for the BEACN Mix Create, on Windows, macOS and Linux.**

<p align="center">
  <img width="460" height="300" src="./assets/img/1.0-preview.png">
</p>

Use your hardware your way. Lighthouse lets you decide what every knob and button on your Mix
Create does, and what its screen shows.

Lighthouse isn't a replacement for the official BEACN App, and it has no audio pipeline of its
own. It controls your system's volume, and each app's volume on Windows and Linux, rather than separate
audio mixes. What it adds is everything around that: many more things the device can control,
and a screen laid out the way you want.

## Requirements

- A **BEACN Mix Create**, or a **BEACN Mix** (experimental: not yet tried on the hardware). The
  Mix has the knobs but none of the buttons, so the settings window shows only the knobs; bind
  a knob press to "Next page" to reach more columns.
- **Windows 10 or 11** (64-bit), with the BEACN App installed: Lighthouse uses the USB driver
  that comes with it. The settings window needs Microsoft's WebView2 Runtime, which Windows 11
  and up-to-date Windows 10 already have.
- **macOS 11 Big Sur or later**, on Apple Silicon or Intel.
- **Linux** (64-bit, preview): a current distribution with GNOME, KDE Plasma or similar, and
  PipeWire or PulseAudio. See [Lighthouse on Linux](docs/linux.md).

Some features need extra software: ffmpeg (and yt-dlp for YouTube) for video cards, OBS Studio
with its WebSocket server on for the OBS plugin, and
[loopMIDI](https://www.tobias-erichsen.de/software/loopmidi.html) for DAW Control mode on
Windows.

## Install

Download the latest build from the
[Releases page](https://github.com/mcumbers/Lighthouse/releases): the `.exe` for Windows,
for macOS the `.dmg` for your Mac (`aarch64` for Apple Silicon, `x64` for Intel), and for
Linux the `.deb` or the `.AppImage` ([Lighthouse on Linux](docs/linux.md) has the steps).
Lighthouse runs in the tray (the menu bar on macOS); open its settings window from there.

Lighthouse and the BEACN App can't use the Mix Create at the same time, so close the BEACN App
first.

Lighthouse isn't code-signed yet, so Windows and macOS warn about it the first time:

**Windows**

1. Run the installer. If SmartScreen says "Windows protected your PC", click **More info**,
   then **Run anyway**.
2. If your browser warns that the file isn't commonly downloaded, choose to keep it.
3. Start Lighthouse from the Start menu (if the installer hasn't already). From then on it
   starts when you sign in.

**macOS**

1. Open the `.dmg` and drag Lighthouse into Applications.
2. Open Lighthouse from Applications. macOS says it can't check it for malicious software:
   click **Done** (or **OK**).
3. Open **System Settings → Privacy & Security**, scroll down to the message about
   Lighthouse, and click **Open Anyway**. Confirm with your password, then click **Open
   Anyway** once more.

    On macOS 14 Sonoma and earlier you can instead right-click (Control-click) Lighthouse in
    Applications, choose **Open**, then **Open** again.

4. Lighthouse appears in the menu bar, and starts when you log in from then on. If it asks to
   use your keychain (for the OBS plugin's password), choose **Always Allow**.

You only need to do this once: from version 1.1.0, Lighthouse updates itself (below).

### Updates

Lighthouse checks for new versions once a day. When there is one, the tray menu (menu bar on
macOS) offers it, and the settings window shows what's new; click the version number next to
its logo for the details. Updating is one click: Lighthouse downloads the update, checks that
it's genuine, and restarts with it, with no installer to run or app to replace. Updates are
signed, and Lighthouse only installs ones signed by its developer. On Linux, the AppImage
updates itself this way; for the `.deb`, install the new one.

To stop the daily check, turn off **Check for updates automatically** in that Updates dialog.

To build it yourself, see [`docs/building.md`](docs/building.md).

## Remap anything

Each knob can turn, press, or do both as one control. Bind them to:

- system volume and mute, or a single app's volume (Windows and Linux);
- keyboard shortcuts, recorded macros, scrolling and media keys;
- launching programs and opening files or links;
- MIDI notes;
- the screen's brightness, or your monitor's (Windows and Linux; on macOS, the built-in screen).

You have as many **columns** of knobs and buttons as you like, and the page buttons scroll
through them. Groups give columns a shared heading. Bind a button as **Alternate (hold)** to
give every other control a second action while you hold it.

Click a column's header, then the push pin by **Pin column**, to keep it in place while the others page and
scroll past (up to three). Alternate actions can be pinned too: click **Pin to knob 1**, for
example, when choosing one, and that knob does the same with Alternate held on every page.

### Keyboard macros

Open **Macros** in the settings window and choose **+ New Macro** from the list. Click
**Record**, press some keys and click **Stop**. The macro appears as a timeline with a named
bar for each key press, in order along the top row; keys pressed at the same time go in rows
below. Drag a bar's ends to change when the key goes down or up, or its middle to move it. To
play it, bind a button or a knob press to **Play macro** and choose the macro and a speed, from
0.25x to 10x.

- The button's card and light show while it's playing, and how far along it is. Pressing the
  button again stops it. One macro plays at a time.
- At any speed, keys are sent in the recorded order and at least 1 ms apart.
- Key combinations your system keeps for itself, such as Alt+Tab, can't be recorded, but you can
  add their keys by hand with **Add Key**.
- To choose from all your macros with one knob, bind the whole knob to **Macro list** and add a
  **List** card: turn to highlight a macro, and press to play it. A dot marks the one playing.
- Macros are plain text in the config file, so don't record passwords.

### Turning without pressing

It's easy to turn a knob a little while pressing it. For an action that takes the whole knob, such
as OBS's scene list, **Pressing the knob** can be set to do nothing, or something else. Bind the
button below it to **Press knob** and that button does the pressing: scroll the scenes with the
knob, then switch with the button.

### One knob for everything

One knob can also work everything on screen. Bind a whole knob to **Select cards**: turn it to
move a highlight between the cards, and press to use one. A button's card is pressed straight
away. For a knob's card, the highlight turns orange and the knob controls it, until you hold it
down for a second or leave it alone for a while (10 seconds, unless you change it). Cards
with nothing to operate, such as clocks, do nothing when pressed.

## Plugins

Plugins add new actions, such as OBS Studio's scenes, recording, streaming and audio, which
ships with Lighthouse. A plugin is a separate program, written in any language, that talks to
Lighthouse over its standard input and output. Plugins can publish live values (stream time,
current scene) for the screen to show, and passwords they need are kept in your system's
keychain. See [`docs/plugins.md`](docs/plugins.md) to write your own.

More plugins can be installed from the settings window's **Plugins** panel, which lists the
ones published in [Lighthouse-Plugins](https://github.com/mcumbers/Lighthouse-Plugins); each
download is checked against a catalog signed by Lighthouse's developer. Any plugin can be
switched off there, so it doesn't run at all.

## Lay out the screen

Each column has a grid of slots on the screen, two across and four down. Place **cards** on
it, and drag or resize them in the settings window. A card can span several columns. Cards
include:

- rings and compact knobs;
- buttons and status lights;
- lists to scroll through and pick from, such as OBS's scenes;
- values and meters, including ones plugins publish;
- text and a clock;
- pictures, GIFs, videos and YouTube links (video needs ffmpeg, and YouTube also needs yt-dlp).

## Themes

How the screen looks is an HTML and CSS theme. Dark and Light are included, and you pick one in
the settings window's Device panel. To make your own, copy a theme's folder into `themes` in
Lighthouse's config folder (`%APPDATA%\Lighthouse` on Windows, `~/Library/Application
Support/Lighthouse` on macOS, `~/.config/Lighthouse` on Linux) and give it a new `<title>`. See
[`docs/themes.md`](docs/themes.md) for everything a theme can show.

## Lightweight

Lighthouse is written in Rust and draws the screen itself with [Blitz](https://github.com/DioxusLabs/blitz). It was written from the ground up to be lightweight and performant. Lighthouse won't bog your system down. In testing, it uses only about 35MB of Memory with the default config. Lighthouse also intentionally avoids re-rendering or re-drawing the screen on the Mix Create unless changes actually happen.

## DAW Control mode (experimental)

Lighthouse can also turn the Mix Create into a basic Mackie Control surface for your DAW. It's
been tested with Reaper, Ableton Live and Logic Pro. Each column becomes a track with its name,
meter, fader, mute, solo and record arm. Turn a knob for volume, press it to solo, and use the
buttons to mute.

- **macOS and Linux:** pick the "Lighthouse MCU" MIDI port as the Mackie Control surface's input and
  output in your DAW.
- **Windows:** create two MIDI ports in
  [loopMIDI](https://www.tobias-erichsen.de/software/loopmidi.html), for example "Lighthouse to
  DAW" and "Lighthouse from DAW", and choose them in the DAW Control panel. In your DAW, set the
  surface's input to the port Lighthouse sends to, and its output to the one Lighthouse listens
  to.
