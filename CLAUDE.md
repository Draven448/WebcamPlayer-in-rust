# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

## Overview

Single-binary Rust desktop webcam viewer (package `webcam`, window title `CapView`) built with `eframe`/`egui` 0.29 and GStreamer 0.23 bindings. One source file: `src/main.rs`. Edition 2024.

## Commands

```bash
cargo build
cargo run          # launches the GUI; needs a display and GStreamer plugins
cargo check
cargo clippy
cargo fmt
```

There are no tests. If tests are added, run one with `cargo test <test_name>`.

Build prerequisites: GStreamer development libraries discoverable by pkg-config (`gstreamer-1.0`, `gstreamer-video-1.0`, `gstreamer-app-1.0`). At runtime the app also requires the GStreamer plugin elements `capsfilter`, `decodebin`, `videoconvert`, `queue`, `audioconvert`, `audioresample`, `volume`, `autoaudiosink`, plus whatever source element the device monitor returns for each device (e.g. `v4l2src`/`pulsesrc`). Missing elements are reported via the status bar string ("Missing GStreamer element: ...").

`Cargo.toml` sets `[profile.dev] opt-level = 2`: the default dev profile (opt-level 0) makes egui's per-pixel `ColorImage` conversion take hundreds of milliseconds per 1080p frame (~5 fps). Do not remove this — `cargo run` uses the dev profile. Also note the capture device's "1920x1080 @ 60 fps" mode actually delivers ~30 fps over USB 2.0; 1280x720 @ 60 genuinely reaches 60 fps.

## Architecture

- **Device discovery**: `devices(class)` uses `gst::DeviceMonitor` filtered on `"Video/Source"` or `"Audio/Source"`. `DeviceMonitor` exposes the same camera twice (native `v4l2src` and a PipeWire `pipewiresrc` wrapper); `devices()` drops the PipeWire wrapper when a native device with the same path exists, because the PipeWire path was far slower for the USB capture device (~6 fps vs 30 fps). `modes(device)` expands the device caps into `Mode { label, caps, score }` entries deduplicated by label and sorted best-first by `(pixel count, fps)`. `Mode.caps` is the capsfilter caps used when building the pipeline.
- **Pipeline (`start`)**: builds and starts a fresh pipeline on each Play or selection change:
  - Video branch: device source → `capsfilter` (selected mode, or unconstrained if none) → `decodebin` → `queue` (`leaky=downstream`, `max-size-buffers=1`) → `videoconvert` → `AppSink`. The queue runs decode and convert/sink on separate threads and drops stale frames if downstream falls behind. `decodebin` is linked dynamically via its `pad-added` signal into the queue's sink pad (guarded by `!pad_target.is_linked()`).
  - The `AppSink` requests RGBA caps, `max-buffers=1`, `drop=true`, `sync=false` (low-latency live view). Its `new_sample` callback builds an `egui::ColorImage` (premultiplied; skips the row copy when the plane is tightly packed), wraps it in `Arc`, stores it in the shared `Frame = Arc<Mutex<Option<Arc<ColorImage>>>>`, then calls `egui::Context::request_repaint()` to wake the UI thread. Do not touch egui/UI state from this GStreamer streaming-thread callback beyond the frame slot and repaint request.
  - Audio branch (optional, same pipeline): audio source → `queue` (`leaky=downstream`, 200 ms max) → `audioconvert` → `audioresample` → `volume` → `autoaudiosink`. The `volume` element is returned so the UI slider can set its `volume` property live.
- **UI loop (`eframe::App::update`)**: each frame it polls the pipeline bus for `Error` messages (stops pipeline and shows the error in the status bar), drains the newest frame from the mutex into `self.last` and uploads/updates the single `TextureHandle` (shared via `Arc` clone, no image copy), and renders the video scaled to fit the central panel. It also tracks displayed fps for the status bar. `self.last` is the image written by `snapshot()` as `capview-<unix_millis>.png` in the current working directory (only PNG is enabled in the `image` crate features).
- **State transitions**: `App::stop()` sets the pipeline to `Null`, drops the volume element, texture, and last frame. Playback starts automatically on the first UI frame and whenever the video/mode/audio selection changes (even if stopped); `play()` calls `stop()` first, so a change while playing immediately restarts the pipeline. `refresh()` re-enumerates devices, stops playback, and resets selections. Selection indices (`video`, `mode`, `audio`) point into `videos`/`modes`/`audios`; keep them consistent in that order (`load_modes` when the video device changes).
- **Device list**: Video devices are deduplicated across providers as described above; audio devices are not, so the audio dropdown still contains PipeWire, PulseAudio, and ALSA entries.
- **Fullscreen**: `F` toggles, `Escape` exits fullscreen; the top controls and bottom status panels are hidden while fullscreen.
- **Startup (`main`)**: calls `gst::init()`, constructs `App` with volume 1.0, calls `app.refresh()` before handing off to `eframe::run_native`; the first `update()` auto-plays the first video device.
