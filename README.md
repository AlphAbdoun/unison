<p align="center">
  <img src="apps/desktop/src-tauri/icons/128x128.png" width="88" alt="Unison logo" />
</p>

<h1 align="center">Unison</h1>

<p align="center">
  One PC, every headphone, one moment.<br />
  Play everything a Windows PC plays on several wired, USB and Bluetooth headphones at once, aligned so every listener hears the same instant.
</p>

![Unison main window](docs/screenshots/main.png)

## Why

Windows sends audio to one output at a time. Tools that mirror it to more outputs ignore the fact that a Bluetooth headset plays 150 to 250 ms after a wired one, so two people watching a film hear every word twice. Unison treats every output as a clock of its own: it measures how late each one is, holds the faster ones back, and keeps all of them locked together for hours, drift included.

- **Any mix of outputs:** a wired jack, USB headsets, Bluetooth A2DP headphones, LE Audio, HDMI.
- **Sample-accurate sync:** each output is resampled continuously by a PI-controlled, variable-ratio polyphase resampler, so 50 ppm clock differences never pile up into echo.
- **Measured, not guessed:** hold a headphone against the PC microphone and Unison times three sine sweeps with GCC-PHAT. In simulation the measurement lands within 0.2 ms of the truth.
- **Live alignment view:** see how long each output is held back and the shared instant everyone hears.
- **Resilient:** unplug a headset and the others keep playing; plug it back and it rejoins in sync.

## What "no delay" means here

Bluetooth headphones buffer and decode audio inside the headset, which adds 100 to 300 ms that no PC software can remove. Unison guarantees two things instead:

1. Every enabled output plays a given sample at the same moment, within about a millisecond once calibrated.
2. The shared latency is the smallest the slowest headset allows, plus a 10 ms safety margin.

The app shows that shared latency. Set the same value as a negative audio delay in your video player (VLC: Tools, Track Synchronization) and lip sync is restored.

## Compatibility

| Setup | Status | Notes |
|---|---|---|
| Wired jack together with Bluetooth or USB | Works | The jack is delayed to match the others. |
| Several USB headsets | Works | Each USB device is an independent output. |
| One USB Bluetooth transmitter per headset | Works, recommended for 3+ headsets | Windows sees each transmitter as a USB sound card, so the PC's Bluetooth stack is not involved. |
| Two or more Bluetooth headsets on the built-in radio | Depends on the radio and driver | Each paired headset is its own output and Unison drives each separately. Microsoft does not support simultaneous A2DP streams, and on many adapters one headset stays silent. Unison detects an output that accepts no audio and says so. |
| Bluetooth LE Audio "Shared audio" (Windows 11 24H2 and later) | Works as one output | Windows merges two LE Audio headsets into one output, which Unison can align with wired or USB ones. |
| A headset in hands-free mode | Works, flagged | Mono and narrowband; Unison suggests the stereo output. |

## Setup

1. **Give Unison a silent source.** Install a free virtual cable such as [VB-CABLE](https://vb-audio.com/Cable/) and make *CABLE Input* the Windows default output. Every app now plays into the cable, nobody hears it directly, and Unison captures it. Any unused output (for example the HDMI output of a monitor without speakers) also works.
2. **Connect the headphones** you want to use: pair Bluetooth headsets, plug in USB and wired ones.
3. **Open Unison** and switch on each output that should play.
4. **Measure each wireless headset** with *Measure latency*: put it on, or hold an ear cup against the PC microphone, and keep the room quiet for four seconds. Wired and USB outputs work fine with their typical values.
5. **Press the power button.** If two outputs still sound slightly apart to your ears, nudge one with *Fine-tune*.

Closing the window while audio flows keeps Unison in the system tray.

| Output card | Measuring a headset |
|---|---|
| ![Outputs](docs/screenshots/outputs.png) | ![Calibration result](docs/screenshots/calibration.png) |

## How it works

```
apps -> Windows mixer -> virtual cable (unheard)
                             | WASAPI loopback, QPC timestamps
                             v
                    capture thread: timeline repair, downmix
                   /         |          \          lock-free ring per output
          sink thread    sink thread    sink thread   MMCSS "Pro Audio"
          resample+PI    resample+PI    resample+PI   delay held to plan
              |              |              |
          wired jack     USB headset    Bluetooth
```

- Every output runs on its own real-time thread with its own WASAPI event-driven stream, so a stalled headset can never block the others.
- The capture clock is published through a seqlock, and each output measures its exact pipeline delay from timestamps, not from buffer fill levels that jump by a packet every 10 ms.
- A planner chooses one shared latency, `max(minimum pipeline + device latency) + margin`, and gives each output the delay it must hold. A PI controller trims each resampler by a few ppm to hold it, and jumps with a fade when the error exceeds 15 ms.

The full reasoning, including why Rust and Tauri, is in [docs/DESIGN.md](docs/DESIGN.md).

## Build from source

Prerequisites: Rust (stable), Node.js 22, pnpm 10, and on Windows the WebView2 runtime (present on Windows 10 and 11).

```bash
cd apps/desktop
pnpm install
pnpm tauri dev      # run the app with hot reload
pnpm tauri build    # NSIS and MSI installers in target/release/bundle
```

Tests and checks, from the repository root:

```bash
cargo test --workspace                 # DSP, engine end-to-end on simulated devices, settings
cargo clippy --workspace --all-targets
cd apps/desktop && pnpm test && pnpm typecheck
```

On Linux and macOS, or with `UNISON_BACKEND=sim` on Windows, the app runs in **demo mode**: a simulated living room with a virtual cable, a wired jack, a USB headset, two Bluetooth headphones on drifting clocks and a microphone. The simulation drives the same engine code as WASAPI, including calibration. The screenshots above come from it. Opening `apps/desktop` with `pnpm dev` in a browser shows a lightweight preview of the interface (`?demo` fills it with outputs).

## Project layout

| Path | Contents |
|---|---|
| `crates/unison-dsp` | Resampler, drift controller, timeline repair, channel maps, gain, meters, alignment planner, calibration probe and estimator. Pure and deterministic. |
| `crates/unison-engine` | Device model, backend trait, supervisor, capture and output threads, calibration, simulated backend, WASAPI backend. |
| `apps/desktop/src-tauri` | Tauri shell: commands, settings persistence, tray. |
| `apps/desktop/src` | React interface. `src/bindings` is generated from the Rust model by `ts-rs`. |
| `docs/DESIGN.md` | Architecture and decisions. |

## Verification status

- Verified automatically: 40 DSP tests (resampler above 80 dB SNR, drift cancellation, GCC-PHAT within 0.2 ms through a coloured echoic path), and end-to-end engine tests on simulated devices with real threads and clocks drifting from -70 to +55 ppm, where wired, USB and two Bluetooth outputs are heard within 1 ms of each other and recover from unplugging.
- Built and tested on Windows by CI: the same 70 engine tests pass on the GitHub Windows runner, which also produces the NSIS and MSI installers (about 5 MB together, downloadable from each CI run).
- Not yet verified on real Bluetooth hardware. The acoustic calibration, MMCSS scheduling and the behaviour of specific Bluetooth radios with several headsets need a first session on a real PC.

## License

MIT
