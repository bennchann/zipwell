//! Keeps the installed app current. A hidden copy of the program looks for a new version,
//! downloads it, waits until Zipwell is closed, and then runs its installer silently.
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::Deserialize;
use sha2::{Digest, Sha256};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
const SETUP: &str = "Zipwell-Setup.exe";
const EVERY: Duration = Duration::from_secs(12 * 3600);
const BIGGEST: u64 = 200 << 20;

// Only a build made for testing sets ZIPWELL_TEST_FEED, and that at compile time.
const LATEST: &str = match option_env!("ZIPWELL_TEST_FEED") {
    Some(url) => url,
    None => "https://api.github.com/repos/bennchann/zipwell/releases/latest",
};
const DOWNLOADS: &str = match option_env!("ZIPWELL_TEST_FEED") {
    Some(_) => "http://127.0.0.1:",
    None => "https://github.com/bennchann/zipwell/releases/download/",
};

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    browser_download_url: String,
    digest: Option<String>,
}

#[derive(Debug, PartialEq)]
pub struct Update {
    pub version: String,
    url: String,
    sha256: String,
}

type Result<T> = std::result::Result<T, String>;

fn number(version: &str) -> Option<[u32; 3]> {
    let mut parts = version.strip_prefix('v').unwrap_or(version).split('.');
    let mut next = || parts.next()?.parse().ok();
    let n = [next()?, next()?, next()?];
    parts.next().is_none().then_some(n)
}

/// The update in this answer from GitHub, if it is newer and complete.
fn newer(json: &str, current: &str) -> Result<Option<Update>> {
    let release: Release = serde_json::from_str(json).map_err(|e| e.to_string())?;
    if number(&release.tag_name) <= number(current) {
        return Ok(None);
    }
    Ok(release.assets.into_iter().find(|a| a.name == SETUP).and_then(|a| {
        let sha256 = a.digest?.strip_prefix("sha256:")?.to_lowercase();
        (sha256.len() == 64 && a.browser_download_url.starts_with(DOWNLOADS)).then(|| Update {
            version: release.tag_name.trim_start_matches('v').into(),
            url: a.browser_download_url,
            sha256,
        })
    }))
}

fn get(url: &str) -> Result<ureq::Body> {
    let config = ureq::Agent::config_builder()
        .timeout_connect(Some(Duration::from_secs(20)))
        .timeout_global(Some(Duration::from_secs(900)))
        .user_agent(concat!("Zipwell/", env!("CARGO_PKG_VERSION")));
    // Windows' own encryption and certificates
    #[cfg(windows)]
    let config = config.tls_config(
        ureq::tls::TlsConfig::builder()
            .provider(ureq::tls::TlsProvider::NativeTls)
            .root_certs(ureq::tls::RootCerts::PlatformVerifier)
            .build(),
    );
    match ureq::Agent::new_with_config(config.build()).get(url).call() {
        Ok(answer) => Ok(answer.into_body()),
        Err(e) => Err(e.to_string()),
    }
}

pub fn check() -> Result<Option<Update>> {
    let mut body = get(LATEST)?;
    newer(&body.read_to_string().map_err(|e| e.to_string())?, VERSION)
}

fn hash(path: &Path) -> Option<String> {
    let mut file = File::open(path).ok()?;
    let mut digest = Sha256::new();
    let mut buf = vec![0; 1 << 18];
    loop {
        match file.read(&mut buf).ok()? {
            0 => return Some(digest.finalize().iter().map(|b| format!("{b:02x}")).collect()),
            n => digest.update(&buf[..n]),
        }
    }
}

/// Keeps the download only if it is exactly the published file.
fn download(update: &Update, folder: &Path) -> Result<PathBuf> {
    let text = |e: std::io::Error| e.to_string();
    fs::create_dir_all(folder).map_err(text)?;
    let path = folder.join(SETUP);
    if hash(&path).as_ref() == Some(&update.sha256) {
        return Ok(path); // from last time
    }
    let mut from = get(&update.url)?.into_with_config().limit(BIGGEST).reader();
    let mut file = File::create(&path).map_err(text)?;
    std::io::copy(&mut from, &mut file).map_err(text)?;
    file.flush().map_err(text)?;
    drop(file);
    if hash(&path).as_ref() != Some(&update.sha256) {
        let _ = fs::remove_file(&path);
        return Err("The download was damaged".into());
    }
    Ok(path)
}

/// The installed program. Copies that run from elsewhere are never replaced.
fn installed() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    exe.with_file_name("Uninstall.exe").exists().then_some(exe)
}

pub fn start() -> bool {
    installed().is_some_and(|exe| std::process::Command::new(exe).arg("--update").spawn().is_ok())
}

/// Called when the app starts: look for updates twice a day at most.
pub fn start_if_due(folder: &Path) {
    let Some(exe) = installed() else { return };
    // The last update renamed the program that was running then.
    for e in fs::read_dir(exe.parent().unwrap_or(folder)).into_iter().flatten().flatten() {
        if e.file_name().to_string_lossy().starts_with("Zipwell.old") {
            let _ = fs::remove_file(e.path());
        }
    }
    let stamp = folder.join("last-check");
    let recent = fs::metadata(&stamp).and_then(|m| m.modified()).ok()
        .and_then(|t| t.elapsed().ok()).is_some_and(|age| age < EVERY);
    if !recent && fs::write(&stamp, "").is_ok() {
        start();
    }
}

/// The hidden copy's whole job.
pub fn background(folder: &Path) {
    let _ = fs::create_dir_all(folder);
    let Ok(only) = File::create(folder.join("update.lock")) else { return };
    if only.try_lock().is_err() {
        return; // another one is already on it
    }
    if let Err(e) = work(folder) {
        // Offline, most likely. Try again at the next start.
        let _ = fs::remove_file(folder.join("last-check"));
        let _ = fs::write(folder.join("update-error.txt"), e);
    } else {
        let _ = fs::remove_file(folder.join("update-error.txt"));
    }
}

fn work(folder: &Path) -> Result<()> {
    let Some(update) = check()? else { return Ok(()) };
    let setup = download(&update, &folder.join("update"))?;
    let running = File::create(folder.join("running.lock")).map_err(|e| e.to_string())?;
    let mut waited = 0;
    while running.try_lock().is_err() {
        std::thread::sleep(Duration::from_secs(1));
        waited += 1;
        if waited > 24 * 3600 {
            return Err("Zipwell was never closed".into());
        }
    }
    // It may have been removed, or updated by hand, while this was waiting.
    if installed().is_none() || hash(&setup).as_ref() != Some(&update.sha256) {
        return Ok(());
    }
    // An archive opened now waits for the lock, so it can't meet a half-installed app.
    let done = std::process::Command::new(&setup).arg("/S").status().map_err(|e| e.to_string())?;
    let _ = fs::remove_file(&setup);
    if done.success() { Ok(()) } else { Err(format!("The installer stopped: {done}")) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn release(tag: &str, name: &str, digest: &str) -> String {
        format!(r#"{{"tag_name":"{tag}","assets":[{{"name":"{name}","browser_download_url":"{DOWNLOADS}x","digest":{digest}}}]}}"#)
    }

    #[test]
    fn only_newer_complete_releases_count() {
        let good = format!("\"sha256:{}\"", "AB".repeat(32));
        let is = |tag: &str, name: &str, digest: &str| newer(&release(tag, name, digest), "1.9.0").unwrap().map(|u| u.version);
        assert_eq!(is("v1.10.0", SETUP, &good).as_deref(), Some("1.10.0"));
        assert_eq!(is("v1.9.0", SETUP, &good), None);
        assert_eq!(is("v1.8.9", SETUP, &good), None);
        assert_eq!(is("nightly", SETUP, &good), None);
        assert_eq!(is("v2.0.0", "Other.exe", &good), None);
        assert_eq!(is("v2.0.0", SETUP, "null"), None);
        let elsewhere = release("v2.0.0", SETUP, &good).replace(DOWNLOADS, "https://example.com/");
        assert_eq!(newer(&elsewhere, "1.9.0").unwrap(), None);
    }
}
