//! Reads each archive format and feeds the files to the engine.
use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{self, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::time::{Duration, SystemTime};

use encoding_rs::Encoding;
use sevenz_rust2 as sevenz;
use zip::ZipArchive;
use zip::read::ZipReadOptions;
use zip::result::ZipError;

use crate::engine::{Entry, Fail, Out, Progress};
use crate::names;
use crate::rar::{Rar, RarError};

const DAMAGED: &str = "The archive is damaged or incomplete";

type Zip = ZipArchive<BufReader<File>>;

enum Kind {
    Zip(Box<Zip>),
    /// The end of the file, with its table of contents, is missing.
    BrokenZip,
    Rar,
    SevenZip(Box<sevenz::ArchiveReader<BufReader<File>>>),
    Tar(Packing),
    Single(Packing),
}

#[derive(Clone, Copy, PartialEq)]
enum Packing { None, Gz, Bz2, Xz, Zst }

pub struct Opened {
    path: PathBuf,
    password: Option<String>,
    kind: Kind,
    /// Known up front for formats with a table of contents.
    pub entries: Option<Vec<Entry>>,
}

struct Counting<'a, R>(R, Option<&'a Progress>);
impl<R: Read> Read for Counting<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.0.read(buf)?;
        if let Some(p) = self.1 {
            p.done.fetch_add(n as u64, Relaxed);
        }
        Ok(n)
    }
}

fn unpacked<'a>(path: &Path, packing: Packing, prog: Option<&'a Progress>) -> io::Result<Box<dyn Read + 'a>> {
    let file = BufReader::with_capacity(256 << 10, Counting(File::open(path)?, prog));
    Ok(match packing {
        Packing::None => Box::new(file),
        Packing::Gz => Box::new(flate2::bufread::MultiGzDecoder::new(file)),
        Packing::Bz2 => Box::new(bzip2::bufread::MultiBzDecoder::new(file)),
        Packing::Xz => Box::new(lzma_rust2::XzReader::new(file, true)),
        Packing::Zst => Box::new(zstd::stream::read::Decoder::with_buffer(file)?),
    })
}

fn is_tar(block: &[u8]) -> bool {
    block.len() >= 262 && &block[257..262] == b"ustar"
}

fn read_start(from: &mut dyn Read) -> Vec<u8> {
    let mut start = Vec::new();
    let _ = from.take(512).read_to_end(&mut start);
    start
}

fn unix_time(secs: u64) -> Option<SystemTime> {
    SystemTime::UNIX_EPOCH.checked_add(Duration::from_secs(secs)).filter(|_| secs > 0)
}

/// Windows time: tenths of microseconds since 1601.
fn file_time(ticks: u64) -> Option<SystemTime> {
    let ticks = ticks.checked_sub(116_444_736_000_000_000)?;
    SystemTime::UNIX_EPOCH.checked_add(Duration::from_nanos(ticks.checked_mul(100)?))
}

fn zip_time(f: &zip::read::ZipFile<'_, impl Read>) -> Option<SystemTime> {
    // Some zips also hold an exact time. The basic one is the maker's local time.
    for field in f.extra_data_fields() {
        if let zip::ExtraField::ExtendedTimestamp(t) = field
            && let Some(secs) = t.mod_time()
        {
            return unix_time(secs as u64);
        }
    }
    let t = f.last_modified()?;
    let day = chrono::NaiveDate::from_ymd_opt(t.year() as i32, t.month() as u32, t.day() as u32)?;
    let time = day.and_hms_opt(t.hour() as u32, t.minute() as u32, t.second() as u32)?;
    time.and_local_timezone(chrono::Local).earliest().map(SystemTime::from)
}

fn zip_fail(e: ZipError) -> Fail {
    match e {
        ZipError::InvalidPassword => Fail::NeedPassword { wrong: true },
        ZipError::UnsupportedArchive(m) if m.to_lowercase().contains("password") => {
            Fail::NeedPassword { wrong: false }
        }
        ZipError::CompressionMethodNotSupported(n) => {
            Fail::other(format!("It uses a compression method that isn't supported ({n})"))
        }
        ZipError::UnsupportedArchive(m) => Fail::other(format!("This kind of zip isn't supported: {m}")),
        _ => Fail::other(DAMAGED),
    }
}

fn rar_fail(e: RarError, had_password: bool) -> Fail {
    match e {
        RarError::NeedPassword => Fail::NeedPassword { wrong: had_password },
        RarError::MissingPart(name) => Fail::other(format!(
            "This archive is split into parts, and “{name}” is missing. Put all parts in one folder and try again")),
        RarError::Stopped => Fail::Cancelled,
        RarError::Damaged => Fail::other(DAMAGED),
        RarError::Other(m) => Fail::Other(m),
    }
}

fn seven_fail(e: sevenz::Error, had_password: bool) -> Fail {
    use sevenz::Error::*;
    match e {
        PasswordRequired => Fail::NeedPassword { wrong: false },
        MaybeBadPassword(_) => Fail::NeedPassword { wrong: had_password },
        UnsupportedCompressionMethod(m) => {
            Fail::other(format!("It uses a compression method that isn't supported ({m})"))
        }
        _ => Fail::other(DAMAGED),
    }
}

impl Opened {
    pub fn open(path: &Path, password: Option<&str>, encoding: &str) -> Result<Self, Fail> {
        let password = password.filter(|p| !p.is_empty());
        let mut file = File::open(path).map_err(|e| match e.kind() {
            io::ErrorKind::NotFound => Fail::other("The file isn't there any more"),
            _ => Fail::other(format!("The file can't be opened: {e}")),
        })?;
        if file.metadata().is_ok_and(|m| m.is_dir()) {
            return Err(Fail::other("This is a folder, not an archive"));
        }
        let start = read_start(&mut file);
        let _ = file.seek(SeekFrom::Start(0));
        // Go by what the file is, not by what it is called.
        let packing = match start.as_slice() {
            [] => return Err(Fail::other("The file is empty")),
            [b'P', b'K', 3 | 5 | 7, ..] | [b'M', b'Z', ..] => {
                match ZipArchive::new(BufReader::with_capacity(64 << 10, file)) {
                    Ok(zip) => return Self::zip(path, password, encoding, zip),
                    Err(_) if start.starts_with(b"PK\x03\x04") => {
                        return Ok(Self::new(path, password, Kind::BrokenZip, None));
                    }
                    Err(_) if start[0] == b'M' => {
                        return Err(Fail::other("This is a program, not an archive"));
                    }
                    Err(e) => return Err(zip_fail(e)),
                }
            }
            [b'R', b'a', b'r', b'!', 0x1a, 7, ..] => return Self::rar(path, password),
            [b'7', b'z', 0xbc, 0xaf, 0x27, 0x1c, ..] => return Self::seven(path, password, file),
            [0x1f, 0x8b, ..] => Packing::Gz,
            [b'B', b'Z', b'h', ..] => Packing::Bz2,
            [0xfd, b'7', b'z', b'X', b'Z', 0, ..] => Packing::Xz,
            [0x28, 0xb5, 0x2f, 0xfd, ..] => Packing::Zst,
            s if is_tar(s) => Packing::None,
            _ => return Err(Fail::other("This isn't an archive that Zipwell can open")),
        };
        let first = unpacked(path, packing, None).map(|mut r| read_start(&mut r));
        let kind = match first {
            Ok(s) if is_tar(&s) => Kind::Tar(packing),
            Ok(_) => Kind::Single(packing),
            Err(_) => return Err(Fail::other(DAMAGED)),
        };
        Ok(Self::new(path, password, kind, None))
    }

    fn new(path: &Path, password: Option<&str>, kind: Kind, entries: Option<Vec<Entry>>) -> Self {
        Opened { path: path.into(), password: password.map(Into::into), kind, entries }
    }

    fn zip(path: &Path, password: Option<&str>, encoding: &str, mut zip: Zip) -> Result<Self, Fail> {
        let raw: Vec<Vec<u8>> = zip.file_names_raw().map(<[u8]>::to_vec).collect();
        let forced = Encoding::for_label(encoding.as_bytes());
        let guessed = names::guess(raw.iter().map(Vec::as_slice));
        let mut entries = Vec::with_capacity(zip.len());
        for i in 0..zip.len() {
            let f = zip.by_index_raw(i).map_err(zip_fail)?;
            let bytes = f.name_raw();
            let utf8 = std::str::from_utf8(bytes).ok();
            let name = match (forced, guessed, utf8) {
                (_, _, Some(s)) if s.is_ascii() => s.to_string(),
                (Some(enc), ..) => enc.decode_without_bom_handling(bytes).0.into_owned(),
                (None, _, Some(s)) => s.to_string(),
                (None, Some(enc), None) => enc.decode_without_bom_handling(bytes).0.into_owned(),
                (None, None, None) => f.name().map(|n| n.into_owned())
                    .unwrap_or_else(|_| String::from_utf8_lossy(bytes).into_owned()),
            };
            entries.push(Entry {
                index: i,
                is_dir: f.is_dir() || name.ends_with(['/', '\\']),
                is_link: f.is_symlink(),
                size: Some(f.size()),
                encrypted: f.encrypted(),
                modified: zip_time(&f),
                name,
            });
        }
        Ok(Self::new(path, password, Kind::Zip(Box::new(zip)), Some(entries)))
    }

    fn rar(path: &Path, password: Option<&str>) -> Result<Self, Fail> {
        let fail = |e| rar_fail(e, password.is_some());
        let mut rar = Rar::open(path, password, true).map_err(fail)?;
        let mut entries = Vec::new();
        loop {
            match rar.next_header() {
                Ok(None) => break,
                Ok(Some(h)) => {
                    entries.push(Entry {
                        index: entries.len(),
                        name: h.name.replace('\\', "/"),
                        // All ones means that the size wasn't known
                        size: Some(h.size).filter(|&s| s < i64::MAX as u64),
                        is_dir: h.is_dir,
                        is_link: h.is_link,
                        encrypted: h.encrypted,
                        modified: file_time(h.filetime),
                    });
                    match rar.skip() {
                        Ok(()) => {}
                        // Unpacking reports a missing part or damage; the list stays useful.
                        Err(RarError::NeedPassword) => return Err(fail(RarError::NeedPassword)),
                        Err(_) => break,
                    }
                }
                Err(e @ RarError::NeedPassword) => return Err(fail(e)),
                Err(e) if entries.is_empty() => return Err(fail(e)),
                Err(_) => break,
            }
        }
        Ok(Self::new(path, password, Kind::Rar, Some(entries)))
    }

    fn seven(path: &Path, password: Option<&str>, file: File) -> Result<Self, Fail> {
        let had = password.is_some();
        let reader = sevenz::ArchiveReader::new(
            BufReader::with_capacity(256 << 10, file), password.unwrap_or("").into())
            .map_err(|e| match seven_fail(e, had) {
                // A wrong password for the file list looks like damage.
                Fail::Other(m) if had && m == DAMAGED => Fail::NeedPassword { wrong: true },
                e => e,
            })?;
        let archive = reader.archive();
        let entries = archive.files.iter().enumerate().map(|(index, f)| Entry {
            index,
            name: f.name.replace('\\', "/"),
            size: Some(f.size),
            is_dir: f.is_directory,
            is_link: f.has_windows_attributes && {
                let unix = f.windows_attributes >> 16;
                f.windows_attributes & 0x400 != 0 || (f.windows_attributes & 0x8000 != 0 && unix & 0xf000 == 0xa000)
            },
            encrypted: archive.is_file_encrypted(index),
            modified: f.has_last_modified_date.then(|| file_time(f.last_modified_date.into())).flatten(),
        }).collect();
        Ok(Self::new(path, password, Kind::SevenZip(Box::new(reader)), Some(entries)))
    }

    pub fn list(self) -> Result<Vec<Entry>, Fail> {
        if let Some(entries) = self.entries {
            return Ok(entries);
        }
        let entry = |index, name| Entry {
            index, name, size: None, is_dir: false, is_link: false, encrypted: false, modified: None,
        };
        match self.kind {
            Kind::Tar(packing) => {
                let mut tar = tar::Archive::new(unpacked(&self.path, packing, None).map_err(|_| Fail::other(DAMAGED))?);
                let mut all = Vec::new();
                for (i, e) in tar.entries().map_err(|_| Fail::other(DAMAGED))?.enumerate() {
                    let Ok(e) = e else {
                        if all.is_empty() { return Err(Fail::other(DAMAGED)) }
                        break;
                    };
                    let kind = e.header().entry_type();
                    all.push(Entry {
                        size: Some(e.size()),
                        is_dir: kind.is_dir(),
                        is_link: kind.is_symlink() || kind.is_hard_link(),
                        modified: e.header().mtime().ok().and_then(unix_time),
                        ..entry(i, String::from_utf8_lossy(&e.path_bytes()).into_owned())
                    });
                }
                Ok(all)
            }
            Kind::Single(_) => Ok(vec![entry(0, single_name(&self.path))]),
            _ => Err(Fail::other("The end of this zip is missing. Extract it to save the files that are still whole")),
        }
    }

    pub fn extract(self, only: Option<&HashSet<usize>>, out: &Out) -> Result<(), Fail> {
        let had = self.password.is_some();
        let entries = self.entries.unwrap_or_default();
        let wanted = |i: usize| only.is_none_or(|o| o.contains(&i));
        // Folders first, so that empty ones exist too.
        let mut left = Vec::new();
        for e in entries.iter().filter(|e| wanted(e.index)) {
            if e.is_dir {
                out.dir(&e.name);
            } else if e.is_link {
                out.skip_link();
            } else {
                left.push(e);
            }
        }
        match self.kind {
            Kind::Zip(zip) => extract_zip(&self.path, *zip, left, self.password.as_deref(), out),
            Kind::BrokenZip => {
                let mut file = BufReader::new(Counting(File::open(&self.path).map_err(|_| Fail::other(DAMAGED))?, Some(out.prog)));
                while let Ok(Some(mut f)) = zip::read::read_zipfile_from_stream(&mut file) {
                    let name = f.name().map(|n| n.into_owned()).unwrap_or_default();
                    if f.is_dir() {
                        out.dir(&name);
                        continue;
                    }
                    let time = zip_time(&f);
                    if out.copy(&name, time, &mut f).is_err() || out.halted() {
                        break;
                    }
                }
                Err(Fail::other("The end of this zip is missing, probably because a download was cut short"))
            }
            Kind::Rar => {
                let keep: HashSet<usize> = left.iter().map(|e| e.index).collect();
                extract_rar(&self.path, self.password.as_deref(), &keep, out)
            }
            Kind::SevenZip(mut reader) => {
                let threads = std::thread::available_parallelism().map_or(1, |n| n.get() as u32);
                reader.set_thread_count(threads);
                let mut by_name: HashMap<String, Vec<&Entry>> = HashMap::new();
                for e in left.iter().rev() {
                    by_name.entry(e.name.clone()).or_default().push(e);
                }
                let locked = left.iter().any(|e| e.encrypted);
                if locked && !had {
                    return Err(Fail::NeedPassword { wrong: false });
                }
                let mut finished = 0;
                let result = reader.for_each_entries_with_decision(|f, data| {
                    if out.halted() {
                        return Ok(sevenz::EntryDecision::Stop);
                    }
                    let entry = by_name.get_mut(&f.name.replace('\\', "/")).and_then(Vec::pop);
                    if let Some(e) = entry {
                        out.copy(&e.name, e.modified, data)?;
                        finished += 1;
                        if finished == left.len() && only.is_some() {
                            return Ok(sevenz::EntryDecision::Stop);
                        }
                    }
                    Ok(sevenz::EntryDecision::Continue)
                });
                result.map_err(|e| match seven_fail(e, had) {
                    Fail::Other(m) if locked && finished <= 1 && m == DAMAGED => Fail::NeedPassword { wrong: had },
                    e => e,
                })
            }
            Kind::Tar(packing) => {
                let damaged = |_| Fail::other(DAMAGED);
                let mut tar = tar::Archive::new(unpacked(&self.path, packing, Some(out.prog)).map_err(damaged)?);
                for (i, e) in tar.entries().map_err(damaged)?.enumerate() {
                    if out.halted() {
                        return Ok(());
                    }
                    let mut e = e.map_err(damaged)?;
                    if !wanted(i) {
                        continue;
                    }
                    let name = String::from_utf8_lossy(&e.path_bytes()).into_owned();
                    let kind = e.header().entry_type();
                    if kind.is_dir() {
                        out.dir(&name);
                    } else if kind.is_file() || kind.is_contiguous() || kind.is_gnu_sparse() {
                        let time = e.header().mtime().ok().and_then(unix_time);
                        out.copy(&name, time, &mut e).map_err(damaged)?;
                    } else if kind.is_symlink() || kind.is_hard_link() {
                        out.skip_link();
                    }
                }
                Ok(())
            }
            Kind::Single(packing) => {
                let mut data = unpacked(&self.path, packing, Some(out.prog)).map_err(|_| Fail::other(DAMAGED))?;
                out.copy(&single_name(&self.path), None, &mut data).map_err(|_| Fail::other(DAMAGED))
            }
        }
    }
}

/// notes.txt.gz -> notes.txt
fn single_name(path: &Path) -> String {
    path.file_stem().map_or("file".into(), |s| s.to_string_lossy().into_owned())
}

fn zip_options(password: Option<&str>) -> ZipReadOptions<'_> {
    ZipReadOptions::new().password(password.map(str::as_bytes))
}

fn extract_zip(path: &Path, mut zip: Zip, mut left: Vec<&Entry>, password: Option<&str>, out: &Out) -> Result<(), Fail> {
    // Try the password on the smallest locked file, so a wrong one fails at once.
    if let Some(e) = left.iter().filter(|e| e.encrypted).min_by_key(|e| (e.size == Some(0), e.size)) {
        if password.is_none() {
            return Err(Fail::NeedPassword { wrong: false });
        }
        let wrong = Fail::NeedPassword { wrong: true };
        let mut f = zip.by_index_with_options(e.index, zip_options(password)).map_err(zip_fail)?;
        io::copy(&mut (&mut f).take(4 << 20), &mut io::sink()).map_err(|_| wrong)?;
    }
    // Every file in a zip stands alone, so all processor cores can work at once.
    left.sort_by_key(|e| std::cmp::Reverse(e.size));
    let cores = std::thread::available_parallelism().map_or(1, |n| n.get());
    let next = AtomicUsize::new(0);
    let table = zip.metadata();
    let work = || {
        let Ok(file) = File::open(path) else {
            return out.halt(Fail::other("The archive can't be opened"));
        };
        // SAFETY: the table was read from this same file, by this same crate.
        let mut zip = unsafe { ZipArchive::unsafe_new_with_metadata(BufReader::with_capacity(128 << 10, file), table.clone()) };
        while let Some(e) = left.get(next.fetch_add(1, Relaxed)) {
            if out.halted() {
                return;
            }
            match zip.by_index_with_options(e.index, zip_options(password)) {
                Ok(mut f) => {
                    if out.copy(&e.name, e.modified, &mut f).is_err() {
                        out.damaged(&e.name);
                    }
                }
                Err(ZipError::CompressionMethodNotSupported(n)) => {
                    out.note(format!("“{}” uses a compression method that isn't supported ({n})", e.name));
                }
                Err(ZipError::InvalidPassword) => out.note(format!("“{}” has a different password", e.name)),
                Err(_) => out.damaged(&e.name),
            }
        }
    };
    std::thread::scope(|s| {
        for _ in 1..cores.min(left.len()).min(16) {
            s.spawn(work);
        }
        work();
    });
    Ok(())
}

fn extract_rar(path: &Path, password: Option<&str>, keep: &HashSet<usize>, out: &Out) -> Result<(), Fail> {
    let had = password.is_some();
    let fail = |e| rar_fail(e, had);
    let mut rar = Rar::open(path, password, false).map_err(fail)?;
    let mut index = 0;
    let mut left = keep.len();
    let mut any = false;
    while left > 0 && !out.halted() {
        let Some(h) = rar.next_header().map_err(fail)? else { break };
        let i = index;
        index += 1;
        if !keep.contains(&i) {
            rar.skip().map_err(fail)?;
            continue;
        }
        left -= 1;
        let name = h.name.replace('\\', "/");
        let Some(mut file) = out.file(&name, file_time(h.filetime)) else {
            rar.skip().map_err(fail)?;
            continue;
        };
        let mut refused = false;
        match rar.read(&mut |data| {
            refused = !file.put(data);
            !refused
        }) {
            Ok(()) => {
                file.finish();
                any = true;
            }
            Err(_) if refused => return Ok(()), // the engine knows why
            Err(RarError::Damaged) if h.encrypted && !any => return Err(Fail::NeedPassword { wrong: had }),
            Err(RarError::Damaged) => out.damaged(&name),
            Err(e) => return Err(fail(e)),
        }
    }
    Ok(())
}
