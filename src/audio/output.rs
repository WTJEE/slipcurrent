//! The way to the sound card: WASAPI on Windows, CoreAudio on a Mac.

#[cfg(target_os = "macos")]
mod macos;
#[cfg(windows)]
mod windows;

#[cfg(target_os = "macos")]
pub use macos::{Output, devices};
#[cfg(windows)]
pub use windows::{Output, devices};

#[derive(Clone, Debug, PartialEq)]
pub struct DeviceInfo {
    pub id: String,
    pub name: String,
}

/// The sound has to go to another device or at another rate now; opening again settles it.
#[derive(Debug)]
pub struct Moved;

impl std::fmt::Display for Moved {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the output has changed")
    }
}

impl std::error::Error for Moved {}

/// Asks the system to put this thread before others.
pub fn prefer_this_thread() {
    #[cfg(windows)]
    {
        let _ = wasapi::initialize_mta();
        let task: Vec<u16> = "Pro Audio\0".encode_utf16().collect();
        let mut index = 0;
        // SAFETY: `task` is a valid nul-terminated wide string and `index` outlives the call.
        unsafe {
            windows_sys::Win32::System::Threading::AvSetMmThreadCharacteristicsW(task.as_ptr(), &mut index);
        }
    }
    #[cfg(target_os = "macos")]
    // SAFETY: only changes the priority of the calling thread.
    unsafe {
        libc::pthread_set_qos_class_self_np(libc::qos_class_t::QOS_CLASS_USER_INTERACTIVE, 0);
    }
}

/// Rates to try in exclusive mode, best first. Integer multiples come before
/// anything else because converting between them is the least invasive.
pub fn rate_candidates(src: u32, upsample: bool) -> Vec<u32> {
    let mut multiples: Vec<u32> = [2, 4, 8].iter().map(|m| src * m).filter(|r| *r <= 384_000).collect();
    let mut v = vec![src];
    if upsample {
        multiples.reverse();
        multiples.append(&mut v);
        v = multiples;
    } else {
        v.append(&mut multiples);
    }
    v.extend([src / 2, src / 4].iter().filter(|r| **r >= 44_100));
    v.extend([192_000, 96_000, 48_000, 44_100]);
    let mut seen = std::collections::HashSet::new();
    v.retain(|r| seen.insert(*r));
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_rate_first_then_same_family() {
        assert_eq!(rate_candidates(44_100, false)[..3], [44_100, 88_200, 176_400]);
        assert_eq!(rate_candidates(44_100, true)[..2], [352_800, 176_400]);
        assert_eq!(rate_candidates(192_000, false)[..2], [192_000, 384_000]);
    }
}
