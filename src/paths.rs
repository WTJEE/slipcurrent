use std::path::{Path, PathBuf};
use std::sync::LazyLock;

static DIRS: LazyLock<(PathBuf, PathBuf)> = LazyLock::new(|| {
    // Lets tests and demos run against a throwaway profile.
    if let Some(p) = std::env::var_os("SLIPCURRENT_HOME") {
        let p = PathBuf::from(p);
        return (p.join("data"), p.join("cache"));
    }
    let d = directories::ProjectDirs::from("", "", "Slipcurrent").expect("home directory");
    (d.data_dir().into(), d.cache_dir().into())
});

pub fn data(name: &str) -> PathBuf {
    std::fs::create_dir_all(&DIRS.0).ok();
    DIRS.0.join(name)
}

pub fn cache(kind: &str) -> PathBuf {
    let p = DIRS.1.join(kind);
    std::fs::create_dir_all(&p).ok();
    p
}

pub fn default_downloads() -> PathBuf {
    if std::env::var_os("SLIPCURRENT_HOME").is_some() {
        return data("downloads");
    }
    directories::UserDirs::new()
        .and_then(|u| u.audio_dir().map(Path::to_path_buf))
        .unwrap_or_else(|| data("music"))
        .join("Slipcurrent")
}

/// Turns untrusted text (titles from the network) into one safe path component.
pub fn safe_name(s: &str) -> String {
    let s: String = s
        .chars()
        .map(|c| if c.is_control() || r#"<>:"/\|?*"#.contains(c) { '_' } else { c })
        .take(90)
        .collect();
    let s = s.trim().trim_end_matches(['.', ' ']).trim_start_matches('.').to_string();
    let stem = s.split('.').next().unwrap_or("").trim().to_uppercase();
    let reserved = ["CON", "PRN", "AUX", "NUL"].contains(&stem.as_str())
        || (stem.len() == 4 && (stem.starts_with("COM") || stem.starts_with("LPT")) && stem.ends_with(|c: char| c.is_ascii_digit()));
    match (s.is_empty(), reserved) {
        (true, _) => "_".into(),
        (_, true) => format!("_{s}"),
        _ => s,
    }
}

/// Write-then-rename, so a crash can never leave a half-written library behind.
pub fn save_json<T: serde::Serialize>(name: &str, value: &T) -> std::io::Result<()> {
    let path = data(name);
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, serde_json::to_vec(value)?)?;
    settle(&tmp, &path)
}

pub fn load_json<T: serde::de::DeserializeOwned + Default>(name: &str) -> T {
    let path = data(name);
    let Ok(bytes) = std::fs::read(&path) else { return T::default() };
    serde_json::from_slice(&bytes).unwrap_or_else(|_| {
        // Unreadable: keep a copy instead of silently overwriting it.
        std::fs::copy(&path, path.with_extension("broken.json")).ok();
        T::default()
    })
}

/// Gives a finished file its name. Where Windows keeps a program's files apart from everyone
/// else's, moving can fail and only copying works.
pub fn settle(part: &Path, dest: &Path) -> std::io::Result<()> {
    if std::fs::rename(part, dest).is_err() {
        std::fs::copy(part, dest).inspect_err(|_| {
            std::fs::remove_file(dest).ok();
        })?;
        std::fs::remove_file(part).ok();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::safe_name;
    #[test]
    fn names_from_the_network_cannot_escape() {
        assert_eq!(safe_name("../../etc/passwd"), "_.._etc_passwd");
        assert_eq!(safe_name(r"C:\Windows"), "C__Windows");
        assert_eq!(safe_name("con.flac"), "_con.flac");
        assert_eq!(safe_name(" .. "), "_");
        assert_eq!(safe_name("Zażółć gęślą"), "Zażółć gęślą");
    }
}
