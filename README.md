# Lighthouse

**A custom companion app for the BEACN Mix Create, on Windows and macOS.**

Use your hardware your way. Lighthouse lets you decide what every knob and button on your Mix
Create does, and what its screen shows.

Lighthouse isn't a replacement for the official BEACN App, and it has no audio pipeline of its
own. It controls your system's volume, and each app's volume on Windows, rather than separate
audio mixes. What it adds is everything around that: many more things the device can control,
and a screen laid out the way you want.

## Install

Download the latest build for Windows or macOS from the
[Releases page](https://github.com/mcumbers/Lighthouse/releases). Lighthouse runs in the tray
(the menu bar on macOS); open its settings window from there.

Lighthouse and the BEACN App can't use the Mix Create at the same time, so close the BEACN App
first.

## Remap anything

Each knob can turn, press, or do both as one control. Bind them to:

- system volume and mute, or a single app's volume (Windows);
- keyboard shortcuts, scrolling and media keys;
- launching programs and opening files or links;
- MIDI notes;
- the screen's brightness, or your monitor's.

You have as many **columns** of knobs and buttons as you like, and the page buttons scroll
through them. Groups give columns a shared heading. Bind a button as **Alternate (hold)** to
give every other control a second action while you hold it.

## Plugins

Plugins add new actions, such as OBS Studio's scenes, recording, streaming and audio, which
ships with Lighthouse. A plugin is a separate program, written in any language, that talks to
Lighthouse over its standard input and output. Plugins can publish live values (stream time,
current scene) for the screen to show, and passwords they need are kept in your system's
keychain. See [`docs/plugins.md`](docs/plugins.md) to write your own.

## Lay out the screen

Each column has a grid of slots on the screen, two across and four down. Place **cards** on
it, and drag or resize them in the settings window. A card can span several columns. Cards
include:

- rings and compact knobs;
- buttons and status lights;
- values and meters, including ones plugins publish;
- text and a clock;
- pictures, GIFs, videos and YouTube links (video needs ffmpeg, and YouTube also needs yt-dlp).

## Themes

How the screen looks is an HTML and CSS theme. Dark and Light are included, and you pick one in
the settings window's Device panel. To make your own, copy a theme's folder into `themes` in
Lighthouse's config folder (`%APPDATA%\Lighthouse` on Windows, `~/Library/Application
Support/Lighthouse` on macOS) and give it a new `<title>`. The comment at the top of
`themes/default/index.html` lists everything a theme can show.

## Lightweight

Lighthouse is written in Rust and draws the screen itself with
[Blitz](https://github.com/DioxusLabs/blitz), a small HTML/CSS renderer, so there's no browser
running in the background. It sends only the parts of the screen that changed, and a quick spin
of a knob turns into one redraw instead of a queue of them. The settings window uses your
system's built-in web view, and only while it's open.

## DAW Control mode (experimental)

Lighthouse can also turn the Mix Create into a basic Mackie Control surface for your DAW. It's
been tested with Reaper, Ableton Live and Logic Pro. Each column becomes a track with its name,
meter, fader, mute, solo and record arm. Turn a knob for volume, press it to solo, and use the
buttons to mute.

- **macOS:** pick the "Lighthouse MCU" MIDI port as the Mackie Control surface's input and
  output in your DAW.
- **Windows:** create two MIDI ports in
  [loopMIDI](https://www.tobias-erichsen.de/software/loopmidi.html), for example "Lighthouse to
  DAW" and "Lighthouse from DAW", and choose them in the DAW Control panel. In your DAW, set the
  surface's input to the port Lighthouse sends to, and its output to the one Lighthouse listens
  to.
