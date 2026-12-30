#![windows_subsystem = "windows"]
mod app;
mod look;
mod style;

use eframe::egui;
use zipwell::{instance, settings};

const RENDERER: &str = "ZIPWELL_RENDERER";

fn main() {
    if std::env::args_os().nth(1).is_some_and(|a| a == "--update") {
        return zipwell::update::background(&settings::folder());
    }
    let request = instance::Request::from_args(std::env::args_os().skip(1));
    let Some(instance) = instance::claim(&settings::folder(), &request) else { return };
    if settings::Settings::load().auto_update {
        zipwell::update::start_if_due(&settings::folder());
    }
    let direct3d = std::env::var_os(RENDERER).is_some();
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Zipwell")
            .with_app_id("zipwell")
            .with_inner_size([620.0, 480.0])
            .with_min_inner_size([460.0, 360.0])
            .with_icon(style::icon()),
        renderer: if direct3d { eframe::Renderer::Wgpu } else { eframe::Renderer::Glow },
        centered: true,
        ..Default::default()
    };
    let inbox = instance.inbox();
    let result = eframe::run_native("Zipwell", options, Box::new(move |cc| Ok(Box::new(app::App::new(cc, request, inbox)))));
    drop(instance);
    let Err(error) = result else { return };
    // Remote desktops and virtual machines can lack OpenGL. Start again with Direct3D.
    if !direct3d && let Ok(exe) = std::env::current_exe() {
        let again = std::process::Command::new(exe).args(std::env::args_os().skip(1)).env(RENDERER, "direct3d").spawn();
        if again.is_ok() {
            return;
        }
    }
    zipwell::os::alert(&format!("Zipwell can't draw its window on this computer.\n\n{error}"));
}
