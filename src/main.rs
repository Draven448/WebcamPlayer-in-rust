use eframe::egui;
use gstreamer_video::VideoFrameExt;
use gst::prelude::*;
use gstreamer as gst;
use gstreamer_app as gst_app;
use gstreamer_video as gst_video;
use std::collections::HashSet;
use std::sync::{Arc, Mutex};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

type Frame = Arc<Mutex<Option<Arc<egui::ColorImage>>>>;

#[derive(Clone)]
struct Mode {
    label: String,
    caps: gst::Caps,
    score: (i64, i32),
}

fn devices(class: &str) -> Vec<gst::Device> {
    let monitor = gst::DeviceMonitor::new();
    monitor.add_filter(Some(class), None);
    if monitor.start().is_err() {
        return Vec::new();
    }
    let mut list: Vec<gst::Device> = monitor.devices().into_iter().collect();
    monitor.stop();

    // The same hardware can be exposed both natively (v4l2src) and via PipeWire.
    // Prefer the native device: the PipeWire wrapper is much slower for capture devices.
    let path = |d: &gst::Device| -> Option<String> {
        if d.find_property("device-path").is_some() {
            d.property::<Option<String>>("device-path")
        } else if d.find_property("properties").is_some() {
            d.property::<gst::Structure>("properties")
                .get::<String>("api.v4l2.path")
                .ok()
        } else {
            None
        }
    };
    let native: HashSet<String> = list
        .iter()
        .filter(|d| d.find_property("device-path").is_some())
        .filter_map(path)
        .collect();
    if !native.is_empty() {
        list.retain(|d| {
            d.find_property("device-path").is_some()
                || path(d).is_none_or(|p| !native.contains(&p))
        });
    }
    list
}

/// Resolution and frame rate combinations the device reports, best first.
fn modes(device: &gst::Device) -> Vec<Mode> {
    let mut out: Vec<Mode> = Vec::new();
    let Some(caps) = device.caps() else { return out };
    for s in caps.iter() {
        let (Ok(w), Ok(h)) = (s.get::<i32>("width"), s.get::<i32>("height")) else { continue };
        let rates: Vec<gst::Fraction> = match s.get::<gst::Fraction>("framerate") {
            Ok(f) => vec![f],
            Err(_) => s
                .get::<gst::List>("framerate")
                .map(|l| l.iter().filter_map(|v| v.get().ok()).collect())
                .unwrap_or_default(),
        };
        let kind = s.name().to_string();
        let format = s.get::<String>("format").ok();
        for r in rates {
            let fps = r.numer() / r.denom().max(1);
            let short = if kind == "image/jpeg" {
                "MJPEG".to_string()
            } else {
                format.clone().unwrap_or_else(|| kind.clone())
            };
            let mut b = gst::Caps::builder(kind.as_str())
                .field("width", w)
                .field("height", h)
                .field("framerate", r);
            if let Some(f) = &format {
                b = b.field("format", f);
            }
            let label = format!("{w}x{h} @ {fps} fps ({short})");
            if !out.iter().any(|m| m.label == label) {
                out.push(Mode { label, caps: b.build(), score: (w as i64 * h as i64, fps) });
            }
        }
    }
    out.sort_by(|a, b| b.score.cmp(&a.score));
    out
}

fn make(name: &str) -> Result<gst::Element, String> {
    gst::ElementFactory::make(name)
        .build()
        .map_err(|_| format!("Missing GStreamer element: {name}"))
}

fn start(
    video: &gst::Device,
    mode: Option<&Mode>,
    audio: Option<&gst::Device>,
    frame: Frame,
    ctx: egui::Context,
) -> Result<(gst::Pipeline, Option<gst::Element>), String> {
    let e = |x: gst::glib::BoolError| x.to_string();
    let pipeline = gst::Pipeline::new();

    let src = video.create_element(None).map_err(e)?;
    let filter = make("capsfilter")?;
    if let Some(m) = mode {
        filter.set_property("caps", &m.caps);
    }
    let decode = make("decodebin")?;
    // Separate thread for decode and convert/sink, leaking old frames if downstream falls behind.
    let vqueue = gst::ElementFactory::make("queue")
        .property_from_str("leaky", "downstream")
        .property("max-size-buffers", 1u32)
        .property("max-size-bytes", 0u32)
        .property("max-size-time", 0u64)
        .build()
        .map_err(e)?;
    let convert = make("videoconvert")?;
    let sink = gst_app::AppSink::builder()
        .caps(&gst_video::VideoCapsBuilder::new().format(gst_video::VideoFormat::Rgba).build())
        .max_buffers(1)
        .drop(true)
        .sync(false)
        .build();

    pipeline
        .add_many([&src, &filter, &decode, &vqueue, &convert, sink.upcast_ref()])
        .map_err(e)?;
    gst::Element::link_many([&src, &filter, &decode]).map_err(e)?;
    gst::Element::link_many([&vqueue, &convert, sink.upcast_ref()]).map_err(e)?;

    let pad_target = vqueue.static_pad("sink").ok_or("No video pad")?;
    decode.connect_pad_added(move |_, pad| {
        if !pad_target.is_linked() {
            let _ = pad.link(&pad_target);
        }
    });

    sink.set_callbacks(
        gst_app::AppSinkCallbacks::builder()
            .new_sample(move |s| {
                let sample = s.pull_sample().map_err(|_| gst::FlowError::Eos)?;
                let caps = sample.caps().ok_or(gst::FlowError::Error)?;
                let info = gst_video::VideoInfo::from_caps(caps).map_err(|_| gst::FlowError::Error)?;
                let buffer = sample.buffer().ok_or(gst::FlowError::Error)?;
                let f = gst_video::VideoFrameRef::from_buffer_ref_readable(buffer, &info)
                    .map_err(|_| gst::FlowError::Error)?;
                let (w, h) = (info.width() as usize, info.height() as usize);
                let stride = f.plane_stride()[0] as usize;
                let data = f.plane_data(0).map_err(|_| gst::FlowError::Error)?;
                // videoconvert emits opaque RGBA (alpha = 255), so premultiplied == unmultiplied.
                let img = if stride == w * 4 && data.len() >= w * h * 4 {
                    egui::ColorImage::from_rgba_premultiplied([w, h], &data[..w * h * 4])
                } else {
                    let mut rgba = Vec::with_capacity(w * h * 4);
                    for row in data.chunks(stride).take(h) {
                        rgba.extend_from_slice(&row[..w * 4]);
                    }
                    egui::ColorImage::from_rgba_premultiplied([w, h], &rgba)
                };
                *frame.lock().unwrap() = Some(Arc::new(img));
                ctx.request_repaint();
                Ok(gst::FlowSuccess::Ok)
            })
            .build(),
    );

    let mut volume = None;
    if let Some(device) = audio {
        let asrc = device.create_element(None).map_err(e)?;
        let queue = gst::ElementFactory::make("queue")
            .property_from_str("leaky", "downstream")
            .property("max-size-time", 200_000_000u64)
            .build()
            .map_err(e)?;
        let aconv = make("audioconvert")?;
        let resample = make("audioresample")?;
        let vol = make("volume")?;
        let out = make("autoaudiosink")?;
        let chain = [&asrc, &queue, &aconv, &resample, &vol, &out];
        pipeline.add_many(chain).map_err(e)?;
        gst::Element::link_many(chain).map_err(e)?;
        volume = Some(vol);
    }

    if pipeline.set_state(gst::State::Playing).is_err() {
        let _ = pipeline.set_state(gst::State::Null);
        return Err("Could not start. Is another app using the device?".into());
    }
    Ok((pipeline, volume))
}

#[derive(Default)]
struct App {
    videos: Vec<gst::Device>,
    audios: Vec<gst::Device>,
    modes: Vec<Mode>,
    video: usize,
    mode: usize,
    audio: Option<usize>,
    pipeline: Option<gst::Pipeline>,
    volume_el: Option<gst::Element>,
    volume: f64,
    frame: Frame,
    last: Option<Arc<egui::ColorImage>>,
    texture: Option<egui::TextureHandle>,
    fullscreen: bool,
    started: bool,
    frames: u32,
    fps: f32,
    fps_t: Option<Instant>,
    status: String,
}

impl App {
    fn refresh(&mut self) {
        self.stop();
        self.videos = devices("Video/Source");
        self.audios = devices("Audio/Source");
        self.video = 0;
        self.audio = None;
        self.load_modes();
        self.status = format!("{} video device(s) found", self.videos.len());
    }

    fn load_modes(&mut self) {
        self.modes = self.videos.get(self.video).map(modes).unwrap_or_default();
        self.mode = 0;
    }

    fn stop(&mut self) {
        if let Some(p) = self.pipeline.take() {
            let _ = p.set_state(gst::State::Null);
        }
        self.volume_el = None;
        self.texture = None;
        self.last = None;
        self.frames = 0;
        self.fps = 0.0;
        self.fps_t = None;
        *self.frame.lock().unwrap() = None;
    }

    fn play(&mut self, ctx: &egui::Context) {
        self.stop();
        let Some(video) = self.videos.get(self.video) else { return };
        let audio = self.audio.and_then(|i| self.audios.get(i));
        match start(video, self.modes.get(self.mode), audio, self.frame.clone(), ctx.clone()) {
            Ok((p, v)) => {
                if let Some(v) = &v {
                    v.set_property("volume", self.volume);
                }
                self.pipeline = Some(p);
                self.volume_el = v;
                self.status = "Playing".into();
            }
            Err(e) => self.status = e,
        }
    }

    fn snapshot(&mut self) {
        let Some(img) = &self.last else { return };
        let bytes: Vec<u8> = img.pixels.iter().flat_map(|p| p.to_array()).collect();
        let secs = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
        let name = format!("capview-{secs}.png");
        let (w, h) = (img.size[0] as u32, img.size[1] as u32);
        self.status = match image::save_buffer(&name, &bytes, w, h, image::ExtendedColorType::Rgba8) {
            Ok(()) => format!("Saved {name}"),
            Err(e) => e.to_string(),
        };
    }

    fn controls(&mut self, ctx: &egui::Context, ui: &mut egui::Ui) {
        let name = |d: Option<&gst::Device>| d.map(|d| d.display_name().to_string());
        let (old_v, old_m, old_a) = (self.video, self.mode, self.audio);

        egui::ComboBox::from_id_salt("video")
            .selected_text(name(self.videos.get(self.video)).unwrap_or("No camera".into()))
            .show_ui(ui, |ui| {
                for (i, d) in self.videos.iter().enumerate() {
                    ui.selectable_value(&mut self.video, i, d.display_name().to_string());
                }
            });
        egui::ComboBox::from_id_salt("mode")
            .selected_text(self.modes.get(self.mode).map_or("Auto", |m| &m.label))
            .show_ui(ui, |ui| {
                for (i, m) in self.modes.iter().enumerate() {
                    ui.selectable_value(&mut self.mode, i, &m.label);
                }
            });
        egui::ComboBox::from_id_salt("audio")
            .selected_text(name(self.audio.and_then(|i| self.audios.get(i))).unwrap_or("No audio".into()))
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut self.audio, None, "No audio");
                for (i, d) in self.audios.iter().enumerate() {
                    ui.selectable_value(&mut self.audio, Some(i), d.display_name().to_string());
                }
            });

        if old_v != self.video {
            self.load_modes();
        }
        // Apply a new selection straight away, starting playback if stopped.
        if (old_v, old_m, old_a) != (self.video, self.mode, self.audio) && !self.videos.is_empty() {
            self.play(ctx);
        }

        if self.pipeline.is_some() {
            if ui.button("Stop").clicked() {
                self.stop();
                self.status = "Stopped".into();
            }
        } else if ui.button("Play").clicked() {
            self.play(ctx);
        }
        if ui.button("Snapshot").clicked() {
            self.snapshot();
        }
        if ui.button("Refresh").clicked() {
            self.refresh();
        }
        if ui.add(egui::Slider::new(&mut self.volume, 0.0..=1.5).text("Volume")).changed() {
            if let Some(v) = &self.volume_el {
                v.set_property("volume", self.volume);
            }
        }
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        if !self.started {
            self.started = true;
            if !self.videos.is_empty() {
                self.play(ctx);
            }
        }

        // Report pipeline errors (unplugged device, unsupported mode, and so on).
        let error = self.pipeline.as_ref().and_then(|p| p.bus()).and_then(|bus| {
            bus.pop_filtered(&[gst::MessageType::Error]).and_then(|m| match m.view() {
                gst::MessageView::Error(e) => Some(e.error().to_string()),
                _ => None,
            })
        });
        if let Some(e) = error {
            self.stop();
            self.status = e;
        }

        if let Some(img) = self.frame.lock().unwrap().take() {
            match &mut self.texture {
                Some(t) => t.set(img.clone(), egui::TextureOptions::LINEAR),
                None => {
                    self.texture =
                        Some(ctx.load_texture("video", img.clone(), egui::TextureOptions::LINEAR))
                }
            }
            self.last = Some(img);
            self.frames += 1;
            match self.fps_t {
                Some(t0) => {
                    let dt = t0.elapsed().as_secs_f32();
                    if dt >= 1.0 {
                        self.fps = self.frames as f32 / dt;
                        self.frames = 0;
                        self.fps_t = Some(Instant::now());
                    }
                }
                None => self.fps_t = Some(Instant::now()),
            }
        }

        let (toggle, escape) =
            ctx.input(|i| (i.key_pressed(egui::Key::F), i.key_pressed(egui::Key::Escape)));
        if toggle || (escape && self.fullscreen) {
            self.fullscreen = !self.fullscreen;
            ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(self.fullscreen));
        }

        if !self.fullscreen {
            egui::TopBottomPanel::top("bar").show(ctx, |ui| {
                ui.horizontal_wrapped(|ui| self.controls(ctx, ui));
            });
            egui::TopBottomPanel::bottom("status").show(ctx, |ui| {
                ui.label(format!("{}   |   {:.0} fps   |   F: fullscreen", self.status, self.fps));
            });
        }

        egui::CentralPanel::default()
            .frame(egui::Frame::none().fill(egui::Color32::BLACK))
            .show(ctx, |ui| {
                if let Some(t) = &self.texture {
                    let size = t.size_vec2();
                    let area = ui.available_size();
                    let scale = (area.x / size.x).min(area.y / size.y);
                    ui.centered_and_justified(|ui| {
                        ui.add(egui::Image::new(t).fit_to_exact_size(size * scale));
                    });
                }
            });
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    gst::init()?;
    let mut app = App { volume: 1.0, ..Default::default() };
    app.refresh();

    let icon = eframe::icon_data::from_png_bytes(include_bytes!("../assets/webcam.png"))?;
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_app_id("webcam")
            .with_icon(icon),
        ..Default::default()
    };

    eframe::run_native("CapView", options, Box::new(|_| Ok(Box::new(app))))?;
    Ok(())
}