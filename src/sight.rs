//! Whether any of the window can be seen. What nobody sees is not drawn.

#[cfg(windows)]
mod windows {
    use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering::Relaxed};
    use std::time::Duration;
    use windows_sys::Win32::Foundation::{POINT, RECT};
    use windows_sys::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
    use windows_sys::Win32::UI::WindowsAndMessaging::*;

    static WINDOW: AtomicIsize = AtomicIsize::new(0);
    static SEEN: AtomicBool = AtomicBool::new(true);

    /// Looks after this window from now on. It has a thread of its own, because Windows may ask
    /// the window something before it answers.
    pub fn watch(window: isize) {
        if WINDOW.swap(window, Relaxed) != 0 {
            return;
        }
        _ = std::thread::Builder::new().name("sight".into()).spawn(|| loop {
            // It comes back at once, and may go on a little after it was covered.
            let now = in_sight(WINDOW.load(Relaxed));
            SEEN.store(now, Relaxed);
            std::thread::sleep(Duration::from_millis(if now { 500 } else { 120 }));
        });
    }

    pub fn seen() -> bool {
        SEEN.load(Relaxed)
    }

    fn in_sight(window: isize) -> bool {
        let window = window as *mut core::ffi::c_void;
        unsafe {
            if IsWindow(window) == 0 || GetForegroundWindow() == window {
                return true;
            }
            if IsIconic(window) != 0 || IsWindowVisible(window) == 0 {
                return false;
            }
            let (mut cloaked, mut r) = (0u32, RECT { left: 0, top: 0, right: 0, bottom: 0 });
            DwmGetWindowAttribute(window, DWMWA_CLOAKED as u32, (&raw mut cloaked).cast(), 4);
            if cloaked != 0 || GetWindowRect(window, &mut r) == 0 {
                return false;
            }
            let (wide, high) = (r.right - r.left, r.bottom - r.top);
            // The middles of small fields, close enough for every corner that looks out.
            (0..ACROSS * DOWN).any(|i| {
                let at = POINT { x: r.left + wide * (2 * (i % ACROSS) + 1) / (2 * ACROSS), y: r.top + high * (2 * (i / ACROSS) + 1) / (2 * DOWN) };
                let top = GetAncestor(WindowFromPoint(at), GA_ROOT);
                top == window || !top.is_null() && lets_through(top)
            })
        }
    }

    /// Whether what lies behind a window can be seen through it. Browsers are often made of
    /// layers, but of solid ones.
    unsafe fn lets_through(window: *mut core::ffi::c_void) -> bool {
        unsafe {
            let (mut key, mut alpha, mut flags) = (0, 0, 0);
            GetWindowLongPtrW(window, GWL_EXSTYLE) & WS_EX_LAYERED as isize != 0
                && (GetLayeredWindowAttributes(window, &mut key, &mut alpha, &mut flags) == 0 || flags & LWA_COLORKEY != 0 || flags & LWA_ALPHA != 0 && alpha < 255)
        }
    }

    const ACROSS: i32 = 12;
    const DOWN: i32 = 8;
}

#[cfg(windows)]
pub use windows::{seen, watch};

/// A Mac does not ask a covered window for pictures anyway.
#[cfg(not(windows))]
pub fn seen() -> bool {
    true
}
