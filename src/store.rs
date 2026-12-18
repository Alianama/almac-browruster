// Data files: same JSON formats as the Electron version (state.json, history.json, bookmarks.json, downloads.json, passwords.vault).
use serde_json::Value;
use std::path::{Path, PathBuf};

pub fn data_dir() -> PathBuf {
    if let Ok(d) = std::env::var("ALMAC_TEST_DATA") {
        return PathBuf::from(d);
    }
    let base = dirs::data_dir().unwrap_or_else(std::env::temp_dir);
    let dir = base.join("Almac Browruster");
    if !dir.exists() {
        std::fs::create_dir_all(&dir).ok();
        // first launch: copy tabs, bookmarks, history, settings and the (encrypted) vault from the pre-release Rust build,
        // else from Almac Browser (Electron). The old folders are left as they are.
        let old = ["Almac Browser Rust", "Almac Browser"].map(|n| base.join(n)).into_iter().find(|d| d.join("state.json").exists());
        if let Some(old) = old {
            for f in ["state.json", "history.json", "bookmarks.json", "downloads.json", "passwords.vault", "adblock-rules-v2.json", "adblock-scriptlets.js"] {
                let _ = std::fs::copy(old.join(f), dir.join(f));
            }
        }
    }
    dir
}

fn tmp_of(file: &Path) -> PathBuf {
    let mut s = file.as_os_str().to_owned();
    s.push(".tmp");
    PathBuf::from(s)
}

// write to a temp file then rename: a crash mid-write never leaves a half-written file
pub fn write_atomic(file: &Path, data: &[u8]) -> std::io::Result<()> {
    let tmp = tmp_of(file);
    std::fs::write(&tmp, data)?;
    std::fs::rename(tmp, file)
}

pub fn write_private(file: &Path, data: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    #[cfg(unix)]
    use std::os::unix::fs::OpenOptionsExt;
    let tmp = tmp_of(file);
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create(true).truncate(true);
    #[cfg(unix)]
    o.mode(0o600);
    o.open(&tmp)?.write_all(data)?;
    std::fs::rename(tmp, file)
}

// a damaged file is never silently replaced with empty data: it is set aside as *.corrupt-<time>
pub fn read_json(file: &Path) -> Option<Value> {
    let s = std::fs::read_to_string(file).ok()?;
    match serde_json::from_str(&s) {
        Ok(v) => Some(v),
        Err(e) => {
            eprintln!("damaged data file set aside: {} ({e})", file.display());
            let mut bad = file.as_os_str().to_owned();
            bad.push(format!(".corrupt-{}", crate::vault::now() as u64));
            let _ = std::fs::rename(file, PathBuf::from(bad));
            None
        }
    }
}
