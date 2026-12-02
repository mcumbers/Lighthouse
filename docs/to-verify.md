# To verify

Committed before being checked on the hardware. Clear this list once it all passes.

## Plugin catalog

Checked on Windows with a debug build and a local, test-signed catalog: listing (with "needs
a newer Lighthouse" and "not for this system"), install, switch off and on (actions come and
go), update 0.1.0 → 0.2.0, remove, refusing to remove OBS, refusing a download whose SHA-256
doesn't match, and refusing a catalog edited after signing.
- [ ] Create `mcumbers/Lighthouse-Plugins` from `examples/plugin-catalog`, add the two
      secrets, tag a release: the workflow (untested) builds and signs `catalog.json`.
- [ ] A release build lists it, installs a plugin, and runs it, on Windows, the Mac and Linux.
- [ ] The On switches in the Plugins panel (only checked through the API so far).
- [ ] A Rust plugin's download runs on the Mac (unsigned programs from a download).

