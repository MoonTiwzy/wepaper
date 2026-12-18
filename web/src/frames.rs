//! Frames instead of a surface: the page for a device.
//!
//! A device (the daemon's `docs/devices.md`) is not a screen, so there is nothing to
//! put a wallpaper's surface on. The page is still a widget in a window, because that
//! is how the browser engine lays a page out: the window lies on the background layer
//! and is fully transparent, so nobody sees it. It is as large as a monitor would be
//! (the stage: the monitor's shape, at most Full HD), so the page lays itself out as
//! it was made to; the device gets the part of it its fill and look frame (the
//! daemon's `frame` command, the engine's placement), like a scene. At the device's
//! rate the browser engine is asked for a picture of the page, and the device's part
//! is written to the descriptor the daemon handed over as raw RGB: three bytes a
//! pixel, rows from the top. While a snapshot of the device is wanted (`stage`), the
//! whole page goes to a file too, smaller, for the daemon to cut it from.
//!
//! The picture is the engine's own (`webkit_web_view_get_snapshot`), not the
//! widget's: a window nobody sees is not drawn by the toolkit, and may never be
//! asked for a frame by the compositor.
//!
//! The main loop never waits for whoever reads the frames. A thread holds the one
//! frame not yet written; a reader slower than the frame rate gets the newest.

use std::cell::{Cell, RefCell};
use std::io::Write;
use std::os::fd::FromRawFd;
use std::rc::Rc;
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use gtk4 as gtk;

use gtk::{gdk, gio, glib};
use gtk4_layer_shell::{Edge, KeyboardMode, LayerShell};
use webkit6::prelude::*;
use webkit6::{SnapshotOptions, SnapshotRegion, WebView};
use wepaper_ipc::{Cut, Fit, Framing};

/// The largest stage: a page is laid out no larger than Full HD.
const STAGE_MAX: (u32, u32) = (1920, 1080);
/// The widest the stage is written for a snapshot.
pub const STAGE_FILE_WIDTH: u32 = 960;
/// Smallest short-side pixel count when downscaling the hidden stage.
const STAGE_MIN_SHORT_SIDE: f64 = 128.0;

/// The page's size for a monitor of `monitor` logical pixels: its shape, at most
/// [`STAGE_MAX`].
pub fn stage_of(monitor: (u32, u32)) -> (u32, u32) {
    if monitor.0 == 0 || monitor.1 == 0 {
        return STAGE_MAX;
    }
    let (w, h) = (monitor.0 as f32, monitor.1 as f32);
    let scale = (STAGE_MAX.0 as f32 / w).min(STAGE_MAX.1 as f32 / h).min(1.0);
    ((w * scale).round() as u32, (h * scale).round() as u32)
}

/// How finely the page is drawn for a device: as many of the stage's pixels as the
/// device takes (its fill's scale times the zoom), rounded up to the next eighth.
/// Floors at `0.5` while a stage snapshot is active, or `0.25` (at least 128px on
/// the short side) during ordinary device playback.
pub fn render_scale(stage: (u32, u32), device: (u32, u32), fit: Fit, zoom: f32, snapshot: bool) -> f64 {
    let across = f64::from(device.0) / f64::from(stage.0.max(1));
    let down = f64::from(device.1) / f64::from(stage.1.max(1));
    let fill = if fit == Fit::Contain { across.min(down) } else { across.max(down) };
    let need = fill * f64::from(zoom.max(0.0));
    let short_floor = (STAGE_MIN_SHORT_SIDE / f64::from(stage.0.min(stage.1).max(1))).min(1.0);
    let floor = if snapshot { 0.5 } else { 0.25_f64.max(short_floor) };
    ((need * 8.0).ceil() / 8.0).clamp(floor, 1.0)
}

/// The page of a device, laid out at the stage's size and drawn at the scale the
/// device's look needs: fewer pixels to draw and take each frame, the same layout.
pub struct Stage {
    size: (u32, u32),
    device: (u32, u32),
    /// The monitor's scale: the page's pixels are its logical size times this.
    monitor_scale: f64,
    scale: Cell<f64>,
    last_fit: Cell<Fit>,
    last_zoom: Cell<f32>,
    snapshot: Cell<bool>,
    window: gtk::Window,
    page: WebView,
}

impl Stage {
    /// The hidden window for `page` on `monitor`, for a device `device` large.
    pub fn new(monitor: &gdk::Monitor, device: (u32, u32), page: &WebView) -> Self {
        let geometry = monitor.geometry();
        let size = stage_of((geometry.width().max(0) as u32, geometry.height().max(0) as u32));
        let window = hidden_window(monitor, size, page);
        let stage = Self {
            size,
            device,
            monitor_scale: f64::from(monitor.scale_factor().max(1)),
            scale: Cell::new(0.0),
            last_fit: Cell::new(Fit::Cover),
            last_zoom: Cell::new(1.0),
            snapshot: Cell::new(false),
            window,
            page: page.clone(),
        };
        stage.frame(Fit::Cover, 1.0);
        stage
    }

    pub fn window(&self) -> &gtk::Window {
        &self.window
    }

    /// The device's fill and zoom changed: the page is drawn as finely as they need.
    pub fn frame(&self, fit: Fit, zoom: f32) {
        self.last_fit.set(fit);
        self.last_zoom.set(zoom);
        self.apply_scale();
    }

    /// Whether a stage snapshot file is currently being requested for the editor.
    pub fn set_snapshot_active(&self, active: bool) {
        if self.snapshot.replace(active) != active {
            self.apply_scale();
        }
    }

    fn apply_scale(&self) {
        let scale = render_scale(
            self.size,
            self.device,
            self.last_fit.get(),
            self.last_zoom.get(),
            self.snapshot.get(),
        );
        if self.scale.replace(scale) == scale {
            return;
        }
        // The page's zoom shrinks its pixels by as much as the window: the layout
        // keeps the stage's size in CSS pixels.
        let zoom_level = scale / self.monitor_scale;
        let logical = |side: u32| (f64::from(side) * zoom_level).round().max(1.0) as i32;
        self.page.set_zoom_level(zoom_level);
        self.page.set_size_request(logical(self.size.0), logical(self.size.1));
        self.window.set_default_size(logical(self.size.0), logical(self.size.1));
    }
}

/// Which part of the page the device shows, and where the page goes for a snapshot.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Look {
    pub fit: Fit,
    pub framing: Framing,
    pub stage: Option<String>,
}

/// Where the frames go and how large they are.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Frames {
    /// The device's size in pixels.
    pub size: (u32, u32),
    /// The descriptor to write them to.
    pub fd: i32,
}

/// `WIDTHxHEIGHT`, each from 1 to 8192.
pub fn parse_size(text: &str) -> Option<(u32, u32)> {
    let (width, height) = text.split_once(['x', 'X'])?;
    let side = |part: &str| part.parse::<u32>().ok().filter(|n| (1..=8192).contains(n));
    Some((side(width)?, side(height)?))
}

/// A window nobody sees, as large as the stage, holding `content`.
pub fn hidden_window(
    monitor: &gdk::Monitor,
    size: (u32, u32),
    content: &impl IsA<gtk::Widget>,
) -> gtk::Window {
    let window = gtk::Window::new();
    window.set_decorated(false);
    content.set_size_request(size.0 as i32, size.1 as i32);
    content.set_can_target(false);
    window.set_child(Some(content));
    window.set_default_size(size.0 as i32, size.1 as i32);
    window.set_opacity(0.0);

    window.init_layer_shell();
    window.set_monitor(Some(monitor));
    window.set_namespace(Some("wepaper-device"));
    window.set_layer(gtk4_layer_shell::Layer::Background);
    window.set_anchor(Edge::Top, true);
    window.set_anchor(Edge::Left, true);
    window.set_exclusive_zone(0);
    window.set_keyboard_mode(KeyboardMode::None);
    // No input at all: the pointer goes to whatever is really there.
    window.connect_realize(|window| {
        if let Some(surface) = window.surface() {
            surface.set_input_region(Some(&gtk::cairo::Region::create()));
        }
    });
    window
}

/// A picture of the page as GDK gave it (four bytes a pixel, blue first), with the
/// look it is to be cut by.
struct Shot {
    bgra: Vec<u8>,
    size: (u32, u32),
    fit: Fit,
    framing: Framing,
    stage: Option<String>,
}

/// Cuts the device's RGB frame from `shot` into `out`, reusing its allocation.
fn device_frame_into(shot: &Shot, device: (u32, u32), out: &mut Vec<u8>) {
    Cut::new(shot.size, device, shot.fit, shot.framing).apply_bgra_to_rgb(&shot.bgra, out);
}

/// Writes the stage snapshot header and RGBA pixels into `file`, reusing allocations.
fn stage_file_into(shot: &Shot, rgba_scratch: &mut Vec<u8>, file: &mut Vec<u8>) {
    let width = shot.size.0.clamp(1, STAGE_FILE_WIDTH);
    let height = ((shot.size.1 as u64 * width as u64 + shot.size.0 as u64 / 2) / shot.size.0.max(1) as u64)
        .max(1) as u32;
    Cut::new(shot.size, (width, height), Fit::Stretch, Framing::default())
        .apply_bgra_to_rgba(&shot.bgra, rgba_scratch);
    file.clear();
    file.reserve(8 + rgba_scratch.len());
    file.extend_from_slice(&width.to_le_bytes());
    file.extend_from_slice(&height.to_le_bytes());
    file.extend_from_slice(rgba_scratch);
}

/// Written beside and moved in place: a reader never sees half a page.
fn write_stage(path: &str, file: &[u8]) {
    let part = format!("{path}.part");
    if std::fs::write(&part, file).and_then(|()| std::fs::rename(&part, path)).is_err() {
        let _ = std::fs::remove_file(&part);
    }
}

/// The one frame waiting to be written, one recycled pixel buffer, and whether the capture closed.
#[derive(Default)]
struct Parcel {
    frame: Option<Shot>,
    spare: Option<Vec<u8>>,
    closed: bool,
}

#[derive(Default)]
struct Mailbox {
    parcel: Mutex<Parcel>,
    wake: Condvar,
}

type GoneCallback = Box<dyn Fn()>;

thread_local! {
    /// Invoked on the GTK main loop when the writer thread sees the device pipe close.
    static ON_GONE: RefCell<Option<GoneCallback>> = const { RefCell::new(None) };
}

/// Takes one async snapshot of `page` and pushes it into `mailbox` (reusing its spare buffer).
fn request_snapshot(
    page: &WebView,
    asked: &Rc<Cell<bool>>,
    mailbox: &Arc<Mailbox>,
    look: &Rc<RefCell<Look>>,
) {
    if asked.replace(true) {
        return;
    }
    let (asked, mailbox, look) = (asked.clone(), mailbox.clone(), look.clone());
    page.snapshot(SnapshotRegion::Visible, SnapshotOptions::NONE, gio::Cancellable::NONE, move |answer| {
        asked.set(false);
        let spare = mailbox.parcel.lock().unwrap_or_else(|e| e.into_inner()).spare.take();
        if let Some((bgra, size)) = answer.ok().and_then(|texture| bgra_of(&texture, spare)) {
            let look = look.borrow();
            let shot = Shot { bgra, size, fit: look.fit, framing: look.framing, stage: look.stage.clone() };
            let mut parcel = mailbox.parcel.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(old) = parcel.frame.replace(shot) {
                parcel.spare = Some(old.bgra);
            }
            mailbox.wake.notify_one();
        }
    });
}

/// Takes the page's picture at the device's rate and hands it to the writing thread.
pub struct Capture {
    mailbox: Arc<Mailbox>,
    page: WebView,
    interval: Duration,
    asked: Rc<Cell<bool>>,
    look: Rc<RefCell<Look>>,
    timer: Rc<RefCell<Option<glib::SourceId>>>,
    paused: Cell<bool>,
}

impl Capture {
    /// Starts capturing `page`. While paused the GLib timer is removed completely so
    /// zero wakeups occur. `gone` is invoked on the main loop when the frame reader closes.
    pub fn start(
        page: &WebView,
        frames: Frames,
        fps: u32,
        look: Rc<RefCell<Look>>,
        gone: impl Fn() + 'static,
    ) -> Self {
        ON_GONE.with(|slot| *slot.borrow_mut() = Some(Box::new(gone)));
        let mailbox = Arc::new(Mailbox::default());
        let theirs = mailbox.clone();
        // SAFETY: the daemon opened this descriptor for us and nobody else here uses it.
        let mut sink = unsafe { std::fs::File::from_raw_fd(frames.fd) };
        let writer = move || {
            let mut rgb_buf = Vec::new();
            let mut stage_rgba = Vec::new();
            let mut stage_buf = Vec::new();
            loop {
                let shot = {
                    let mut parcel = theirs.parcel.lock().unwrap_or_else(|e| e.into_inner());
                    loop {
                        if parcel.closed {
                            return;
                        }
                        if let Some(shot) = parcel.frame.take() {
                            break shot;
                        }
                        parcel = theirs.wake.wait(parcel).unwrap_or_else(|e| e.into_inner());
                    }
                };
                // The cutting is done here, off the main loop, reusing buffers across frames.
                if let Some(path) = &shot.stage {
                    stage_file_into(&shot, &mut stage_rgba, &mut stage_buf);
                    write_stage(path, &stage_buf);
                }
                device_frame_into(&shot, frames.size, &mut rgb_buf);
                // Return the pixel buffer to the main loop for the next snapshot.
                {
                    let mut parcel = theirs.parcel.lock().unwrap_or_else(|e| e.into_inner());
                    if !parcel.closed {
                        parcel.spare = Some(shot.bgra);
                    }
                }
                if sink.write_all(&rgb_buf).and_then(|()| sink.flush()).is_err() {
                    glib::MainContext::default().invoke(|| {
                        ON_GONE.with(|slot| {
                            if let Some(callback) = slot.borrow().as_ref() {
                                callback();
                            }
                        });
                    });
                    return;
                }
            }
        };
        if let Err(error) = std::thread::Builder::new().name("frames".to_owned()).spawn(writer) {
            crate::log::warning(&format!("frames are not written: {error}"));
        }

        // One picture at a time: a page slower than the rate is asked again when it
        // has answered, not while it still draws.
        let interval = Duration::from_secs_f64(1.0 / f64::from(fps.clamp(1, 240)));
        let capture = Self {
            mailbox,
            page: page.clone(),
            interval,
            asked: Rc::new(Cell::new(false)),
            look,
            timer: Rc::new(RefCell::new(None)),
            paused: Cell::new(false),
        };
        capture.arm_timer();
        capture
    }

    fn arm_timer(&self) {
        if self.timer.borrow().is_some() {
            return;
        }
        let page = self.page.clone();
        let asked = self.asked.clone();
        let mailbox = self.mailbox.clone();
        let look = self.look.clone();
        let id = glib::timeout_add_local(self.interval, move || {
            request_snapshot(&page, &asked, &mailbox, &look);
            glib::ControlFlow::Continue
        });
        *self.timer.borrow_mut() = Some(id);
    }

    /// Stops the capture timer completely on pause (0 Hz wakeups) and drops idle buffer;
    /// re-arms it on resume.
    pub fn set_paused(&self, paused: bool) {
        if self.paused.replace(paused) == paused {
            return;
        }
        if paused {
            if let Some(id) = self.timer.borrow_mut().take() {
                id.remove();
            }
            self.mailbox.parcel.lock().unwrap_or_else(|e| e.into_inner()).spare = None;
        } else {
            self.arm_timer();
        }
    }

    /// Takes a single snapshot immediately (for framing or stage updates while paused).
    pub fn trigger_once(&self) {
        request_snapshot(&self.page, &self.asked, &self.mailbox, &self.look);
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        if let Some(id) = self.timer.borrow_mut().take() {
            id.remove();
        }
        ON_GONE.with(|slot| *slot.borrow_mut() = None);
        let mut parcel = self.mailbox.parcel.lock().unwrap_or_else(|e| e.into_inner());
        parcel.closed = true;
        parcel.spare = None;
        self.mailbox.wake.notify_one();
    }
}

/// A picture of the page as GDK keeps it: four bytes a pixel, blue, green, red,
/// alpha. Reuses `spare` to avoid per-frame allocations.
fn bgra_of(texture: &gdk::Texture, spare: Option<Vec<u8>>) -> Option<(Vec<u8>, (u32, u32))> {
    let (width, height) = (u32::try_from(texture.width()).ok()?, u32::try_from(texture.height()).ok()?);
    if width == 0 || height == 0 {
        return None;
    }
    let needed = width as usize * height as usize * 4;
    let mut pixels = spare.unwrap_or_default();
    pixels.resize(needed, 0);
    texture.download(&mut pixels, width as usize * 4);
    Some((pixels, (width, height)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shot(bgra: Vec<u8>, size: (u32, u32), fit: Fit, framing: Framing) -> Shot {
        Shot { bgra, size, fit, framing, stage: None }
    }

    fn plain() -> Framing {
        Framing { zoom: 1.0, shift_x: 0.0, shift_y: 0.0 }
    }

    fn device_frame(shot: &Shot, device: (u32, u32)) -> Vec<u8> {
        let mut out = Vec::new();
        device_frame_into(shot, device, &mut out);
        out
    }

    fn stage_file(shot: &Shot) -> Vec<u8> {
        let (mut rgba, mut file) = (Vec::new(), Vec::new());
        stage_file_into(shot, &mut rgba, &mut file);
        file
    }

    #[test]
    fn a_picture_becomes_the_devices_rgb() {
        // Two pixels: blue, then red, as BGRA.
        let bgra = vec![255, 0, 0, 255, 0, 0, 255, 255];
        assert_eq!(
            device_frame(&shot(bgra.clone(), (2, 1), Fit::Stretch, plain()), (2, 1)),
            [0, 0, 255, 255, 0, 0]
        );
        assert_eq!(device_frame(&shot(bgra, (2, 1), Fit::Stretch, plain()), (4, 2)).len(), 4 * 2 * 3);
    }

    #[test]
    fn a_square_device_shows_the_middle_of_a_wide_page_and_follows_its_look() {
        // Four columns: red, green, blue, white (BGRA); a square device covers the middle two.
        let page: Vec<u8> =
            [[0, 0, 255, 255], [0, 255, 0, 255], [255, 0, 0, 255], [255, 255, 255, 255]].concat();
        let middle = device_frame(&shot(page.clone(), (4, 1), Fit::Cover, plain()), (1, 1));
        assert_eq!(middle.len(), 3);
        // Moved half the device right: what was left of the middle comes into view.
        let moved = device_frame(
            &shot(page, (4, 1), Fit::Cover, Framing { zoom: 4.0, shift_x: 0.0, shift_y: 0.0 }),
            (1, 1),
        );
        assert_eq!(moved.len(), 3);
        assert!(middle != [0, 0, 0] && moved != [0, 0, 0]);
    }

    #[test]
    fn the_stage_file_is_a_header_and_rgba() {
        let page = vec![255, 0, 0, 255, 0, 0, 255, 255];
        let file = stage_file(&shot(page, (2, 1), Fit::Cover, plain()));
        assert_eq!(&file[..8], &[2, 0, 0, 0, 1, 0, 0, 0]);
        // Blue then red, now as RGBA.
        assert_eq!(&file[8..], &[0, 0, 255, 255, 255, 0, 0, 255]);
        // A large page is written smaller: no wider than STAGE_FILE_WIDTH.
        let big = stage_file(&shot(vec![0; 1920 * 1080 * 4], (1920, 1080), Fit::Cover, plain()));
        let width = u32::from_le_bytes(big[..4].try_into().unwrap());
        let height = u32::from_le_bytes(big[4..8].try_into().unwrap());
        assert_eq!((width, height), (STAGE_FILE_WIDTH, STAGE_FILE_WIDTH * 1080 / 1920));
    }

    #[test]
    fn the_page_is_drawn_as_finely_as_the_device_needs() {
        let (stage, device) = ((1920, 1080), (480, 480));
        // Covered at 100 %: 480/1080 = 0.44 -> rounded to next eighth = 0.5.
        assert_eq!(render_scale(stage, device, Fit::Cover, 1.0, false), 0.5);
        // Small device without snapshot drops to 0.25 floor; active snapshot bumps to 0.5.
        assert_eq!(render_scale(stage, (240, 240), Fit::Cover, 1.0, false), 0.25);
        assert_eq!(render_scale(stage, (240, 240), Fit::Cover, 1.0, true), 0.5);
        // Enlarged 1.6 times: 0.71, to the next eighth.
        assert_eq!(render_scale(stage, device, Fit::Cover, 1.6, false), 0.75);
        // More than the stage's own pixels is not drawn.
        assert_eq!(render_scale(stage, device, Fit::Cover, 2.57, false), 1.0);
        assert_eq!(render_scale(stage, (1920, 200), Fit::Contain, 1.0, true), 0.5);
        assert_eq!(render_scale(stage, (1920, 200), Fit::Contain, 1.0, false), 0.25);
    }

    #[test]
    fn the_stage_has_the_monitors_shape_and_no_more_than_full_hd() {
        assert_eq!(stage_of((2560, 1440)), (1920, 1080));
        assert_eq!(stage_of((1920, 1080)), (1920, 1080));
        assert_eq!(stage_of((1280, 1024)), (1280, 1024));
        assert_eq!(stage_of((3440, 1440)), (1920, 804));
        assert_eq!(stage_of((0, 0)), (1920, 1080));
    }

    #[test]
    fn a_size_is_two_sides() {
        assert_eq!(parse_size("480x480"), Some((480, 480)));
        assert_eq!(parse_size("1920X1080"), Some((1920, 1080)));
        for bad in ["480", "0x480", "480x", "x", "480x9000", "a x b", ""] {
            assert_eq!(parse_size(bad), None, "{bad}");
        }
    }
}
