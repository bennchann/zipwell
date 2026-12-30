//! Unpacks the archives from make_fixtures.py. Runs on Linux and, through Wine, on the Windows build.
use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

use zipwell::engine::{self, Fail, Job, Outcome, Progress};

fn fixture(name: &str) -> PathBuf {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let made = root.join("target/fixtures").join(name);
    if made.exists() { made } else { root.join("tests/data").join(name) }
}

struct Place(PathBuf);
impl Place {
    fn new() -> Self {
        static N: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!("zipwell-test-{}-{}", std::process::id(), N.fetch_add(1, Relaxed)));
        fs::create_dir_all(dir.join("inner")).unwrap();
        Place(dir)
    }
    /// Unpack into a folder with room around it, to catch anything that climbs out.
    fn job(&self, name: &str) -> Job {
        Job { archive: fixture(name), dest: self.0.join("inner"), ..Default::default() }
    }
    fn items(&self) -> Vec<String> {
        let mut v: Vec<_> = fs::read_dir(self.0.join("inner")).unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
        v.sort();
        v
    }
}
impl Drop for Place {
    fn drop(&mut self) {
        let outside: Vec<_> = fs::read_dir(&self.0).unwrap().map(|e| e.unwrap().file_name()).collect();
        let _ = fs::remove_dir_all(&self.0);
        if !std::thread::panicking() {
            assert_eq!(outside, ["inner"], "something was written outside the folder");
        }
    }
}

fn run(job: &Job) -> Result<Outcome, Fail> {
    engine::extract(job, &Progress::default())
}

fn tree(dir: &Path) -> BTreeMap<String, Vec<u8>> {
    fn walk(dir: &Path, base: &Path, all: &mut BTreeMap<String, Vec<u8>>) {
        for e in fs::read_dir(dir).unwrap() {
            let p = e.unwrap().path();
            let name = p.strip_prefix(base).unwrap().to_str().unwrap().replace('\\', "/");
            assert!(!p.is_symlink(), "a link was created: {name}");
            if p.is_dir() {
                all.insert(name + "/", vec![]);
                walk(&p, base, all);
            } else {
                all.insert(name, fs::read(&p).unwrap());
            }
        }
    }
    let mut all = BTreeMap::new();
    walk(dir, dir, &mut all);
    all
}

fn names(dir: &Path) -> Vec<String> {
    tree(dir).into_keys().collect()
}

#[test]
fn one_folder_is_not_nested_and_nothing_is_overwritten() {
    let p = Place::new();
    let first = run(&p.job("one-folder.zip")).unwrap();
    assert_eq!((first.files, first.problems.len()), (300, 0));
    assert_eq!(first.path.file_name().unwrap(), "report");
    let files = tree(&first.path);
    assert_eq!(files["part5/file250.txt"], "line 250\n".repeat(10_000).as_bytes());
    let again = run(&p.job("one-folder.zip")).unwrap();
    assert_eq!(again.path.file_name().unwrap(), "report (2)");
    assert_eq!(p.items(), ["report", "report (2)"]);
}

#[test]
fn loose_files_get_a_folder_and_a_single_file_does_not() {
    let p = Place::new();
    let r = run(&p.job("loose.zip")).unwrap();
    assert_eq!(r.path.file_name().unwrap(), "loose");
    assert_eq!(names(&r.path), ["a.txt", "b/", "b/c.txt", "empty/", "zero.txt"]);
    run(&p.job("one-file.zip")).unwrap();
    run(&p.job("one-file.zip")).unwrap();
    assert_eq!(p.items(), ["loose", "notes (2).txt", "notes.txt"]);
}

#[test]
fn hostile_names_stay_inside() {
    let p = Place::new();
    let r = run(&p.job("evil.zip")).unwrap();
    assert_eq!(names(&r.path), [
        "C_/", "C_/Windows/", "C_/Windows/drive.txt", "_CON.txt", "_nul", "abs.txt",
        "cv_fdp.exe", "doc.txt_hidden.exe", "ok.txt", "tail"]);
    assert!(r.problems[0].contains("Blocked 4 files"), "{:?}", r.problems);
}

#[test]
fn links_are_never_followed() {
    let p = Place::new();
    let r = run(&p.job("link.zip")).unwrap();
    assert_eq!(names(&r.path), ["fine.txt", "way-out/", "way-out/planted.txt"]);
    assert!(r.problems[0].contains("1 link"));
}

#[test]
fn names_that_differ_only_by_case_are_both_kept() {
    let p = Place::new();
    let r = run(&p.job("same-name.zip")).unwrap();
    assert_eq!(names(&r.path).len(), 4, "{:?}", names(&r.path));
}

#[test]
fn old_encodings_are_recognised() {
    let p = Place::new();
    for (zip, inside) in [
        ("japanese.zip", vec!["会議の資料.txt", "写真の説明.txt"]),
        ("chinese.zip", vec!["會議記錄與報告.txt", "照片說明文件.txt"]),
        ("western.zip", vec!["Müller.txt", "résumé.txt"]),
    ] {
        let mut want: Vec<_> = inside.into_iter().map(String::from).collect();
        want.sort();
        assert_eq!(names(&run(&p.job(zip)).unwrap().path), want);
    }
    // and can be set by hand
    let list = engine::list(&fixture("japanese.zip"), None, "big5").unwrap();
    assert!(!list[0].name.contains("新しい"));
}

#[test]
fn every_format_gives_the_same_files() {
    let p = Place::new();
    let want = tree(&fixture("src"));
    for name in ["plain.7z", "ppmd.7z", "bcj.7z", "deflate64.zip", "locked.7z", "locked-names.7z", "aes.zip", "zipcrypto.zip"] {
        let r = run(&Job { password: Some("secret".into()), ..p.job(name) }).unwrap();
        assert_eq!(r.problems, [""; 0], "{name}");
        assert!(tree(&r.path) == want, "{name} differs");
    }
    for name in ["lzma.zip", "bzip2.zip"] {
        assert_eq!(tree(&run(&p.job(name)).unwrap().path)["a.txt"], vec![b'A'; 5000]);
    }
}

#[test]
fn tar_family() {
    let p = Place::new();
    for name in ["files.tar", "files.tar.bz2", "files.tar.xz", "files.tar.zst", "misnamed.zip"] {
        let r = run(&p.job(name)).unwrap();
        assert_eq!(names(&r.path), ["a.txt", "deep/", "deep/b.txt"], "{name}");
        assert_eq!(r.problems.len(), 2, "{name}: {:?}", r.problems);
        let time = fs::metadata(r.path.join("a.txt")).unwrap().modified().unwrap();
        assert_eq!(time.duration_since(std::time::UNIX_EPOCH).unwrap().as_secs(), 1_600_000_000);
    }
    for name in ["notes.txt.gz", "notes.txt.xz"] {
        assert_eq!(fs::read(run(&p.job(name)).unwrap().path).unwrap(), b"plain notes");
    }
}

#[test]
fn passwords() {
    let p = Place::new();
    for name in ["aes.zip", "zipcrypto.zip", "locked.7z", "locked-names.7z", "crypted.rar", "comment-hpw-password.rar"] {
        let ask = |pw: Option<&str>| run(&Job { password: pw.map(Into::into), ..p.job(name) });
        assert_eq!(ask(None).unwrap_err(), Fail::NeedPassword { wrong: false }, "{name}");
        assert_eq!(ask(Some("nope")).unwrap_err(), Fail::NeedPassword { wrong: true }, "{name}");
    }
    assert_eq!(p.items(), [""; 0], "failed tries leave nothing behind");
    let r = run(&Job { password: Some("unrar".into()), ..p.job("crypted.rar") }).unwrap();
    assert_eq!(r.files, 1);
}

#[test]
fn rar() {
    let p = Place::new();
    let r = run(&p.job("version.rar")).unwrap();
    assert_eq!(fs::read_to_string(&r.path).unwrap(), "unrar-0.4.0");
    let list = engine::list(&fixture("unicode.rar"), None, "").unwrap();
    assert!(!list.is_empty());
    let r = run(&p.job("unicode.rar")).unwrap();
    assert!(r.files > 0 && r.problems.is_empty());
    assert!(run(&p.job("solid.rar")).unwrap().files > 0);
    match run(&p.job("archive.part1.rar")) {
        Err(Fail::Other(m)) => assert!(m.contains("part2.rar"), "{m}"),
        Ok(r) => assert!(r.problems.iter().any(|m| m.contains("part2.rar")), "{:?}", r.problems),
        e => panic!("{e:?}"),
    }
}

#[test]
fn damage_keeps_the_good_files() {
    let p = Place::new();
    let r = run(&p.job("damaged.zip")).unwrap();
    assert_eq!(r.files, 299);
    assert!(r.problems[0].contains("file250.txt") && !r.path.join("part5/file250.txt").exists());
    let r = run(&p.job("cut-short.zip")).unwrap();
    assert!(r.files > 100 && r.problems[0].contains("cut short"), "{r:?}");
    let good = tree(&run(&p.job("one-folder.zip")).unwrap().path);
    assert!(tree(&r.path).iter().all(|(n, data)| good[n] == *data));
    for name in ["not-an-archive.zip", "no-bytes.zip", "nothing.zip", "damaged.7z"] {
        match run(&p.job(name)) {
            Err(Fail::Other(_)) => {}
            Ok(r) if name == "damaged.7z" => assert!(!r.problems.is_empty()),
            e => panic!("{name}: {e:?}"),
        }
    }
}

#[test]
fn bombs_are_stopped() {
    let p = Place::new();
    for name in ["bomb.zip", "bomb.gz"] {
        assert!(matches!(run(&p.job(name)), Err(Fail::Suspicious { .. })), "{name}");
    }
    let r = run(&p.job("lying-bomb.zip"));
    assert!(r.is_err(), "{r:?}");
    assert_eq!(p.items(), [""; 0]);
}

#[test]
fn cancel_leaves_nothing() {
    let p = Place::new();
    let prog = Progress::default();
    let job = Job { allow_big: true, ..p.job("bomb.zip") };
    std::thread::scope(|s| {
        let run = s.spawn(|| engine::extract(&job, &prog));
        while prog.fraction() < 0.05 {
            std::thread::yield_now();
        }
        prog.cancel.store(true, Relaxed);
        assert_eq!(run.join().unwrap().unwrap_err(), Fail::Cancelled);
    });
    assert_eq!(p.items(), [""; 0]);
}

#[test]
fn only_what_was_chosen() {
    let p = Place::new();
    for name in ["plain.7z", "deflate64.zip"] {
        let list = engine::list(&fixture(name), None, "").unwrap();
        let only: HashSet<_> = list.iter().filter(|e| e.name.ends_with("b.bin")).map(|e| e.index).collect();
        let r = run(&Job { only: Some(only), ..p.job(name) }).unwrap();
        assert_eq!((r.files, names(&r.path)), (1, vec!["b.bin".to_string()]), "{name}");
    }
}
