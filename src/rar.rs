//! Reads RAR through the official UnRAR source. UnRAR only ever hands us data:
//! it never creates files itself, so names in the archive can't steer it.
use std::ffi::{c_int, c_uint, c_void};
use std::path::{Path, PathBuf};
use unrar_sys as ffi;

pub struct Header {
    pub name: String,
    pub size: u64,
    pub is_dir: bool,
    pub is_link: bool,
    pub encrypted: bool,
    pub filetime: u64,
}

#[derive(Debug, PartialEq)]
pub enum RarError {
    NeedPassword,
    MissingPart(String),
    Damaged,
    Stopped,
    Other(String),
}

type Sink<'a> = &'a mut dyn FnMut(&[u8]) -> bool;

struct Context<'a> {
    password: Vec<ffi::WCHAR>,
    asked: bool,
    missing: Option<String>,
    stopped: bool,
    sink: Option<Sink<'a>>,
}

pub struct Rar<'a> {
    handle: *const ffi::Handle,
    ctx: Box<Context<'a>>,
}

#[cfg(windows)]
fn wide(s: &std::ffi::OsStr) -> Vec<ffi::WCHAR> {
    use std::os::windows::ffi::OsStrExt;
    s.encode_wide().chain([0]).collect()
}
#[cfg(windows)]
fn wide_str(s: &str) -> Vec<ffi::WCHAR> {
    wide(s.as_ref())
}
#[cfg(windows)]
fn from_wide(s: &[ffi::WCHAR]) -> String {
    let end = s.iter().position(|&c| c == 0).unwrap_or(s.len());
    String::from_utf16_lossy(&s[..end])
}
#[cfg(not(windows))]
fn wide_str(s: &str) -> Vec<ffi::WCHAR> {
    s.chars().map(|c| c as ffi::WCHAR).chain([0]).collect()
}
#[cfg(not(windows))]
fn from_wide(s: &[ffi::WCHAR]) -> String {
    s.iter()
        .take_while(|&&c| c != 0)
        .map(|&c| char::from_u32(c as u32).unwrap_or('\u{fffd}'))
        .collect()
}

extern "C" fn callback(msg: ffi::UINT, user: ffi::LPARAM, p1: ffi::LPARAM, p2: ffi::LPARAM) -> c_int {
    // SAFETY: user is the boxed Context that outlives the handle, and UnRAR calls
    // back on the thread that is inside one of its functions.
    let ctx = unsafe { &mut *(user as *mut Context) };
    match msg {
        ffi::UCM_PROCESSDATA => {
            let data = unsafe { std::slice::from_raw_parts(p1 as *const u8, p2 as usize) };
            if let Some(sink) = ctx.sink.as_mut()
                && !sink(data)
            {
                ctx.stopped = true;
                return -1;
            }
            1
        }
        ffi::UCM_CHANGEVOLUMEW => {
            if p2 == ffi::RAR_VOL_ASK {
                let name = unsafe {
                    let start = p1 as *const ffi::WCHAR;
                    let mut len = 0;
                    while len < 2048 && *start.add(len) != 0 {
                        len += 1;
                    }
                    from_wide(std::slice::from_raw_parts(start, len))
                };
                let name = name.rsplit(['/', '\\']).next().unwrap_or("").to_string();
                ctx.missing = Some(name);
                return -1;
            }
            1
        }
        ffi::UCM_CHANGEVOLUME => {
            if p2 == ffi::RAR_VOL_ASK { -1 } else { 1 }
        }
        ffi::UCM_NEEDPASSWORDW => {
            ctx.asked = true;
            if ctx.password.len() <= 1 || p2 <= 0 {
                return -1;
            }
            let n = ctx.password.len().min(p2 as usize);
            unsafe {
                let to = p1 as *mut ffi::WCHAR;
                std::ptr::copy_nonoverlapping(ctx.password.as_ptr(), to, n);
                *to.add(n - 1) = 0;
            }
            1
        }
        ffi::UCM_NEEDPASSWORD => -1,
        _ => 0,
    }
}

impl<'a> Rar<'a> {
    pub fn open(path: &Path, password: Option<&str>, list: bool) -> Result<Self, RarError> {
        let mut ctx = Box::new(Context {
            password: wide_str(password.unwrap_or("")),
            asked: false,
            missing: None,
            stopped: false,
            sink: None,
        });
        let mode: c_uint = if list { ffi::RAR_OM_LIST } else { ffi::RAR_OM_EXTRACT };
        #[cfg(windows)]
        let name = wide(path.as_os_str());
        #[cfg(not(windows))]
        let name = {
            use std::os::unix::ffi::OsStrExt;
            std::ffi::CString::new(path.as_os_str().as_bytes()).map_err(|_| RarError::Damaged)?
        };
        let mut data = ffi::OpenArchiveDataEx::new(name.as_ptr(), mode);
        data.callback = Some(callback);
        data.user_data = (&mut *ctx as *mut Context as *mut c_void) as ffi::LPARAM;
        // The struct is written to by UnRAR, though the binding calls it const.
        let data = &mut data as *mut ffi::OpenArchiveDataEx;
        let handle = unsafe { ffi::RAROpenArchiveEx(data) };
        let code = unsafe { (*data).open_result } as c_int;
        let rar = Rar { handle, ctx };
        if handle.is_null() || code != 0 {
            return Err(rar.error(code));
        }
        Ok(rar)
    }

    fn error(&self, code: c_int) -> RarError {
        if self.ctx.stopped {
            return RarError::Stopped;
        }
        if let Some(name) = &self.ctx.missing {
            return RarError::MissingPart(name.clone());
        }
        match code {
            ffi::ERAR_MISSING_PASSWORD | ffi::ERAR_BAD_PASSWORD => RarError::NeedPassword,
            // Without the right password the file list itself is noise.
            _ if self.ctx.asked => RarError::NeedPassword,
            ffi::ERAR_BAD_DATA | ffi::ERAR_BAD_ARCHIVE | ffi::ERAR_EREAD => RarError::Damaged,
            ffi::ERAR_NO_MEMORY => RarError::Other("There isn't enough memory to unpack this".into()),
            ffi::ERAR_UNKNOWN_FORMAT => RarError::Other("This RAR version isn't supported".into()),
            ffi::ERAR_EOPEN => RarError::Other("The archive can't be opened".into()),
            n => RarError::Other(format!("The archive can't be read (RAR error {n})")),
        }
    }

    pub fn next_header(&mut self) -> Result<Option<Header>, RarError> {
        let mut h = Box::new(ffi::HeaderDataEx::default());
        let code = unsafe { ffi::RARReadHeaderEx(self.handle, &mut *h as *mut ffi::HeaderDataEx) };
        match code {
            0 => {}
            ffi::ERAR_END_ARCHIVE => return Ok(None),
            n => return Err(self.error(n)),
        }
        Ok(Some(Header {
            name: from_wide(&h.filename_w),
            size: (h.unp_size as u64) | ((h.unp_size_high as u64) << 32),
            is_dir: h.flags & ffi::RHDF_DIRECTORY != 0,
            is_link: h.redir_type != 0,
            encrypted: h.flags & ffi::RHDF_ENCRYPTED != 0,
            filetime: (h.mtime_low as u64) | ((h.mtime_high as u64) << 32),
        }))
    }

    pub fn skip(&mut self) -> Result<(), RarError> {
        self.process(ffi::RAR_SKIP)
    }

    /// Unpack the current file, handing each piece to `sink` until it says stop.
    pub fn read(&mut self, sink: &mut dyn FnMut(&[u8]) -> bool) -> Result<(), RarError> {
        // SAFETY: the sink is dropped from the context before this function returns.
        let sink: Sink<'a> = unsafe { std::mem::transmute::<Sink<'_>, Sink<'a>>(sink) };
        self.ctx.sink = Some(sink);
        let result = self.process(ffi::RAR_TEST);
        self.ctx.sink = None;
        result
    }

    fn process(&mut self, op: c_int) -> Result<(), RarError> {
        let none = std::ptr::null();
        match unsafe { ffi::RARProcessFileW(self.handle, op, none, none) } {
            0 => Ok(()),
            n => Err(self.error(n)),
        }
    }
}

impl Drop for Rar<'_> {
    fn drop(&mut self) {
        if !self.handle.is_null() {
            unsafe { ffi::RARCloseArchive(self.handle) };
        }
    }
}

/// One of several parts, by its name.
pub fn is_split(path: &Path) -> bool {
    let name = path.file_name().unwrap_or_default().to_string_lossy().to_ascii_lowercase();
    name.contains(".part") || !name.ends_with(".rar") && name.contains(".r") || path.with_extension("r00").exists()
}

/// Any part of a split archive -> its first part, which is where unpacking starts.
pub fn first_part(path: &Path) -> PathBuf {
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return path.into();
    };
    let lower = name.to_ascii_lowercase();
    let first = if let Some(stem) = lower.strip_suffix(".rar") {
        match stem.rfind(".part") {
            Some(i) if stem.len() > i + 5 && stem[i + 5..].bytes().all(|b| b.is_ascii_digit()) => {
                let width = stem.len() - i - 5;
                format!("{}{:0width$}{}", &name[..i + 5], 1, &name[stem.len()..])
            }
            _ => return path.into(),
        }
    } else {
        // Old style: movie.rar, movie.r00, movie.r01...
        match lower.rfind(".r") {
            Some(i) if lower.len() == i + 4 && lower[i + 2..].bytes().all(|b| b.is_ascii_digit()) => {
                format!("{}.rar", &name[..i])
            }
            _ => return path.into(),
        }
    };
    let first = path.with_file_name(first);
    if first.exists() { first } else { path.into() }
}
