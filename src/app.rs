use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering::Relaxed;
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use eframe::egui::{self, Align, Layout, RichText, Sense, vec2};
use zipwell::engine::{self, Fail, Job, Outcome, Progress, size_text};
use zipwell::instance::{self, Action, Request};
use zipwell::{names, os, settings, update};

use crate::look::{Ask, Look, fail_text, password_box};
use crate::style;

enum State {
    Waiting,
    Working(Instant),
    Done(Outcome),
    Failed(Fail),
}

struct Item {
    id: usize,
    job: Job,
    state: Arc<Mutex<State>>,
    prog: Arc<Progress>,
    typed: String,
    /// Taken out to be opened, not to be kept
    peek: bool,
    handled: bool,
}

pub struct App {
    settings: settings::Settings,
    items: Vec<Item>,
    look: Option<Look>,
    show_settings: bool,
    /// Shared with the workers, so one password can open a whole batch.
    passwords: Arc<Mutex<Vec<String>>>,
    requests: Receiver<Request>,
    /// Opened from Explorer to do one thing: go away again when it is done.
    leave: bool,
    next_id: usize,
    /// What the last look for updates found; empty while it runs
    news: Arc<Mutex<Option<String>>>,
}

const ENDINGS: &[&str] = &["zip", "rar", "7z", "tar", "gz", "tgz", "bz2", "tbz2", "xz", "txz", "zst", "jar", "cbz", "cbr"];

impl App {
    pub fn new(cc: &eframe::CreationContext, request: Request, inbox: PathBuf) -> Self {
        style::setup(&cc.egui_ctx);
        let (send, requests) = std::sync::mpsc::channel();
        let ctx = cc.egui_ctx.clone();
        std::thread::spawn(move || loop {
            for r in instance::collect(&inbox) {
                if send.send(r).is_err() {
                    return;
                }
                ctx.request_repaint();
            }
            std::thread::sleep(Duration::from_millis(150));
        });
        std::thread::spawn(clear_peeks);
        let mut app = App {
            settings: settings::Settings::load(), items: vec![], look: None, show_settings: false,
            passwords: Default::default(), requests, leave: !request.files.is_empty(), next_id: 0, news: Default::default(),
        };
        app.accept(request, &cc.egui_ctx);
        app
    }

    fn accept(&mut self, r: Request, ctx: &egui::Context) {
        let look = r.action == Action::Look || (r.action == Action::Open && self.settings.look_first);
        if look && let [one] = r.files.as_slice() {
            self.leave = false;
            self.show_settings = false;
            self.look = Some(Look::new(one.clone(), &self.passwords.lock().unwrap(), ctx));
            return;
        }
        for file in r.files {
            self.add(Job { archive: file, ..Default::default() }, false);
        }
    }

    fn dest(&self, archive: &Path) -> PathBuf {
        self.settings.dest.clone().unwrap_or_else(|| archive.parent().unwrap_or(Path::new(".")).into())
    }

    fn add(&mut self, mut job: Job, peek: bool) {
        if job.dest.as_os_str().is_empty() {
            job.dest = self.dest(&job.archive);
        }
        self.next_id += 1;
        self.items.push(Item {
            id: self.next_id, job, state: Arc::new(Mutex::new(State::Waiting)), prog: Default::default(),
            typed: String::new(), peek, handled: false,
        });
    }

    /// Runs the queue one archive at a time; each already uses the whole processor.
    fn work(&mut self, ctx: &egui::Context) {
        if self.items.iter().any(|i| matches!(*i.state.lock().unwrap(), State::Working(_))) {
            ctx.request_repaint_after(Duration::from_millis(60));
            return;
        }
        let Some(item) = self.items.iter().find(|i| matches!(*i.state.lock().unwrap(), State::Waiting)) else { return };
        *item.state.lock().unwrap() = State::Working(Instant::now());
        let (mut job, state, prog, ctx) = (item.job.clone(), item.state.clone(), item.prog.clone(), ctx.clone());
        let passwords = self.passwords.clone();
        let recycle = self.settings.recycle && !item.peek && job.only.is_none();
        std::thread::spawn(move || {
            let known = passwords.lock().unwrap().clone();
            let mut known = known.iter().rev();
            let result = loop {
                let attempt = std::panic::catch_unwind(|| engine::extract(&job, &prog))
                    .unwrap_or_else(|_| Err(Fail::other("The archive is damaged")));
                match (&attempt, known.next()) {
                    // Ask only when none of the passwords used so far fit.
                    (Err(Fail::NeedPassword { .. }), Some(p)) => job.password = Some(p.clone()),
                    _ => break attempt,
                }
            };
            let result = result.map(|mut outcome| {
                if let Some(p) = &job.password {
                    let mut all = passwords.lock().unwrap();
                    all.retain(|q| q != p);
                    all.push(p.clone());
                }
                let split = zipwell::rar::is_split(&job.archive);
                if recycle && outcome.problems.is_empty() && !split && trash::delete(&job.archive).is_err() {
                    outcome.problems.push("The archive couldn't be moved to the Recycle Bin".into());
                }
                outcome
            });
            *state.lock().unwrap() = match result {
                Ok(o) => State::Done(o),
                Err(f) => State::Failed(f),
            };
            ctx.request_repaint();
        });
    }

    /// Open what just finished, and close if that was the whole errand.
    fn follow_up(&mut self, ctx: &egui::Context) {
        for item in self.items.iter_mut().filter(|i| !i.handled) {
            if let State::Done(o) = &*item.state.lock().unwrap() {
                item.handled = true;
                if item.peek {
                    // It can sit in the folders that it had in the archive.
                    let mut path = o.path.clone();
                    while let Some(inner) = std::fs::read_dir(&path).ok().and_then(|mut d| d.next()?.ok()) {
                        path = inner.path();
                    }
                    if !os::open(&path) {
                        os::reveal(&path); // no program for this kind of file
                    }
                } else if self.settings.open_folder {
                    os::reveal(&o.path);
                }
            }
        }
        self.items.retain(|i| !(i.peek && matches!(*i.state.lock().unwrap(), State::Done(_))));
        let clean = self.items.iter().all(|i| matches!(&*i.state.lock().unwrap(), State::Done(o) if o.problems.is_empty()));
        if self.leave && clean {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }

    fn home(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.heading("Zipwell");
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.button("Settings").clicked() {
                    self.show_settings = true;
                    self.leave = false;
                }
                let over = |i: &Item| matches!(*i.state.lock().unwrap(), State::Done(_) | State::Failed(Fail::Cancelled | Fail::Other(_)));
                if self.items.len() > 1 && self.items.iter().any(over) && ui.button("Clear finished").clicked() {
                    self.items.retain(|i| !over(i));
                }
            });
        });
        let hovering = ui.input(|i| !i.raw.hovered_files.is_empty());
        let height = if self.items.is_empty() { ui.available_height() } else { 84.0 };
        self.drop_zone(ui, height, hovering);
        ui.add_space(2.0);
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            let mut look = None;
            for item in &mut self.items {
                let id = item.id;
                ui.push_id(id, |ui| style::card(ui, |ui| row(ui, item, &mut look, &mut self.leave)));
            }
            if let Some(archive) = look {
                self.look = Some(Look::new(archive, &self.passwords.lock().unwrap(), ui.ctx()));
            }
        });
    }

    fn drop_zone(&mut self, ui: &mut egui::Ui, height: f32, hovering: bool) {
        let c = style::colors(ui);
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
        ui.painter().rect_filled(rect, 10.0, if hovering { c.tint } else { c.card });
        style::dashed(ui, rect, if hovering { c.accent } else { c.line });
        let small = height < 120.0;
        let mut inner = ui.new_child(egui::UiBuilder::new().max_rect(rect.shrink(12.0)).layout(Layout::top_down(Align::Center)));
        let ui = &mut inner;
        if !small {
            ui.add_space((height - 24.0 - 190.0).max(0.0) / 2.0);
            let (mark, _) = ui.allocate_exact_size(vec2(64.0, 64.0), Sense::hover());
            style::zipper(ui, mark.center(), 64.0, c.accent, c.card);
            ui.add_space(6.0);
        }
        ui.label(RichText::new("Drop archives here to extract them").family(style::bold()).size(if small { 14.0 } else { 17.0 }));
        if style::primary(ui, "Choose files").clicked()
            && let Some(files) = rfd::FileDialog::new().add_filter("Archives", ENDINGS).add_filter("All files", &["*"]).pick_files()
        {
            self.leave = false;
            self.accept(Request { action: Action::Open, files }, &ui.ctx().clone());
        }
        if !small {
            ui.label(RichText::new("Zip, RAR, 7z, tar, gz, bz2, xz and zst").color(c.soft).small());
        }
    }

    fn settings_page(&mut self, ui: &mut egui::Ui) {
        let c = style::colors(ui);
        ui.horizontal(|ui| {
            if ui.button("Back").clicked() {
                self.show_settings = false;
            }
            ui.heading("Settings");
        });
        let before = self.settings.clone();
        let s = &mut self.settings;
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            style::card(ui, |ui| {
                ui.label(RichText::new("When I open an archive").family(style::bold()));
                ui.radio_value(&mut s.look_first, false, "Extract it right away");
                ui.radio_value(&mut s.look_first, true, "Show me what's inside first");
            });
            style::card(ui, |ui| {
                ui.label(RichText::new("Put the files").family(style::bold()));
                if ui.radio(s.dest.is_none(), "Next to the archive").clicked() {
                    s.dest = None;
                }
                let text = s.dest.as_ref().map_or("In one folder…".into(), |d| format!("In {}", d.display()));
                if ui.radio(s.dest.is_some(), text).clicked()
                    && let Some(d) = rfd::FileDialog::new().pick_folder()
                {
                    s.dest = Some(d);
                }
            });
            style::card(ui, |ui| {
                ui.label(RichText::new("When it's done").family(style::bold()));
                ui.checkbox(&mut s.open_folder, "Open the extracted files");
                ui.checkbox(&mut s.recycle, "Move the archive to the Recycle Bin");
            });
            style::card(ui, |ui| {
                ui.label(RichText::new("Open archives with Zipwell").family(style::bold()));
                ui.label(RichText::new("Windows lets only you choose this. Pick Zipwell for .zip, .rar and the others on the page that opens.").color(c.soft));
                if ui.button("Open Windows default apps").clicked() && !os::default_apps() {
                    os::alert("Open Windows Settings, then Apps, then Default apps, and look for Zipwell.");
                }
            });
            style::card(ui, |ui| {
                ui.label(RichText::new("Updates").family(style::bold()));
                ui.checkbox(&mut s.auto_update, "Install new versions automatically, when Zipwell is closed");
                ui.horizontal(|ui| {
                    let found = self.news.lock().unwrap().clone();
                    let busy = found.as_deref() == Some("");
                    if ui.add_enabled(!busy, egui::Button::new(if busy { "Checking" } else { "Check now" })).clicked() {
                        *self.news.lock().unwrap() = Some(String::new());
                        look_for_updates(self.news.clone(), ui.ctx().clone());
                    }
                    ui.label(RichText::new(found.unwrap_or_default()).color(c.soft));
                });
            });
            ui.label(RichText::new(concat!("Zipwell ", env!("CARGO_PKG_VERSION"), ". RAR support uses UnRAR source code by Alexander Roshal.")).color(c.soft).small());
        });
        if *s != before {
            s.save();
        }
    }
}

fn row(ui: &mut egui::Ui, item: &mut Item, look: &mut Option<PathBuf>, leave: &mut bool) {
    let c = style::colors(ui);
    let mut state = item.state.lock().unwrap();
    let mut retry = false;
    let name = item.job.archive.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let title = |ui: &mut egui::Ui| ui.add(egui::Label::new(RichText::new(&name).family(style::bold())).truncate());
    match &*state {
        State::Waiting => {
            title(ui);
            ui.label(RichText::new("Waiting").color(c.soft));
        }
        State::Working(since) => {
            ui.horizontal(|ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let stopping = item.prog.cancel.load(Relaxed);
                    if ui.add_enabled(!stopping, egui::Button::new(if stopping { "Stopping" } else { "Cancel" })).clicked() {
                        item.prog.cancel.store(true, Relaxed);
                    }
                    ui.with_layout(Layout::left_to_right(Align::Center), title);
                });
            });
            let f = item.prog.fraction();
            style::bar(ui, f);
            let secs = since.elapsed().as_secs_f32();
            let mut text = format!("{:.0}%", f * 100.0);
            if secs > 2.0 && f > 0.01 {
                let left = secs / f * (1.0 - f);
                text += &if left < 60.0 { format!(", {:.0} seconds left", left.max(1.0)) } else { format!(", {:.0} min left", (left / 60.0).ceil()) };
            }
            ui.label(RichText::new(text).color(c.soft));
        }
        State::Done(o) => {
            ui.horizontal(|ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.button("Show files").clicked() {
                        os::reveal(&o.path);
                    }
                    ui.with_layout(Layout::left_to_right(Align::Center), title);
                });
            });
            let files = if o.files == 1 { "1 file".into() } else { format!("{} files", o.files) };
            let to = o.path.file_name().unwrap_or_default().to_string_lossy();
            ui.label(RichText::new(format!("{files}, {}, in “{to}”", size_text(o.bytes))).color(c.soft));
            for p in &o.problems {
                ui.label(RichText::new(p).color(c.warn));
            }
        }
        State::Failed(Fail::NeedPassword { wrong }) => {
            title(ui);
            ui.label(fail_text(&Fail::NeedPassword { wrong: *wrong }));
            if let Some(p) = password_box(ui, &mut item.typed) {
                item.job.password = Some(p);
                retry = true;
            }
        }
        State::Failed(why) => {
            title(ui);
            ui.label(RichText::new(fail_text(why)).color(if *why == Fail::Cancelled { c.soft } else { c.warn }));
            ui.horizontal(|ui| match why {
                Fail::Suspicious { .. } => {
                    if ui.button("Look inside").clicked() {
                        *look = Some(item.job.archive.clone());
                    }
                    if ui.button("I trust it, extract").clicked() {
                        item.job.allow_big = true;
                        retry = true;
                    }
                }
                Fail::CantWrite(_) => {
                    if style::primary(ui, "Choose another folder").clicked()
                        && let Some(d) = rfd::FileDialog::new().pick_folder()
                    {
                        item.job.dest = d;
                        retry = true;
                    }
                }
                _ => {
                    if ui.button("Try again").clicked() {
                        retry = true;
                    }
                }
            });
        }
    }
    if retry {
        // Cancelling and then trying again is a choice to stay.
        *leave &= !matches!(*state, State::Failed(Fail::Cancelled));
        item.prog = Default::default();
        *state = State::Waiting;
    }
}

fn look_for_updates(news: Arc<Mutex<Option<String>>>, ctx: egui::Context) {
    std::thread::spawn(move || {
        let text = match update::check() {
            Ok(None) => format!("{} is the newest version", update::VERSION),
            Ok(Some(u)) if update::start() => format!("{} will install when you close Zipwell", u.version),
            Ok(Some(u)) => format!("{} is out, but this copy wasn't installed with the installer", u.version),
            Err(_) => "Couldn't check. Are you online?".into(),
        };
        *news.lock().unwrap() = Some(text);
        ctx.request_repaint();
    });
}

fn peek_folder() -> PathBuf {
    std::env::temp_dir().join("Zipwell")
}

/// Files that were opened straight from an archive, a day later.
fn clear_peeks() {
    for e in std::fs::read_dir(peek_folder()).into_iter().flatten().flatten() {
        let old = e.metadata().and_then(|m| m.modified()).ok()
            .and_then(|t| SystemTime::now().duration_since(t).ok())
            .is_some_and(|age| age > Duration::from_secs(86_400));
        if old {
            let _ = std::fs::remove_dir_all(e.path());
        }
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        while let Ok(r) = self.requests.try_recv() {
            self.accept(r, &ctx);
            ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        }
        let dropped: Vec<PathBuf> = ctx.input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).filter(|p| !p.as_os_str().is_empty()).collect());
        if !dropped.is_empty() {
            self.leave = false;
            self.look = None;
            self.show_settings = false;
            self.accept(Request { action: Action::Extract, files: dropped }, &ctx);
        }

        egui::Frame::new().fill(style::colors(ui).back).inner_margin(16).show(ui, |ui| {
            ui.set_min_size(ui.available_size());
            if self.show_settings {
                self.settings_page(ui);
            } else if let Some(mut look) = self.look.take() {
                let dest = self.dest(&look.archive);
                let ask = look.show(ui, &dest.display().to_string());
                let job = |only: Option<HashSet<usize>>| Job {
                    archive: look.archive.clone(), only, password: look.password.clone(),
                    encoding: names::ENCODINGS[look.encoding].1.into(), ..Default::default()
                };
                match ask {
                    Ask::Nothing => self.look = Some(look),
                    Ask::Back => {}
                    Ask::Extract(only) => self.add(job(only), false),
                    Ask::Open(index) => {
                        let stamp = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_millis());
                        self.add(Job { dest: peek_folder().join(stamp.to_string()), ..job(Some([index].into())) }, true);
                        self.look = Some(look);
                    }
                }
            } else {
                self.home(ui);
            }
        });
        // A file opened from the list can need a password or fail: show that.
        if self.look.is_some() && self.items.iter().any(|i| i.peek && matches!(*i.state.lock().unwrap(), State::Failed(_))) {
            self.look = None;
        }
        self.work(&ctx);
        self.follow_up(&ctx);
    }
}
