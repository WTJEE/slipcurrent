//! Added by Slipcurrent: when the vsync thread has a reason to ask windows for a frame.
//!
//! The original asks every window for a frame on every vsync, forever. For a player
//! that rests behind other windows this was most of its cost. Here the thread sleeps until a window gets a
//! message, a task runs on the main thread, or something was drawn (an animation goes on
//! as long as it draws). It still looks around four times a second.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Condvar, Mutex, PoisonError};
use std::time::Duration;

/// How many more vsyncs are wanted.
static WANTED: AtomicU32 = AtomicU32::new(3);
static DOOR: Mutex<()> = Mutex::new(());
static BELL: Condvar = Condvar::new();

const REST: Duration = Duration::from_millis(250);

/// Asks for the next few vsyncs.
pub(crate) fn wake() {
    wake_for(3);
}

pub(crate) fn wake_for(vsyncs: u32) {
    if WANTED.fetch_max(vsyncs, Ordering::AcqRel) == 0 {
        let _door = DOOR.lock().unwrap_or_else(PoisonError::into_inner);
        BELL.notify_all();
    }
}

/// Returns at once while vsyncs are wanted, and otherwise sleeps until they are.
pub(crate) fn rest() {
    let door = DOOR.lock().unwrap_or_else(PoisonError::into_inner);
    if WANTED.load(Ordering::Acquire) == 0 {
        drop(BELL.wait_timeout(door, REST));
    }
    let _ = WANTED.try_update(Ordering::AcqRel, Ordering::Acquire, |n| n.checked_sub(1));
}

/// Whether a message can be the reason for a new picture. Painting is not: it is what
/// the vsync thread itself causes.
pub(crate) fn matters(msg: u32) -> bool {
    use windows::Win32::UI::WindowsAndMessaging::*;
    !matches!(msg, WM_PAINT | WM_NCPAINT | WM_ERASEBKGND | WM_GETICON | WM_GETOBJECT | WM_GETTEXT | WM_GETTEXTLENGTH | WM_NULL)
}
