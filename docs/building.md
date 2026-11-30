# Building Lighthouse

How to build and run Lighthouse from source, test it, and make the installers.

## What you need

- [Rust](https://rustup.rs), stable.
- **Windows:** Visual Studio 2022 Build Tools with the **Desktop development with C++**
  workload (for the MSVC compiler and the Windows SDK).
- **macOS:** the Xcode Command Line Tools (`xcode-select --install`).

A Mix Create is optional: `--no-device` runs everything else (below).

## Build and run

```
cargo build --release
```

builds everything, including the plugins in `plugins/` (such as OBS's). Close the BEACN App
first if you want Lighthouse to use the Mix Create, since only one of them can.

There are two ways to run it:

| | Command | |
|---|---|---|
| The app | `cargo run --release -p lighthouse-app` | What users get: the tray icon, the settings window, and logs in a file. Debug builds (`cargo run -p lighthouse-app`) also keep a console window with the log |
| The daemon | `cargo run --release -p lighthoused` | The same engine in a console, without the tray or window. Open the settings with the link it prints at startup (`settings UI: http://127.0.0.1:4747/#key=...`) |

`cargo run -p <one>` only rebuilds that one, so run `cargo build --release` again after
changing a plugin.

**Options** (both accept them; after `--`, as in `cargo run --release -p lighthoused --
--no-device`):

| Option | |
|---|---|
| `--no-device` | Run without the Mix Create: the screen is rendered for the settings window's preview only. Handy for UI and theme work |
| `--config FILE` | Use, and save to, a different config file |
| `--theme FILE` | Always render that theme file, whatever the config picks |
| `--plugins FOLDER` | Also load plugins from that folder, e.g. `--plugins examples/plugins` |
| `--port N`, `--no-api` | Serve the settings on another port, or not at all |
| `--exit-after SECONDS` | Shut down cleanly after a while |

Logging: `RUST_LOG=lighthoused=debug` adds detail, including every frame's render and send
times.

**The settings API's key.** Each time Lighthouse starts, it makes a random key that the
settings page has to send with every API request, so other programs (including other users'
on the same computer, which can reach 127.0.0.1 too) can't change the config, which can bind
"Launch program". The app passes the key to its own window; `lighthoused` puts it in the link
it prints. A page opened without it, or from an earlier run, says so.

**Stop it cleanly:** Quit from the tray menu, or Ctrl+C (or closing the console window) for
the daemon. Killing the process while an image is being sent can freeze the Mix Create until
it's unplugged.

A development build never turns on **Start at Login** by itself (an installed copy does on its
first run), and starting a second copy just brings up the first one's settings window.

### Where things are

| | Windows | macOS |
|---|---|---|
| Config | `%APPDATA%\Lighthouse\config.json` | `~/Library/Application Support/Lighthouse/config.json` |
| Your plugins and themes | `plugins` and `themes` next to the config | the same |
| App logs | `%LOCALAPPDATA%\Lighthouse\logs` | `~/Library/Application Support/Lighthouse/logs` |

The config is created from `config/default.json` the first time Lighthouse runs. Secrets
(plugin passwords) are in the system keychain, under the service `Lighthouse`.

## Tests

```
cargo test --workspace
```

The tests don't need the Mix Create, OBS or a DAW: they use stand-ins, such as a simulated DAW
for DAW Control mode and a real host for the plugin protocol. They also check that the default
config and every shipped theme fit together.

Two examples help with hardware and themes:

- `cargo run --release -p lighthoused --example render_theme -- --out frame.png` renders a
  theme with a config's state to a PNG, without the device (`--config`, `--theme`, `--page`,
  `--hold mix`).
- `cargo run --release -p lighthoused --example light_test` lights each button in turn, to
  check the device's lights.

## Installers

The installers are made with
[cargo-packager](https://github.com/crabnebula-dev/cargo-packager), configured in
`crates/lighthouse-app/Cargo.toml` under `[package.metadata.packager]`. Install it once:

```
cargo install cargo-packager --locked
```

Then, from the repo root (each command builds the release binaries first):

| For | Run on | Command | Makes, in `target/packages` |
|---|---|---|---|
| Windows | Windows | `cargo packager --release -p lighthouse-app --formats nsis` | `lighthouse_<version>_x64-setup.exe` |
| Apple Silicon Macs | a Mac | `cargo packager --release -p lighthouse-app --formats app,dmg` | `Lighthouse.app`, `Lighthouse_<version>_aarch64.dmg` |
| Intel Macs | a Mac | see below | `Lighthouse.app`, `Lighthouse_<version>_x64.dmg` |

A Windows package has to be built on Windows, and a Mac package on a Mac. The version comes
from `crates/lighthouse-app/Cargo.toml`.

**Intel Macs** can be built on an Apple Silicon Mac (and the other way round). Add the target
once, then build for it:

```
rustup target add x86_64-apple-darwin
CARGO_BUILD_TARGET=x86_64-apple-darwin cargo packager --release -p lighthouse-app --target x86_64-apple-darwin --formats app,dmg
```

`--target` tells the packager where to find the binaries, and `CARGO_BUILD_TARGET` makes its
build step compile them for Intel. `.cargo/config.toml` has the linker sign the Intel programs, which
the packager's signing step needs (Apple Silicon programs are always signed that way). An Apple Silicon Mac can run the Intel build through Rosetta
2 to try it. Both builds write `Lighthouse.app` to the same place, so build the one you're
releasing last, or copy the `.dmg` files out; each has its own name.

### What's in a package

- `lighthouse` (the app) and `lighthouse-obs` (the OBS plugin's program).
- `themes/`, `ui/settings/`, `config/default.json` and `plugins/obs/plugin.json`. On Windows
  they're next to `lighthouse.exe`; on macOS in `Lighthouse.app/Contents/Resources`, with the
  programs in `Contents/MacOS`. Lighthouse looks in both places, then in the working folder,
  then in the repo, which is why `cargo run` works without them being copied anywhere.
- The Windows installer is per user (no admin rights needed) and installs to
  `%LOCALAPPDATA%\Lighthouse`.

ffmpeg and yt-dlp, for media cards, aren't included. Apps started from Finder don't get the
shell's `PATH`, so on macOS Lighthouse also looks in `/opt/homebrew/bin` and `/usr/local/bin`.

### Signing

The packages aren't code-signed, so the first time they're opened:

- **Windows:** SmartScreen says "Windows protected your PC". Choose **More info → Run
  anyway**.
- **macOS:** the app is ad-hoc signed. After the first attempt to open it, use **Open
  Anyway** in System Settings → Privacy & Security (on macOS 14 and earlier, right-click it and
  choose **Open** instead). The README's Install section has the steps users see.

To sign them: `[package.metadata.packager.macos]` takes a `signingIdentity` (a Developer ID)
and notarization credentials, and `[package.metadata.packager.nsis]` a
`certificateThumbprint` or a `signCommand`.

### Icons

`assets/icon/lighthouse.svg` is the source drawing. The tray icons (a filled silhouette, since
an outline is too thin at tray size) and the app icon are made from it with:

```
cargo run -p lighthouse-app --example make_icons
```

which rewrites `assets/icon/tray-*.png`, `app-*.png` and `app.ico`. The Windows executable
gets `app.ico` built in by `crates/lighthouse-app/build.rs`.

## The code

| Path | What |
|---|---|
| `crates/lighthouse-app` | The app: the daemon behind a tray icon, with the settings in a window |
| `crates/lighthoused` | The daemon: config, the device loop, the settings API, themes, media |
| `crates/lighthouse-core` | Input events, the device and renderer interfaces, theme binding, frame diffing |
| `crates/lighthouse-actions` | Actions: the module interface, the config, feedback, cards, and the plugin host |
| `crates/lighthouse-system` | The built-in system actions: volume, keys, media keys, MIDI, launching |
| `crates/lighthouse-beacn` | The Mix Create, through [beacn-lib](https://github.com/beacn-on-linux/beacn-lib) |
| `crates/lighthouse-render-blitz` | The screen renderer, on [Blitz](https://github.com/DioxusLabs/blitz) |
| `crates/lighthouse-mackie` | DAW Control mode (Mackie Control) |
| `crates/lighthouse-plugin` | The Rust SDK for plugins ([`plugins.md`](plugins.md)) |
| `plugins/obs` | The OBS Studio plugin |
| `examples/plugins/counter` | A whole plugin in plain Python |
| `themes/` | The Dark (`default`) and Light themes ([`themes.md`](themes.md)) |
| `ui/settings` | The settings window's page, served by the daemon |
| `config/default.json` | The config new users start with |
| `assets/icon` | The icon and the files made from it |
