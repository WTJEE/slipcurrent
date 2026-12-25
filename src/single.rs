//! One Slipcurrent at a time. Two would write over each other's library, and Spotify's
//! player refuses to run twice.

#[cfg(windows)]
mod win {
    use std::path::PathBuf;
    use std::time::{Duration, Instant};
    use windows_sys::Win32::Foundation::{CloseHandle, HWND, LPARAM};
    use windows_sys::Win32::System::Threading::{GetCurrentProcessId, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW};
    use windows_sys::Win32::UI::WindowsAndMessaging::*;

    fn program(pid: u32) -> Option<PathBuf> {
        unsafe {
            let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if h.is_null() {
                return None;
            }
            let (mut buf, mut n) = ([0u16; 1024], 1024u32);
            let ok = QueryFullProcessImageNameW(h, 0, buf.as_mut_ptr(), &mut n);
            CloseHandle(h);
            (ok != 0).then(|| String::from_utf16_lossy(&buf[..n as usize]).into())
        }
    }

    unsafe extern "system" fn note(h: HWND, found: LPARAM) -> i32 {
        unsafe {
            let mut title = [0u16; 32];
            let n = GetWindowTextW(h, title.as_mut_ptr(), 32).max(0) as usize;
            if IsWindowVisible(h) != 0 && String::from_utf16_lossy(&title[..n]) == "Slipcurrent" {
                (*(found as *mut Vec<HWND>)).push(h);
            }
        }
        1
    }

    /// Windows of other running copies, and the program each belongs to.
    fn others() -> Vec<(HWND, PathBuf)> {
        let mut found: Vec<HWND> = vec![];
        unsafe { EnumWindows(Some(note), (&raw mut found) as LPARAM) };
        let me = unsafe { GetCurrentProcessId() };
        found
            .into_iter()
            .filter_map(|h| {
                let mut pid = 0;
                unsafe { GetWindowThreadProcessId(h, &mut pid) };
                let path = program(pid).filter(|_| pid != me)?;
                super::is_ours(&path).then_some((h, path))
            })
            .collect()
    }

    pub fn settle() -> bool {
        let me = std::env::current_exe().unwrap_or_default();
        let open = others();
        if let Some((h, _)) = open.iter().find(|o| o.1 == me) {
            unsafe {
                if IsIconic(*h) != 0 {
                    ShowWindow(*h, SW_RESTORE);
                }
                SetForegroundWindow(*h);
            }
            return false;
        }
        for (h, _) in &open {
            // Asks politely, so that it can save and put Spotify's player away.
            unsafe { PostMessageW(*h, WM_CLOSE, 0, 0) };
        }
        let until = Instant::now() + Duration::from_secs(6);
        while !open.is_empty() && Instant::now() < until {
            if others().is_empty() {
                // The process outlives its window for a moment.
                std::thread::sleep(Duration::from_millis(900));
                break;
            }
            std::thread::sleep(Duration::from_millis(60));
        }
        true
    }
}

/// Whether a program is some version of Slipcurrent.
#[cfg_attr(not(windows), expect(dead_code))]
fn is_ours(path: &std::path::Path) -> bool {
    path.file_stem().is_some_and(|s| s.to_string_lossy().to_lowercase().starts_with("slipcurrent"))
}

/// Shows the copy that already runs and returns false, or closes one of another version
/// and returns true.
pub fn settle() -> bool {
    // A throwaway profile gets in nobody's way.
    #[cfg(windows)]
    if std::env::var_os("SLIPCURRENT_HOME").is_none() {
        return win::settle();
    }
    true
}

#[cfg(test)]
mod tests {
    #[test]
    fn versions_know_each_other() {
        for (p, ours) in [("C:/a/Slipcurrent.exe", true), ("C:/a/slipcurrent-3.exe", true), ("C:/Slipcurrent/notepad.exe", false)] {
            assert_eq!(super::is_ours(p.as_ref()), ours, "{p}");
        }
    }
}
