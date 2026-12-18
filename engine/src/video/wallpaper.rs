//! A video wallpaper: one video, drawn to fill an output.

use crate::doc::Project;
use crate::gpu::{Blend, Mesh};
use crate::math::Mat4;
use crate::{Engine, Fill};

use super::hub::SharedVideo;
use super::stream::DirectDmaBuf;

/// A holder's place on a shared stream, given up when dropped.
pub(crate) struct VideoHold {
    pub(crate) stream: SharedVideo,
    key: u64,
}

impl VideoHold {
    /// Joins as a silent holder (e.g. a scene video texture).
    pub(crate) fn new(stream: SharedVideo) -> Self {
        let key = stream.borrow_mut().join();
        Self { stream, key }
    }

    /// Joins as an audible holder (a video wallpaper).
    pub(crate) fn new_heard(stream: SharedVideo) -> Self {
        let key = stream.borrow_mut().join_heard();
        Self { stream, key }
    }

    pub(crate) fn set_paused(&self, paused: bool) {
        self.stream.borrow_mut().hold_paused(self.key, paused);
    }
}

impl Drop for VideoHold {
    fn drop(&mut self) {
        // A stream that is being borrowed right now is being dropped itself.
        if let Ok(mut stream) = self.stream.try_borrow_mut() {
            stream.leave(self.key);
        }
    }
}

/// The quad a video is drawn on, and what it was made for.
struct Quad {
    mesh: Mesh,
    /// The video's size.
    video: (u32, u32),
    /// The output's size.
    output: (u32, u32),
    fill: Fill,
    frame: crate::Frame,
}

/// One playing copy of a video wallpaper, for one output.
pub struct VideoInstance {
    project: Project,
    hold: VideoHold,
    fill: Fill,
    /// The part of the video the output shows, on top of the fill.
    frame: crate::Frame,
    /// The quad the video is drawn on, for the sizes it was last made for.
    quad: Option<Quad>,
    /// The frame this instance drew last.
    seen: u64,
}

impl VideoInstance {
    pub(crate) fn new(project: Project, stream: SharedVideo) -> Self {
        Self {
            project,
            hold: VideoHold::new_heard(stream),
            fill: Fill::Cover,
            frame: crate::Frame::default(),
            quad: None,
            seen: 0,
        }
    }

    /// Creates a video wallpaper instance directly over a software [`SharedVideo`] stream,
    /// without requiring an [`Engine`] or OpenGL context.
    pub fn open_sw(project: Project, stream: SharedVideo) -> Self {
        Self::new(project, stream)
    }

    /// The underlying shared stream.
    pub fn stream(&self) -> &SharedVideo {
        &self.hold.stream
    }

    /// The wallpaper's `project.json`.
    pub fn project(&self) -> &Project {
        &self.project
    }

    /// Whether the video ended for good: the file cannot be played.
    pub fn failed(&self) -> bool {
        self.hold.stream.borrow().ended()
    }

    /// How the video fills an output of another shape.
    pub fn fill(&self) -> Fill {
        self.fill
    }

    /// Changes how the video fills an output of another shape.
    pub fn set_fill(&mut self, fill: Fill) {
        self.fill = fill;
    }

    /// Which part of the video the output shows, on top of its fill.
    pub fn frame(&self) -> crate::Frame {
        self.frame
    }

    /// Changes which part of the video the output shows.
    pub fn set_frame(&mut self, frame: crate::Frame) {
        self.frame = frame;
    }

    /// The video's announced native display size `(dwidth, dheight)`, if known.
    pub fn native_size(&self) -> Option<(u32, u32)> {
        self.hold.stream.borrow().native_size()
    }

    /// The video's rendered frame size (after `max_width` capping), if known.
    pub fn video_size(&self) -> Option<(u32, u32)> {
        let stream = self.hold.stream.borrow();
        stream.size().or_else(|| stream.target_size())
    }

    /// Sets how loud the video is, 0 to 100. Shown on several outputs it is one
    /// video, as loud as it was set last.
    pub fn set_volume(&mut self, volume: f32) {
        self.hold.stream.borrow_mut().set_volume(volume);
    }

    /// Switches audio track decoding on or off on the underlying stream.
    pub fn set_audio(&self, on: bool) {
        self.hold.stream.borrow_mut().set_audio(on);
    }

    /// Sets how fast the video plays: 1 as it was made. Shown on several outputs it
    /// is one video, at the speed set last.
    pub fn set_rate(&mut self, rate: f32) {
        self.hold.stream.borrow_mut().set_speed(rate);
    }

    /// Pauses or resumes. A video shown on several outputs stops only when all pause it.
    pub fn set_paused(&mut self, paused: bool) {
        self.hold.set_paused(paused);
    }

    /// The last stream serial drawn or presented by this instance.
    pub fn seen(&self) -> u64 {
        self.seen
    }

    /// Records that this instance has presented stream frame `serial` (used on zero-copy CPU paths).
    pub fn mark_seen(&mut self, serial: u64) {
        self.seen = serial;
    }

    /// Whether the underlying stream has a decoded frame waiting to be rendered.
    pub fn has_fresh_frame(&self) -> bool {
        self.hold.stream.borrow().has_fresh_frame()
    }

    /// Whether the underlying stream is backed by an active Vulkan Video decoder
    /// supporting zero-GL direct `zwp_linux_dmabuf_v1` presentation.
    pub fn has_vulkan_dmabuf(&self) -> bool {
        self.hold.stream.borrow().has_vulkan_dmabuf()
    }

    /// Polls the Vulkan Video stream for a direct DMA-BUF frame without touching OpenGL.
    ///
    /// Returns `None` when no newer frame arrived (unless `force_redraw` is `true`),
    /// when non-Vulkan, or on fallback to software decode. Each `Some(buf)` must be paired
    /// with [`release_direct_token`](Self::release_direct_token).
    pub fn poll_direct_dmabuf(&mut self, force_redraw: bool) -> Option<DirectDmaBuf> {
        let mut stream = self.hold.stream.borrow_mut();
        let dmabuf = stream.poll_direct_dmabuf_for_instance(force_redraw, self.seen)?;
        self.seen = stream.serial();
        Some(dmabuf)
    }

    /// Releases a previously acquired direct DMA-BUF lease token once the Wayland
    /// compositor finishes with its `wl_buffer` (or if presentation is skipped).
    pub fn release_direct_token(&mut self, token: u64) {
        self.hold.stream.borrow_mut().release_direct_token(token);
    }

    /// Transitions this video wallpaper from direct Wayland DMA-BUF presentation back to
    /// OpenGL rendering so the next [`draw`](Self::draw) renders seamlessly via GL.
    pub fn flush_direct_to_gl(&mut self) {
        self.hold.stream.borrow_mut().flush_direct_to_gl();
        self.seen = 0;
    }

    /// Drains destroyed Vulkan `OutputRing` DMA-BUF `buffer_id`s for Wayland `wl_buffer` cache eviction.
    pub fn take_evicted_dmabuf_ids(&mut self) -> Vec<u64> {
        self.hold.stream.borrow_mut().take_evicted_dmabuf_ids()
    }

    /// Polls a software video stream and reports whether this instance has a frame to
    /// present (a newer frame than last seen, or `force` with a frame ready).
    pub fn poll_cpu(&mut self, force: bool) -> bool {
        let mut stream = self.hold.stream.borrow_mut();
        stream.poll_or_redraw(force);
        if stream.cpu_frame().is_none() {
            return false;
        }
        let serial = stream.serial();
        if serial == self.seen && !force {
            return false;
        }
        self.seen = serial;
        true
    }

    /// Draws the current frame into `to` if it is newer than what this instance drew
    /// last, or if `force` says the destination lost its contents. Returns whether it drew.
    pub fn draw(
        &mut self,
        engine: &mut Engine,
        to: Option<glow::Framebuffer>,
        size: (u32, u32),
        force: bool,
    ) -> bool {
        let mut stream = self.hold.stream.borrow_mut();
        if stream.supports_direct_render()
            && stream.holder_count() == 1
            && self.frame == crate::Frame::default()
        {
            stream.drain_events();
            let reuse_offscreen = to.is_some() && stream.has_frame();
            if !reuse_offscreen && stream.direct_fill_ready(self.fill) {
                self.quad = None;
                let need_draw = force || stream.serial() != self.seen;
                if stream.render_direct_to(to, size, self.fill, need_draw) {
                    self.seen = stream.serial();
                    return true;
                }
                return false;
            }
            // Queue the desired fill asynchronously and fall back to the offscreen quad
            // for this draw so single-frame renders and paused fill edits never race mpv.
            stream.sync_mpv_fill(self.fill);
        }
        if stream.is_software() {
            let missing = stream.serial() > 0 && stream.cpu_frame().is_none();
            stream.poll_or_redraw(force || missing);
            stream.ensure_gl_texture(&engine.gl);
        } else {
            let missing = stream.serial() > 0 && !stream.has_gl_texture();
            stream.poll_or_redraw(force || missing);
        }
        let serial = stream.serial();
        if serial == self.seen && !force {
            return false;
        }
        let (Some(texture), Some(video)) = (stream.texture(), stream.size()) else { return false };
        self.seen = serial;
        if self.quad.as_ref().is_none_or(|quad| {
            (quad.video, quad.output, quad.fill, quad.frame) != (video, size, self.fill, self.frame)
        }) {
            let (vw, vh, ow, oh) = (video.0 as f32, video.1 as f32, size.0 as f32, size.1 as f32);
            let scale = match self.fill {
                Fill::Cover => (ow / vw).max(oh / vh),
                Fill::Contain => (ow / vw).min(oh / vh),
                Fill::Stretch => 0.0,
            };
            // Half the video's size on the output, in clip units; what is past the edge is cropped.
            let (x, y) =
                if self.fill == Fill::Stretch { (1.0, 1.0) } else { (vw * scale / ow, vh * scale / oh) };
            // The frame: the quad larger or smaller about the middle, and moved.
            let (x, y) = (x * self.frame.zoom, y * self.frame.zoom);
            let (dx, dy) = (self.frame.shift[0] * 2.0, self.frame.shift[1] * 2.0);
            match Mesh::quad(
                &engine.gl,
                &[
                    [dx - x, dy - y, 0.0, 0.0, 1.0],
                    [dx + x, dy - y, 0.0, 1.0, 1.0],
                    [dx - x, dy + y, 0.0, 0.0, 0.0],
                    [dx + x, dy + y, 0.0, 1.0, 0.0],
                ],
            ) {
                Ok(mesh) => {
                    self.quad = Some(Quad { mesh, video, output: size, fill: self.fill, frame: self.frame })
                }
                Err(error) => {
                    log::warn!("video quad: {error}");
                    return false;
                }
            }
        }
        engine.gl.bind_framebuffer(to, size);
        // Where the video may not reach: bars, or what a frame moved it away from.
        if self.fill == Fill::Contain || self.frame != crate::Frame::default() {
            engine.clear([0.0, 0.0, 0.0, 1.0]);
        }
        engine.gl.set_blend(Blend::None);
        engine.composite(texture, &Mat4::IDENTITY, 1.0);
        if let Some(Quad { mesh, .. }) = &self.quad {
            mesh.draw();
        }
        stream.mark_gl_drawn();
        true
    }
}
