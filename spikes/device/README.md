# Device spike

Proves the three unknowns from the project brief against real hardware, using
[beacn-lib](https://github.com/beacn-on-linux/beacn-lib) `v0.4.4`:

1. enumerate and open a BEACN Mix Create,
2. read knob and button events,
3. push a JPEG to the 800x480 screen (one full frame, then small partial updates per knob).

## Run

```
cargo run --release -- [--seconds N] [--quality Q] [--image path.jpg] [--bench N]
```

- Defaults: 60 seconds, JPEG quality 80, a generated test card (red/green/blue/white corner
  markers, orange header bar) with four level meters.
- Turning a knob moves its meter and re-sends only that 120x300 region.
- Pressing a knob lights the mute button under it orange while held (beacn-lib's `Dial` lights are the mute-button LEDs). Pressing a page or Mix button lights that button.
- Every image send is logged with its byte size and transfer time.
- `--bench N` sends N full frames back to back and reports the sustained frame rate.

**Exit with Ctrl+C, never by killing the process.** beacn-lib warns that terminating while
an image is mid-send can lock the device firmware until it is power cycled. The spike finishes
the in-flight transfer, disables the device, and then exits.

## Windows notes

- Interface 0 of the Mix Create (`USB\VID_33AE&PID_0007&MI_00`) is bound to `WINUSB` by the
  official BEACN driver package, so `nusb` can claim it without Zadig or a custom INF.
- Build with the MSVC Rust toolchain (needs Visual Studio Build Tools, C++ workload). The
  rustup GNU toolchain alone fails: its bundled `dlltool` can't build `windows-sys` import libs.

Findings are recorded in [`docs/spike-findings.md`](../../docs/spike-findings.md).
