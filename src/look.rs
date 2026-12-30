//! Shows what is inside an archive, and picks files from it.
use std::collections::{BTreeMap, HashSet};
use std::path::PathBuf;
use std::sync::mpsc::Receiver;

use eframe::egui::{self, RichText, Sense, vec2};
use zipwell::engine::{self, Entry, Fail, size_text};
use zipwell::names::ENCODINGS;

use crate::style;

type Listing = Result<Vec<Entry>, Fail>;

pub struct Look {
    pub archive: PathBuf,
    pub password: Option<String>,
    pub encoding: usize,
    waiting: Option<Receiver<(Listing, Option<String>)>>,
    result: Listing,
    typed: String,
    folder: String, // "" or "a/b/"
    find: String,
    chosen: HashSet<usize>,
    rows: Vec<Row>,
    stale: bool,
}

struct Row {
    label: String,
    /// The folder it leads to
    into: Option<String>,
    entries: Vec<usize>,
    size: Option<u64>,
    date: String,
}

pub enum Ask {
    Nothing,
    Back,
    Extract(Option<HashSet<usize>>),
    Open(usize),
}

impl Look {
    pub fn new(archive: PathBuf, passwords: &[String], ctx: &egui::Context) -> Self {
        let mut look = Look {
            archive, password: None, encoding: 0, waiting: None, result: Ok(vec![]), typed: String::new(),
            folder: String::new(), find: String::new(), chosen: HashSet::new(), rows: vec![], stale: true,
        };
        look.load(passwords.to_vec(), ctx);
        look
    }

    fn load(&mut self, passwords: Vec<String>, ctx: &egui::Context) {
        let (send, receive) = std::sync::mpsc::channel();
        let (archive, encoding, ctx) = (self.archive.clone(), ENCODINGS[self.encoding].1, ctx.clone());
        std::thread::spawn(move || {
            let mut result = (engine::list(&archive, None, encoding), None);
            for p in passwords.iter().rev() {
                if !matches!(result.0, Err(Fail::NeedPassword { .. })) {
                    break;
                }
                result = (engine::list(&archive, Some(p), encoding), Some(p.clone()));
            }
            let _ = send.send(result);
            ctx.request_repaint();
        });
        self.waiting = Some(receive);
    }

    fn fill(&mut self) {
        self.stale = false;
        self.rows.clear();
        let Ok(all) = &self.result else { return };
        let find = self.find.to_lowercase();
        let mut folders: BTreeMap<&str, Row> = BTreeMap::new();
        let mut files = Vec::new();
        for e in all {
            let name = e.name.trim_start_matches("./").trim_start_matches('/');
            let file = |label: &str| Row {
                label: label.into(), into: None, entries: vec![e.index], size: e.size,
                date: e.modified.map(|t| chrono::DateTime::<chrono::Local>::from(t).format("%Y-%m-%d %H:%M").to_string()).unwrap_or_default(),
            };
            if !find.is_empty() {
                if !e.is_dir && name.to_lowercase().contains(&find) {
                    files.push(file(name));
                }
                continue;
            }
            let Some(rest) = name.strip_prefix(&self.folder) else { continue };
            match rest.split_once('/') {
                None if rest.is_empty() => {}
                None if !e.is_dir => files.push(file(rest)),
                inner => {
                    let sub = inner.map_or(rest, |(s, _)| s);
                    let row = folders.entry(sub).or_insert_with(|| Row {
                        label: sub.into(), into: Some(format!("{}{sub}/", self.folder)),
                        entries: vec![], size: Some(0), date: String::new(),
                    });
                    row.entries.push(e.index);
                    row.size = row.size.zip(if e.is_dir { Some(0) } else { e.size }).map(|(a, b)| a.saturating_add(b));
                }
            }
        }
        files.sort_by_cached_key(|r| r.label.to_lowercase());
        let mut folders: Vec<_> = folders.into_values().collect();
        folders.sort_by_cached_key(|r| r.label.to_lowercase());
        self.rows = folders;
        self.rows.append(&mut files);
    }

    pub fn show(&mut self, ui: &mut egui::Ui, dest: &str) -> Ask {
        let c = style::colors(ui);
        let mut ask = Ask::Nothing;
        if let Some((result, password)) = self.waiting.as_ref().and_then(|w| w.try_recv().ok()) {
            self.waiting = None;
            self.result = result;
            self.password = password;
            self.stale = true;
        }
        ui.horizontal(|ui| {
            if ui.button("Back").clicked() {
                ask = Ask::Back;
            }
            let name = self.archive.file_name().unwrap_or_default().to_string_lossy();
            ui.add(egui::Label::new(RichText::new(name).family(style::bold()).size(16.0)).truncate());
        });
        if self.waiting.is_some() {
            ui.centered_and_justified(|ui| ui.spinner());
            return ask;
        }
        match self.result.clone().err() {
            Some(Fail::NeedPassword { wrong }) => {
                ui.add_space(12.0);
                ui.label(if wrong { "That password didn't work. Try again:" } else { "The file list is locked with a password:" });
                if let Some(p) = password_box(ui, &mut self.typed) {
                    self.load(vec![p], &ui.ctx().clone());
                }
                return ask;
            }
            Some(why) => {
                ui.add_space(12.0);
                ui.label(RichText::new(fail_text(&why)).color(c.warn));
                if style::primary(ui, "Extract anyway").clicked() {
                    ask = Ask::Extract(None);
                }
                return ask;
            }
            None => {}
        }

        ui.horizontal(|ui| {
            let find = ui.add(egui::TextEdit::singleline(&mut self.find).hint_text("Search").desired_width(180.0).margin(vec2(8.0, 6.0)));
            if find.changed() {
                self.stale = true;
            }
            let before = self.encoding;
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                egui::ComboBox::from_id_salt("encoding").selected_text(ENCODINGS[self.encoding].0).show_ui(ui, |ui| {
                    for (i, (name, _)) in ENCODINGS.iter().enumerate() {
                        ui.selectable_value(&mut self.encoding, i, *name);
                    }
                });
                ui.label(RichText::new("Names look wrong?").color(c.soft).small());
            });
            if self.encoding != before {
                self.folder.clear();
                self.chosen.clear();
                self.load(self.password.clone().into_iter().collect(), &ui.ctx().clone());
            }
        });
        if self.find.is_empty() && !self.folder.is_empty() {
            let mut go = None;
            ui.horizontal_wrapped(|ui| {
                if style::quiet(ui, "All files").clicked() {
                    go = Some(String::new());
                }
                let mut path = String::new();
                for part in self.folder.trim_end_matches('/').split('/') {
                    path = format!("{path}{part}/");
                    ui.label(RichText::new("/").color(c.soft));
                    if path == self.folder {
                        ui.label(part);
                    } else if style::quiet(ui, part).clicked() {
                        go = Some(path.clone());
                    }
                }
            });
            if let Some(to) = go {
                self.folder = to;
                self.stale = true;
            }
        }
        if self.stale {
            self.fill();
        }

        let list_height = ui.available_height() - 54.0;
        let mut go = None;
        egui::Frame::new().fill(c.card).stroke(egui::Stroke::new(1.0, c.line)).corner_radius(8).inner_margin(4).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.set_height(list_height - 10.0);
            if self.rows.is_empty() {
                ui.centered_and_justified(|ui| ui.label(RichText::new(if self.find.is_empty() { "Nothing here" } else { "No files match" }).color(c.soft)));
                return;
            }
            ui.spacing_mut().item_spacing.y = 0.0;
            let area = egui::ScrollArea::vertical().auto_shrink(false).id_salt((&self.folder, self.find.is_empty()));
            area.show_rows(ui, 30.0, self.rows.len(), |ui, range| {
                for row in &self.rows[range] {
                    let (rect, r) = ui.allocate_exact_size(vec2(ui.available_width(), 30.0), Sense::click());
                    r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &row.label));
                    if r.hovered() || r.has_focus() {
                        ui.painter().rect_filled(rect, 5.0, c.tint);
                    }
                    let inner = rect.shrink2(vec2(8.0, 0.0));
                    let mut all = !row.entries.is_empty() && row.entries.iter().all(|i| self.chosen.contains(i));
                    let tick = egui::Rect::from_min_size(inner.min, vec2(22.0, 30.0));
                    if ui.put(tick, egui::Checkbox::without_text(&mut all)).changed() {
                        for i in &row.entries {
                            if all { self.chosen.insert(*i); } else { self.chosen.remove(i); }
                        }
                    }
                    let mark = inner.left_center() + vec2(38.0, 0.0);
                    if row.into.is_some() { style::folder_mark(ui, mark, c.accent) } else { style::file_mark(ui, mark, c.soft) }
                    let font = egui::FontId::proportional(14.0);
                    let small = egui::FontId::proportional(12.5);
                    let wide = inner.width() > 480.0;
                    let right = inner.right_center();
                    if wide {
                        ui.painter().text(right, egui::Align2::RIGHT_CENTER, &row.date, small.clone(), c.soft);
                    }
                    let size_x = if wide { 130.0 } else { 0.0 };
                    ui.painter().text(right - vec2(size_x, 0.0), egui::Align2::RIGHT_CENTER, row.size.map(size_text).unwrap_or_default(), small, c.soft);
                    let room = inner.width() - 56.0 - size_x - 80.0;
                    let mut job = egui::text::LayoutJob::simple_singleline(row.label.clone(), font, c.text);
                    job.wrap = egui::text::TextWrapping::truncate_at_width(room);
                    let text = ui.painter().layout_job(job);
                    ui.painter().galley(inner.left_center() + vec2(56.0, -text.size().y / 2.0), text, c.text);
                    let enter = r.has_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    match &row.into {
                        Some(to) if r.clicked() || enter => go = Some(to.clone()),
                        None if r.double_clicked() || enter => ask = Ask::Open(row.entries[0]),
                        None => {
                            r.on_hover_text_at_pointer("Double-click to open");
                        }
                        _ => {}
                    }
                }
            });
        });
        if let Some(to) = go {
            self.folder = to;
            self.stale = true;
        }

        ui.horizontal(|ui| {
            let n = self.chosen.len();
            if n == 0 {
                if style::primary(ui, "Extract all").clicked() {
                    ask = Ask::Extract(None);
                }
            } else {
                if style::primary(ui, "Extract selected").clicked() {
                    ask = Ask::Extract(Some(self.chosen.clone()));
                }
                if ui.button("Clear").clicked() {
                    self.chosen.clear();
                }
            }
            ui.add(egui::Label::new(RichText::new(format!("to {dest}")).color(c.soft)).truncate());
        });
        ask
    }
}

/// Some(password) once it is entered.
pub fn password_box(ui: &mut egui::Ui, typed: &mut String) -> Option<String> {
    ui.horizontal(|ui| {
        let id = ui.scope_id().with("password");
        let show: bool = ui.data(|d| d.get_temp(id)).unwrap_or(false);
        let field = ui.add(egui::TextEdit::singleline(typed).password(!show).hint_text("Password").desired_width(200.0).margin(vec2(8.0, 6.0)));
        if ui.memory(|m| m.focused().is_none()) && !field.lost_focus() {
            field.request_focus();
        }
        let enter = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        let go = style::primary(ui, "Unlock").clicked();
        if style::quiet(ui, if show { "Hide" } else { "Show" }).clicked() {
            ui.data_mut(|d| d.insert_temp(id, !show));
        }
        ((enter || go) && !typed.is_empty()).then(|| std::mem::take(typed))
    }).inner
}

pub fn fail_text(why: &Fail) -> String {
    match why {
        Fail::NeedPassword { wrong: false } => "This archive needs a password".into(),
        Fail::NeedPassword { wrong: true } => "That password didn't work. Try again".into(),
        Fail::Suspicious { size } => format!(
            "Stopped: this small file unpacks to {} or more. Traps called zip bombs do that to fill up a disk", size_text(*size)),
        Fail::CantWrite(dir) => format!("Windows doesn't allow saving files in {}", dir.display()),
        Fail::Cancelled => "Cancelled".into(),
        Fail::Other(text) => text.clone(),
    }
}
