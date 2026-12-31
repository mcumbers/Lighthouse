# Building Lighthouse

How to build and run Lighthouse from source, test it, make the installers, and release it.

## What you need

- [Rust](https://rustup.rs), stable.
- **Windows:** Visual Studio 2022 Build Tools with the **Desktop development with C++**
  workload (for the MSVC compiler and the Windows SDK).
- **macOS:** the Xcode Command Line Tools (`xcode-select --install`).
- **Linux** (Debian or Ubuntu names; the release builds on Ubuntu 22.04):

  ```
  sudo apt install build-essential pkg-config libwebkit2gtk-4.1-dev libgtk-3-dev \
    libayatana-appindicator3-dev libxdo-dev libasound2-dev libpulse-dev libdbus-1-dev \
    libudev-dev libssl-dev
  ```

  For the AppImage, also `libgdk-pixbuf2.0-bin librsvg2-dev libgirepository1.0-dev
  xdg-utils file`. To use the Mix Create without root, see "Letting Lighthouse use the Mix
  Create" in [`linux.md`](linux.md).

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
| The daemon | `cargo run --release -p lighthoused` | The same engine in a console, without the tray or window. Open the settings with the link it prints at startup (`settings UI: http://127.0.0.1:4747/?v=...#key=...`) |

`cargo run -p <one>` only rebuilds that one, so run `cargo build --release` again after
changing a plugin.

**Options** (both accept them; after `--`, as in `cargo run --release -p lighthoused --
--no-device`):

| Option | |
|---|---|
| `--no-device` | Run without the Mix Create: the screen is rendered for the settings window's preview only. Handy for UI and theme work |
| `--model mix` | With `--no-device`: lay the settings window out for a BEACN Mix (knobs only) instead of the last device connected (`mix_create` for the Mix Create) |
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

On Linux: `~/.config/Lighthouse/config.json` and `~/.local/share/Lighthouse/logs`.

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
| Linux | Linux (x64 or Arm64) | `bash scripts/package-linux.sh` | `lighthouse_<version>_amd64.deb` and `lighthouse_<version>_x86_64.AppImage` (on Arm64: `_arm64.deb`, `_aarch64.AppImage`) |

Each package has to be built on its own system. The version comes from the workspace's
`Cargo.toml`. For a release, let GitHub build them all instead ([Releasing](#releasing)).

**Linux** packages come from a script rather than `cargo packager` alone: it works around
three things in cargo-packager's AppImage (explained at its top), and signs the result. Build
on the oldest Ubuntu you want to support (the release uses 22.04): the packages need its
libraries or newer. Docker works too, on any system: an `ubuntu:22.04` container with Rust,
cargo-packager and the packages above. In a folder shared with Windows, point
`LIGHTHOUSE_PACKAGES` somewhere inside the container, since the AppImage needs symlinks.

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
- On Linux the programs are in `/usr/bin` and the rest in `/usr/lib/lighthouse` (inside the
  AppImage too). The `.deb` also installs `assets/linux/70-lighthouse.rules` as a udev rule,
  which lets the logged-in user open the Mix Create; the AppImage carries it for users to
  install ([`linux.md`](linux.md)). The `.deb` lists its libraries as dependencies; the
  AppImage includes them, apart from what every desktop has.

ffmpeg and yt-dlp, for media cards, aren't included. Apps started from Finder don't get the
shell's `PATH`, so on macOS Lighthouse also looks in `/opt/homebrew/bin` and `/usr/local/bin`.

### Code signing

The packages aren't code-signed, so the first time they're opened:

- **Windows:** SmartScreen says "Windows protected your PC". Choose **More info → Run
  anyway**.
- **macOS:** the app is ad-hoc signed. After the first attempt to open it, use **Open
  Anyway** in System Settings → Privacy & Security (on macOS 14 and earlier, right-click it and
  choose **Open** instead). The README's Install section has the steps users see.

To sign them: `[package.metadata.packager.macos]` takes a `signingIdentity` (a Developer ID)
and notarization credentials, and `[package.metadata.packager.nsis]` a
`certificateThumbprint` or a `signCommand`.

### Updates

The app updates itself from GitHub releases (`crates/lighthouse-app/src/updates.rs`):

- About 30 seconds after starting, and then once a day, it fetches
  `https://github.com/mcumbers/Lighthouse/releases/latest/download/latest.json`: the newest
  published release's version, notes, and an update file and signature for each platform.
  The config's `check_for_updates: false` (a switch in the settings window's Updates dialog)
  turns the automatic checks off; checking from the tray menu or the dialog still works.
- A newer version shows in the tray menu ("Update to Lighthouse 1.2.0"), as a banner in the
  settings window, and in its Updates dialog (from the version next to the logo), with the
  release notes.
- Installing only happens when the user asks. Lighthouse downloads the file and checks its
  signature against the public key built into it, stops cleanly (releasing the Mix Create),
  and installs: on Windows it runs the installer in passive mode (a progress bar, no
  questions), which then starts the new version; on macOS it replaces `Lighthouse.app` in
  place and opens it again; on Linux it replaces the AppImage file and starts it again.
- Development builds (run from `target`), Macs running Lighthouse from the disk image or
  from Downloads, and Linux copies installed from the `.deb` check but don't install (the
  `.deb` says to install the new one).
- The updater's own download carries no "downloaded from the internet" mark, so neither
  SmartScreen nor Gatekeeper gets in the way. On macOS, the keychain may ask once more for
  the OBS plugin's password after an update, since an unsigned app's identity changes with
  every build.

**The update key.** Updates are signed with a key pair separate from code signing. The public
half is `assets/update-key.pub`, built into the app (by `crates/lighthouse-app/build.rs`); a
build without that file doesn't check for updates. The private half signs each release, and
must never be in the repo. Make the pair once:

```
cargo packager signer generate --path <somewhere outside the repo>/lighthouse-update.key
```

It asks for a password. Then:

1. Copy `lighthouse-update.key.pub` to `assets/update-key.pub` and commit it.
2. Add the private key to the GitHub repo: Settings → Secrets and variables → Actions → New
   repository secret, named `UPDATE_KEY`, with the contents of `lighthouse-update.key`. Add
   its password as `UPDATE_KEY_PASSWORD`.
3. Back up `lighthouse-update.key` and its password, in a password manager for example. If
   they're lost, installed copies can't take updates any more, and users have to download
   and install a new version (with a new key) by hand.

**If the private key leaks.** On its own it's not enough to reach anyone: installed copies
only download from this repo's releases, so someone would also need the GitHub account. Keep
that account well protected (two-factor sign-in, ideally a passkey or security key), and
replace the key through an ordinary update, so nobody has to reinstall:

1. Make a new pair (as above), copy its `.pub` to `assets/update-key.pub`, and commit it.
2. Release that version **with the old key still in the secrets**. Installed copies only
   accept updates signed with the key they have, so this one release must be signed with
   the old key; once installed, it trusts only the new one.
3. After it's published, replace `UPDATE_KEY` and `UPDATE_KEY_PASSWORD` with the new key's,
   for every release from then on. Delete the old key.

Do it in that order: a release signed with the new key is refused by every copy that hasn't
installed step 2's version yet. Installed copies only ever look at the latest release, so
anyone still on an older version when the next release comes out has to download it by
hand; leaving some time before that next release lets most people update first.

With `CARGO_PACKAGER_SIGN_PRIVATE_KEY` (the key, or the path to it) and
`CARGO_PACKAGER_SIGN_PRIVATE_KEY_PASSWORD` set, `cargo packager` also signs what it makes:
`lighthouse_<version>_x64-setup.exe.sig` on Windows, on macOS `Lighthouse.app.tar.gz`
(the update) with its `.sig`, and on Linux (through `scripts/package-linux.sh`) the
AppImage's `.sig`.

**Testing an update without publishing it.** `LIGHTHOUSE_UPDATE_URL` replaces the
`latest.json` address, so a copy of the app can update from a local web server. The files
must still be signed with the key the copy was built with: make a throwaway pair for this,
and put its `.pub` in `assets/update-key.pub` only for the test build. Then:

1. Build and install a copy (on Windows, an installed copy; on macOS, in Applications; on
   Linux, an AppImage).
2. Raise the version in `Cargo.toml`, and make a signed package of it.
3. In a folder with that package and its `.sig`, write a `latest.json` like the one the
   release workflow writes (in `.github/workflows/release.yml`), with `http://127.0.0.1:8000/`
   addresses, and serve the folder: `python3 -m http.server 8000`.
4. Quit the installed copy and start it with `LIGHTHOUSE_UPDATE_URL` set to
   `http://127.0.0.1:8000/latest.json`.

### Icons

`assets/icon/lighthouse.svg` is the source drawing. The tray icons (a filled silhouette, since
an outline is too thin at tray size) and the app icon are made from it with:

```
cargo run -p lighthouse-app --example make_icons
```

which rewrites `assets/icon/tray-*.png`, `app-*.png` and `app.ico`. The Windows executable
gets `app.ico` built in by `crates/lighthouse-app/build.rs`.

## Releasing

`.github/workflows/release.yml` builds a release on GitHub when a version tag is pushed: the
Windows installer, both Mac disk images, the Linux `.deb` and AppImage, the signed update
files, and `latest.json`. It
needs the update key's secrets and `assets/update-key.pub` (above).

1. Raise `version` in the workspace's `Cargo.toml`, and run `cargo build` so `Cargo.lock`
   follows.
2. Write the release notes in `docs/releases/<version>.md` (such as `docs/releases/1.2.0.md`).
   They go under the release's "Lighthouse X" title, and installed copies show them as plain
   text in the Updates dialog, so keep them short, written for users, and without a title of
   their own.
3. Commit, then tag and push:

   ```
   git tag v1.2.0
   git push origin main v1.2.0
   ```

4. Watch it in the repo's **Actions** tab. It takes a while (five builds, in parallel), and
   stops early if the tag doesn't match the version, or the key isn't set up.
5. It leaves a **draft** release with the files and a description: the title and notes, a
   downloads table with SHA-256 checksums, "Before you install", and GitHub's list of changes
   (merged pull requests, and a link comparing with the last release). The fixed parts are
   in the workflow's "Write latest.json and the release notes" step. Look it over (you can
   still edit the description), try a download if you like, then **Publish release**. Installed
   copies only find a release once it's published (and not marked as a pre-release), within a
   day or when someone checks from the tray menu.

If a build fails, delete the tag (`git push --delete origin v1.2.0` and `git tag -d v1.2.0`),
fix the problem, and tag again.

Versions before 1.1.0 have no updater, so people on them need to download a newer version
once by hand.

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
| `assets/update-key.pub` | The public key updates are checked against |
| `assets/linux` | The udev rule that lets the logged-in user open the Mix Create |
| `scripts/package-linux.sh` | Builds the Linux packages |
| `docs/linux.md` | Lighthouse on Linux, for users |
| `docs/releases` | Each version's release notes |
| `.github/workflows/release.yml` | Builds and drafts a release when a version tag is pushed |
