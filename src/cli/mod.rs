//! The command line: the daemon's client and the offline tools.

pub mod client;
pub mod render;
pub mod tools;

use std::path::PathBuf;

/// What a failed command says before the process exits with status 1.
pub type Failure = String;

/// The value of the option that was just read, as text.
pub fn value(args: &mut lexopt::Parser) -> Result<String, Failure> {
    args.value().map(|value| value.to_string_lossy().into_owned()).map_err(|e| e.to_string())
}

/// A `WIDTHxHEIGHT` argument.
pub fn parse_size(text: &str) -> Result<(u32, u32), Failure> {
    let size = text.split_once(['x', 'X']).and_then(|(w, h)| Some((w.parse().ok()?, h.parse().ok()?)));
    size.filter(|&(w, h): &(u32, u32)| w > 0 && h > 0 && w <= 16384 && h <= 16384)
        .ok_or_else(|| format!("'{text}' is not a size like 1920x1080"))
}

/// A `name=value` argument; the value is JSON when it parses as JSON, text otherwise.
pub fn parse_property(text: &str) -> Result<(String, wepaper_json::Value), Failure> {
    let (name, value) = text.split_once('=').ok_or_else(|| format!("'{text}' is not name=value"))?;
    Ok((name.to_owned(), wepaper_json::parse(value).unwrap_or_else(|_| wepaper_json::Value::from(value))))
}

/// Where wepaper keeps what it can rebuild: `$XDG_CACHE_HOME/wepaper`.
pub fn cache_dir() -> PathBuf {
    std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .unwrap_or_else(|| PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".cache"))
        .join("wepaper")
}

/// Finds Mesa's GLVND EGL vendor manifest (e.g. `/usr/share/glvnd/egl_vendor.d/50_mesa.json`)
/// so CPU mode can prevent GLVND from loading hardware GPU ICDs.
pub fn find_mesa_egl_vendor() -> Option<PathBuf> {
    let mut dirs = vec![
        PathBuf::from("/usr/share/glvnd/egl_vendor.d"),
        PathBuf::from("/etc/glvnd/egl_vendor.d"),
        PathBuf::from("/run/opengl-driver/share/glvnd/egl_vendor.d"),
    ];
    if let Some(xdg) = std::env::var_os("XDG_DATA_DIRS") {
        for part in std::env::split_paths(&xdg) {
            let candidate = part.join("glvnd/egl_vendor.d");
            if !dirs.contains(&candidate) {
                dirs.push(candidate);
            }
        }
    }
    find_mesa_egl_vendor_in(&dirs)
}

fn find_mesa_egl_vendor_in(dirs: &[PathBuf]) -> Option<PathBuf> {
    for dir in dirs {
        let Ok(entries) = std::fs::read_dir(dir) else { continue };
        let mut files: Vec<PathBuf> = entries
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| path.extension().is_some_and(|ext| ext == "json"))
            .collect();
        files.sort();
        if let Some(found) = files.iter().find(|path| {
            path.file_name().is_some_and(|name| name.to_string_lossy().to_ascii_lowercase().contains("mesa"))
        }) {
            return Some(found.clone());
        }
        if let Some(found) = files
            .iter()
            .find(|path| std::fs::read_to_string(path).is_ok_and(|text| text.contains("libEGL_mesa")))
        {
            return Some(found.clone());
        }
    }
    None
}

/// Configures process environment variables for Zero-VRAM Mesa `llvmpipe` software GL.
///
/// # Safety
/// Must be called while the process is strictly single-threaded (before spawning any thread
/// or loading `libEGL.so.1`).
pub unsafe fn prepare_software_gl_env(gl_threads: u32) -> Option<PathBuf> {
    let vendor = find_mesa_egl_vendor();
    let threads = gl_threads.clamp(1, 16).to_string();
    // SAFETY: caller guarantees the process is single-threaded.
    unsafe {
        if let Some(path) = &vendor {
            std::env::set_var("__EGL_VENDOR_LIBRARY_FILENAMES", path);
        }
        std::env::set_var("__GLX_VENDOR_LIBRARY_NAME", "mesa");
        std::env::set_var("LIBGL_ALWAYS_SOFTWARE", "1");
        std::env::set_var("GALLIUM_DRIVER", "llvmpipe");
        std::env::set_var("MESA_LOADER_DRIVER_OVERRIDE", "llvmpipe");
        std::env::set_var("EGL_PLATFORM", "surfaceless");
        std::env::set_var("LP_NUM_THREADS", &threads);
        std::env::set_var("VK_DRIVER_FILES", "/dev/null");
        std::env::set_var("VK_ICD_FILENAMES", "/dev/null");
        std::env::set_var("CUDA_VISIBLE_DEVICES", "");
        std::env::remove_var("LIBVA_DRIVER_NAME");
        std::env::remove_var("VDPAU_DRIVER");
    }
    vendor
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_and_properties_parse() {
        assert_eq!(parse_size("1920x1080"), Ok((1920, 1080)));
        assert!(parse_size("1920").is_err() && parse_size("0x5").is_err() && parse_size("axb").is_err());
        assert_eq!(parse_property("speed=2").unwrap(), ("speed".to_owned(), wepaper_json::Value::from(2)));
        assert_eq!(parse_property("on=true").unwrap().1, wepaper_json::Value::from(true));
        assert_eq!(parse_property("name=hello world").unwrap().1, wepaper_json::Value::from("hello world"));
        assert_eq!(parse_property("tint=1 0.5 0").unwrap().1, wepaper_json::Value::from("1 0.5 0"));
        assert!(parse_property("novalue").is_err());
    }

    #[test]
    fn finds_mesa_vendor_manifest_by_name_or_contents() {
        let dir = std::env::temp_dir().join(format!("wepaper-test-egl-vendor-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("10_other.json"), r#"{"ICD":{"library_path":"libEGL_other.so.0"}}"#).unwrap();
        assert_eq!(find_mesa_egl_vendor_in(std::slice::from_ref(&dir)), None);

        std::fs::write(dir.join("60_custom.json"), r#"{"ICD":{"library_path":"libEGL_mesa.so.0"}}"#).unwrap();
        assert_eq!(find_mesa_egl_vendor_in(std::slice::from_ref(&dir)), Some(dir.join("60_custom.json")));

        std::fs::write(dir.join("50_mesa.json"), r#"{"ICD":{"library_path":"libEGL_mesa.so.0"}}"#).unwrap();
        assert_eq!(find_mesa_egl_vendor_in(std::slice::from_ref(&dir)), Some(dir.join("50_mesa.json")));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
