#![allow(dead_code)]
use egui_kittest::Harness;
use northbook::ui::{App, Tab};

pub type H = Harness<'static, App>;

/// The app without its background thread or saved settings, warmed up on a fixed day.
pub fn open(size: [f32; 2], seed: u32) -> H {
    open_at(size, seed, 0.25)
}

/// The same with a frame every `dt` seconds. A click takes three frames, so only short ones are as quick as a person.
pub fn open_at(size: [f32; 2], seed: u32, dt: f32) -> H {
    build(size, seed, dt, None)
}

/// A folder that goes when the test ends.
pub struct Dir(pub std::path::PathBuf);
impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The app with each day's returns beside its settings, or none where they have not been made.
pub fn open_daily(size: [f32; 2], seed: u32) -> Option<(H, Dir)> {
    let f = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../data/returns.bin");
    if !f.exists() {
        println!("skipped: data/returns.bin is made from your own prices, see the README");
        return None;
    }
    static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let k = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = Dir(std::env::temp_dir().join(format!("northbook-daily-{}-{k}", std::process::id())));
    std::fs::create_dir_all(&dir.0).unwrap();
    std::fs::copy(f, dir.0.join("returns.bin")).unwrap();
    let h = build(size, seed, 0.25, Some(dir.0.join("settings.json")));
    assert!(h.state().lab.daily);
    Some((h, dir))
}

/// An empty folder for one test, gone when it ends.
pub fn folder(name: &str) -> Dir {
    let dir = Dir(std::env::temp_dir().join(format!("northbook-{name}-{}", std::process::id())));
    let _ = std::fs::remove_dir_all(&dir.0);
    std::fs::create_dir_all(&dir.0).unwrap();
    dir
}

pub fn build(size: [f32; 2], seed: u32, dt: f32, path: Option<std::path::PathBuf>) -> H {
    let mut h = Harness::builder().with_size(size).with_step_dt(dt).with_max_steps(60).wgpu().build_eframe(move |c| App::new(&c.egui_ctx, path, seed, false));
    h.state().world.lock().unwrap().warm_up();
    h.run_steps(2);
    h
}

/// Let the simulated market run.
pub fn run(h: &mut H, secs: f64) {
    h.state().world.lock().unwrap().run_for(secs);
    h.run_steps(2);
}

pub fn tab(h: &mut H, t: Tab) {
    h.state_mut().tab = t;
    h.run_steps(2);
}

/// Wait for execution runs to finish.
pub fn settle(h: &mut H) {
    h.run_steps(2);
    let t = std::time::Instant::now();
    while h.state().exec.busy() && t.elapsed().as_secs() < 60 {
        std::thread::sleep(std::time::Duration::from_millis(20));
        h.run_steps(1);
    }
    h.run_steps(2);
}
