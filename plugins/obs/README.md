# OBS Studio plugin

Control OBS Studio from the Mix Create: switch scenes, start and stop recording or streaming,
and turn or mute audio sources. Everything follows OBS, so changes made in OBS show on the
device too.

| Action | Bind to | Does | Shows |
|---|---|---|---|
| Switch scene | button, knob press | Makes the chosen scene live | Lit and "Live" while that scene is on program |
| Scene list | whole knob | Turning scrolls through your scenes; pressing makes the highlighted one live | The highlighted scene, or every scene on a List card, with the live one marked |
| Record (start/stop) | button, knob press | Starts or stops recording | Red and "REC" while recording |
| Stream (start/stop) | button, knob press | Starts or stops streaming | Red and "LIVE" while live |
| Audio source volume | knob (or knob turn) | Moves the source's fader in OBS's mixer. As a whole knob, pressing mutes | The fader position, and the level in dB |
| Audio source mute | button, knob press | Mutes or unmutes the source | Red and "Muted" while muted |

Scenes and audio sources are picked from lists that come from OBS, so OBS has to be running
while you set them up.

It also publishes these values for screen cards (Value, Meter and Status cards, under
"OBS Studio" in **Shows**). The scene and on/off states update the moment they change in
OBS; the timers and stats update every second. While OBS is offline, cards show a dash.

| Value | Key | Type |
|---|---|---|
| Current scene | `obs.scene.current` | text |
| Streaming | `obs.stream.active` | on/off |
| Stream time | `obs.stream.duration` | duration |
| Dropped frames | `obs.stream.dropped` | number (frames the stream skipped) |
| Recording | `obs.record.active` | on/off |
| Recording paused | `obs.record.paused` | on/off |
| Recording time | `obs.record.duration` | duration |
| OBS CPU | `obs.stats.cpu` | number, % |
| FPS | `obs.stats.fps` | number |
| Skipped render frames | `obs.stats.render_skipped` | number |

## Setup

1. In OBS (version 28 or later), open **Tools → WebSocket Server Settings** and turn on
   **Enable WebSocket server**. Note the port (normally 4455). If authentication is on, click
   **Show Connect Info** to see the password.
2. In Lighthouse's settings UI, open **Plugins**. Under OBS Studio, enter the address (only
   needed if the port isn't 4455, or OBS runs on another computer) and the password. Then
   click **Save and restart**. The password goes to your system's keychain, not the config
   file.
3. The status line under OBS Studio turns green once it's connected. If OBS isn't running,
   the plugin keeps trying every few seconds.

## Building

It's part of the Lighthouse workspace: `cargo build --release` at the root builds it next to
`lighthoused`, where Lighthouse finds it. Building only the daemon
(`cargo run -p lighthoused`) doesn't rebuild the plugin.

It uses obs-websocket 5 directly (`src/obs.rs`): connecting, authenticating, requests and
events. The volume knob follows OBS's own fader curve: 0 dB at the top, -96 dB at the
bottom, spaced the way OBS's mixer spaces them.
