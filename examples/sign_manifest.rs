// Signs a release manifest for the in-app updater: prints the base64 Ed25519 signature of <file>.
// Usage: cargo run --release --example sign_manifest -- ~/.almac/update-key.pem almac-update.json
use base64::{Engine, engine::general_purpose::STANDARD as B64};

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let (Some(key), Some(file)) = (args.get(1), args.get(2)) else { eprintln!("usage: sign_manifest <key.pem> <file>"); std::process::exit(2) };
    let pem = std::fs::read_to_string(key).expect("read key");
    let der = B64.decode(pem.lines().filter(|l| !l.starts_with("-----")).collect::<String>()).expect("PEM base64");
    let pair = ring::signature::Ed25519KeyPair::from_pkcs8_maybe_unchecked(&der).expect("Ed25519 PKCS#8 key");
    let data = std::fs::read(file).expect("read file");
    println!("{}", B64.encode(pair.sign(&data).as_ref()));
}
