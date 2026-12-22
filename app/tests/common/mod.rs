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
    let mut h = Harness::builder().with_size(size).with_step_dt(dt).with_max_steps(60).wgpu().build_eframe(move |c| App::new(&c.egui_ctx, None, seed, false));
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
