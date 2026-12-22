//! The few things Northbook asks of Windows itself.

use std::sync::Mutex;

#[link(name = "kernel32")]
unsafe extern "system" {
    fn SetThreadExecutionState(flags: u32) -> u32;
    fn CreateMutexW(security: *const u8, owned: i32, name: *const u16) -> isize;
}

#[link(name = "user32")]
unsafe extern "system" {
    fn MessageBoxW(window: isize, text: *const u16, title: *const u16, kind: u32) -> i32;
    fn FindWindowW(class: *const u16, title: *const u16) -> isize;
    fn ShowWindow(window: isize, how: i32) -> i32;
    fn SetForegroundWindow(window: isize) -> i32;
    fn IsIconic(window: isize) -> i32;
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

/// Keep this computer from going to sleep by itself, or let it. The screen may still go dark. Windows counts this for the
/// thread that asks, so always call it from the same one.
pub fn stay_awake(on: bool) {
    static IS: Mutex<bool> = Mutex::new(false);
    let mut is = IS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if *is != on {
        const CONTINUOUS: u32 = 0x8000_0000;
        const SYSTEM: u32 = 1;
        // SAFETY: takes and returns plain numbers.
        unsafe { SetThreadExecutionState(if on { CONTINUOUS | SYSTEM } else { CONTINUOUS }) };
        *is = on;
    }
}

/// Whether this is the first Northbook of this user, from now until it ends.
pub fn first() -> bool {
    const ALREADY_EXISTS: i32 = 183;
    let name = wide("Local\\Northbook window");
    // SAFETY: the name ends in a zero and outlives the call. The handle is kept until Windows closes it with the program.
    let h = unsafe { CreateMutexW(std::ptr::null(), 0, name.as_ptr()) };
    h == 0 || std::io::Error::last_os_error().raw_os_error() != Some(ALREADY_EXISTS)
}

/// A Northbook window that is open, or 0.
fn window() -> isize {
    let (class, title) = (wide("Window Class"), wide("Northbook"));
    // SAFETY: both names end in a zero and outlive the call.
    unsafe { FindWindowW(class.as_ptr(), title.as_ptr()) }
}

/// Whether a Northbook window is open.
pub fn open() -> bool {
    window() != 0
}

/// Bring the Northbook window that is open to the front. False when there is none.
pub fn raise() -> bool {
    const RESTORE: i32 = 9;
    let w = window();
    if w != 0 {
        // SAFETY: the handle came from Windows and is only handed back to it. Windows ignores one that is gone.
        unsafe {
            if IsIconic(w) != 0 {
                ShowWindow(w, RESTORE);
            }
            SetForegroundWindow(w);
        }
    }
    w != 0
}

/// Say something without a window of our own, and wait until it is read.
pub fn tell(text: &str) {
    const WARNING: u32 = 0x30;
    /// Above other windows, or it could open behind them and never be seen.
    const FRONT: u32 = 0x1_0000 | 0x4_0000;
    let (text, title) = (wide(text), wide("Northbook"));
    // SAFETY: both texts end in a zero and outlive the call.
    unsafe { MessageBoxW(0, text.as_ptr(), title.as_ptr(), WARNING | FRONT) };
}
