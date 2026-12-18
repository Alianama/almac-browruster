// Almac password vault, byte-compatible with passwords.js (Electron version):
// file {v:1, kdf:"pbkdf2-sha256", iter, data}, data = base64 [salt 16][nonce 16][ciphertext][tag 16], AAD = salt.
use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::aes::Aes256;
use aes_gcm::{AesGcm, Nonce};
use base64::{Engine, engine::general_purpose::STANDARD as B64};
use rand::{Rng, RngCore};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::time::SystemTime;

type Cipher = AesGcm<Aes256, aes_gcm::aead::consts::U16>;
pub const ITER: u32 = 600_000;

pub fn derive(password: &str, salt: &[u8], iter: u32) -> [u8; 32] {
    let mut key = [0u8; 32];
    pbkdf2::pbkdf2_hmac::<sha2::Sha256>(password.as_bytes(), salt, iter, &mut key);
    key
}

pub fn seal(key: &[u8; 32], salt: &[u8], text: &str) -> String {
    let mut nonce = [0u8; 16];
    rand::thread_rng().fill_bytes(&mut nonce);
    let ct = Cipher::new(key.into())
        .encrypt(Nonce::from_slice(&nonce), Payload { msg: text.as_bytes(), aad: salt })
        .expect("encrypt");
    B64.encode([salt, &nonce[..], &ct].concat())
}

// None = wrong key (GCM tag mismatch) or damaged blob
pub fn open(key: &[u8; 32], blob: &str) -> Option<String> {
    let b = B64.decode(blob).ok()?;
    if b.len() < 48 {
        return None;
    }
    let pt = Cipher::new(key.into())
        .decrypt(Nonce::from_slice(&b[16..32]), Payload { msg: &b[32..], aad: &b[..16] })
        .ok()?;
    String::from_utf8(pt).ok()
}

pub fn now() -> f64 {
    SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map(|d| d.as_millis() as f64).unwrap_or(0.0)
}

fn num(v: &Value) -> f64 {
    v.as_f64().unwrap_or(0.0)
}

// merge two vault contents (another device wrote via Google Drive): newest `updated` wins per entry, tombstones in `deleted`
pub fn merge(a: &Value, b: &Value) -> Value {
    let mut deleted = b["deleted"].as_object().cloned().unwrap_or_default();
    for (id, t) in a["deleted"].as_object().into_iter().flatten() {
        let cur = deleted.get(id).map(num).unwrap_or(0.0);
        deleted.insert(id.clone(), json!(num(t).max(cur)));
    }
    let alive = |id: &str, t: f64| !(deleted.get(id).map(num).is_some_and(|d| d >= t));
    let newest = |x: Option<&Value>, y: &Value| match x {
        Some(x) if num(&y["updated"]) < num(&x["updated"]) => x.clone(),
        _ => y.clone(),
    };
    let mut by_id: Vec<(String, Value)> = vec![];
    for e in b["entries"].as_array().into_iter().flatten().chain(a["entries"].as_array().into_iter().flatten()) {
        let id = e["id"].as_str().unwrap_or("").to_string();
        match by_id.iter_mut().find(|(k, _)| *k == id) {
            Some(slot) => slot.1 = newest(Some(&slot.1), e),
            None => by_id.push((id, e.clone())),
        }
    }
    let mut by_login: Vec<(String, Value)> = vec![];
    for (id, e) in &by_id {
        if !alive(id, num(&e["updated"])) {
            continue;
        }
        let k = format!("{}\n{}", e["origin"].as_str().unwrap_or(""), e["username"].as_str().unwrap_or(""));
        match by_login.iter_mut().find(|(x, _)| *x == k) {
            Some(slot) => slot.1 = newest(Some(&slot.1), e),
            None => by_login.push((k, e.clone())),
        }
    }
    let mut devices = serde_json::Map::new();
    for src in [&b["devices"], &a["devices"]] {
        for (k, d) in src.as_object().into_iter().flatten() {
            if alive(&format!("dev:{k}"), num(&d["updated"])) {
                let v = newest(devices.get(k), d);
                devices.insert(k.clone(), v);
            }
        }
    }
    let mut never: Vec<Value> = vec![];
    for v in b["never"].as_array().into_iter().flatten().chain(a["never"].as_array().into_iter().flatten()) {
        if !never.contains(v) {
            never.push(v.clone());
        }
    }
    let mut out = b.as_object().cloned().unwrap_or_default();
    out.extend(a.as_object().cloned().unwrap_or_default());
    out.insert("entries".into(), Value::Array(by_login.into_iter().map(|x| x.1).collect()));
    out.insert("never".into(), Value::Array(never));
    out.insert("devices".into(), Value::Object(devices));
    out.insert("deleted".into(), Value::Object(deleted));
    Value::Object(out)
}

pub struct Vault {
    pub file: PathBuf,
    key: Option<[u8; 32]>,
    salt: Vec<u8>,
    pub data: Value,
    seen: String,
    seen_mtime: Option<SystemTime>,
}

impl Vault {
    pub fn new(file: PathBuf) -> Self {
        Vault { file, key: None, salt: vec![], data: Value::Null, seen: String::new(), seen_mtime: None }
    }
    pub fn exists(&self) -> bool {
        self.file.exists()
    }
    pub fn unlocked(&self) -> bool {
        self.key.is_some()
    }
    fn read(&self) -> Result<Value, String> {
        let s = std::fs::read_to_string(&self.file).map_err(|e| e.to_string())?;
        serde_json::from_str(&s).map_err(|e| e.to_string())
    }
    fn mtime(&self) -> Option<SystemTime> {
        std::fs::metadata(&self.file).and_then(|m| m.modified()).ok()
    }
    // pick up changes another device wrote; strict = refuse a file locked with a different master password
    pub fn pull(&mut self, strict: bool) -> Result<(), String> {
        let Some(key) = self.key else { return Ok(()) };
        let m = self.mtime();
        if m.is_none() || m == self.seen_mtime {
            return Ok(());
        }
        let f = self.read()?;
        let blob = f["data"].as_str().unwrap_or("").to_string();
        if blob != self.seen {
            match open(&key, &blob) {
                None if strict => return Err("The vault was changed on another device with a different master password. Lock and unlock it again.".into()),
                None => return Ok(()),
                Some(other) => {
                    let other: Value = serde_json::from_str(&other).map_err(|e| e.to_string())?;
                    self.data = merge(&self.data, &other);
                    self.seen = blob;
                }
            }
        }
        self.seen_mtime = m;
        Ok(())
    }
    pub fn save(&mut self) -> Result<(), String> {
        self.pull(true)?;
        let key = self.key.ok_or("Passwords are locked")?;
        self.seen = seal(&key, &self.salt, &self.data.to_string());
        let body = json!({ "v": 1, "kdf": "pbkdf2-sha256", "iter": ITER, "data": self.seen }).to_string();
        crate::store::write_private(&self.file, body.as_bytes()).map_err(|e| e.to_string())?;
        self.seen_mtime = self.mtime();
        Ok(())
    }
    fn use_key(&mut self, key: [u8; 32], blob: &str) -> bool {
        let Some(plain) = open(&key, blob) else { return false };
        let Ok(mut data) = serde_json::from_str::<Value>(&plain) else { return false };
        for (k, d) in [("entries", json!([])), ("never", json!([])), ("deleted", json!({}))] {
            if data.get(k).is_none_or(|v| v.is_null()) {
                data[k] = d;
            }
        }
        self.key = Some(key);
        self.salt = B64.decode(blob).map(|b| b[..16].to_vec()).unwrap_or_default();
        self.data = data;
        self.seen = blob.to_string();
        self.seen_mtime = self.mtime();
        true
    }
    pub fn setup(&mut self, password: &str) -> Result<(), String> {
        if self.exists() {
            return Err("Vault already exists".into());
        }
        let mut salt = [0u8; 16];
        rand::thread_rng().fill_bytes(&mut salt);
        self.key = Some(derive(password, &salt, ITER));
        self.salt = salt.to_vec();
        self.data = json!({ "entries": [], "never": [], "deleted": {} });
        self.save()
    }
    pub fn unlock(&mut self, password: &str) -> bool {
        let Ok(f) = self.read() else { return false };
        let blob = f["data"].as_str().unwrap_or("").to_string();
        let Ok(raw) = B64.decode(&blob) else { return false };
        if raw.len() < 48 {
            return false;
        }
        let iter = f["iter"].as_u64().unwrap_or(ITER as u64) as u32;
        let key = derive(password, &raw[..16], iter);
        self.use_key(key, &blob)
    }
    pub fn change_password(&mut self, old: &str, new: &str) -> bool {
        if !self.unlock(old) {
            return false;
        }
        let mut salt = [0u8; 16];
        rand::thread_rng().fill_bytes(&mut salt);
        self.key = Some(derive(new, &salt, ITER));
        self.salt = salt.to_vec();
        self.save().is_ok()
    }
    pub fn remove(&mut self, id: &str) -> Result<(), String> {
        self.data["deleted"][id] = json!(now());
        if let Some(host) = id.strip_prefix("dev:") {
            if let Some(d) = self.data["devices"].as_object_mut() {
                d.remove(host);
            }
        } else if let Some(list) = self.data["entries"].as_array_mut() {
            list.retain(|e| e["id"] != id);
        }
        self.save()
    }
    pub fn lock(&mut self) {
        if let Some(k) = self.key.as_mut() {
            k.fill(0);
        }
        self.key = None;
        self.salt.clear();
        self.data = Value::Null;
        self.seen.clear();
        self.seen_mtime = None;
    }
    pub fn entries(&mut self) -> &mut Vec<Value> {
        let _ = self.pull(false);
        if !self.data["entries"].is_array() {
            self.data["entries"] = json!([]);
        }
        self.data["entries"].as_array_mut().unwrap()
    }
}

// random password from the OS CSPRNG; always has lower, upper, digit and symbol
pub fn generate(len: usize) -> String {
    let sets = ["abcdefghijkmnopqrstuvwxyz", "ABCDEFGHJKLMNPQRSTUVWXYZ", "23456789", "!@#$%^&*-_=+?"];
    let all: Vec<char> = sets.concat().chars().collect();
    let mut rng = rand::rngs::OsRng;
    loop {
        let pw: String = (0..len).map(|_| all[rng.gen_range(0..all.len())]).collect();
        if sets.iter().all(|s| pw.chars().any(|c| s.contains(c))) {
            return pw;
        }
    }
}

// CSV: Apple Passwords (Title,URL,Username,Password,Notes,OTPAuth) and Chrome/Brave/Edge (name,url,username,password,note)
pub fn parse_csv(text: &str) -> Result<Vec<Value>, String> {
    let mut rows: Vec<Vec<String>> = vec![vec![]];
    let (mut field, mut q) = (String::new(), false);
    let cs: Vec<char> = text.chars().collect();
    let mut i = 0;
    while i < cs.len() {
        let c = cs[i];
        if q {
            if c == '"' && cs.get(i + 1) == Some(&'"') {
                field.push('"');
                i += 1;
            } else if c == '"' {
                q = false;
            } else {
                field.push(c);
            }
        } else if c == '"' {
            q = true;
        } else if c == ',' {
            rows.last_mut().unwrap().push(std::mem::take(&mut field));
        } else if c == '\n' || c == '\r' {
            if c == '\r' && cs.get(i + 1) == Some(&'\n') {
                i += 1;
            }
            rows.last_mut().unwrap().push(std::mem::take(&mut field));
            rows.push(vec![]);
        } else {
            field.push(c);
        }
        i += 1;
    }
    rows.last_mut().unwrap().push(field);
    let mut rows = rows.into_iter().filter(|r| r.iter().any(|x| !x.is_empty()));
    let Some(head) = rows.next() else { return Ok(vec![]) };
    let col = |n: &str| head.iter().position(|h| h.trim().eq_ignore_ascii_case(n));
    let iu = col("url").or_else(|| col("website"));
    let (iun, ip) = (col("username"), col("password"));
    let (Some(iu), Some(ip)) = (iu, ip) else { return Err("CSV needs url and password columns".into()) };
    let get = |r: &Vec<String>, i: Option<usize>| i.and_then(|i| r.get(i)).cloned().unwrap_or_default();
    let opt = |r: &Vec<String>, names: &[&str]| names.iter().map(|n| get(r, col(n))).find(|v| !v.is_empty()).unwrap_or_default();
    Ok(rows
        .map(|r| json!({ "url": get(&r, Some(iu)), "username": get(&r, iun), "password": get(&r, Some(ip)),
            "title": opt(&r, &["title", "name"]), "notes": opt(&r, &["notes", "note"]), "otp": opt(&r, &["otpauth"]) }))
        .filter(|r| r["url"] != "" && r["password"] != "")
        .collect())
}

pub fn to_csv(entries: &[Value]) -> String {
    let cell = |v: &Value| {
        let s = v.as_str().unwrap_or("").to_string();
        if s.contains(['"', ',', '\r', '\n']) { format!("\"{}\"", s.replace('"', "\"\"")) } else { s }
    };
    let mut out = String::from("Title,URL,Username,Password,Notes,OTPAuth\n");
    for e in entries {
        let title = if e["title"].as_str().unwrap_or("").is_empty() {
            json!(url::Url::parse(e["origin"].as_str().unwrap_or("")).ok().and_then(|u| u.host_str().map(String::from)).unwrap_or_default())
        } else {
            e["title"].clone()
        };
        let cols = [title, e["origin"].clone(), e["username"].clone(), e["password"].clone(), e["notes"].clone(), e["otp"].clone()];
        out += &cols.iter().map(cell).collect::<Vec<_>>().join(",");
        out.push('\n');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seal_open_roundtrip_and_wrong_key() {
        let salt = [7u8; 16];
        let k = derive("correct horse", &salt, 1000);
        let blob = seal(&k, &salt, "{\"a\":1}");
        assert_eq!(open(&k, &blob).as_deref(), Some("{\"a\":1}"));
        assert!(open(&derive("wrong", &salt, 1000), &blob).is_none());
    }

    #[test]
    fn vault_setup_unlock_and_merge() {
        let dir = std::env::temp_dir().join(format!("almac-vault-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("passwords.vault");
        let _ = std::fs::remove_file(&file);
        let mut v = Vault::new(file.clone());
        v.setup("master-password").unwrap();
        v.entries().push(json!({"id":"k1","origin":"https://a.com","username":"u","password":"p","updated":1}));
        v.save().unwrap();
        v.lock();
        assert!(!v.unlock("nope"));
        assert!(v.unlock("master-password"));
        assert_eq!(v.entries().len(), 1);
        let m = merge(&json!({"entries":[{"id":"k1","origin":"o","username":"u","updated":1}]}), &json!({"entries":[],"deleted":{"k1":5}}));
        assert_eq!(m["entries"].as_array().unwrap().len(), 0);
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn csv_roundtrip() {
        let rows = parse_csv("Title,URL,Username,Password,Notes,OTPAuth\nA,https://a.com,\"x,y\",\"p\"\"w\",,\n").unwrap();
        assert_eq!(rows[0]["username"], "x,y");
        assert_eq!(rows[0]["password"], "p\"w");
        let pw = generate(20);
        assert_eq!(pw.len(), 20);
    }
}

#[cfg(test)]
mod compat {
    // ALMAC_NODE_VAULT=<file made by passwords.js with master "node-master-pw"> cargo test compat
    #[test]
    fn opens_vault_written_by_electron_version() {
        let Ok(f) = std::env::var("ALMAC_NODE_VAULT") else { return };
        let mut v = super::Vault::new(f.into());
        assert!(v.unlock("node-master-pw"));
        assert_eq!(v.entries()[0]["password"], "s3cret");
    }
}
