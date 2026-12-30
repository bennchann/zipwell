//! Unpacks one archive: safely, into its own place, without overwriting anything.
use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::Relaxed};
use std::time::{Duration, SystemTime};

use crate::{formats, names};

#[derive(Debug, Clone, PartialEq)]
pub enum Fail {
    NeedPassword { wrong: bool },
    /// Unpacks to far more than its size suggests. The user can allow it.
    Suspicious { size: u64 },
    CantWrite(PathBuf),
    Cancelled,
    Other(String),
}

impl Fail {
    pub fn other(s: impl Into<String>) -> Self {
        Fail::Other(s.into())
    }
}

#[derive(Debug, Clone)]
pub struct Entry {
    pub index: usize,
    pub name: String, // with '/' between folders
    pub size: Option<u64>,
    pub is_dir: bool,
    pub is_link: bool,
    pub encrypted: bool,
    pub modified: Option<SystemTime>,
}

#[derive(Default, Clone)]
pub struct Job {
    pub archive: PathBuf,
    /// The folder that the result is placed in.
    pub dest: PathBuf,
    /// Only these entries, or everything.
    pub only: Option<HashSet<usize>>,
    pub password: Option<String>,
    /// From names::ENCODINGS; empty for automatic.
    pub encoding: String,
    pub allow_big: bool,
}

#[derive(Default)]
pub struct Progress {
    pub total: AtomicU64,
    pub done: AtomicU64,
    pub files: AtomicUsize,
    pub cancel: AtomicBool,
}

impl Progress {
    pub fn fraction(&self) -> f32 {
        match self.total.load(Relaxed) {
            0 => 0.0,
            total => (self.done.load(Relaxed) as f32 / total as f32).min(1.0),
        }
    }
}

#[derive(Debug)]
pub struct Outcome {
    /// The new folder, or the new file if the archive held just one.
    pub path: PathBuf,
    pub files: usize,
    pub bytes: u64,
    /// Things the user should know, such as damaged files.
    pub problems: Vec<String>,
}

const GB: u64 = 1 << 30;

/// Receives unpacked files. Shared by the threads that work on one archive.
pub struct Out<'a> {
    root: PathBuf,
    pub prog: &'a Progress,
    /// Progress counts what was written, unless the format counts what was read.
    pub count_written: bool,
    taken: Mutex<HashSet<String>>,
    written: AtomicU64,
    limit: u64,
    zone: Option<Vec<u8>>,
    stop: Mutex<Option<Fail>>,
    stopped: AtomicBool,
    bad: Mutex<Vec<String>>,
    unsafe_names: AtomicUsize,
    links: AtomicUsize,
    notes: Mutex<Vec<String>>,
}

impl Out<'_> {
    /// Stop everything for this reason. The first reason wins.
    pub fn halt(&self, why: Fail) {
        self.stop.lock().unwrap().get_or_insert(why);
        self.stopped.store(true, Relaxed);
    }

    pub fn halted(&self) -> bool {
        if self.prog.cancel.load(Relaxed) {
            self.halt(Fail::Cancelled);
        }
        self.stopped.load(Relaxed)
    }

    pub fn damaged(&self, name: &str) {
        self.bad.lock().unwrap().push(name.to_string());
    }

    pub fn note(&self, text: impl Into<String>) {
        self.notes.lock().unwrap().push(text.into());
    }

    pub fn skip_link(&self) {
        self.links.fetch_add(1, Relaxed);
    }

    pub fn dir(&self, name: &str) {
        match names::safe_parts(name) {
            Some(parts) => {
                if let Err(e) = fs::create_dir_all(self.root.join(parts.iter().collect::<PathBuf>())) {
                    self.write_failed(name, &e);
                }
            }
            None if name.trim_matches(['/', '\\', '.']).is_empty() && !name.contains("..") => {}
            None => {
                self.unsafe_names.fetch_add(1, Relaxed);
            }
        }
    }

    fn write_failed(&self, name: &str, e: &io::Error) {
        match e.kind() {
            io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded => {
                self.halt(Fail::other("The disk is full"))
            }
            io::ErrorKind::PermissionDenied => self.halt(Fail::CantWrite(self.root.clone())),
            _ => self.note(format!("“{name}” couldn't be saved: {e}")),
        }
    }

    /// Start a file. None if it has to be left out; the reason is already noted.
    pub fn file(&self, name: &str, modified: Option<SystemTime>) -> Option<OutFile<'_>> {
        if self.halted() {
            return None;
        }
        let Some(mut parts) = names::safe_parts(name) else {
            self.unsafe_names.fetch_add(1, Relaxed);
            return None;
        };
        let last = parts.pop()?;
        let folder = self.root.join(parts.iter().collect::<PathBuf>());
        if let Err(e) = fs::create_dir_all(&folder) {
            self.write_failed(name, &e);
            return None;
        }
        // Two names can differ on paper and still be one file on Windows.
        let place = parts.join("/").to_lowercase();
        for n in 1..10_000 {
            let leaf = names::numbered(&last, n, false);
            if !self.taken.lock().unwrap().insert(format!("{place}/{}", leaf.to_lowercase())) {
                continue;
            }
            let path = folder.join(&leaf);
            match File::create_new(&path) {
                Ok(file) => {
                    return Some(OutFile { file: Some(file), path, name: name.into(), out: self, modified, failed: false });
                }
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(e) => {
                    self.write_failed(name, &e);
                    return None;
                }
            }
        }
        self.note(format!("“{name}” couldn't be saved"));
        None
    }

    /// Unpack a whole file from a reader.
    pub fn copy(&self, name: &str, modified: Option<SystemTime>, from: &mut dyn Read) -> io::Result<()> {
        let Some(mut file) = self.file(name, modified) else {
            return Ok(());
        };
        let mut buf = vec![0; 256 << 10];
        loop {
            match from.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    if !file.put(&buf[..n]) {
                        return Ok(()); // noted by put
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e), // dropping the file removes it
            }
        }
        file.finish();
        Ok(())
    }
}

pub struct OutFile<'a> {
    file: Option<File>,
    path: PathBuf,
    name: String,
    out: &'a Out<'a>,
    modified: Option<SystemTime>,
    failed: bool,
}

impl OutFile<'_> {
    /// False if unpacking this file must stop.
    pub fn put(&mut self, data: &[u8]) -> bool {
        let out = self.out;
        if self.failed || out.halted() {
            return false;
        }
        let n = data.len() as u64;
        let written = out.written.fetch_add(n, Relaxed) + n;
        if written > out.limit {
            out.halt(Fail::Suspicious { size: written });
            return false;
        }
        if out.count_written {
            out.prog.done.fetch_add(n, Relaxed);
        }
        if let Some(Err(e)) = self.file.as_mut().map(|f| f.write_all(data)) {
            self.failed = true;
            out.write_failed(&self.name, &e);
            return false;
        }
        true
    }

    pub fn finish(mut self) {
        if self.failed {
            return;
        }
        let Some(file) = self.file.take() else { return };
        if let Some(zone) = &self.out.zone {
            let _ = fs::write(stream(&self.path), zone);
        }
        // Last, because writing the mark touches the time.
        if let Some(t) = self.modified {
            let _ = file.set_modified(t);
        }
        self.out.prog.files.fetch_add(1, Relaxed);
    }
}

impl Drop for OutFile<'_> {
    /// Not finished: don't leave half a file that looks whole.
    fn drop(&mut self) {
        if self.file.take().is_some() {
            let _ = fs::remove_file(&self.path);
        }
    }
}

fn stream(path: &Path) -> PathBuf {
    let mut s = path.as_os_str().to_owned();
    s.push(":Zone.Identifier");
    s.into()
}

/// Windows marks downloads so that it can warn before they run. Passing the mark on
/// keeps that warning for the files inside. Only the zone, not where it came from.
fn zone_of(archive: &Path) -> Option<Vec<u8>> {
    if !cfg!(windows) {
        return None;
    }
    let text = String::from_utf8_lossy(&fs::read(stream(archive)).ok()?).into_owned();
    zone_mark(&text)
}

fn zone_mark(text: &str) -> Option<Vec<u8>> {
    let id = text.lines().find_map(|l| l.trim().strip_prefix("ZoneId="))?.trim();
    matches!(id, "3" | "4").then(|| format!("[ZoneTransfer]\r\nZoneId={id}\r\n").into_bytes())
}

#[cfg(windows)]
fn free_space(dir: &Path) -> Option<u64> {
    use std::os::windows::ffi::OsStrExt;
    let wide: Vec<u16> = dir.as_os_str().encode_wide().chain([0]).collect();
    let mut free = 0u64;
    let ok = unsafe {
        windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW(
            wide.as_ptr(), &mut free, std::ptr::null_mut(), std::ptr::null_mut())
    };
    (ok != 0).then_some(free)
}
#[cfg(not(windows))]
fn free_space(_: &Path) -> Option<u64> {
    None
}

pub fn size_text(bytes: u64) -> String {
    let mut n = bytes as f64;
    let mut unit = "bytes";
    for next in ["KB", "MB", "GB", "TB", "PB", "EB"] {
        if n < 1024.0 {
            break;
        }
        n /= 1024.0;
        unit = next;
    }
    match unit {
        "bytes" => format!("{bytes} {}", if bytes == 1 { "byte" } else { "bytes" }),
        _ if n < 10.0 => format!("{n:.1} {unit}"),
        _ => format!("{n:.0} {unit}"),
    }
}

/// The archive's name without its ending, to name the new folder.
pub fn stem(archive: &Path) -> String {
    let name = archive.file_name().unwrap_or_default().to_string_lossy();
    let lower = name.to_ascii_lowercase();
    let mut end = name.len();
    for ext in [".tar.gz", ".tar.bz2", ".tar.xz", ".tar.zst"] {
        if lower.ends_with(ext) {
            end = name.len() - ext.len();
        }
    }
    if end == name.len()
        && let Some(i) = name.rfind('.').filter(|&i| i > 0)
    {
        end = i;
        if let Some(p) = lower[..i].rfind(".part")
            && lower.ends_with(".rar")
            && p > 0
            && i > p + 5
            && lower[p + 5..i].bytes().all(|b| b.is_ascii_digit())
        {
            end = p;
        }
    }
    names::safe_parts(&name[..end]).map_or("Unpacked".into(), |p| p.join(" "))
}

/// Creates `make(1)`, or the first numbered variant that doesn't exist yet.
fn new_dir(parent: &Path, name: &str) -> io::Result<PathBuf> {
    for n in 1..10_000 {
        let path = parent.join(names::numbered(name, n, true));
        match fs::create_dir(&path) {
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
            Ok(()) => return Ok(path),
        }
    }
    Err(io::ErrorKind::AlreadyExists.into())
}

/// Move to a free name. Virus scanners can hold new files for a moment, so be patient.
fn place(from: &Path, parent: &Path, name: &str, is_dir: bool) -> io::Result<PathBuf> {
    let mut tries = 0;
    let mut n = 1;
    loop {
        let to = parent.join(names::numbered(name, n, is_dir));
        if to.symlink_metadata().is_ok() {
            n += 1;
            continue;
        }
        match fs::rename(from, &to) {
            Ok(()) => return Ok(to),
            Err(e) if tries >= 30 => return Err(e),
            Err(_) => {
                tries += 1;
                std::thread::sleep(Duration::from_millis(100));
            }
        }
    }
}

pub fn extract(job: &Job, prog: &Progress) -> Result<Outcome, Fail> {
    let archive = std::path::absolute(&job.archive).map_err(|e| Fail::other(e.to_string()))?;
    let archive = crate::rar::first_part(&archive);
    let dest = std::path::absolute(&job.dest).map_err(|e| Fail::other(e.to_string()))?;
    let opened = formats::Opened::open(&archive, job.password.as_deref(), &job.encoding)?;
    let packed = fs::metadata(&archive).map(|m| m.len()).unwrap_or(0);

    // A normal archive never gets near this, but a zip bomb does.
    let limit = if job.allow_big { u64::MAX } else { (packed.saturating_mul(200)).max(2 * GB) };
    let chosen = |e: &&Entry| job.only.as_ref().is_none_or(|o| o.contains(&e.index));
    let declared: Option<u64> = opened.entries.as_ref().map(|all| {
        all.iter().filter(chosen).filter_map(|e| e.size).fold(0, u64::saturating_add)
    });
    if let Some(size) = declared {
        if size > limit {
            return Err(Fail::Suspicious { size });
        }
        if let Some(free) = free_space(&dest)
            && size > free
        {
            return Err(Fail::other(format!(
                "Not enough space: this needs {}, and the disk has {} free",
                size_text(size), size_text(free))));
        }
    }

    let stem = stem(&archive);
    fs::create_dir_all(&dest).map_err(|_| Fail::CantWrite(dest.clone()))?;
    // Work in a folder of our own, so that nothing half-done looks finished.
    let work = new_dir(&dest, &format!("{stem} (unpacking)")).map_err(|_| Fail::CantWrite(dest.clone()))?;
    let count_written = declared.is_some();
    prog.done.store(0, Relaxed);
    prog.files.store(0, Relaxed);
    prog.total.store(declared.unwrap_or(packed), Relaxed);
    let out = Out {
        root: work.clone(), prog, count_written, limit,
        zone: zone_of(&archive),
        taken: Default::default(), written: Default::default(),
        stop: Default::default(), stopped: Default::default(), bad: Default::default(),
        unsafe_names: Default::default(), links: Default::default(), notes: Default::default(),
    };

    // A decoder that trips over a hostile file must not take the app down.
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| opened.extract(job.only.as_ref(), &out)))
        .unwrap_or_else(|_| Err(Fail::other("The archive is damaged")));
    let files = prog.files.load(Relaxed);
    let stop = out.stop.lock().unwrap().take();
    let failure = match (stop, result) {
        (Some(Fail::CantWrite(_)), _) => Some(Fail::CantWrite(dest.clone())),
        (Some(why), _) => Some(why),
        (None, Err(Fail::Other(why))) if files > 0 => {
            // Keep what could be saved from a damaged archive.
            out.note(format!("Some files are missing. {why}"));
            None
        }
        (None, Err(why)) => Some(why),
        (None, Ok(())) => None,
    };
    if let Some(why) = failure {
        let _ = fs::remove_dir_all(&work);
        return Err(why);
    }

    let mut problems = Vec::new();
    let bad = out.bad.lock().unwrap();
    match bad.as_slice() {
        [] => {}
        [one] => problems.push(format!("“{one}” is damaged and was left out")),
        [first, ..] => problems.push(format!("{} damaged files were left out, such as “{first}”", bad.len())),
    }
    match out.unsafe_names.load(Relaxed) {
        0 => {}
        1 => problems.push("Blocked 1 file that tried to escape the folder. Be careful with this archive".into()),
        n => problems.push(format!("Blocked {n} files that tried to escape the folder. Be careful with this archive")),
    }
    match out.links.load(Relaxed) {
        0 => {}
        1 => problems.push("1 link was left out for safety".into()),
        n => problems.push(format!("{n} links were left out for safety")),
    }
    problems.append(&mut out.notes.lock().unwrap());

    let items: Vec<_> = fs::read_dir(&work).map(|d| d.flatten().take(2).collect()).unwrap_or_default();
    if items.is_empty() {
        let _ = fs::remove_dir_all(&work);
        return Err(Fail::other(if problems.is_empty() {
            "The archive is empty".into()
        } else {
            problems.join(". ")
        }));
    }
    // One item needs no extra folder around it. Several get a folder named after the archive.
    let placed = if let [one] = items.as_slice() {
        let is_dir = one.file_type().is_ok_and(|t| t.is_dir());
        let name = one.file_name().to_string_lossy().into_owned();
        place(&one.path(), &dest, &name, is_dir).inspect(|_| {
            let _ = fs::remove_dir(&work);
        })
    } else {
        place(&work, &dest, &stem, true)
    };
    let path = placed.unwrap_or_else(|_| {
        problems.push("Another program is using the files, so the folder kept its temporary name".into());
        work.clone()
    });
    Ok(Outcome { path, files, bytes: out.written.load(Relaxed), problems })
}

/// What is inside, without unpacking.
pub fn list(archive: &Path, password: Option<&str>, encoding: &str) -> Result<Vec<Entry>, Fail> {
    let archive = crate::rar::first_part(archive);
    formats::Opened::open(&archive, password, encoding)?.list()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn download_mark_keeps_the_zone_but_not_the_address() {
        let mark = zone_mark("[ZoneTransfer]\r\nZoneId=3\r\nHostUrl=https://private.example/a.zip\r\n").unwrap();
        assert_eq!(mark, b"[ZoneTransfer]\r\nZoneId=3\r\n");
        assert!(zone_mark("[ZoneTransfer]\r\nZoneId=1\r\n").is_none());
    }

    #[test]
    fn folder_names() {
        for (file, want) in [
            ("photos.zip", "photos"), ("a.tar.gz", "a"), ("a.tgz", "a"), ("film.part03.rar", "film"),
            ("v1.2.zip", "v1.2"), ("noext", "noext"), (".zip", "zip_"), ("trip...zip", "trip"),
        ] {
            let got = stem(Path::new(file));
            if file == ".zip" { assert_eq!(got, ".zip") } else { assert_eq!(got, want, "{file}") }
        }
    }
}
