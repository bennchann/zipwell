//! Opening five archives at once starts the program five times. The first one gets
//! the others' work, so there is one window with one queue.
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Debug)]
pub enum Action {
    /// Whatever the settings say
    Open,
    Extract,
    Look,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
pub struct Request {
    pub action: Action,
    pub files: Vec<PathBuf>,
}

impl Request {
    pub fn from_args(args: impl Iterator<Item = std::ffi::OsString>) -> Self {
        let mut r = Request { action: Action::Open, files: vec![] };
        for a in args {
            match a.to_str() {
                Some("--extract") => r.action = Action::Extract,
                Some("--look") => r.action = Action::Look,
                _ => r.files.push(std::path::absolute(&a).unwrap_or_else(|_| a.into())),
            }
        }
        r
    }
}

pub struct Instance {
    folder: PathBuf,
    _lock: File, // held until the program ends
}

/// Become the one running copy, or hand the request to it and return None.
pub fn claim(folder: &Path, request: &Request) -> Option<Instance> {
    let inbox = folder.join("inbox");
    let _ = fs::create_dir_all(&inbox);
    let Ok(lock) = File::create(folder.join("running.lock")) else {
        // Can't coordinate, so just run. Nothing can be passed on either.
        let spare = File::open(std::env::current_exe().ok()?).ok()?;
        return Some(Instance { folder: folder.into(), _lock: spare });
    };
    if lock.try_lock().is_ok() {
        return Some(Instance { folder: inbox, _lock: lock });
    }
    let stamp = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
    let letter = inbox.join(format!("{stamp:030}-{}.json", std::process::id()));
    let draft = letter.with_extension("tmp");
    fs::write(&draft, serde_json::to_vec(request).ok()?).ok()?;
    fs::rename(&draft, &letter).ok()?;
    loop {
        if !letter.exists() {
            return None;
        }
        // The other copy may have been about to close.
        if lock.try_lock().is_ok() {
            return fs::remove_file(&letter).is_ok().then_some(Instance { folder: inbox, _lock: lock });
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

impl Instance {
    pub fn inbox(&self) -> PathBuf {
        self.folder.clone()
    }
}

/// Requests from other copies, oldest first.
pub fn collect(inbox: &Path) -> Vec<Request> {
    let mut letters: Vec<_> = fs::read_dir(inbox).into_iter().flatten().flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "json"))
        .collect();
    letters.sort();
    letters.iter().filter_map(|p| {
        let data = fs::read(p).ok()?;
        fs::remove_file(p).ok()?;
        serde_json::from_slice(&data).ok()
    }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_second_copy_hands_over_its_files() {
        let dir = std::env::temp_dir().join(format!("zipwell-instance-{}", std::process::id()));
        let request = Request { action: Action::Look, files: vec!["a b.zip".into()] };
        let first = claim(&dir, &request).expect("first copy runs");
        let got = std::thread::scope(|s| {
            let second = s.spawn(|| claim(&dir, &request).is_none());
            let got = loop {
                let got = collect(&first.inbox());
                if !got.is_empty() { break got }
            };
            assert!(second.join().unwrap(), "second copy ends");
            got
        });
        assert_eq!(got, [request.clone()]);
        // and takes over when the first copy closes without reading it
        std::thread::scope(|s| {
            let second = s.spawn(|| claim(&dir, &request).is_some());
            std::thread::sleep(Duration::from_millis(200));
            drop(first);
            assert!(second.join().unwrap());
        });
        let _ = fs::remove_dir_all(&dir);
    }
}
