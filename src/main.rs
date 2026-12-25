// Without this, Windows opens a console behind the window.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod settings;
mod tabs;

use eframe::egui;

const OPENGL: &str = "--opengl";

fn icon() -> egui::IconData {
    eframe::icon_data::from_png_bytes(include_bytes!("../packaging/icon-256.png"))
        .expect("the icon is a valid PNG")
}

fn main() -> eframe::Result {
    let opengl = std::env::args().any(|a| a == OPENGL);
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("RustyDC")
            .with_app_id("rustydc")
            .with_icon(icon())
            .with_inner_size([1180.0, 760.0])
            .with_min_inner_size([860.0, 560.0]),
        renderer: if opengl {
            eframe::Renderer::Glow
        } else {
            eframe::Renderer::Wgpu
        },
        ..Default::default()
    };
    let result = eframe::run_native(
        "RustyDC",
        options,
        Box::new(|cc| Ok(Box::new(app::App::new(cc)))),
    );
    // Some older machines have OpenGL but nothing newer. A window system can
    // only be started once per process, so try again in a fresh one.
    if result.is_err()
        && !opengl
        && let Ok(exe) = std::env::current_exe()
        && std::process::Command::new(exe).arg(OPENGL).spawn().is_ok()
    {
        return Ok(());
    }
    result
}
