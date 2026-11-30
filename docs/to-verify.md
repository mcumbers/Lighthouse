# To verify on hardware

Things that were committed before they could be tested on the Mix Create, a DAW or the
MacBook. Check an item off (or note what went wrong) once it's been tried, and delete it once
it's settled.

## The app and installers (2026-11-30)

Built and tried on Windows only with `--no-device`, from the installed folder layout (not an
actual install). The macOS side has never been compiled: the Windows machine can't build it.
How to build each package: [`docs/packaging.md`](packaging.md).

**Windows**
- [ ] The installer runs (past SmartScreen's "More info → Run anyway") and Lighthouse starts
      from the Start menu.
- [ ] The tray icon is white on a dark taskbar and black on a light one, and follows a switch
      between them within a couple of seconds.
- [ ] Left-clicking the icon opens the settings window; right-clicking shows the menu, whose
      status line says whether the Mix Create is connected.
- [ ] The settings window works like the browser page did (autosave, undo/redo shortcuts,
      screen preview, layout editor). Closing it leaves Lighthouse running in the tray.
- [ ] Starting Lighthouse again from the Start menu brings up the open copy's window.
- [ ] "Start at Login" is ticked after the first run, and Lighthouse starts after signing out
      and in again. Unticking it stops that.
- [ ] Quit Lighthouse blanks the Mix Create's screen and releases it (the BEACN App can take it
      after a restart).
- [ ] The OBS plugin works from the installed copy.
- [ ] Uninstalling (Settings → Apps) removes it; the config in `%APPDATA%\Lighthouse` stays.

**macOS**
- [ ] `cargo packager --release -p lighthouse-app --formats app,dmg` builds. (Never compiled
      for macOS yet: expect a fix or two.)
- [ ] The .dmg opens, the app copies to Applications, and opens with right-click → Open.
- [ ] The menu bar icon is the silhouette, adapting to light and dark menu bars; there's no Dock
      icon until the settings window opens, and it goes away when the window closes.
- [ ] Clicking the icon shows the menu; Open Lighthouse Settings… brings the window to the
      front.
- [ ] Cmd+C, Cmd+V, Cmd+A and Cmd+Z work in the settings window's text fields.
- [ ] "Start at Login" is ticked after the first run (a `Lighthouse` LaunchAgent in
      `~/Library/LaunchAgents`), and Lighthouse starts after logging out and in.
- [ ] Media cards with video or YouTube still find ffmpeg and yt-dlp from Homebrew.
- [ ] The OBS plugin's password is still read from the Keychain (macOS may ask to allow it
      once for the new app).
- [ ] Quit Lighthouse releases the Mix Create cleanly.
