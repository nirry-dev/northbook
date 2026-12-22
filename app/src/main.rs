#![windows_subsystem = "windows"]

use eframe::egui;
use northbook::ui::{App, Settings};
use northbook::win;
use std::panic::{AssertUnwindSafe, catch_unwind};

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

/// Two windows would write over each other's settings and orders. True when another one is open.
fn second() -> bool {
    if !win::first() {
        // It may still be starting, and have no window yet.
        if !(0..20).any(|_| win::raise() || { std::thread::sleep(std::time::Duration::from_millis(250)); false }) {
            win::tell("Northbook is already running, but its window can't be found. End it in Task Manager, then open it again.");
        }
        return true;
    }
    // One from before there could be only one doesn't say that it is there.
    let old = win::open();
    if old {
        win::tell("An older version of Northbook is still open. Close its window, then open Northbook again.");
        win::raise();
    }
    old
}

fn main() {
    if second() {
        return;
    }
    keep_crashes();
    // A different simulated day each launch; the README says how to replay one.
    let seed = std::env::args().nth(1).and_then(|s| s.parse().ok()).unwrap_or_else(|| std::time::UNIX_EPOCH.elapsed().map_or(2082, |d| d.as_secs() as u32 % 100_000));
    let icon = eframe::icon_data::from_png_bytes(include_bytes!("../assets/icon.png")).expect("embedded icon");
    let view = egui::ViewportBuilder::default().with_title("Northbook").with_app_id("Northbook").with_inner_size([1440.0, 900.0]).with_min_inner_size([1180.0, 760.0]).with_icon(icon);
    let opts = eframe::NativeOptions { viewport: view, renderer: eframe::Renderer::Wgpu, centered: true, ..Default::default() };
    let ran = catch_unwind(AssertUnwindSafe(|| eframe::run_native("Northbook", opts, Box::new(move |c| Ok(Box::new(App::new(&c.egui_ctx, Settings::path(), seed, true)))))));
    match ran {
        Ok(Ok(())) => {}
        Ok(Err(e)) => win::tell(&format!("Northbook could not open its window: {e}\n\nNew drivers for your graphics card may help.")),
        Err(_) => win::tell("Northbook has stopped because of a fault. If you had orders open, look in TWS.\n\nOpen Northbook again to go on. What happened is in crash.txt, in the folder Northbook under %LOCALAPPDATA%."),
    }
}
