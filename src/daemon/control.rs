//! The control tree: what a client can read, change and do.

use std::cell::Cell;
use std::path::Path;
use std::time::{Duration, Instant};

use wepaper_engine::{Fill, Wallpaper};
use wepaper_ipc::{PROTOCOL, Request, error, ok, split_path};
use wepaper_json::{Map, Value, obj};

use super::plugins::{Happening, Kind, RenderEnv};
use super::settings::{KEYS, Remembered, Renderer, Settings, typed_flag, typed_number};
use super::{Daemon, Shown, SlotMedia, fill_to_fit};

thread_local! {
    /// Cached `(captured_at, daytime_fraction)` updated at most once per second so the
    /// render loop never invokes `localtime_r` every frame.
    static DAYTIME_CACHE: Cell<Option<(Instant, f64)>> = const { Cell::new(None) };
}

/// The time of day, 0 (midnight) to 1, in the local time zone.
pub(super) fn daytime() -> f32 {
    let now = Instant::now();
    DAYTIME_CACHE.with(|cell| {
        if let Some((at, base)) = cell.get() {
            let elapsed = now.duration_since(at).as_secs_f64();
            if elapsed < 1.0 {
                return ((base + elapsed / 86400.0) % 1.0) as f32;
            }
        }
        // SAFETY: `time` and `localtime_r` are given valid pointers to locals.
        let fraction = unsafe {
            let raw = libc::time(std::ptr::null_mut());
            let mut local: libc::tm = std::mem::zeroed();
            libc::localtime_r(&raw, &mut local);
            f64::from(local.tm_hour * 3600 + local.tm_min * 60 + local.tm_sec) / 86400.0
        };
        cell.set(Some((now, fraction)));
        fraction as f32
    })
}

/// Reads the config file into `settings` and returns the devices it describes. No
/// file is no settings and no devices; a broken one is said so.
pub(super) fn read_config(settings: &mut Settings, file: &Path) -> Value {
    let Ok(text) = std::fs::read_to_string(file) else { return Value::Null };
    match wepaper_json::parse(&text) {
        Ok(doc) => {
            settings.apply(&doc, &file.display().to_string());
            doc.get("devices").clone()
        }
        Err(error) => {
            log::error!("{}: {error}; the defaults are used", file.display());
            Value::Null
        }
    }
}

/// The node at `path` in `tree`.
fn descend<'a>(tree: &'a Value, path: &[&str]) -> Option<&'a Value> {
    path.iter().try_fold(tree, |node, part| match node {
        Value::Object(map) => map.get(part),
        Value::Array(items) => items.get(part.parse::<usize>().ok()?),
        _ => None,
    })
}

/// Whether setting `outputs/<name>/look/<key>` requires copy-on-write forking a shared scene.
///
/// Only a real change in playback `rate` requires splitting a shared scene onto its own clock;
/// no-op resets (for example setting `rate = null` when `rate` is already `1.0`) must not fork.
fn rate_change_needs_fork(key: &str, current_rate: f32, next_rate: f32) -> bool {
    key == "rate" && current_rate.to_bits() != next_rate.to_bits()
}

/// Whether the answer to a request for `path` holds the allocator's count.
fn asks_heap(path: &[&str]) -> bool {
    path.iter().zip(["memory", "heap"]).all(|(part, known)| *part == known)
}

/// The allocator's own count of the process's memory: what is in use, what it holds
/// free for the next request, and what it took from the system in blocks of their own.
/// Tells a leak (in use grows) from a heap that is only not given back (free grows).
///
/// Counting walks every free block of the heap, on the thread that draws: a third of a
/// second in a heap of two gigabytes. It is done for who asks for it, not for every
/// answer the tree gives.
#[cfg(target_env = "gnu")]
fn heap() -> Value {
    // SAFETY: reads the allocator's statistics; no preconditions.
    let info = unsafe { libc::mallinfo2() };
    obj! {
        "used" => info.uordblks as u64,
        "free" => info.fordblks as u64,
        "blocks" => info.hblkhd as u64,
        "block_count" => info.hblks as u64,
    }
}

#[cfg(not(target_env = "gnu"))]
fn heap() -> Value {
    Value::Null
}

/// An output's node of the tree: what it is and what it shows.
fn output_node(
    slot: &super::Slot,
    wallpaper: Option<&Wallpaper>,
    size: (u32, u32),
    scale: f64,
    device: bool,
) -> Value {
    let wallpaper = match (wallpaper, &slot.shown.wallpaper) {
        (Some(wallpaper), Some(folder)) => {
            let project = wallpaper.project();
            let mut node = Map::new();
            node.insert("path", Value::from(folder.to_string_lossy().into_owned()));
            node.insert("kind", Value::from(project.kind.name()));
            node.insert("title", Value::from(&project.title));
            node.insert("state", Value::from("playing"));
            for (key, value) in wallpaper.tree().members() {
                node.insert(key, value.clone());
            }
            Value::Object(node)
        }
        (None, Some(folder)) if slot.renderer.is_some() => {
            let plugin = slot.renderer.as_ref().map(|r| r.plugin.clone()).unwrap_or_default();
            obj! {
                "path" => folder.to_string_lossy().into_owned(),
                "kind" => plugin.clone(),
                "title" => &slot.title,
                "state" => "playing",
                "plugin" => plugin,
                "properties" => Value::Object(slot.shown.properties.iter().map(|(k, v)| (k.clone(), v.clone())).collect()),
            }
        }
        _ => Value::Null,
    };
    obj! {
        "size" => vec![Value::from(size.0), Value::from(size.1)],
        "scale" => scale,
        // Not a screen: its frames go to a program (`devices/<name>`).
        "device" => device,
        "paused" => slot.paused,
        "covered" => slot.covered,
        "fill" => slot.shown.fill.map(Fill::name),
        "look" => slot.shown.look.to_value(),
        // The count of the last full second; nothing drawn for two means none.
        "fps" => if slot.last_draw.elapsed().as_secs() >= 2 { 0 } else { slot.frames.2 },
        "error" => slot.error.clone(),
        "wallpaper" => wallpaper,
    }
}

impl Daemon {
    /// Everything the daemon knows, as one tree; the allocator's count only `with_heap`.
    fn tree(&mut self, with_heap: bool) -> Value {
        let mut outputs = Map::new();
        for head in &self.display.heads {
            let (Some(name), Some(slot)) = (&head.name, self.slots.get(&head.id)) else { continue };
            let size = head.sheet.as_ref().map(|sheet| sheet.pixels()).unwrap_or((0, 0));
            let scale = head.sheet.as_ref().map_or(1.0, |sheet| f64::from(sheet.scale_120) / 120.0);
            let wp = self.slot_wallpaper(slot);
            outputs.insert(name.clone(), output_node(slot, wp, size, scale, false));
        }
        let mut devices = Map::new();
        for (name, spec) in &self.device_specs {
            let mut node = spec.to_value();
            let running = self.devices.iter().find(|device| device.name == *name);
            if let Value::Object(map) = &mut node {
                map.insert("running", Value::from(running.is_some_and(|device| device.running())));
                map.insert("sent", Value::from(running.map_or(0, |device| device.sent())));
                map.insert("error", Value::from(running.and_then(|device| device.error.clone())));
            }
            devices.insert(name.clone(), node);
        }
        for device in &self.devices {
            let Some(slot) = self.slots.get(&device.id) else { continue };
            let wp = self.slot_wallpaper(slot);
            outputs.insert(device.name.clone(), output_node(slot, wp, device.spec.size, 1.0, true));
        }
        let memory = self.backend.gl_memory();
        let mut plugins = Map::new();
        for manifest in &self.plugins.manifests {
            let mut node = Map::new();
            node.insert("name", Value::from(&manifest.name));
            node.insert("kind", Value::from(manifest.kind.name()));
            node.insert("enabled", Value::from(manifest.enabled));
            match manifest.kind {
                Kind::Service => node.insert("running", Value::from(self.plugins.running(&manifest.id))),
                Kind::Shader => {
                    let params: Vec<(String, f32)> = match self.backend.gl() {
                        Some(gl) => gl
                            .shaders
                            .iter()
                            .find(|(id, _)| *id == manifest.id)
                            .map(|(_, pass)| pass.params.clone())
                            .unwrap_or_default(),
                        None => manifest.params.iter().map(|(k, &v)| (k.clone(), v)).collect(),
                    };
                    node.insert(
                        "params",
                        Value::Object(
                            params.into_iter().map(|(name, value)| (name, Value::from(value))).collect(),
                        ),
                    );
                }
                Kind::Renderer => {
                    node.insert("handles", Value::Array(manifest.handles.iter().map(Value::from).collect()))
                }
                Kind::Hook => {}
            }
            plugins.insert(manifest.id.clone(), Value::Object(node));
        }
        obj! {
            "config" => self.settings.to_value(),
            "plugins" => Value::Object(plugins),
            "devices" => Value::Object(devices),
            "outputs" => Value::Object(outputs),
            "memory" => obj! {
                "renderer" => self.active_renderer.name(),
                "textures" => memory.textures,
                "buffers" => memory.targets,
                "video" => memory.video,
                "shm" => self.shm_bytes(),
                "videos" => self.backend.videos_playing(),
                "optimising" => self.optimising,
                "listening" => self.backend.listening(),
                "peak_effect_buffers" => self.backend.peak_buffers(),
                "heap" => if with_heap { heap() } else { Value::Null },
            },
        }
    }

    /// The ids of the outputs a name stands for: one output, or all for `None` and `*`.
    /// Devices are outputs like the monitors.
    fn targets(&self, output: Option<&str>) -> Result<Vec<u32>, String> {
        let outputs: Vec<(u32, &str)> = self
            .display
            .heads
            .iter()
            .filter_map(|head| Some((head.id, head.name.as_deref()?)))
            .chain(self.devices.iter().map(|device| (device.id, device.name.as_str())))
            .collect();
        match output.filter(|name| *name != "*") {
            None => Ok(outputs.iter().map(|(id, _)| *id).filter(|id| self.slots.contains_key(id)).collect()),
            Some(name) => match outputs.iter().find(|(_, known)| *known == name) {
                Some((id, _)) => Ok(vec![*id]),
                None => Err(format!(
                    "there is no output \"{name}\" (outputs: {})",
                    outputs.iter().map(|(_, known)| *known).collect::<Vec<_>>().join(", ")
                )),
            },
        }
    }

    /// Answers one request.
    pub(super) fn handle(&mut self, request: Request, client: usize) -> Value {
        let result = match request {
            Request::Version => Ok(obj! {
                "version" => env!("CARGO_PKG_VERSION"),
                "protocol" => PROTOCOL,
                "renderer" => self.active_renderer.name(),
                "features" => vec![
                    Value::from("scene"),
                    Value::from("video"),
                    Value::from("snapshot-look"),
                    Value::from("snapshot-size"),
                    Value::from("snapshot-rgba"),
                    Value::from("cpu-renderer"),
                    Value::from("render-scale"),
                    Value::from("pause-vram"),
                    Value::from("single-pixel-pause"),
                ],
                "gpu" => self.backend.description(),
            }),
            Request::Get { path } => {
                let parts = split_path(&path);
                let tree = self.tree(asks_heap(&parts));
                descend(&tree, &parts).cloned().ok_or_else(|| format!("there is nothing at \"{path}\""))
            }
            Request::List { path } => {
                // The names under a path: none of them takes counting the heap.
                let tree = self.tree(false);
                match descend(&tree, &split_path(&path)) {
                    Some(Value::Object(map)) => {
                        Ok(Value::Array(map.iter().map(|(key, _)| Value::from(key)).collect()))
                    }
                    Some(Value::Array(items)) => {
                        Ok(Value::Array((0..items.len()).map(Value::from).collect()))
                    }
                    Some(_) => Err(format!("\"{path}\" is a value, not a list")),
                    None => Err(format!("there is nothing at \"{path}\"")),
                }
            }
            Request::Set { path, value } => self.set(&split_path(&path), &value).map(|()| Value::Null),
            Request::Reset { path } => self.reset(&split_path(&path)).map(|()| Value::Null),
            Request::Show { wallpaper, output, properties } => {
                // Said in the log too: whoever asked may not pass the refusal on, and
                // a log with nothing between two wallpapers explains nothing.
                log::info!("asked to show {wallpaper} on {}", output.as_deref().unwrap_or("every output"));
                let shown = self.show(&wallpaper, output.as_deref(), properties);
                if let Err(why) = &shown {
                    log::warn!("{wallpaper} is not shown: {why}");
                }
                shown.map(|()| Value::Null)
            }
            Request::Hide { output } => self.targets(output.as_deref()).map(|ids| {
                for id in ids {
                    self.release_slot_dmabuf(id);
                    self.detach_slot_media(id);
                    let old_ghost = {
                        let Some(slot) = self.slots.get_mut(&id) else { continue };
                        slot.renderer = None;
                        slot.retiring = None;
                        slot.arriving = None;
                        slot.linger = false;
                        slot.renew_swapchain = false;
                        slot.covered = false;
                        slot.paused_since = None;
                        slot.pause_tier = 0;
                        slot.shown = Shown::default();
                        slot.error = None;
                        slot.stale = true;
                        slot.rejected_dmabuf_format = None;
                        slot.ghost.take()
                    };
                    Self::retire_ghost_surfaceless(&mut self.backend, old_ghost, false);
                    // The surface would keep its last frame: a new one has nothing on
                    // it, and what is under the wallpaper shows.
                    let name = self.name_of(id);
                    if let Some(device) = self.devices.iter_mut().find(|device| device.id == id) {
                        if let Some(gl) = self.backend.gl_mut() {
                            let _ = gl.make_current_surfaceless();
                        }
                        device.release_buffers();
                        // Nothing to send: the program's input closes, and it ends.
                        device.stop();
                    } else {
                        self.backend.invalidate_surface(id);
                        self.detach_shared_shm_head(id);
                        if let Some(head) = self.display.heads.iter_mut().find(|head| head.id == id) {
                            head.sheet = None;
                        }
                        self.display.cover(id, self.settings.layer, self.settings.passthrough);
                    }
                    self.plugins.announce(&Happening {
                        event: "hidden",
                        output: name.unwrap_or_default(),
                        ..Happening::default()
                    });
                }
                self.prune_shared_shm();
                self.sound_dirty = true;
                self.state.last = Shown::default();
                self.release();
                self.save_state();
                Value::Null
            }),
            Request::Pause { output, covered } => self.pause(output.as_deref(), true, Some(covered)),
            Request::Resume { output } => self.pause(output.as_deref(), false, Some(false)),
            Request::Snapshot { output, file, look, size, raw } => self
                .snapshot(output.as_deref(), Path::new(&file), look, size, raw)
                .map(|drawn| drawn.to_value()),
            Request::Watch => {
                self.server.watch(client);
                Ok(Value::Null)
            }
            Request::Reload => {
                self.state.overrides = Map::new();
                self.state.devices = Map::new();
                self.recompute_settings();
                self.save_state();
                Ok(Value::Null)
            }
            Request::Quit => {
                self.quit = true;
                Ok(Value::Null)
            }
        };
        match result {
            Ok(value) => ok(value),
            Err(why) => error(why),
        }
    }

    fn pause(&mut self, output: Option<&str>, paused: bool, covered: Option<bool>) -> Result<Value, String> {
        let now = Instant::now();
        let ids = self.targets(output)?;
        let mut touched_scenes = Vec::new();
        let mut covered_changes = Vec::new();
        for id in ids {
            let mut scene_id = None;
            let mut dropped_ghost = None;
            if let Some(slot) = self.slots.get_mut(&id) {
                let was_paused = slot.paused;
                let prev_covered = slot.covered;
                slot.paused = paused;
                if paused {
                    if let Some(cov) = covered {
                        slot.covered = cov;
                    }
                    // Tier 1 immediate reclamation: drop transient transition buffers.
                    dropped_ghost = slot.ghost.take();
                    if slot.paused_since.is_none() {
                        slot.paused_since = Some(now);
                    }
                    slot.pause_tier = slot.pause_tier.max(1);
                    if was_paused && prev_covered != slot.covered {
                        covered_changes.push((id, prev_covered, slot.covered));
                    }
                } else {
                    slot.covered = false;
                    slot.paused_since = None;
                    slot.pause_tier = 0;
                    slot.stale = true;
                    slot.last_tick = now;
                    slot.due = now;
                }
                match &mut slot.media {
                    SlotMedia::Scene(sid) => scene_id = Some(*sid),
                    SlotMedia::Video(wallpaper) => wallpaper.set_paused(paused),
                    SlotMedia::None => {}
                }
                if let Some(renderer) = &mut slot.renderer {
                    renderer.send(&obj! { "cmd" => if paused { "pause" } else { "resume" } });
                }
            }
            if dropped_ghost.is_some() {
                Self::retire_ghost_surfaceless(&mut self.backend, dropped_ghost, false);
            }
            if paused && let Some(device) = self.devices.iter_mut().find(|d| d.id == id) {
                if let Some(gl) = self.backend.gl_mut() {
                    let _ = gl.make_current_surfaceless();
                }
                device.release_buffers();
            }
            if let Some(sid) = scene_id {
                if !paused && let Some(shared) = self.shared_scenes.get_mut(&sid) {
                    shared.evicted = false;
                    shared.idle_sleeping = false;
                    shared.last_tick = now;
                }
                if !touched_scenes.contains(&sid) {
                    touched_scenes.push(sid);
                }
            }
            let output = self.name_of(id).unwrap_or_default();
            self.plugins.announce(&Happening {
                event: if paused { "paused" } else { "resumed" },
                output,
                ..Happening::default()
            });
        }
        for (id, prev, cov) in covered_changes {
            self.apply_covered_transition(id, prev, cov, now);
        }
        for sid in touched_scenes {
            self.sync_shared_scene_pause(sid);
        }
        self.sound_dirty = true;
        if paused {
            // A frozen output needs no pooled effect buffers until it plays again.
            self.backend.trim();
        }
        self.notify("paused", Value::from(paused));
        Ok(Value::Null)
    }

    fn show(
        &mut self,
        wallpaper: &str,
        output: Option<&str>,
        properties: Option<Vec<(String, Value)>>,
    ) -> Result<(), String> {
        let folder = wepaper_engine::locate::wallpaper(wallpaper)
            .ok_or_else(|| format!("no such wallpaper: {wallpaper}"))?;
        let ids = self.targets(output)?;
        if ids.is_empty() {
            return Err("there are no outputs to show it on".to_owned());
        }
        // Values named now are the values; otherwise the wallpaper comes back as it was left.
        let remembered = Remembered::load(&self.memory_dir, &folder);
        let named = properties.is_some();
        let properties = properties.map_or(remembered.properties, |named| named.into_iter().collect());
        let shown = Shown {
            wallpaper: Some(folder.clone()),
            properties,
            edits: remembered.edits,
            ..Shown::default()
        };
        // An output that cannot show it keeps what it had; the others are not undone
        // for it, and what they show now is what is remembered.
        let (any, failure) = self.show_on_outputs(&ids, &folder, &shown);
        if any {
            if named {
                self.remember(&shown);
            }
            if output.is_none_or(|name| name == "*") {
                self.state.last = shown;
            }
            self.save_state();
            self.notify("shown", Value::from(folder.to_string_lossy().into_owned()));
        }
        failure.map_or(Ok(()), Err)
    }

    /// Keeps a wallpaper's values for the next time it is shown.
    fn remember(&self, shown: &Shown) {
        if let Some(folder) = &shown.wallpaper {
            Remembered { properties: shown.properties.clone(), edits: shown.edits.clone() }
                .save(&self.memory_dir, folder);
        }
    }

    /// Loads again what the outputs called `name` show: for values that only a
    /// fresh wallpaper has back.
    fn reload_outputs(&mut self, name: &str) -> Result<(), String> {
        for id in self.targets(Some(name))? {
            let Some(shown) =
                self.slots.get(&id).map(|slot| slot.shown.clone()).filter(|shown| shown.wallpaper.is_some())
            else {
                continue;
            };
            self.load(id, &shown)?;
            self.remember(&shown);
        }
        Ok(())
    }

    fn set(&mut self, path: &[&str], value: &Value) -> Result<(), String> {
        match path {
            ["config", key] => {
                self.settings.set(key, value)?;
                self.state.overrides.insert(*key, value.clone());
                self.settings_changed(key);
                self.save_state();
                Ok(())
            }
            ["outputs", name, "paused"] => {
                let paused = typed_flag(value).ok_or("paused takes true or false")?;
                let covered = if paused { None } else { Some(false) };
                self.pause(Some(name), paused, covered).map(|_| ())
            }
            ["outputs", name, "covered"] => {
                let covered = typed_flag(value).ok_or("covered takes true or false")?;
                let now = Instant::now();
                for id in self.targets(Some(name))? {
                    let prev_covered = match self.slots.get_mut(&id) {
                        Some(slot) => {
                            let prev = slot.covered;
                            slot.covered = covered;
                            prev
                        }
                        None => continue,
                    };
                    self.apply_covered_transition(id, prev_covered, covered, now);
                }
                self.notify(&format!("outputs/{name}/covered"), Value::from(covered));
                Ok(())
            }
            ["outputs", name, "look", key] => {
                let ids = self.targets(Some(name))?;
                // Validate first on a copy before mutating or forking any shared scene.
                let mut probe = super::look::Look::default();
                probe.set(key, value)?;
                for &id in &ids {
                    if self
                        .slots
                        .get(&id)
                        .is_some_and(|slot| rate_change_needs_fork(key, slot.shown.look.rate, probe.rate))
                    {
                        self.fork_shared_scene_if_needed(id, &ids)?;
                    }
                    let is_device = self.devices.iter().any(|device| device.id == id);
                    let Some(slot) = self.slots.get_mut(&id) else { continue };
                    let prev_look = slot.shown.look;
                    slot.shown.look.set(key, value)?;
                    if slot.shown.look != prev_look {
                        slot.stale = true;
                    }
                    let rate = slot.shown.look.rate;
                    let frame = slot.shown.look.frame();
                    match &mut slot.media {
                        SlotMedia::Scene(sid) => {
                            if let Some(shared) = self.shared_scenes.get_mut(sid) {
                                if *key == "rate" {
                                    shared.rate_bits = rate.to_bits();
                                }
                                shared.wallpaper.set_frame(frame);
                                shared.idle_sleeping = false;
                            }
                        }
                        SlotMedia::Video(wallpaper) => {
                            wallpaper.set_rate(rate);
                            wallpaper.set_frame(frame);
                        }
                        SlotMedia::None => {}
                    }
                    if let (true, Some(renderer)) = (is_device, &mut slot.renderer) {
                        renderer.send(
                            &slot.shown.look.plugin_frame(slot.shown.fill.unwrap_or(self.settings.fill)),
                        );
                    }
                }
                if *key == "volume" {
                    self.sound_dirty = true;
                    self.apply_sound();
                }
                self.save_state();
                Ok(())
            }
            ["outputs", name, "fill"] => {
                let fill = match value {
                    Value::Null => None,
                    other => Some(
                        other
                            .as_str()
                            .and_then(Fill::from_name)
                            .ok_or("fill takes cover, contain or stretch (or null for the setting)")?,
                    ),
                };
                for id in self.targets(Some(name))? {
                    let is_device = self.devices.iter().any(|device| device.id == id);
                    if let Some(slot) = self.slots.get_mut(&id) {
                        slot.shown.fill = fill;
                        slot.stale = true;
                        let effective = fill.unwrap_or(self.settings.fill);
                        match &mut slot.media {
                            SlotMedia::Scene(sid) => {
                                if let Some(shared) = self.shared_scenes.get_mut(sid) {
                                    shared.wallpaper.set_fill(effective);
                                    shared.idle_sleeping = false;
                                }
                            }
                            SlotMedia::Video(wallpaper) => wallpaper.set_fill(effective),
                            SlotMedia::None => {}
                        }
                        if let (true, Some(renderer)) = (is_device, &mut slot.renderer) {
                            renderer.send(&slot.shown.look.plugin_frame(effective));
                        }
                    }
                }
                self.save_state();
                Ok(())
            }
            ["devices", name] => {
                super::device::name_ok(name)?;
                if !value.is_null()
                    && self.display.heads.iter().any(|head| head.name.as_deref() == Some(*name))
                {
                    return Err(format!("\"{name}\" is a monitor's name: a device needs one of its own"));
                }
                match value {
                    // Taken away: one of the config file's has to be said to be gone.
                    Value::Null if self.device_config.get(name).is_null() => {
                        self.state.devices.remove(name);
                    }
                    Value::Null => {
                        self.state.devices.insert(*name, Value::Null);
                    }
                    described => {
                        let spec = super::device::Spec::from_value(described)?;
                        self.state.devices.insert(*name, spec.to_value());
                    }
                }
                self.devices_dirty = true;
                self.save_state();
                self.notify(&format!("devices/{name}"), value.clone());
                Ok(())
            }
            ["devices", name, field] => {
                let mut spec = self
                    .device_specs
                    .get(*name)
                    .cloned()
                    .ok_or_else(|| format!("there is no device \"{name}\""))?;
                spec.set(field, value)?;
                self.state.devices.insert(*name, spec.to_value());
                self.devices_dirty = true;
                self.save_state();
                self.notify(&format!("devices/{name}/{field}"), value.clone());
                Ok(())
            }
            ["plugins", id, "enabled"] => {
                let enabled = typed_flag(value).ok_or("enabled takes true or false")?;
                let manifest = self
                    .plugins
                    .manifests
                    .iter_mut()
                    .find(|m| m.id == *id)
                    .ok_or_else(|| format!("there is no plugin \"{id}\""))?;
                manifest.enabled = enabled;
                if let Some(gl) = self.backend.gl_mut()
                    && let Some((_, pass)) = gl.shaders.iter_mut().find(|(shader, _)| shader == id)
                {
                    pass.enabled = enabled;
                }
                self.retire_shared_shm();
                self.redraw_all();
                Ok(())
            }
            ["plugins", id, "params", param] => {
                let number = typed_number(value).ok_or("a parameter takes a number")? as f32;
                let manifest_idx = self
                    .plugins
                    .manifests
                    .iter()
                    .position(|m| m.id == *id && m.kind == Kind::Shader)
                    .ok_or_else(|| format!("there is no shader plugin \"{id}\""))?;
                if let Some(gl) = self.backend.gl_mut() {
                    let (_, pass) = gl
                        .shaders
                        .iter_mut()
                        .find(|(shader, _)| shader == id)
                        .ok_or_else(|| format!("there is no shader plugin \"{id}\""))?;
                    if !pass.set(param, number) {
                        return Err(format!("the shader of \"{id}\" has no parameter \"{param}\""));
                    }
                    self.plugins.manifests[manifest_idx].params.insert((*param).to_owned(), number);
                } else if self.plugins.manifests[manifest_idx].params.contains_key(*param) {
                    // CPU mode before lazy GL init: update known manifest param without loading Mesa GL.
                    self.plugins.manifests[manifest_idx].params.insert((*param).to_owned(), number);
                } else {
                    // Param not in manifest defaults: lazily compile shaders to verify all GLSL uniforms.
                    let (auto_tex, max_width, limits) = self.output_render_limits();
                    let gl = self.backend.ensure_cpu_gl(
                        &self.settings,
                        &self.plugins.manifests,
                        auto_tex,
                        limits,
                        max_width,
                    )?;
                    let (_, pass) = gl
                        .shaders
                        .iter_mut()
                        .find(|(shader, _)| shader == id)
                        .ok_or_else(|| format!("there is no shader plugin \"{id}\""))?;
                    if !pass.set(param, number) {
                        return Err(format!("the shader of \"{id}\" has no parameter \"{param}\""));
                    }
                    self.plugins.manifests[manifest_idx].params.insert((*param).to_owned(), number);
                }
                self.redraw_all();
                Ok(())
            }
            ["outputs", name, "wallpaper", "properties", property]
                if self
                    .targets(Some(name))?
                    .iter()
                    .any(|id| self.slots.get(id).is_some_and(|slot| slot.renderer.is_some())) =>
            {
                let mut remembered = Vec::new();
                for id in self.targets(Some(name))? {
                    let Some(slot) = self.slots.get_mut(&id) else { continue };
                    if let Some(renderer) = &mut slot.renderer {
                        let mut values = Map::new();
                        values.insert(*property, value.clone());
                        renderer.send(&obj! { "cmd" => "properties", "values" => Value::Object(values) });
                        slot.shown.properties.insert((*property).to_owned(), value.clone());
                        remembered.push(slot.shown.clone());
                    }
                }
                for shown in &remembered {
                    self.remember(shown);
                }
                self.save_state();
                Ok(())
            }
            ["outputs", name, "wallpaper", rest @ ..] if !rest.is_empty() => {
                let ids = self.targets(Some(name))?;
                let mut changed = false;
                let mut failure = None;
                let mut remembered = Vec::new();
                let mut edited_scenes: Vec<(u64, Result<(), String>)> = Vec::new();
                for &id in &ids {
                    if let Err(why) = self.fork_shared_scene_if_needed(id, &ids) {
                        failure = failure.or(Some(why));
                        continue;
                    }
                    let Some(slot) = self.slots.get_mut(&id) else { continue };
                    let edit_res = match &mut slot.media {
                        SlotMedia::None => continue,
                        SlotMedia::Video(wallpaper) => wallpaper.edit(rest, value),
                        SlotMedia::Scene(sid) => {
                            let sid = *sid;
                            if let Some((_, prev)) = edited_scenes.iter().find(|(s, _)| *s == sid) {
                                prev.clone()
                            } else {
                                let res = match self.shared_scenes.get_mut(&sid) {
                                    Some(shared) => {
                                        let r = shared.wallpaper.edit(rest, value);
                                        if r.is_ok() {
                                            shared.idle_sleeping = false;
                                            match rest {
                                                ["properties", property] => {
                                                    shared
                                                        .properties
                                                        .insert((*property).to_owned(), value.clone());
                                                }
                                                _ => {
                                                    shared.edits.insert(rest.join("/"), value.clone());
                                                }
                                            }
                                        }
                                        r
                                    }
                                    None => Err("no wallpaper is shown there".to_owned()),
                                };
                                edited_scenes.push((sid, res.clone()));
                                res
                            }
                        }
                    };
                    if let Err(why) = edit_res {
                        failure = failure.or(Some(why));
                        continue;
                    }
                    slot.stale = true;
                    changed = true;
                    match rest {
                        ["properties", property] => {
                            slot.shown.properties.insert((*property).to_owned(), value.clone())
                        }
                        _ => slot.shown.edits.insert(rest.join("/"), value.clone()),
                    };
                    remembered.push(slot.shown.clone());
                }
                for shown in &remembered {
                    self.remember(shown);
                }
                if changed {
                    self.save_state();
                }
                match failure {
                    Some(why) => Err(why),
                    None if !changed => Err("no wallpaper is shown there".to_owned()),
                    None => Ok(()),
                }
            }
            _ => Err(format!("\"{}\" cannot be set", path.join("/"))),
        }
    }

    fn reset(&mut self, path: &[&str]) -> Result<(), String> {
        match path {
            ["config"] => {
                self.state.overrides = Map::new();
                self.recompute_settings();
            }
            ["config", key] if KEYS.contains(key) => {
                self.state.overrides.remove(key);
                self.recompute_settings();
            }
            // Back to the devices of the config file.
            ["devices"] => {
                self.state.devices = Map::new();
                self.devices_dirty = true;
            }
            ["devices", name] => {
                self.state.devices.remove(name);
                self.devices_dirty = true;
            }
            ["outputs", name, "wallpaper", "properties", rest @ ..] if rest.len() <= 1 => {
                let ids = self.targets(Some(name))?;
                let mut remembered = Vec::new();
                let mut reset_scenes: Vec<u64> = Vec::new();
                for &id in &ids {
                    self.fork_shared_scene_if_needed(id, &ids)?;
                    let Some(slot) = self.slots.get_mut(&id) else { continue };
                    match &mut slot.media {
                        SlotMedia::None => continue,
                        SlotMedia::Video(wallpaper) => {
                            let defaults: Vec<(String, Value)> = wallpaper
                                .project()
                                .properties
                                .iter()
                                .map(|p| (p.name.clone(), p.default.clone()))
                                .collect();
                            for (property, default) in defaults
                                .iter()
                                .filter(|(property, _)| rest.first().is_none_or(|only| only == property))
                            {
                                if !default.is_null() {
                                    wallpaper.set_property(property, default);
                                }
                                slot.shown.properties.remove(property);
                            }
                        }
                        SlotMedia::Scene(sid) => {
                            let sid = *sid;
                            let Some(shared) = self.shared_scenes.get_mut(&sid) else { continue };
                            let defaults: Vec<(String, Value)> = shared
                                .wallpaper
                                .project()
                                .properties
                                .iter()
                                .map(|p| (p.name.clone(), p.default.clone()))
                                .collect();
                            let first_time = !reset_scenes.contains(&sid);
                            if first_time {
                                reset_scenes.push(sid);
                                shared.idle_sleeping = false;
                            }
                            for (property, default) in defaults
                                .iter()
                                .filter(|(property, _)| rest.first().is_none_or(|only| only == property))
                            {
                                if first_time {
                                    if !default.is_null() {
                                        shared.wallpaper.set_property(property, default);
                                    }
                                    shared.properties.remove(property);
                                }
                                slot.shown.properties.remove(property);
                            }
                        }
                    }
                    slot.stale = true;
                    remembered.push(slot.shown.clone());
                }
                for shown in &remembered {
                    self.remember(shown);
                }
            }
            // What was changed inside the wallpaper is undone by loading it again without.
            ["outputs", name, "wallpaper", rest @ ..] => {
                let under = rest.join("/");
                for id in self.targets(Some(name))? {
                    let Some(slot) = self.slots.get_mut(&id) else { continue };
                    if rest.is_empty() {
                        slot.shown.properties.clear();
                    }
                    slot.shown.edits.retain(|path, _| {
                        !(under.is_empty() || path == &under || path.starts_with(&format!("{under}/")))
                    });
                }
                self.reload_outputs(name)?;
            }
            _ => return Err(format!("\"{}\" cannot be reset", path.join("/"))),
        }
        self.save_state();
        Ok(())
    }

    /// Settings anew: the config file, then what the socket changed, then the command line.
    fn recompute_settings(&mut self) {
        let before = self.settings.clone();
        let mut settings = Settings::default();
        self.device_config = read_config(&mut settings, &self.config_file);
        self.devices_dirty = true;
        settings.apply(&Value::Object(self.state.overrides.clone()), "saved settings");
        for (key, value) in &self.from_flags {
            let _ = settings.set(key, value);
        }
        self.settings = settings;
        for key in KEYS {
            if before.to_value().get(key) != self.settings.to_value().get(key) {
                self.settings_changed(key);
            }
        }
    }

    /// Makes a changed setting take effect on what is running.
    fn settings_changed(&mut self, key: &str) {
        match key {
            "volume" | "mute" => {
                self.sound_dirty = true;
                self.apply_sound();
            }
            "fps" => {
                for renderer in self.slots.values_mut().filter_map(|slot| slot.renderer.as_mut()) {
                    renderer.send(&obj! { "cmd" => "fps", "value" => self.settings.fps });
                }
                self.backend.set_video_target_fps(f64::from(self.settings.fps));
                self.sync_engine_limits();
            }
            "fill" => {
                for slot in self.slots.values_mut() {
                    slot.stale = true;
                    let effective = slot.shown.fill.unwrap_or(self.settings.fill);
                    match &mut slot.media {
                        SlotMedia::Scene(sid) => {
                            if let Some(shared) = self.shared_scenes.get_mut(sid) {
                                shared.wallpaper.set_fill(effective);
                                shared.idle_sleeping = false;
                            }
                        }
                        SlotMedia::Video(wallpaper) => wallpaper.set_fill(effective),
                        SlotMedia::None => {}
                    }
                }
            }
            "renderer" => {
                if self.settings.renderer != self.active_renderer {
                    log::info!(
                        "renderer set to \"{}\": restart the daemon for it to take effect (running \"{}\")",
                        self.settings.renderer.name(),
                        self.active_renderer.name()
                    );
                }
            }
            "render_scale" => {
                for head in &mut self.display.heads {
                    if let Some(sheet) = head.sheet.as_mut().filter(|s| s.is_configured()) {
                        sheet.resized = true;
                    }
                }
                self.retire_shared_shm();
                self.sync_engine_limits();
                self.redraw_all();
            }
            "texture_max_side" | "compress_textures" | "video_max_width" => {
                self.sync_engine_limits();
            }
            "video_hardware" => {
                if !self.settings.video_hardware {
                    let dmabuf_heads: Vec<u32> = self
                        .display
                        .heads
                        .iter()
                        .filter(|h| h.sheet.as_ref().is_some_and(super::Sheet::has_dmabuf_active))
                        .map(|h| h.id)
                        .collect();
                    for id in dmabuf_heads {
                        self.release_slot_dmabuf(id);
                        if let Some(slot) = self.slots.get_mut(&id) {
                            slot.stale = true;
                        }
                    }
                }
                for slot in self.slots.values_mut() {
                    slot.rejected_dmabuf_format = None;
                }
                self.sync_engine_limits();
            }
            "cpu_threads" => {
                let threads = self.settings.effective_video_threads(self.active_renderer);
                self.backend.set_video_threads(threads);
                self.plugins.set_render_env(RenderEnv {
                    cpu: self.active_renderer == Renderer::Cpu,
                    cpu_threads: self.settings.cpu_threads,
                });
            }
            "pause_vram" => {
                if self.settings.pause_vram {
                    let now = Instant::now();
                    for slot in self.slots.values_mut() {
                        if slot.paused && slot.paused_since.is_none() {
                            slot.paused_since = Some(now);
                            slot.pause_tier = slot.pause_tier.max(1);
                        }
                    }
                }
            }
            "layer" | "passthrough" => {
                // A surface's layer and input region are set when it is made: make them anew.
                let ids: Vec<u32> = self.display.heads.iter().map(|head| head.id).collect();
                for id in ids {
                    self.release_slot_dmabuf(id);
                    self.backend.invalidate_surface(id);
                    self.detach_shared_shm_head(id);
                    if let Some(head) = self.display.heads.iter_mut().find(|head| head.id == id) {
                        head.sheet = None;
                    }
                    self.display.cover(id, self.settings.layer, self.settings.passthrough);
                    if let Some(slot) = self.slots.get_mut(&id) {
                        slot.stale = true;
                        slot.last_shared_frame = (0, 0);
                        slot.rejected_dmabuf_format = None;
                    }
                }
                self.prune_shared_shm();
            }
            _ => {}
        }
        self.notify(&format!("config/{key}"), self.settings.to_value().get(key).clone());
    }

    /// Has every output draw again, though nothing in its wallpaper changed.
    fn redraw_all(&mut self) {
        for slot in self.slots.values_mut() {
            slot.stale = true;
        }
        for shared in self.shared_scenes.values_mut() {
            shared.idle_sleeping = false;
        }
    }

    /// Writes what the output shows to `file`; with `look`, that one frame is drawn
    /// with that framing instead, and with `size` at that size (best of the
    /// output's shape), and the output goes on as it was; `raw` writes the pixels
    /// as they are instead of a PNG. Returns the framing drawn.
    fn snapshot(
        &mut self,
        output: Option<&str>,
        file: &Path,
        look: Option<wepaper_ipc::Framing>,
        size: Option<(u32, u32)>,
        raw: bool,
    ) -> Result<wepaper_ipc::Framing, String> {
        use wepaper_engine::gpu::TextureFormat;
        let id = *self.targets(output)?.first().ok_or("there are no outputs")?;
        let size = size.unwrap_or_else(|| {
            let viewport = self.viewport(id);
            (viewport.width, viewport.height)
        });
        // A device has no pointer: its wallpaper sees it in the middle.
        let pointer =
            self.display.heads.iter().find(|head| head.id == id).map_or([0.5, 0.5], |head| head.pointer);
        let is_device = self.devices.iter().any(|device| device.id == id);
        let stage_file = self.socket.with_file_name(format!("stage-{id}.rgba"));
        let fill = self.slots.get(&id).and_then(|slot| slot.shown.fill).unwrap_or(self.settings.fill);
        let (own, clock, has_renderer, has_media) = {
            let slot = self.slots.get(&id).ok_or("the output is gone")?;
            (slot.shown.look, slot.clock, slot.renderer.is_some(), slot.media.is_some())
        };

        // A device a plugin draws for (a web page): the plugin writes its page while
        // snapshots are asked for, and the snapshot is cut from it as the plugin cuts
        // the device's frames.
        if !has_media && is_device && has_renderer {
            let slot = self.slots.get_mut(&id).ok_or("the output is gone")?;
            if slot.stage.is_none()
                && let Some(renderer) = &mut slot.renderer
            {
                renderer.send(&obj! { "cmd" => "stage", "file" => stage_file.to_string_lossy().as_ref() });
            }
            slot.stage = Some((stage_file.clone(), Instant::now() + Duration::from_secs(3)));
            let drawn = look.unwrap_or_else(|| slot.shown.look.framing());
            let page =
                std::fs::read(&stage_file).map_err(|_| "the page has not been drawn for a snapshot yet")?;
            let side =
                |at: usize| page.get(at..at + 4).map_or(0, |b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
            let (width, height) = (side(0), side(4));
            if width == 0 || height == 0 || page.len() != 8 + width as usize * height as usize * 4 {
                return Err("the page written for a snapshot is broken".to_owned());
            }
            let fit = fill_to_fit(fill);
            let rgba = wepaper_ipc::Cut::new((width, height), size, fit, drawn).apply(&page[8..]);
            write_snapshot(file, size, &rgba, raw)?;
            return Ok(drawn);
        }

        if !has_media {
            return Err("no wallpaper is shown there".to_owned());
        }
        let drawn = look.map_or(own, |framing| own.framed(framing));

        // Pure Zero-VRAM CPU snapshot path for software videos (never initializes Mesa GL!).
        if self.active_renderer == Renderer::Cpu
            && let Some(SlotMedia::Video(Wallpaper::Video(video))) =
                self.slots.get_mut(&id).map(|s| &mut s.media)
        {
            let _ = video.poll_cpu(true);
            let stream = video.stream().clone();
            let stream_ref = stream.borrow();
            let cpu_frame = stream_ref.cpu_frame().ok_or("the video has not produced a frame yet")?;
            // One-shot RGBA buffer dropped immediately after writing (never retains up to 33 MiB).
            let mut scratch_rgba = Vec::new();
            let framing = super::look_framing(&drawn);
            wepaper_ipc::Cut::new(cpu_frame.size(), size, fill_to_fit(fill), framing)
                .apply_bgr0_to_rgba_strided(cpu_frame.bytes(), cpu_frame.stride(), &mut scratch_rgba);
            if drawn.flip {
                super::look::mirror_rows(&mut scratch_rgba, size.0 as usize);
            }
            write_snapshot(file, size, &scratch_rgba, raw)?;
            return Ok(drawn.framing());
        }

        // GL snapshot path (GPU mode, or CPU scene via Mesa software GL).
        let Some(gl) = self.backend.gl_mut() else {
            return Err("no renderer available for snapshot".to_owned());
        };
        gl.make_current_surfaceless()?;
        let frame = gl.engine.pool().take(size.0, size.1, TextureFormat::Rgba8).map_err(|e| e.to_string())?;
        frame.clear([0.0, 0.0, 0.0, 1.0]);
        let scene_clock = match self.slots.get(&id).map(|s| &s.media) {
            Some(SlotMedia::Scene(sid)) => self.shared_scenes.get(sid).map_or(clock, |s| s.clock),
            _ => clock,
        };
        let input = wepaper_engine::scene::FrameInput {
            time: scene_clock,
            pointer,
            pointer_down: false,
            daytime: daytime(),
        };
        match self.slots.get_mut(&id).map(|s| &mut s.media) {
            Some(SlotMedia::Scene(sid)) => {
                if let Some(shared) = self.shared_scenes.get_mut(sid) {
                    shared.wallpaper.set_fill(fill);
                    shared.wallpaper.set_frame(drawn.frame());
                    shared.wallpaper.draw_stepped(
                        &mut gl.engine,
                        &input,
                        Some(frame.framebuffer()),
                        size,
                        true,
                    );
                    shared.wallpaper.set_frame(own.frame());
                }
            }
            Some(SlotMedia::Video(wallpaper)) => {
                wallpaper.flush_direct_to_gl();
                wallpaper.set_frame(drawn.frame());
                wallpaper.draw(&mut gl.engine, &input, Some(frame.framebuffer()), size, true);
                wallpaper.set_frame(own.frame());
            }
            _ => {
                gl.engine.pool().give(frame);
                return Err("no wallpaper is shown there".to_owned());
            }
        }
        let mut rgba = frame.read_rgba();
        gl.engine.pool().give(frame);
        if drawn.flip {
            super::look::mirror_rows(&mut rgba, size.0 as usize);
        }
        write_snapshot(file, size, &rgba, raw)?;
        Ok(drawn.framing())
    }

    /// Tells the watchers that something changed.
    fn notify(&mut self, what: &str, value: Value) {
        if self.server.has_watchers() {
            self.server.broadcast(&obj! { "event" => "changed", "what" => what, "value" => value });
        }
    }
}

/// A snapshot written out: raw RGBA (moved in place, so a reader never sees half a
/// frame) or a PNG.
fn write_snapshot(file: &Path, size: (u32, u32), rgba: &[u8], raw: bool) -> Result<(), String> {
    if raw {
        let part = file.with_extension(format!("{}.part", std::process::id()));
        std::fs::write(&part, rgba)
            .and_then(|()| std::fs::rename(&part, file))
            .map_err(|e| format!("{}: {e}", file.display()))
    } else {
        crate::cli::render::write_png(file, size.0, size.1, rgba)
    }
}

#[cfg(test)]
mod tests {
    use super::{asks_heap, daytime, rate_change_needs_fork};

    #[test]
    fn the_heap_is_counted_for_who_asks_for_it_only() {
        for path in [&[][..], &["memory"], &["memory", "heap"], &["memory", "heap", "used"]] {
            assert!(asks_heap(path), "{path:?}");
        }
        for path in
            [&["outputs"][..], &["memory", "optimising"], &["config", "fps"], &["outputs", "DP-1", "fps"]]
        {
            assert!(!asks_heap(path), "{path:?}");
        }
    }

    #[test]
    fn cached_daytime_stays_in_unit_range() {
        let a = daytime();
        let b = daytime();
        assert!((0.0..1.0).contains(&a), "a={a}");
        assert!((0.0..1.0).contains(&b), "b={b}");
    }

    #[test]
    fn rate_look_fork_skips_noops_and_non_rate_keys() {
        // Identical rate (e.g. `set look/rate = null` when already 1.0) must NOT fork.
        assert!(!rate_change_needs_fork("rate", 1.0, 1.0));
        assert!(!rate_change_needs_fork("rate", 0.5, 0.5));
        // Actual rate change MUST fork the shared scene onto its own clock.
        assert!(rate_change_needs_fork("rate", 1.0, 1.5));
        assert!(rate_change_needs_fork("rate", 1.0, 0.0));
        // Other look keys never fork shared scenes.
        assert!(!rate_change_needs_fork("volume", 1.0, 0.5));
        assert!(!rate_change_needs_fork("flip", 1.0, 2.0));
        assert!(!rate_change_needs_fork("zoom", 1.0, 2.0));
    }
}
