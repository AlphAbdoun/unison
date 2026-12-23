# Unison design

Unison plays everything a Windows PC is playing on several headphones at once: wired jacks,
USB headsets, Bluetooth headphones, or any mix of them. All of them are kept aligned to the same
instant, so two people watching a film hear every word at the same moment.

This document explains what the product promises, the physics it has to work around, the
architecture, and the reasoning behind each choice.

## 1. What "no delay" can and cannot mean

A Bluetooth headset is a computer with its own clock, its own decoder and its own jitter buffer.
Classic Bluetooth audio (A2DP) adds 100 to 300 ms between the PC and the ear, and the value
differs per model, per codec and sometimes per connection. A wired jack adds 1 to 5 ms. No
software on the PC can remove latency that lives inside the headset.

What software can guarantee is that every listener hears the same sample at the same time.
Unison therefore makes two promises:

1. **Mutual sync.** Every enabled output plays a given sample at the same wall-clock instant,
   within about 1 ms once calibrated. The fastest outputs (wired, USB) are held back to match the
   slowest one.
2. **Minimum common latency.** The shared latency is the smallest value the slowest device allows,
   plus a small safety margin. Unison never adds delay that is not needed for alignment.

The common latency is shown in the app, so a video player can be told to show pictures later by the
same amount (VLC: Tools > Track Synchronization > Audio track synchronization, negative value), which
restores lip sync.

## 2. What Windows allows

| Setup | Status | Notes |
|---|---|---|
| Wired jack + any other output | Works | The jack is held back to match the others. |
| Several USB headsets | Works | Each USB device is an independent audio endpoint with its own clock. |
| USB Bluetooth transmitter dongles (one per headset) | Works, recommended | Windows sees each dongle as a USB sound card, so the PC's Bluetooth stack is not involved. This is the reliable way to serve 3 or more Bluetooth headsets. |
| Two or more classic Bluetooth headsets on the built-in radio | Depends on the radio and driver | Each paired headset appears as its own endpoint, and Unison drives each one independently. Microsoft does not support simultaneous A2DP streams on its stack, and on many adapters one headset goes silent or stutters. Unison detects the silent stream (no buffer progress) and reports it. |
| Bluetooth LE Audio "Shared audio" (Windows 11 24H2 and later) | Works as one output | Windows mixes two LE Audio headsets into one endpoint. Unison treats it as a single sink and can align it with wired or USB outputs. Requires a PC whose radio and driver support LE Audio broadcast. |
| A headset in hands-free mode | Works, flagged | The hands-free endpoint is mono and narrowband. Unison marks it and suggests the stereo endpoint. |

## 3. Signal path

```
 apps ──> Windows audio engine ──> source endpoint (unheard)
                                       │ WASAPI loopback, event driven
                                       ▼
                              ┌──────────────────┐
                              │  capture thread  │  timeline repair, downmix to stereo
                              └────────┬─────────┘
                    ┌──────────────────┼──────────────────┐
               SPSC ring          SPSC ring          SPSC ring       one lock-free ring per sink
                    ▼                  ▼                  ▼
             ┌────────────┐     ┌────────────┐     ┌────────────┐
             │ sink thread│     │ sink thread│     │ sink thread│   one MMCSS "Pro Audio" thread each
             │ resample   │     │ resample   │     │ resample   │   variable-ratio polyphase sinc
             │ gain, meter│     │ gain, meter│     │ gain, meter│
             └─────┬──────┘     └─────┬──────┘     └─────┬──────┘
                   ▼                  ▼                  ▼
              wired jack          USB headset       BT headphones
```

### 3.1 Source

Unison captures a render endpoint in loopback mode. Windows keeps playing the original sound on
that endpoint, so the source should be an output nobody listens to:

- **Recommended:** a virtual cable (for example VB-CABLE) set as the Windows default output. No one
  hears it, and loopback receives a clean, full-level signal.
- **Fallback:** any unused output, such as the HDMI output of a monitor without speakers.

If the source endpoint is also selected as a sink, people would hear the original and the delayed
copy. The planner refuses that configuration and the UI explains why.

Loopback stops delivering packets when nothing is playing. The capture thread keeps a timeline:
when no packet arrives within three periods it writes silence for the elapsed time, and when packets
resume it trims or pads them by their device timestamps, so the stream has no gaps and no overlaps
(`unison_dsp::timeline`).

### 3.2 Sinks

Each sink runs on its own thread with its own WASAPI shared-mode, event-driven render client. A
dead or unplugged device can only stop its own thread. The capture thread never blocks on a sink:
when a ring is full, that sink loses frames and its controller resynchronises.

### 3.3 Clocks and drift

The source and every sink run on different crystals that disagree by 10 to 200 ppm. At 100 ppm a
fixed buffer drifts by 6 ms per minute, which would destroy the alignment within a song. Every sink
therefore resamples with a ratio that a PI controller trims continuously.

The controller does not use the ring fill level, which jumps by a whole packet every 10 ms. It uses
timestamps instead:

```
pipeline delay = (now - capture time of the newest frame) + frames in ring / Fc
               + resampler group delay + staged output / Fd
               + device padding / Fd + stream latency
```

The capture time of the newest frame and the ring write count are published through a seqlock
(`unison_engine::clock`), so a sink never reads a half-updated pair. The resulting measurement is
smooth to well under a millisecond, which lets the controller hold the target delay to about 0.2 ms.
When the error exceeds 15 ms (start-up, a changed offset, an underrun) the sink jumps instead of
slewing: it inserts silence or drops frames, with a short fade, and the controller resumes.

### 3.4 Alignment planner

Each sink has three latency terms:

- `min_pipeline`: the smallest delay its pipeline can run at, from the device period and a jitter
  margin.
- `external`: latency outside the PC (Bluetooth codec, radio, headset buffer). It starts from a
  preset for the transport and is replaced by a measured value after calibration.
- `trim`: a manual offset from the listener.

The planner sets the common latency `L = max(min_pipeline + external + trim) + margin` and gives
every sink the target pipeline delay `L - external - trim`. A hysteresis band keeps `L` from moving
when a device joins with only a slightly smaller requirement, so nobody hears a jump for no reason.

### 3.5 Calibration

Bluetooth latency is not reported by any Windows API, so Unison measures it acoustically:

1. The listener holds the headphone against the PC microphone.
2. Unison plays three logarithmic sine sweeps (300 Hz to 6 kHz) on that sink only, and timestamps
   the moment each sweep leaves the PC.
3. The microphone recording is matched against the sweep with GCC-PHAT, a cross-correlation
   whitened by its magnitude spectrum. Whitening makes the peak sharp even when the headphone
   speaker and the laptop microphone colour the sound heavily.
4. The three estimates are combined by their median. Their spread and the peak-to-sidelobe ratio
   give a confidence score, and a result below the threshold is rejected rather than applied.

Microphone input latency is the same for every sink, so it cancels out of the differences between
sinks. Mutual sync depends only on those differences.

## 4. Real-time rules

The audio threads follow the usual hard rules:

- No locks, no allocation and no blocking I/O on the capture and sink paths after start-up. Buffers
  are preallocated. Communication with the UI goes through atomics and lock-free rings.
- Threads register with MMCSS under "Pro Audio" so the scheduler treats them as time-critical.
- Every WASAPI error is mapped: `AUDCLNT_E_DEVICE_INVALIDATED` ends only that sink and marks it
  disconnected, the supervisor reopens it when the endpoint comes back (`IMMNotificationClient`).

## 5. Stack

| Layer | Choice | Why |
|---|---|---|
| Audio engine | Rust | No garbage collector, so no pauses on the audio threads. Memory safety around raw COM buffers. Strict types across the whole engine. |
| Windows audio | `windows` crate (official Microsoft bindings) over WASAPI | Direct access to loopback, event-driven render, `IAudioClock`, MMCSS and device notifications, with nothing in between. |
| Desktop shell | Tauri 2 | Native WebView2 window with a Rust backend in the same process. The installer is a few MB, against more than 80 MB for Electron. |
| Interface | React 19 + TypeScript (strict) + Vite | Fast to iterate, and the types are generated from the Rust structs with `ts-rs`, so the UI and the engine cannot disagree on a field. |
| Installer | NSIS and MSI through the Tauri bundler | Per-user install without admin rights, WebView2 bootstrapper included. |

Alternatives considered:

| Option | Pros | Cons |
|---|---|---|
| C# / .NET 8 with NAudio and WinUI 3 | Fast Windows development, mature audio library | Garbage-collector pauses on the audio path must be fought with pinned buffers and careful allocation. A larger runtime to ship. |
| C++ with Qt | Full control, proven for pro audio | Slower to build safely, manual memory management around COM, heavier licensing and packaging. |
| Electron | Familiar web tooling | Large install, high idle memory, and the audio engine would still need a native module. |

## 6. Crate layout

| Crate | Role | Platform |
|---|---|---|
| `unison-dsp` | Resampler, drift controller, timeline repair, channel maps, gain, meters, calibration probe and estimator, alignment planner. Pure, deterministic, fully unit-tested. | Any |
| `unison-engine` | Device model, backend trait, supervisor, capture and sink threads, seqlock clock, calibration session, simulated backend, WASAPI backend. | Any; WASAPI on Windows |
| `apps/desktop` | Tauri shell: commands, settings persistence, tray, React interface. | Windows build; demo on others |

The simulated backend models devices with their own clock skew, jitter, period and external
latency. It drives the same engine code as WASAPI, which is how the end-to-end tests prove that
outputs align to within a millisecond without any hardware, and how the app runs in demo mode on
Linux and macOS.

## 7. Failure handling

| Event | Behaviour |
|---|---|
| A sink is unplugged or powered off | That sink stops and shows Disconnected. The others keep playing. It resumes automatically when the same endpoint returns. |
| The source endpoint disappears | Playback stops with a clear message, and resumes when it returns. |
| A Bluetooth headset reconnects with a new latency | Its calibration is kept but marked as possibly stale. One click recalibrates. |
| A ring overflows or underflows | The sink resynchronises with a fade, and the underrun counter is shown. |
| Default device changes | Only matters when the source is "Default output"; the capture restarts on the new device. |

## 8. Limits and future work

- A virtual source driver of Unison's own (based on the SysVAD sample) would remove the need for
  VB-CABLE. It needs a kernel driver, an EV certificate and Microsoft attestation signing.
- Exclusive-mode output would shave about 10 ms of Windows mixing latency on wired outputs. It
  does not help Bluetooth, which dominates the common latency.
- Per-application capture (process loopback, Windows 10 2004 and later) would let one person hear
  only the film while the PC speakers play notifications.
