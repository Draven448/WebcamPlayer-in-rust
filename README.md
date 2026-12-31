# CapView — Webcam Player in Rust

![Rust](https://img.shields.io/badge/Rust-2024-orange?logo=rust)
![GStreamer](https://img.shields.io/badge/GStreamer-1.x-blue?logo=gstreamer)
![egui](https://img.shields.io/badge/UI-egui-green)
![License](https://img.shields.io/badge/License-GPL--3.0-blue)


A fast, focused webcam and USB capture viewer for Linux, built in Rust with
[eframe/egui](https://github.com/emilk/egui) and GStreamer.

**Inspired by AMCap**, the classic Windows video capture app — reimagined as a
tiny native desktop tool that just works: pick a device, see your video, grab a
snapshot, done. Completely free and no ads.

---

## ✨ Features

- 🎥 **Live video capture** from webcams and USB HDMI capture devices
- ⚡ **Auto-play** — starts the first available camera on launch; switching
  video, mode, or audio starts playback immediately
- 🎛️ **Device & mode picker** — choose camera, resolution, frame rate, and
  pixel format (MJPEG, YUY2, ...), sorted best-first
- 🔊 **Optional audio monitoring** with a live volume slider
- 📸 **One-click snapshots** saved as PNG (`capview-<unix_millis>.png` in the
  current working directory)
- 📈 **Live FPS counter** in the status bar
- 🖥️ **Fullscreen** with `F` / `Esc`
- 🔄 **Refresh devices** at any time (hot-plug friendly)
- 🧹 **Clean device list** — prefers native V4L2 sources over slower PipeWire
  duplicates
- 🪶 Lightweight, single binary, no Electron

## 🚀 Quick Start

### Prerequisites

- Rust (recent stable toolchain, edition 2024)
- GStreamer development libraries and plugins
- A Linux desktop with a display server (X11/Wayland)

On Debian/Ubuntu:

```bash
sudo apt install build-essential pkg-config \
  libgstreamer1.0-dev libgstreamer-plugins-base1.0-dev \
  gstreamer1.0-plugins-base gstreamer1.0-plugins-good \
  gstreamer1.0-plugins-bad gstreamer1.0-libav
```

For audio playback you may also need `gstreamer1.0-pulseaudio` or your distro's
PipeWire/PulseAudio GStreamer plugin.

### Build & Run

```bash
git clone https://github.com/Draven448/WebcamPlayer-in-rust.git
cd WebcamPlayer-in-rust
cargo run --release
```

Or build and run the debug binary (already optimized via `[profile.dev]
opt-level = 2`):

```bash
cargo build
./target/debug/webcam
```

## 🎮 Usage

| Control | What it does |
| --- | --- |
| **Video** dropdown | Select camera / capture device (playback starts automatically) |
| **Mode** dropdown | Pick resolution, FPS, and format |
| **Audio** dropdown | Monitor audio from a capture device or microphone, or choose *No audio* |
| **Volume** slider | Adjust audio volume live |
| **Play / Stop** | Start or stop the stream |
| **Snapshot** | Save the current frame as a PNG in the working directory |
| **Refresh** | Re-scan for connected devices |
| **F** | Toggle fullscreen |
| **Esc** | Leave fullscreen |

The bottom bar shows playback status, current FPS, and the fullscreen shortcut.

## 📌 Notes & Tips

- **USB 2.0 capture devices** (e.g. MacroSilicon MS2109) often advertise
  `1920x1080 @ 60 fps` MJPEG but only deliver ~30 fps in that mode. The FPS
  counter shows the real rate — switch to `1280x720 @ 60 fps` if you want a
  true 60 fps stream.
- Device names like `USB Video: USB Video` are the native V4L2 sources. The app
  hides PipeWire wrappers (`... (V4L2)`) when the same hardware is available
  natively, since native capture is noticeably faster.
- Snapshots use the pane's video frame at full capture resolution, even if the
  window is smaller.
- The window title is **CapView**; the package/binary name is `webcam`.

## 🛠️ Under the Hood

- **Rust** + **eframe/egui 0.29** for the immediate-mode GUI
- **GStreamer 0.23** bindings for capture:
  - Video: device source → `capsfilter` → `decodebin` → leaky `queue` →
    `videoconvert` → `AppSink` (RGBA)
  - Audio: device source → leaky `queue` → `audioconvert` → `audioresample` →
    `volume` → `autoaudiosink`
- Device enumeration via `GstDeviceMonitor`
- Frames move from GStreamer streaming threads to the UI through a shared
  `Arc<Mutex<...>>` slot; the UI uploads them to a single egui texture

## 🙏 Acknowledgements

- Inspired by **AMCap** by Noel Danjou — the go-to tiny capture tool on Windows
  for decades.
- Built with [egui/eframe](https://github.com/emilk/egui) and
  [gstreamer-rs](https://gitlab.freedesktop.org/gstreamer/gstreamer-rs).

## 📄 License

GNU General Public License v3.0 — see [LICENSE](LICENSE).
