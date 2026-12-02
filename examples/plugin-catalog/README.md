# Lighthouse plugin catalog (template)

This folder is a starting point for the `mcumbers/Lighthouse-Plugins` repo: the plugins
Lighthouse's settings window can install. Copy everything here (including `.github`) into
the new repo's root.

Lighthouse reads the newest release's `catalog.json`:
`https://github.com/mcumbers/Lighthouse-Plugins/releases/latest/download/catalog.json`. It only
uses the catalog if `catalog.json.sig` matches the update key built into Lighthouse, and only
installs a download whose SHA-256 matches the catalog. How it works on Lighthouse's side is in
Lighthouse's `docs/plugins.md` ("The plugin catalog").

## Setting the repo up

1. Create `mcumbers/Lighthouse-Plugins` on GitHub (public, so the downloads work without
   signing in) and copy this folder's contents into it.
2. Add the same two Actions secrets as the Lighthouse repo (Settings → Secrets and variables
   → Actions): `UPDATE_KEY` (the update key file's contents) and `UPDATE_KEY_PASSWORD`. The
   catalog has to be signed with the key Lighthouse has built in.
3. Add plugins (below), then release (below).

## A plugin

Each plugin is a folder in `plugins/`, named after its id, with its `plugin.json` (the same
file Lighthouse loads; see Lighthouse's `docs/plugins.md`). For the catalog it also carries:

```json
{
  "id": "weather",
  "name": "Weather",
  "version": "1.0.0",
  "description": "Current conditions and forecasts on cards.",
  "author": "Michael Cumbers",
  "homepage": "https://github.com/mcumbers/Lighthouse-Plugins/tree/main/plugins/weather",
  "min_lighthouse": "1.3.0",
  "protocol": 1,
  "run": ["lighthouse-weather"],
  "actions": []
}
```

`min_lighthouse` is optional: older copies of Lighthouse show the plugin as needing an update.

Two kinds of plugin:

- **Compiled (Rust):** the folder has a `Cargo.toml`, and `run` names the program it builds
  (`lighthouse-weather`, without `.exe`). The release builds it for every platform Lighthouse
  runs on, and each download holds `plugin.json`, the program, and the folder's `assets/` if
  there is one. Plugins use the SDK from the Lighthouse repo:

  ```toml
  [dependencies]
  lighthouse-plugin = { git = "https://github.com/mcumbers/Lighthouse", tag = "v1.3.0" }
  ```

- **Scripts** (Python, Node, ...): no `Cargo.toml`. The download is the whole folder, the same
  for every platform (`any`). The script's interpreter has to be installed on the computer,
  so say so in the description.

## Releasing

Raise the version in the `plugin.json` of each plugin that changed, commit, then tag and push:

```
git tag v2026.12.1
git push origin main v2026.12.1
```

(Any tag starting with `v` works; a date is easy to keep unique.) `.github/workflows/release.yml`
builds every plugin, writes `catalog.json` with every download's SHA-256, signs it, and leaves
a **draft** release. Look it over and publish it: Lighthouse only sees published releases,
and each release holds the whole catalog, so older releases can be deleted.
