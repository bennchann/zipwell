//! Hands files and folders to the system.
use std::path::Path;

#[cfg(windows)]
fn shell(target: &std::ffi::OsStr) -> bool {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL};
    let wide: Vec<u16> = target.encode_wide().chain([0]).collect();
    let result = unsafe {
        ShellExecuteW(std::ptr::null_mut(), std::ptr::null(), wide.as_ptr(), std::ptr::null(), std::ptr::null(), SW_SHOWNORMAL)
    };
    result as isize > 32
}
#[cfg(not(windows))]
fn shell(target: &std::ffi::OsStr) -> bool {
    std::process::Command::new("xdg-open").arg(target).spawn().is_ok()
}

/// Open a file with its own program, or a folder.
pub fn open(path: &Path) -> bool {
    shell(path.as_os_str())
}

/// Open a new folder, or show a new file in its folder.
pub fn reveal(path: &Path) {
    if path.is_dir() {
        open(path);
        return;
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // Explorer wants the quotes around the path only. A name can't hold a quote.
        let _ = std::process::Command::new("explorer.exe")
            .raw_arg(format!("/select,\"{}\"", path.display()))
            .spawn();
    }
    #[cfg(not(windows))]
    if let Some(parent) = path.parent() {
        open(parent);
    }
}

/// The Windows page where the user picks which archives open with Zipwell.
pub fn default_apps() -> bool {
    shell("ms-settings:defaultapps?registeredAppUser=Zipwell".as_ref())
}

pub fn alert(text: &str) {
    rfd::MessageDialog::new().set_title("Zipwell").set_description(text).set_level(rfd::MessageLevel::Error).show();
}
