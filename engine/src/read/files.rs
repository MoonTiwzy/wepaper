//! The layered filesystem.

use std::collections::HashMap;
use std::fs::File;
use std::io;
use std::os::unix::fs::FileExt;
use std::path::{Path, PathBuf};

use super::{Archive, FNV_SEED, fnv, normalize};

/// An open file in a [`Files`] tree supporting random-access reads without reading the
/// entire file into memory.
pub struct FileHandle<'a> {
    source: FileSource<'a>,
    length: u64,
}

enum FileSource<'a> {
    Disk(File),
    Archive { file: &'a File, base: u64 },
    Memory(&'a [u8]),
}

impl FileHandle<'_> {
    /// Total length of the file in bytes.
    pub fn len(&self) -> u64 {
        self.length
    }

    /// Whether the file has zero length.
    pub fn is_empty(&self) -> bool {
        self.length == 0
    }

    /// Reads `dst.len()` bytes starting at `offset`.
    pub fn read_into(&self, offset: u64, dst: &mut [u8]) -> io::Result<()> {
        let Some(end) = offset.checked_add(dst.len() as u64) else {
            return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "offset overflow"));
        };
        if end > self.length {
            return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "read past end of file"));
        }
        if dst.is_empty() {
            return Ok(());
        }
        match &self.source {
            FileSource::Disk(file) => file.read_exact_at(dst, offset),
            FileSource::Archive { file, base } => file.read_exact_at(dst, base + offset),
            FileSource::Memory(bytes) => {
                dst.copy_from_slice(&bytes[offset as usize..end as usize]);
                Ok(())
            }
        }
    }

    /// Reads `length` bytes starting at `offset` into a newly allocated buffer.
    pub fn read_range(&self, offset: u64, length: usize) -> io::Result<Vec<u8>> {
        let Some(end) = offset.checked_add(length as u64) else {
            return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "offset overflow"));
        };
        if end > self.length {
            return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "read past end of file"));
        }
        let mut buf = vec![0; length];
        self.read_into(offset, &mut buf)?;
        Ok(buf)
    }
}

enum Layer {
    Dir(PathBuf),
    Archive(Archive),
    Memory(HashMap<String, Vec<u8>>),
}

/// Where a lookup found its file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Located {
    /// The file's identity for caches: the same for every spelling of its path,
    /// different for the same path in another layer.
    pub key: u64,
    /// The file itself, when it is a plain file on disk and not inside an archive.
    pub disk: Option<PathBuf>,
}

/// Folders, archives and generated files stacked into one tree.
///
/// What was mounted last is looked in first, so a wallpaper's own files shadow the
/// stock assets under them. Paths are compared without regard to case or the kind
/// of slash, as wallpapers written on Windows expect.
#[derive(Default)]
pub struct Files {
    layers: Vec<Layer>,
}

impl Files {
    /// An empty tree.
    pub fn new() -> Self {
        Self::default()
    }

    /// Puts a folder on top.
    pub fn mount_dir(&mut self, dir: PathBuf) {
        self.layers.push(Layer::Dir(dir));
    }

    /// Puts an archive on top.
    pub fn mount_archive(&mut self, archive: Archive) {
        self.layers.push(Layer::Archive(archive));
    }

    /// Puts files that exist only in memory on top.
    pub fn mount_memory(&mut self, files: impl IntoIterator<Item = (String, Vec<u8>)>) {
        self.layers
            .push(Layer::Memory(files.into_iter().map(|(name, data)| (normalize(&name).1, data)).collect()));
    }

    /// The contents of `path` from the topmost layer that has it.
    pub fn read(&self, path: &str) -> io::Result<Vec<u8>> {
        let (clean, key) = normalize(path);
        for layer in self.layers.iter().rev() {
            match layer {
                Layer::Dir(root) => {
                    if let Some(found) = find_in_dir(root, &clean) {
                        return std::fs::read(found);
                    }
                }
                Layer::Archive(archive) => {
                    if let Some(result) = archive.read(&key) {
                        return result;
                    }
                }
                Layer::Memory(files) => {
                    if let Some(data) = files.get(&key) {
                        return Ok(data.clone());
                    }
                }
            }
        }
        Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!("no such file in the wallpaper or the assets: {clean}"),
        ))
    }

    /// Opens `path` from the topmost layer that has it for random-access reads.
    pub fn open(&self, path: &str) -> io::Result<FileHandle<'_>> {
        let (clean, key) = normalize(path);
        for layer in self.layers.iter().rev() {
            match layer {
                Layer::Dir(root) => {
                    if let Some(found) = find_in_dir(root, &clean) {
                        let file = File::open(found)?;
                        let length = file.metadata()?.len();
                        return Ok(FileHandle { source: FileSource::Disk(file), length });
                    }
                }
                Layer::Archive(archive) => {
                    if let Some((file, base, length)) = archive.entry_file(&key) {
                        return Ok(FileHandle { source: FileSource::Archive { file, base }, length });
                    }
                }
                Layer::Memory(files) => {
                    if let Some(data) = files.get(&key) {
                        return Ok(FileHandle {
                            source: FileSource::Memory(data.as_slice()),
                            length: data.len() as u64,
                        });
                    }
                }
            }
        }
        Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!("no such file in the wallpaper or the assets: {clean}"),
        ))
    }

    /// Reads `length` bytes of `path` starting at `offset` without loading the whole file.
    pub fn read_at(&self, path: &str, offset: u64, length: usize) -> io::Result<Vec<u8>> {
        self.open(path)?.read_range(offset, length)
    }

    /// The contents of `path` as text, without a byte order mark.
    pub fn read_text(&self, path: &str) -> io::Result<String> {
        let bytes = self.read(path)?;
        match String::from_utf8(bytes) {
            Ok(mut text) => {
                if text.starts_with('\u{feff}') {
                    text.drain(..'\u{feff}'.len_utf8());
                }
                Ok(text)
            }
            Err(err) => {
                let bytes = err.into_bytes();
                let text = String::from_utf8_lossy(&bytes);
                Ok(text.strip_prefix('\u{feff}').unwrap_or(&text).to_owned())
            }
        }
    }

    /// Whether any layer has `path`.
    pub fn exists(&self, path: &str) -> bool {
        self.locate(path).is_some()
    }

    /// Which file a lookup of `path` lands on.
    pub fn locate(&self, path: &str) -> Option<Located> {
        let (clean, key) = normalize(path);
        for (depth, layer) in self.layers.iter().enumerate().rev() {
            match layer {
                Layer::Dir(root) => {
                    if let Some(found) = find_in_dir(root, &clean) {
                        let seed = fnv(FNV_SEED, root.to_string_lossy().as_bytes());
                        return Some(Located { key: fnv(seed, key.as_bytes()), disk: Some(found) });
                    }
                }
                Layer::Archive(archive) => {
                    if archive.contains(&key) {
                        return Some(Located { key: fnv(archive.key(), key.as_bytes()), disk: None });
                    }
                }
                Layer::Memory(files) => {
                    if files.contains_key(&key) {
                        let seed = fnv(FNV_SEED, &(depth as u64).to_le_bytes());
                        return Some(Located { key: fnv(seed, key.as_bytes()), disk: None });
                    }
                }
            }
        }
        None
    }
}

/// `relative` under `root`, whatever case its parts are written in on disk.
fn find_in_dir(root: &Path, relative: &str) -> Option<PathBuf> {
    let direct = root.join(relative);
    if direct.is_file() {
        return Some(direct);
    }
    let mut current = root.to_owned();
    for part in relative.split('/') {
        let exact = current.join(part);
        if exact.exists() {
            current = exact;
            continue;
        }
        let wanted = part.to_lowercase();
        let entry = std::fs::read_dir(&current)
            .ok()?
            .flatten()
            .find(|e| e.file_name().to_string_lossy().to_lowercase() == wanted)?;
        current = entry.path();
    }
    current.is_file().then_some(current)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn read_text_strips_bom_and_handles_invalid_utf8() {
        let mut files = Files::new();
        files.mount_memory([
            ("plain.txt".to_owned(), b"hello".to_vec()),
            ("bom.txt".to_owned(), b"\xef\xbb\xbfworld".to_vec()),
            ("lossy.txt".to_owned(), b"\xef\xbb\xbfok\xff!".to_vec()),
        ]);
        assert_eq!(files.read_text("plain.txt").unwrap(), "hello");
        assert_eq!(files.read_text("bom.txt").unwrap(), "world");
        assert_eq!(files.read_text("lossy.txt").unwrap(), "ok\u{fffd}!");
    }

    #[test]
    fn open_and_read_at_slice_without_reading_full_file() {
        let mut files = Files::new();
        files.mount_memory([("blob.bin".to_owned(), (0u8..64).collect())]);
        let handle = files.open("BLOB.BIN").unwrap();
        assert_eq!(handle.len(), 64);
        assert_eq!(files.read_at("blob.bin", 10, 4).unwrap(), vec![10, 11, 12, 13]);
        assert!(files.read_at("blob.bin", 62, 4).is_err());
    }
}
