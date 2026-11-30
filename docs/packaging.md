# Packaging

The Lighthouse app (`crates/lighthouse-app`, binary `lighthouse`) is the daemon behind a tray
icon (the menu bar on macOS), with the settings UI in its own window. Installers are made with
[cargo-packager](https://github.com/crabnebula-dev/cargo-packager), configured in
`crates/lighthouse-app/Cargo.toml` under `[package.metadata.packager]`.

## Building the installers

Once per machine:

```
cargo install cargo-packager --locked
```

Then, from the repo root, on each platform (it builds the release binaries first):

| Platform | Command | Result in `target/packages/` |
|---|---|---|
| Windows | `cargo packager --release -p lighthouse-app --formats nsis` | `lighthouse_<version>_x64-setup.exe` |
| macOS | `cargo packager --release -p lighthouse-app --formats app,dmg` | `Lighthouse.app`, `Lighthouse_<version>_<arch>.dmg` |

Neither platform can build the other's package. The version comes from
`crates/lighthouse-app/Cargo.toml`.

## What's in a package

- `lighthouse` (the app) and `lighthouse-obs` (the OBS plugin's program).
- The resources: `themes/`, `ui/settings/`, `config/default.json` and
  `plugins/obs/plugin.json`. On Windows they sit next to `lighthouse.exe`; on macOS in
  `Lighthouse.app/Contents/Resources`. `lighthoused::resource` looks in both places, then in
  the working directory, then in the repo, so `cargo run` works unchanged.
- Plugin programs are found next to the app's executable (`Contents/MacOS` on macOS).

ffmpeg and yt-dlp (media cards) aren't bundled. On macOS the app adds `/opt/homebrew/bin`
and `/usr/local/bin` to its `PATH`, since apps started from Finder don't get the shell's.

## Unsigned builds

The packages aren't code-signed yet, so on first install:

- **Windows:** SmartScreen says "Windows protected your PC": choose **More info → Run
  anyway**. The installer is per user (no admin rights) and installs to
  `%LOCALAPPDATA%\Lighthouse`. WebView2, which the settings window uses, comes with Windows 11.
- **macOS:** the app is ad-hoc signed. Drag it to Applications, then the first time
  right-click (Control-click) it and choose **Open**, then **Open** again. (Or System Settings →
  Privacy & Security → **Open Anyway**.)

Signing later: `[package.metadata.packager.macos]` takes a `signingIdentity` (a Developer ID)
and notarization credentials; `[package.metadata.packager.nsis]` takes a
`certificateThumbprint` or a `signCommand`.

## Running

- **Tray menu:** Open Lighthouse Settings…, the device's status, Start at Login, Open Log
  Folder, Quit Lighthouse. On Windows a left click on the icon opens the settings; on macOS
  any click opens the menu.
- **Starting at login** is switched on the first time an installed copy runs (a `Run` entry in
  the registry on Windows, a LaunchAgent in `~/Library/LaunchAgents` on macOS), and after that
  only from the tray menu. Copies run from a `target` folder (cargo builds) never switch it on
  by themselves.
- **One copy at a time:** starting Lighthouse while it's running brings up the running copy's
  settings window (`POST /api/show-window`).
- **Logs:** `%LOCALAPPDATA%\Lighthouse\logs` on Windows, `~/Library/Application
  Support/Lighthouse/logs` on macOS. A new file each day; the last week is kept.
- **Quit from the tray menu**, which blanks and releases the Mix Create cleanly. Killing the
  process can leave the device frozen until it's unplugged.
- The app takes the same options as `lighthoused` (`--no-device`, `--port`, `--config`...).
  Debug builds (`cargo run -p lighthouse-app`) keep a console window for the logs.

## Icons

`assets/icon/lighthouse.svg` is the source drawing. The tray icons (a filled silhouette, since
the outline is too thin at tray size) and the app icon (white silhouette on orange) are made
from it with:

```
cargo run -p lighthouse-app --example make_icons
```

which rewrites `assets/icon/tray-*.png`, `app-*.png` and `app.ico`.
