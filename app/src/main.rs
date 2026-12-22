#![windows_subsystem = "windows"]

use eframe::egui;
use northbook::ui::{App, Settings};

/// There is no console to print to, so leave the reason for a crash beside the settings.
fn keep_crashes() {
    let old = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |p| {
        if let Some(f) = Settings::path().map(|p| p.with_file_name("crash.txt")) {
            let _ = std::fs::write(f, format!("{p}\n{}", std::backtrace::Backtrace::force_capture()));
        }
        old(p);
    }));
}

fn main() -> eframe::Result {
    keep_crashes();
    // A different simulated day each launch; the README says how to replay one.
    let seed = std::env::args().nth(1).and_then(|s| s.parse().ok()).unwrap_or_else(|| std::time::UNIX_EPOCH.elapsed().map_or(2082, |d| d.as_secs() as u32 % 100_000));
    let icon = eframe::icon_data::from_png_bytes(include_bytes!("../assets/icon.png")).expect("embedded icon");
    let view = egui::ViewportBuilder::default().with_title("Northbook").with_app_id("Northbook").with_inner_size([1440.0, 900.0]).with_min_inner_size([1180.0, 760.0]).with_icon(icon);
    let opts = eframe::NativeOptions { viewport: view, renderer: eframe::Renderer::Wgpu, centered: true, ..Default::default() };
    eframe::run_native("Northbook", opts, Box::new(move |c| Ok(Box::new(App::new(&c.egui_ctx, Settings::path(), seed, true)))))
}
