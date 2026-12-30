//! Turns the names stored inside an archive into names that are safe to create.
use encoding_rs::Encoding;

/// A stored name as path parts that can only ever land inside the output folder.
/// None means the name tries to climb out of it, or is empty.
pub fn safe_parts(name: &str) -> Option<Vec<String>> {
    let mut parts = Vec::new();
    for raw in name.split(['/', '\\']) {
        if raw.is_empty() || raw == "." {
            continue;
        }
        // Windows ignores trailing dots and spaces, so ".. " would also climb out.
        if raw.trim_end_matches(['.', ' ']).is_empty() && raw.starts_with("..") {
            return None;
        }
        parts.push(safe_part(raw));
    }
    (!parts.is_empty()).then_some(parts)
}

fn safe_part(raw: &str) -> String {
    let mut s: String = raw
        .chars()
        .map(|c| match c {
            // ':' would reach a drive or a hidden alternate data stream
            ':' | '*' | '?' | '"' | '<' | '>' | '|' => '_',
            // Direction overrides make "exe.pdf" out of "fdp.exe"
            '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' => '_',
            c if c.is_control() => '_',
            c => c,
        })
        .collect();
    let kept = s.trim_end_matches(['.', ' ']).len();
    s.truncate(kept);
    if s.is_empty() {
        s.push('_');
    }
    let stem = s.split('.').next().unwrap_or("").trim_end().to_uppercase();
    let device = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$")
        || ((stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.chars().count() == 4
            && stem.chars().last().is_some_and(|c| c.is_ascii_digit() || "¹²³".contains(c)));
    if device {
        s.insert(0, '_');
    }
    shorten(&s, 200)
}

/// Keep the extension when a name is too long for the disk.
fn shorten(s: &str, max: usize) -> String {
    if s.len() <= max {
        return s.to_string();
    }
    let ext = s.rfind('.').map(|i| &s[i..]).filter(|e| e.len() <= 20).unwrap_or("");
    let mut end = max - ext.len();
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}{ext}", &s[..end])
}

/// "report.pdf" -> "report (2).pdf"
pub fn numbered(name: &str, n: usize, is_dir: bool) -> String {
    if n < 2 {
        return name.to_string();
    }
    match name.rfind('.') {
        Some(i) if i > 0 && !is_dir => format!("{} ({n}){}", &name[..i], &name[i..]),
        _ => format!("{name} ({n})"),
    }
}

pub const ENCODINGS: &[(&str, &str)] = &[
    ("Automatic", ""),
    ("Japanese", "shift_jis"),
    ("Chinese (simplified)", "gb18030"),
    ("Chinese (traditional)", "big5"),
    ("Korean", "euc-kr"),
    ("Cyrillic", "ibm866"),
    ("Western", "windows-1252"),
    ("Unicode", "utf-8"),
];

/// Old zips store names in the maker's local encoding without saying which.
/// Look at all of them together to work it out. None means plain DOS names.
pub fn guess<'a>(names: impl Iterator<Item = &'a [u8]> + Clone) -> Option<&'static Encoding> {
    let odd = names.filter(|n| !n.is_ascii());
    if odd.clone().all(|n| std::str::from_utf8(n).is_ok()) {
        return Some(encoding_rs::UTF_8);
    }
    let mut detector = chardetng::EncodingDetector::new(chardetng::Iso2022JpDetection::Deny);
    for name in odd {
        detector.feed(name, false);
        detector.feed(b"\n", false);
    }
    detector.feed(b"", true);
    let found = detector.guess(None, chardetng::Utf8Detection::Deny);
    (found != encoding_rs::WINDOWS_1252).then_some(found)
}
