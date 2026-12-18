// In-app update without an Apple Developer ID, same scheme as Almac Browser (Electron): the latest GitHub release holds
// almac-update.json + almac-update.json.sig. The manifest is signed with Ed25519 by the repo owner's private key
// (~/.almac/update-key.pem, see scripts/release.sh) and the app installs only a zip whose SHA-512 is in a validly signed
// manifest, so even a hijacked GitHub account cannot ship a fake update.
use base64::{Engine, engine::general_purpose::STANDARD as B64};
use serde_json::Value;
use sha2::{Digest, Sha512};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

pub const REPO: &str = "Alianama/almac-browruster";
// raw Ed25519 public key (the 32 bytes at the end of ~/.almac/update-key.pub.pem)
const PUBLIC_KEY: [u8; 32] = [
    0x5f, 0x16, 0x32, 0x9d, 0x10, 0xf9, 0x13, 0xd6, 0x1c, 0x1c, 0x31, 0x84, 0x2b, 0x96, 0x0e, 0x04, 0xcc, 0x02, 0xb7, 0x45, 0x09, 0x3e,
    0xf9, 0xa8, 0x2f, 0x04, 0xac, 0x22, 0xc3, 0x33, 0xb1, 0x08,
];

/// 1.10.0 > 1.9.2 (no prereleases)
pub fn newer(a: &str, b: &str) -> bool {
    let p = |v: &str| -> Vec<u64> { v.split('.').map(|n| n.parse().unwrap_or(0)).chain(std::iter::repeat(0)).take(3).collect() };
    p(a) > p(b)
}

pub fn arch() -> &'static str {
    if cfg!(target_arch = "aarch64") { "arm64" } else { "x64" }
}

pub fn verify(json: &str, sig_b64: &str) -> bool {
    let Ok(sig) = B64.decode(sig_b64.trim()) else { return false };
    ring::signature::UnparsedPublicKey::new(&ring::signature::ED25519, PUBLIC_KEY).verify(json.as_bytes(), &sig).is_ok()
}

/// The running .app: .../Almac Browruster.app/Contents/MacOS/almac-browruster
fn bundle() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let app = exe.parent()?.parent()?.parent()?;
    (app.extension()? == "app").then(|| app.to_path_buf())
}

/// Why this copy cannot update itself, if it cannot.
pub fn cannot_update() -> Option<String> {
    if !cfg!(target_os = "macos") {
        return Some("In-app updates are available on macOS only.".into());
    }
    let Some(app) = bundle() else { return Some("Development build: update with git pull and cargo build --release.".into()) };
    let s = app.to_string_lossy();
    if s.contains("AppTranslocation") || s.starts_with("/Volumes/") {
        return Some("Move Almac Browruster to the Applications folder first, then reopen it.".into());
    }
    let dir = app.parent()?;
    let probe = dir.join(format!(".almac-write-test-{}", std::process::id()));
    match std::fs::write(&probe, b"") {
        Ok(_) => { let _ = std::fs::remove_file(probe); None }
        Err(_) => Some(format!("No permission to replace the app in {}.", dir.display())),
    }
}

fn get(url: &str) -> Result<String, String> {
    ureq::get(url).call().and_then(|mut r| r.body_mut().with_config().limit(1 << 20).read_to_string()).map_err(|e| format!("{url}: {e}"))
}

/// A newer signed release: (version, notes, file entry {name, size, sha512}). None = up to date.
pub fn check(current: &str) -> Result<Option<(String, String, Value)>, String> {
    let latest = format!("https://github.com/{REPO}/releases/latest/download/");
    let json = get(&(latest.clone() + "almac-update.json"))?;
    let sig = get(&(latest + "almac-update.json.sig"))?;
    if !verify(&json, &sig) {
        return Err("Update signature is invalid. The update was refused.".into());
    }
    let m: Value = serde_json::from_str(&json).map_err(|e| e.to_string())?;
    let version = m["version"].as_str().unwrap_or("").to_string();
    if !newer(&version, current) {
        return Ok(None);
    }
    let file = m["files"][arch()].clone();
    if !file["name"].is_string() || !file["size"].is_u64() || !file["sha512"].is_string() {
        return Err(format!("No {} build in this release.", arch()));
    }
    let notes = get(&format!("https://api.github.com/repos/{REPO}/releases/tags/v{version}")).ok()
        .and_then(|b| serde_json::from_str::<Value>(&b).ok()?["body"].as_str().map(|s| s.chars().take(4000).collect()))
        .unwrap_or_default();
    Ok(Some((version, notes, file)))
}

/// Downloads and checks the zip, then unpacks it. Returns (new .app, temp folder).
pub fn download(version: &str, file: &Value, progress: impl Fn(f64)) -> Result<(PathBuf, PathBuf), String> {
    let name = file["name"].as_str().unwrap_or("");
    let size = file["size"].as_u64().unwrap_or(0);
    // the name comes from the signed manifest, still never let it leave the release folder
    if name.is_empty() || name.contains('/') || name.contains("..") {
        return Err("Bad file name in the update manifest.".into());
    }
    let dir = std::env::temp_dir().join(format!("almac-update-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let result = (|| {
        let url = format!("https://github.com/{REPO}/releases/download/v{version}/{name}");
        let r = ureq::get(&url).call().map_err(|e| format!("Download failed: {e}"))?;
        let mut body = r.into_body().into_with_config().limit(size + 1).reader();
        let zip = dir.join("update.zip");
        let mut out = std::fs::File::create(&zip).map_err(|e| e.to_string())?;
        let (mut hash, mut got, mut buf) = (Sha512::new(), 0u64, vec![0u8; 64 * 1024]);
        loop {
            let n = body.read(&mut buf).map_err(|e| format!("Download failed: {e}"))?;
            if n == 0 { break; }
            got += n as u64;
            if got > size { return Err("Download is larger than expected.".into()); }
            hash.update(&buf[..n]);
            out.write_all(&buf[..n]).map_err(|e| e.to_string())?;
            progress(got as f64 / size.max(1) as f64);
        }
        drop(out);
        if got != size || B64.encode(hash.finalize()) != file["sha512"].as_str().unwrap_or("") {
            return Err("Downloaded file does not match the signed checksum. The update was refused.".into());
        }
        // ditto keeps the bundle as built (symlinks, exec bits, signature)
        let ok = std::process::Command::new("/usr/bin/ditto").arg("-x").arg("-k").arg(&zip).arg(&dir).status().is_ok_and(|s| s.success());
        if !ok { return Err("Could not unpack the update.".into()); }
        let app = std::fs::read_dir(&dir).map_err(|e| e.to_string())?.flatten().map(|e| e.path()).find(|p| p.extension().is_some_and(|x| x == "app"));
        app.ok_or_else(|| "Update archive has no app inside.".to_string())
    })();
    match result {
        Ok(app) => Ok((app, dir)),
        Err(e) => { let _ = std::fs::remove_dir_all(&dir); Err(e) }
    }
}

/// Swaps the bundle after this process exits (a small script waits for our PID), then reopens the app.
/// Paths go in as arguments ($1..$5), never into the script text. The caller quits right after.
pub fn install(new_app: &Path, dir: &Path) -> Result<(), String> {
    let target = bundle().ok_or("Not running from an app bundle.")?;
    let backup = PathBuf::from(format!("{}.old", target.display()));
    let script = r#"
      while kill -0 "$1" 2>/dev/null; do sleep 0.2; done
      rm -rf "$4"
      if mv "$3" "$4" && mv "$2" "$3"; then rm -rf "$4"; else rm -rf "$3"; mv "$4" "$3"; fi
      rm -rf "$5"
      open "$3""#;
    std::process::Command::new("/bin/sh")
        .args(["-c", script, "almac-update", &std::process::id().to_string()])
        .arg(new_app).arg(&target).arg(&backup).arg(dir)
        .spawn()
        .map(|_| ())
        .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions() {
        assert!(newer("1.10.0", "1.9.2"));
        assert!(newer("2.0.0", "1.99.99"));
        assert!(!newer("1.0.0", "1.0.0"));
        assert!(!newer("0.9", "1.0.0"));
    }

    #[test]
    fn signature() {
        assert!(!verify("{}", "AAAA"));
        assert!(!verify("{}", "not base64"));
        // a real signature made with ~/.almac/update-key.pem (scripts/release.sh) must verify; set by sign_check below
        if let (Ok(json), Ok(sig)) = (std::env::var("ALMAC_TEST_MANIFEST"), std::env::var("ALMAC_TEST_SIG")) {
            assert!(verify(&json, &sig));
            assert!(!verify(&(json + " "), &sig)); // any change breaks it
        }
    }
}
