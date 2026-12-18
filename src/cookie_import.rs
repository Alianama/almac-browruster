// One-off import of website logins (cookies) from Almac Browser (Electron/Chromium), started from Terminal:
//   open -a "Almac Browruster" --args --import-almac-cookies
// Reads each profile's Chromium cookie database, decrypts it with the "Almac Browser Safe Storage" key from the macOS
// Keychain (macOS asks once), and hands the cookies to the matching WebKit profile store. Nothing leaves the Mac and
// decrypted values are never written to disk. localStorage / IndexedDB are not imported (Chromium's LevelDB format).
use serde_json::Value;
use std::path::Path;

pub struct Cookie {
    pub domain: String, // ".example.com" = domain cookie, "example.com" = host-only, as in Chromium
    pub name: String,
    pub value: String,
    pub path: String,
    pub expires: Option<f64>, // unix seconds; None = session cookie
    pub secure: bool,
    pub http_only: bool,
    pub same_site: Option<&'static str>, // "lax" / "strict"; None = no restriction
}

/// Chromium's macOS cookie key: PBKDF2-HMAC-SHA1(keychain password, "saltysalt", 1003) -> 16 bytes
pub fn key_from(password: &str) -> [u8; 16] {
    let mut key = [0u8; 16];
    ring::pbkdf2::derive(ring::pbkdf2::PBKDF2_HMAC_SHA1, std::num::NonZeroU32::new(1003).unwrap(), b"saltysalt", password.as_bytes(), &mut key);
    key
}

/// "v10" + AES-128-CBC (IV = 16 spaces, PKCS#7). Since cookie DB version 24 the plaintext starts with SHA-256(host).
pub fn decrypt(key: &[u8; 16], data: &[u8], strip_host_hash: bool) -> Option<String> {
    use aes::cipher::{BlockDecrypt, KeyInit, generic_array::GenericArray};
    let ct = data.strip_prefix(b"v10")?;
    if ct.is_empty() || ct.len() % 16 != 0 {
        return None;
    }
    let aes = aes::Aes128::new(GenericArray::from_slice(key));
    let mut prev = [b' '; 16];
    let mut out = Vec::with_capacity(ct.len());
    for block in ct.chunks(16) {
        let mut b = GenericArray::clone_from_slice(block);
        aes.decrypt_block(&mut b);
        out.extend(b.iter().zip(prev).map(|(x, p)| x ^ p));
        prev.copy_from_slice(block);
    }
    let pad = *out.last()? as usize;
    if pad == 0 || pad > 16 || out.len() < pad || !out[out.len() - pad..].iter().all(|&b| b as usize == pad) {
        return None; // wrong key
    }
    out.truncate(out.len() - pad);
    let plain = if strip_host_hash { out.get(32..)? } else { &out[..] };
    String::from_utf8(plain.to_vec()).ok()
}

fn hex(s: &str) -> Vec<u8> {
    (0..s.len() / 2).filter_map(|i| u8::from_str_radix(&s[i * 2..i * 2 + 2], 16).ok()).collect()
}

/// Cookies of one Chromium "Cookies" file (read from a temporary copy: Almac Browser may have it open).
fn read_db(file: &Path, key: &[u8; 16]) -> Result<Vec<Cookie>, String> {
    let tmp = std::env::temp_dir().join(format!("almac-cookies-{}.db", std::process::id()));
    std::fs::copy(file, &tmp).map_err(|e| e.to_string())?;
    let sql = |q: &str| std::process::Command::new("/usr/bin/sqlite3").arg("-json").arg("-readonly").arg(&tmp).arg(q).output();
    let meta = sql("select value from meta where key = 'version'");
    let rows = sql("select host_key, name, value, hex(encrypted_value) as ev, path, expires_utc, has_expires, is_secure, is_httponly, samesite from cookies");
    let _ = std::fs::remove_file(&tmp);
    let parse = |o: std::io::Result<std::process::Output>| -> Vec<Value> {
        o.ok().and_then(|o| serde_json::from_slice::<Vec<Value>>(&o.stdout).ok()).unwrap_or_default()
    };
    let version: i64 = parse(meta).first().and_then(|r| r["value"].as_str()?.parse().ok()).unwrap_or(0);
    let now = crate::vault::now() / 1000.0;
    let mut out = vec![];
    for r in parse(rows) {
        let s = |k: &str| r[k].as_str().unwrap_or("").to_string();
        let value = match s("ev").as_str() {
            "" => s("value"),
            ev => match decrypt(key, &hex(ev), version >= 24) { Some(v) => v, None => continue },
        };
        // Chromium time: microseconds since 1601-01-01
        let expires = (r["has_expires"] == 1).then(|| r["expires_utc"].as_f64().unwrap_or(0.0) / 1e6 - 11_644_473_600.0);
        if expires.is_some_and(|e| e < now) || s("name").is_empty() {
            continue;
        }
        out.push(Cookie {
            domain: s("host_key"),
            name: s("name"),
            value,
            path: if s("path").is_empty() { "/".into() } else { s("path") },
            expires,
            secure: r["is_secure"] == 1,
            http_only: r["is_httponly"] == 1,
            same_site: match r["samesite"].as_i64() { Some(1) => Some("lax"), Some(2) => Some("strict"), _ => None },
        });
    }
    Ok(out)
}

/// Every Almac Browser profile/container store (its Partitions folder name = our store key) with its cookies.
pub fn read_all() -> Result<Vec<(String, Vec<Cookie>)>, String> {
    let parts = dirs::data_dir().unwrap_or_default().join("Almac Browser").join("Partitions");
    let dirs = std::fs::read_dir(&parts).map_err(|_| "Almac Browser data not found on this Mac.".to_string())?;
    let pw = std::process::Command::new("/usr/bin/security")
        .args(["find-generic-password", "-w", "-s", "Almac Browser Safe Storage", "-a", "Almac Browser Key"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim_end_matches('\n').to_string())
        .ok_or("macOS did not give access to the Almac Browser key (Keychain). Run the command again and click Allow.")?;
    let key = key_from(&pw);
    let mut all = vec![];
    for d in dirs.flatten() {
        let file = d.path().join("Cookies");
        if file.is_file() {
            let cookies = read_db(&file, &key)?;
            if !cookies.is_empty() {
                all.push((d.file_name().to_string_lossy().to_string(), cookies));
            }
        }
    }
    Ok(all)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decrypts_like_chromium() {
        // made with: openssl enc -aes-128-cbc, key = PBKDF2-SHA1("test-safe-storage-pw", "saltysalt", 1003), plaintext = sha256("example.com") + "hello-cookie"
        let key = key_from("test-safe-storage-pw");
        assert_eq!(key, hex("8fcf29c014b11f9f0f9464ba517140a5")[..]);
        let mut data = b"v10".to_vec();
        data.extend(hex("33d8311dabdeaf204c5fbf4e42a8455e78318ad589cace9638f7bea47350216e583cb96e2777102fc0263b5515df095f"));
        assert_eq!(decrypt(&key, &data, true).as_deref(), Some("hello-cookie"));
        assert!(decrypt(&key_from("wrong"), &data, true).is_none()); // wrong key fails the padding check
        assert!(decrypt(&key, b"v11abc", true).is_none());
    }
}
