//! Plugins: what extends the daemon without being part of it.
//!
//! A plugin is a folder with a `plugin.json`. There are four kinds:
//!
//! - `hook`: a command run when something happens, told what through `WEPAPER_*`
//!   variables.
//! - `service`: a process the daemon keeps running, which talks to it over the
//!   control socket like any client.
//! - `shader`: a fragment shader run over every finished frame, with parameters
//!   that can be set while it runs.
//! - `renderer`: a process that draws a kind of wallpaper the daemon does not
//!   (web wallpapers), one per output.

use std::collections::BTreeMap;
use std::io::Write;
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use wepaper_json::{Value, obj};

/// What a plugin is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Hook,
    Service,
    Shader,
    Renderer,
}

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Kind::Hook => "hook",
            Kind::Service => "service",
            Kind::Shader => "shader",
            Kind::Renderer => "renderer",
        }
    }
}

/// A plugin's `plugin.json`.
#[derive(Debug, Clone, PartialEq)]
pub struct Manifest {
    /// The name it is addressed by: its folder's name unless the manifest gives one.
    pub id: String,
    /// A name for people.
    pub name: String,
    pub kind: Kind,
    /// The folder it lives in; relative paths in the manifest start here.
    pub dir: PathBuf,
    /// The command of a hook, service or renderer.
    pub exec: String,
    /// The events a hook runs on; empty for all.
    pub events: Vec<String>,
    /// The wallpaper kinds a renderer draws.
    pub handles: Vec<String>,
    /// A shader plugin's fragment shader file.
    pub shader: String,
    /// The defaults of a shader's parameters.
    pub params: BTreeMap<String, f32>,
    pub enabled: bool,
}

impl Manifest {
    /// Reads a manifest. The error says what is wrong with it.
    pub fn parse(doc: &Value, dir: &Path) -> Result<Self, String> {
        let text = |key: &str| doc.get(key).as_str().unwrap_or("").to_owned();
        let list =
            |key: &str| doc.get(key).items().filter_map(Value::as_str).map(str::to_owned).collect::<Vec<_>>();
        let kind = match doc.get("kind").as_str() {
            Some("hook") => Kind::Hook,
            Some("service") => Kind::Service,
            Some("shader") => Kind::Shader,
            Some("renderer") => Kind::Renderer,
            Some(other) => {
                return Err(format!("unknown kind \"{other}\" (hook, service, shader or renderer)"));
            }
            None => return Err("no \"kind\"".to_owned()),
        };
        let folder = dir.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
        let manifest = Self {
            id: Some(text("id")).filter(|id| !id.is_empty()).unwrap_or(folder),
            name: text("name"),
            kind,
            dir: dir.to_owned(),
            exec: text("exec"),
            events: list("events"),
            handles: list("handles"),
            shader: text("shader"),
            // A parameter is a number, or an object with a "default".
            params: doc
                .get("params")
                .members()
                .filter_map(|(name, value)| {
                    Some((name.to_owned(), value.as_f32().or_else(|| value.get("default").as_f32())?))
                })
                .collect(),
            enabled: doc.get("enabled").as_bool().unwrap_or(true),
        };
        if manifest.id.is_empty() || manifest.id.contains('/') {
            return Err("the id must be a name without slashes".to_owned());
        }
        match kind {
            Kind::Shader if manifest.shader.is_empty() => {
                Err("a shader plugin names its \"shader\" file".to_owned())
            }
            Kind::Renderer if manifest.handles.is_empty() => {
                Err("a renderer says which kinds it \"handles\"".to_owned())
            }
            Kind::Hook | Kind::Service | Kind::Renderer if manifest.exec.is_empty() => {
                Err(format!("a {} plugin needs \"exec\"", kind.name()))
            }
            _ => Ok(manifest),
        }
    }

    /// The program of `exec` with paths relative to the plugin's folder resolved.
    pub fn program(&self) -> PathBuf {
        let beside = std::env::current_exe().ok().and_then(|exe| exe.parent().map(Path::to_owned));
        self.program_beside(beside.as_deref())
    }

    /// The same, told where the daemon's own program is. A bare name is first looked
    /// for there: a plugin's program is installed next to the daemon, and that folder
    /// need not be on the PATH (a package run from its store path is not).
    fn program_beside(&self, beside: Option<&Path>) -> PathBuf {
        let first = self.exec.split_whitespace().next().unwrap_or("");
        if first.starts_with("./") || first.starts_with("../") {
            return self.dir.join(first);
        }
        if !first.contains('/')
            && let Some(sibling) = beside.map(|dir| dir.join(first)).filter(|file| file.is_file())
        {
            return sibling;
        }
        PathBuf::from(first)
    }
}

/// The folders plugins are looked for in, later ones winning over earlier ones:
/// next to the binary, the system's data folders, the user's data folder, the
/// user's config folder, and the ones named on the command line.
pub fn search_dirs(extra: &[PathBuf]) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Ok(exe) = std::env::current_exe()
        && let Some(prefix) = exe.parent().and_then(Path::parent)
    {
        dirs.push(prefix.join("share/wepaper/plugins"));
    }
    let data_dirs =
        std::env::var("XDG_DATA_DIRS").unwrap_or_else(|_| "/usr/local/share:/usr/share".to_owned());
    dirs.extend(data_dirs.split(':').filter(|d| !d.is_empty()).map(|d| Path::new(d).join("wepaper/plugins")));
    dirs.push(super::settings::xdg_dir("XDG_DATA_HOME", ".local/share").join("plugins"));
    dirs.push(super::settings::xdg_dir("XDG_CONFIG_HOME", ".config").join("plugins"));
    dirs.extend(extra.iter().cloned());
    dirs
}

/// Every plugin found in `dirs`. A plugin in a later folder replaces one of the
/// same id from an earlier one; a broken manifest is reported and skipped.
pub fn discover(dirs: &[PathBuf]) -> Vec<Manifest> {
    let mut found: BTreeMap<String, Manifest> = BTreeMap::new();
    for dir in dirs {
        for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let folder = entry.path();
            let Ok(text) = std::fs::read_to_string(folder.join("plugin.json")) else { continue };
            let manifest = wepaper_json::parse(&text)
                .map_err(|e| e.to_string())
                .and_then(|doc| Manifest::parse(&doc, &folder));
            match manifest {
                Ok(manifest) => {
                    found.insert(manifest.id.clone(), manifest);
                }
                Err(why) => log::warn!("{}: {why}", folder.join("plugin.json").display()),
            }
        }
    }
    found.into_values().collect()
}

/// What happened, for hooks.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Happening {
    /// `shown`, `hidden`, `paused`, `resumed`, `started`, `stopping`.
    pub event: &'static str,
    pub output: String,
    pub wallpaper: String,
    pub title: String,
    pub kind: String,
}

impl Happening {
    /// The variables a hook is run with.
    pub fn variables(&self, socket: &Path) -> Vec<(&'static str, String)> {
        vec![
            ("WEPAPER_EVENT", self.event.to_owned()),
            ("WEPAPER_OUTPUT", self.output.clone()),
            ("WEPAPER_WALLPAPER", self.wallpaper.clone()),
            ("WEPAPER_TITLE", self.title.clone()),
            ("WEPAPER_KIND", self.kind.clone()),
            ("WEPAPER_SOCKET", socket.to_string_lossy().into_owned()),
        ]
    }
}

/// A service and when it may be started again.
struct Running {
    child: Option<Child>,
    /// How long to wait before the next start; doubles each time it dies young.
    backoff: Duration,
    retry_at: Instant,
    started: Instant,
}

/// A renderer plugin's process for one output.
pub struct Renderer {
    /// There until the process is seen off.
    child: Option<Child>,
    pub plugin: String,
    /// It stopped reading its input, and that was said once.
    deaf: bool,
    /// What it wrote that is not a whole line yet.
    heard: Vec<u8>,
    /// It said its wallpaper is up.
    ready: bool,
}

impl Renderer {
    /// Sends the process one message. False when it is gone.
    ///
    /// The pipe does not block: a process that stopped reading loses the message
    /// (and is told so in the log once) and never holds the daemon up.
    pub fn send(&mut self, message: &Value) -> bool {
        let Some(pipe) = self.child.as_mut().and_then(|child| child.stdin.as_mut()) else { return false };
        let mut line = message.to_json();
        line.push('\n');
        match pipe.write_all(line.as_bytes()) {
            Ok(()) => true,
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                if !std::mem::replace(&mut self.deaf, true) {
                    log::warn!("plugin {}: it does not read what it is told", self.plugin);
                }
                true
            }
            Err(_) => false,
        }
    }

    /// Whether the process is still there.
    pub fn alive(&mut self) -> bool {
        self.child.as_mut().is_some_and(|child| matches!(child.try_wait(), Ok(None)))
    }

    /// Reads what the process wrote since last asked (its events, a line each), and
    /// says whether it has told that its wallpaper is up: loaded, and in full view.
    /// Asked now and then also after that: a pipe nobody reads fills up, and the
    /// process would wait on it.
    pub fn ready(&mut self) -> bool {
        use std::io::Read;
        let Some(pipe) = self.child.as_mut().and_then(|child| child.stdout.as_mut()) else {
            return self.ready;
        };
        let mut chunk = [0u8; 4096];
        // The pipe does not block: this takes what is there.
        while let Ok(read @ 1..) = pipe.read(&mut chunk) {
            self.heard.extend_from_slice(&chunk[..read]);
        }
        while let Some(end) = self.heard.iter().position(|byte| *byte == b'\n') {
            let line: Vec<u8> = self.heard.drain(..=end).collect();
            let event = std::str::from_utf8(&line).ok().and_then(|text| wepaper_json::parse(text).ok());
            if event.is_some_and(|event| event.get("event").as_str() == Some("ready")) {
                self.ready = true;
            }
        }
        // A process that writes no lines is not kept in memory.
        if self.heard.len() > 1 << 16 {
            self.heard.clear();
        }
        self.ready
    }
}

impl Drop for Renderer {
    fn drop(&mut self) {
        // It leaves on `quit` or when its input closes; if it does neither in half a
        // second, it is made to. Nobody waits for it here: the daemon draws on.
        let _ = self.send(&obj! { "cmd" => "quit" });
        let Some(mut child) = self.child.take() else { return };
        drop(child.stdin.take());
        let _ = std::thread::Builder::new().name("plugin reaper".to_owned()).spawn(move || {
            for _ in 0..20 {
                if !matches!(child.try_wait(), Ok(None)) {
                    return;
                }
                std::thread::sleep(Duration::from_millis(25));
            }
            let _ = child.kill();
            let _ = child.wait();
        });
    }
}

/// The descriptor a renderer plugin finds a device's frames pipe at.
pub const FRAMES_FD: i32 = 3;

/// Renderer mode propagated to renderer plugins so they stay off the GPU in CPU mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct RenderEnv {
    /// True when the daemon runs in Zero-VRAM CPU mode.
    pub cpu: bool,
    /// Configured CPU worker thread cap (`0` = auto).
    pub cpu_threads: u32,
}

/// Resolves the worker thread cap for CPU rendering (`0` = auto).
pub fn effective_cpu_threads(configured: u32) -> u32 {
    if configured > 0 {
        return configured.clamp(1, 16);
    }
    let cores = std::thread::available_parallelism().map_or(4, std::num::NonZeroUsize::get) as u32;
    (cores / 4).clamp(2, 4)
}

/// Finds Mesa's GLVND EGL vendor JSON so software-rendered plugins never open a hardware ICD.
pub fn mesa_egl_vendor_json() -> Option<PathBuf> {
    for dir in [
        "/usr/share/glvnd/egl_vendor.d",
        "/etc/glvnd/egl_vendor.d",
        "/run/opengl-driver/share/glvnd/egl_vendor.d",
    ] {
        let preferred = Path::new(dir).join("50_mesa.json");
        if preferred.is_file() {
            return Some(preferred);
        }
        if let Ok(entries) = std::fs::read_dir(dir) {
            let mut found: Vec<PathBuf> = entries
                .flatten()
                .map(|entry| entry.path())
                .filter(|path| {
                    path.is_file()
                        && path
                            .file_name()
                            .and_then(|name| name.to_str())
                            .is_some_and(|name| name.contains("mesa") && name.ends_with(".json"))
                })
                .collect();
            found.sort();
            if let Some(path) = found.into_iter().next() {
                return Some(path);
            }
        }
    }
    None
}

/// Environment variables propagated to renderer plugins for `env`.
pub fn render_env_vars(env: RenderEnv) -> Vec<(&'static str, String)> {
    let mut vars = vec![("WEPAPER_RENDERER", if env.cpu { "cpu" } else { "gpu" }.to_owned())];
    if env.cpu_threads > 0 {
        vars.push(("WEPAPER_CPU_THREADS", env.cpu_threads.to_string()));
    }
    if !env.cpu {
        return vars;
    }
    let threads = effective_cpu_threads(env.cpu_threads).to_string();
    if env.cpu_threads == 0 {
        vars.push(("WEPAPER_CPU_THREADS", threads.clone()));
    }
    vars.extend([
        // GTK4 UI process: software Cairo surface, never probe Vulkan/GL/dmabuf.
        ("GSK_RENDERER", "cairo".to_owned()),
        ("GDK_DISABLE", "gl,vulkan,dmabuf".to_owned()),
        // WebKitGTK WebProcess + GStreamer: CPU Skia and SHM backing store only.
        ("WEBKIT_DISABLE_DMABUF_RENDERER", "1".to_owned()),
        ("WEBKIT_DISABLE_DMABUF_ATLAS", "1".to_owned()),
        ("WEBKIT_DISABLE_COMPOSITING_MODE", "1".to_owned()),
        ("WEBKIT_SKIA_ENABLE_CPU_RENDERING", "1".to_owned()),
        ("WEBKIT_SKIA_CPU_PAINTING_THREADS", threads.clone()),
        ("WEBKIT_GST_DISABLE_GL_SINK", "1".to_owned()),
        ("WEBKIT_GST_DMABUF_SINK_DISABLED", "1".to_owned()),
        // EGL/GLX/Mesa/Vulkan/CUDA fence if WebGL or media probes GL, GLX, Vulkan, or CUDA.
        ("__GLX_VENDOR_LIBRARY_NAME", "mesa".to_owned()),
        ("LIBGL_ALWAYS_SOFTWARE", "1".to_owned()),
        ("GALLIUM_DRIVER", "llvmpipe".to_owned()),
        ("MESA_LOADER_DRIVER_OVERRIDE", "llvmpipe".to_owned()),
        ("LP_NUM_THREADS", threads),
        ("VK_DRIVER_FILES", "/dev/null".to_owned()),
        ("VK_ICD_FILENAMES", "/dev/null".to_owned()),
        ("CUDA_VISIBLE_DEVICES", String::new()),
    ]);
    if let Some(mesa) = mesa_egl_vendor_json() {
        vars.push(("__EGL_VENDOR_LIBRARY_FILENAMES", mesa.to_string_lossy().into_owned()));
    }
    vars
}

/// The plugins and what of them runs.
pub struct Plugins {
    pub manifests: Vec<Manifest>,
    socket: PathBuf,
    render_env: RenderEnv,
    services: BTreeMap<String, Running>,
    /// Hooks that were started and have not been waited for yet.
    hooks: Vec<Child>,
}

impl Plugins {
    pub fn new(manifests: Vec<Manifest>, socket: PathBuf) -> Self {
        Self {
            manifests,
            socket,
            render_env: RenderEnv::default(),
            services: BTreeMap::new(),
            hooks: Vec::new(),
        }
    }

    /// Sets the renderer mode and CPU thread cap passed to spawned renderer plugins.
    pub fn set_render_env(&mut self, env: RenderEnv) {
        self.render_env = env;
    }

    /// The renderer plugin that draws wallpapers of `kind`.
    pub fn renderer_for(&self, kind: &str) -> Option<&Manifest> {
        self.manifests
            .iter()
            .find(|m| m.kind == Kind::Renderer && m.enabled && m.handles.iter().any(|h| h == kind))
    }

    /// Runs every hook that listens for `happening`. They are not waited for here.
    pub fn announce(&mut self, happening: &Happening) {
        for manifest in self.manifests.iter().filter(|m| m.kind == Kind::Hook && m.enabled) {
            if !manifest.events.is_empty() && !manifest.events.iter().any(|event| event == happening.event) {
                continue;
            }
            let mut command = Command::new("sh");
            command
                .arg("-c")
                .arg(&manifest.exec)
                .current_dir(&manifest.dir)
                .envs(happening.variables(&self.socket));
            command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
            match command.spawn() {
                Ok(child) => self.hooks.push(child),
                Err(error) => log::warn!("hook {}: {error}", manifest.id),
            }
        }
    }

    /// Keeps services running and takes leave of hooks that finished. Call now and then.
    pub fn upkeep(&mut self) {
        self.hooks.retain_mut(|child| matches!(child.try_wait(), Ok(None)));
        let now = Instant::now();
        for manifest in self.manifests.iter().filter(|m| m.kind == Kind::Service) {
            let running = self.services.entry(manifest.id.clone()).or_insert(Running {
                child: None,
                backoff: Duration::from_secs(1),
                retry_at: now,
                started: now,
            });
            if !manifest.enabled {
                if let Some(mut child) = running.child.take() {
                    let _ = child.kill();
                    let _ = child.wait();
                }
                continue;
            }
            if let Some(child) = &mut running.child {
                match child.try_wait() {
                    Ok(None) => continue,
                    _ => {
                        // One that lasted a minute starts over at once; one that keeps dying waits longer each time.
                        running.backoff = if running.started.elapsed() > Duration::from_secs(60) {
                            Duration::from_secs(1)
                        } else {
                            (running.backoff * 2).min(Duration::from_secs(60))
                        };
                        running.retry_at = now + running.backoff;
                        running.child = None;
                        log::warn!(
                            "service {} stopped; next start in {} s",
                            manifest.id,
                            running.backoff.as_secs()
                        );
                    }
                }
            }
            if now < running.retry_at {
                continue;
            }
            let mut command = Command::new("sh");
            command
                .arg("-c")
                .arg(&manifest.exec)
                .current_dir(&manifest.dir)
                .env("WEPAPER_SOCKET", &self.socket)
                .stdin(Stdio::null());
            match command.spawn() {
                Ok(child) => {
                    running.child = Some(child);
                    running.started = now;
                }
                Err(error) => {
                    log::warn!("service {}: {error}", manifest.id);
                    running.retry_at = now + running.backoff;
                }
            }
        }
    }

    /// Whether a service's process is there.
    pub fn running(&self, id: &str) -> bool {
        self.services.get(id).is_some_and(|running| running.child.is_some())
    }

    /// Starts a renderer plugin's process for one output. `frames`, for an output
    /// that is a device, becomes the process's descriptor 3: where it writes its
    /// frames instead of drawing on a surface.
    pub fn render(
        &self,
        manifest: &Manifest,
        arguments: &[String],
        frames: Option<std::os::fd::OwnedFd>,
    ) -> Result<Renderer, String> {
        let mut words = manifest.exec.split_whitespace().skip(1).map(str::to_owned).collect::<Vec<_>>();
        words.extend_from_slice(arguments);
        let mut command = Command::new(manifest.program());
        command
            .args(words)
            .current_dir(&manifest.dir)
            .env("WEPAPER_SOCKET", &self.socket)
            .envs(render_env_vars(self.render_env))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped());
        if self.render_env.cpu {
            command.env_remove("LIBVA_DRIVER_NAME").env_remove("VDPAU_DRIVER");
        }
        if let Some(frames) = &frames {
            use std::os::unix::process::CommandExt;
            let from = frames.as_raw_fd();
            // SAFETY: `dup2` and `fcntl` are async-signal-safe, and `from` stays open
            // until the spawn below has returned.
            unsafe {
                command.pre_exec(move || {
                    // The copy at 3 is the plugin's; a descriptor that is 3 already
                    // only has to stay open in it.
                    let made = if from == FRAMES_FD {
                        libc::fcntl(from, libc::F_SETFD, 0)
                    } else {
                        libc::dup2(from, FRAMES_FD)
                    };
                    if made < 0 {
                        return Err(std::io::Error::last_os_error());
                    }
                    Ok(())
                });
            }
        }
        let child = command
            .spawn()
            .map_err(|e| format!("{} could not be started: {e}", manifest.program().display()))?;
        // Ours is closed now: the frames end when the plugin goes.
        drop(frames);
        for pipe in
            [child.stdin.as_ref().map(AsRawFd::as_raw_fd), child.stdout.as_ref().map(AsRawFd::as_raw_fd)]
                .into_iter()
                .flatten()
        {
            // SAFETY: sets a flag on a descriptor this process owns.
            unsafe {
                let flags = libc::fcntl(pipe, libc::F_GETFL);
                libc::fcntl(pipe, libc::F_SETFL, flags | libc::O_NONBLOCK);
            }
        }
        Ok(Renderer {
            child: Some(child),
            plugin: manifest.id.clone(),
            deaf: false,
            heard: Vec::new(),
            ready: false,
        })
    }
}

impl Drop for Plugins {
    fn drop(&mut self) {
        for running in self.services.values_mut() {
            if let Some(mut child) = running.child.take() {
                let _ = child.kill();
                let _ = child.wait();
            }
        }
        // Hooks get a moment to finish; one that does not is not waited for forever.
        for _ in 0..20 {
            self.hooks.retain_mut(|hook| matches!(hook.try_wait(), Ok(None)));
            if self.hooks.is_empty() {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        for mut hook in self.hooks.drain(..) {
            let _ = hook.kill();
            let _ = hook.wait();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("wepaper-test-plugins-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn manifest(json: &str, dir: &Path) -> Result<Manifest, String> {
        Manifest::parse(&wepaper_json::parse(json).unwrap(), dir)
    }

    #[test]
    fn a_plugins_program_is_found_beside_the_daemon_before_the_path() {
        let dir = temp("beside");
        let bin = dir.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::write(bin.join("wepaper-web"), "").unwrap();
        let json = r#"{ "id": "web", "kind": "renderer", "handles": ["web"], "exec": "wepaper-web --flag" }"#;
        let plugin = manifest(json, &dir).unwrap();
        // Installed next to the daemon: that one, wherever the PATH points.
        assert_eq!(plugin.program_beside(Some(&bin)), bin.join("wepaper-web"));
        // Not there: by its name, for the PATH to find.
        assert_eq!(plugin.program_beside(Some(&dir)), PathBuf::from("wepaper-web"));
        assert_eq!(plugin.program_beside(None), PathBuf::from("wepaper-web"));
        // A path of the plugin's own stays the plugin's.
        let own = manifest(r#"{ "id": "own", "kind": "hook", "exec": "./run.sh" }"#, &dir).unwrap();
        assert_eq!(own.program_beside(Some(&bin)), dir.join("./run.sh"));
    }

    #[test]
    fn manifest_kinds() {
        let dir = Path::new("/plugins/crt");
        let shader = manifest(r#"{"kind": "shader", "shader": "crt.frag", "params": {"strength": 0.5, "curve": {"default": 2, "min": 0, "max": 4}}}"#, dir).unwrap();
        assert_eq!(
            (shader.id.as_str(), shader.kind, shader.enabled),
            ("crt", Kind::Shader, true),
            "the folder's name is the id"
        );
        assert_eq!(shader.params, [("curve".to_owned(), 2.0), ("strength".to_owned(), 0.5)].into());
        let renderer = manifest(r#"{"id": "web", "kind": "renderer", "exec": "wepaper-web --fast", "handles": ["web"], "enabled": false}"#, dir).unwrap();
        assert_eq!(
            (renderer.id.as_str(), renderer.handles.as_slice(), renderer.enabled),
            ("web", &["web".to_owned()][..], false)
        );
        assert_eq!(renderer.program(), PathBuf::from("wepaper-web"), "a bare name is looked up on the PATH");
        let local =
            manifest(r#"{"kind": "hook", "exec": "./notify.sh now", "events": ["shown"]}"#, dir).unwrap();
        assert_eq!(
            local.program(),
            PathBuf::from("/plugins/crt/./notify.sh"),
            "a relative path starts at the plugin's folder"
        );
        assert!(manifest(r#"{"kind": "dance"}"#, dir).unwrap_err().contains("unknown kind"));
        assert!(manifest(r#"{"exec": "x"}"#, dir).unwrap_err().contains("kind"));
        assert!(manifest(r#"{"kind": "shader"}"#, dir).unwrap_err().contains("shader"));
        assert!(manifest(r#"{"kind": "renderer", "exec": "x"}"#, dir).unwrap_err().contains("handles"));
        assert!(manifest(r#"{"kind": "service"}"#, dir).unwrap_err().contains("exec"));
        assert!(manifest(r#"{"kind": "hook", "exec": "x", "id": "a/b"}"#, dir).is_err());
    }

    #[test]
    fn later_folders_win_and_broken_manifests_are_skipped() {
        let (system, user) = (temp("system"), temp("user"));
        for (root, name, body) in [
            (&system, "a", r#"{"kind": "hook", "exec": "true", "name": "system a"}"#),
            (&system, "b", r#"{"kind": "hook", "exec": "true"}"#),
            (&user, "a", r#"{"kind": "hook", "exec": "true", "name": "user a"}"#),
            (&user, "broken", r#"{ not json"#),
            (&user, "nokind", r#"{"exec": "true"}"#),
        ] {
            std::fs::create_dir_all(root.join(name)).unwrap();
            std::fs::write(root.join(name).join("plugin.json"), body).unwrap();
        }
        let found = discover(&[system, user, PathBuf::from("/nonexistent/plugins")]);
        assert_eq!(
            found.iter().map(|m| (m.id.as_str(), m.name.as_str())).collect::<Vec<_>>(),
            [("a", "user a"), ("b", "")]
        );
    }

    #[test]
    fn hook_receives_event_variables() {
        let dir = temp("hook");
        let out = dir.join("out.txt");
        let hook = manifest(&format!(r#"{{"kind": "hook", "events": ["shown"], "exec": "echo $WEPAPER_EVENT $WEPAPER_OUTPUT $WEPAPER_KIND \"$WEPAPER_TITLE\" $WEPAPER_SOCKET > {}"}}"#, out.display()), &dir).unwrap();
        let mut plugins = Plugins::new(vec![hook], PathBuf::from("/run/wepaper.sock"));
        plugins.announce(&Happening { event: "paused", output: "DP-1".into(), ..Happening::default() });
        plugins.announce(&Happening {
            event: "shown",
            output: "DP-1".into(),
            wallpaper: "/w/1".into(),
            title: "A B".into(),
            kind: "scene".into(),
        });
        for _ in 0..200 {
            plugins.upkeep();
            if plugins.hooks.is_empty() {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(
            std::fs::read_to_string(&out).unwrap().trim(),
            "shown DP-1 scene A B /run/wepaper.sock",
            "only the event it listens for ran it"
        );
    }

    #[test]
    fn service_restarts_with_backoff() {
        let dir = temp("service");
        let service = manifest(r#"{"id": "service", "kind": "service", "exec": "exit 1"}"#, &dir).unwrap();
        let mut plugins = Plugins::new(vec![service], PathBuf::from("/run/wepaper.sock"));
        plugins.upkeep();
        std::thread::sleep(Duration::from_millis(150));
        plugins.upkeep();
        let running = &plugins.services["service"];
        assert!(running.child.is_none(), "the process that exited is noticed");
        assert_eq!(running.backoff, Duration::from_secs(2), "it died young: the wait doubles");
        assert!(
            running.retry_at > Instant::now() + Duration::from_secs(1),
            "and it is not started again at once"
        );
        plugins.upkeep();
        assert!(!plugins.running("service"));
    }

    #[test]
    fn cpu_render_env_isolates_gtk_webkit_and_gl() {
        let gpu = render_env_vars(RenderEnv { cpu: false, cpu_threads: 0 });
        assert_eq!(gpu, [("WEPAPER_RENDERER", "gpu".to_owned())]);

        let cpu = render_env_vars(RenderEnv { cpu: true, cpu_threads: 3 });
        let get = |key: &str| cpu.iter().find(|(k, _)| *k == key).map(|(_, v)| v.as_str());
        assert_eq!(get("WEPAPER_RENDERER"), Some("cpu"));
        assert_eq!(get("WEPAPER_CPU_THREADS"), Some("3"));
        assert_eq!(get("GSK_RENDERER"), Some("cairo"));
        assert_eq!(get("GDK_DISABLE"), Some("gl,vulkan,dmabuf"));
        assert_eq!(get("WEBKIT_DISABLE_DMABUF_RENDERER"), Some("1"));
        assert_eq!(get("WEBKIT_DISABLE_DMABUF_ATLAS"), Some("1"));
        assert_eq!(get("WEBKIT_DISABLE_COMPOSITING_MODE"), Some("1"));
        assert_eq!(get("WEBKIT_SKIA_ENABLE_CPU_RENDERING"), Some("1"));
        assert_eq!(get("WEBKIT_SKIA_CPU_PAINTING_THREADS"), Some("3"));
        assert_eq!(get("__GLX_VENDOR_LIBRARY_NAME"), Some("mesa"));
        assert_eq!(get("LIBGL_ALWAYS_SOFTWARE"), Some("1"));
        assert_eq!(get("GALLIUM_DRIVER"), Some("llvmpipe"));
        assert_eq!(get("LP_NUM_THREADS"), Some("3"));
        assert_eq!(get("VK_DRIVER_FILES"), Some("/dev/null"));
        assert_eq!(get("VK_ICD_FILENAMES"), Some("/dev/null"));
        assert_eq!(get("CUDA_VISIBLE_DEVICES"), Some(""));
    }
}
