# Almac Browruster

Almac Browser rebuilt in Rust: tao + wry on the system WebView (WKWebView on macOS) instead of Electron + Chromium.
Binary ~7 MB, no bundled Chromium. Pixel UI from [Almac Browser](https://github.com/Alianama/almac-browser).

```sh
cargo run --release          # run
cargo test                   # vault, look-alike, ad blocker, updater
ALMAC_TEST_DATA=/tmp/almac cargo run   # separate data folder
scripts/bundle.sh            # dist/Almac Browruster.app
scripts/release.sh           # dmg + zip + signed update manifest, tag, push, GitHub release
```

## How it works
- **UI**: `ui/` (HTML/CSS/JS, embedded in the binary). `src/js/ui-shim.js` provides the `window.almac` API (`cmd` / `ask` / `on*`) over wry IPC.
- **Tabs**: one WKWebView per awake tab. Hidden tabs sleep after the memory-saver time and free their WebKit process.
- **Data**: `~/Library/Application Support/Almac Browruster`. On first launch it copies tabs, bookmarks, history, settings and the
  encrypted vault from Almac Browser (cookies/logins cannot be copied: different engine).
- **Passwords**: vault is byte-compatible with Almac Browser (AES-256-GCM, PBKDF2-SHA256 600k). `src/js/password-preload.js` does autofill.
- **Ad blocker**: the filter lists Brave ships (EasyList, EasyPrivacy, uBlock Origin, Brave, ABPindo) compiled to WebKit content rule lists
  (split at 145k rules, every exception repeated in each list), plus uBlock Origin Lite scriptlets (GPLv3) injected at document start.
  Refreshed weekly; a partial download keeps last week's set. YouTube: ads muted and skipped (`src/js/youtube.js`).
  ⌘K → "Pause / resume ad blocker on this site" when a site breaks.
- **Screenshot** (⌘⇧2): page snapshot framed as a dark browser window, copied as PNG and saved to the macOS screenshot folder.
- **Updates**: `src/updater.rs`. The latest release holds `almac-update.json` + `.sig` (Ed25519, key `~/.almac/update-key.pem`, signed by
  `examples/sign_manifest.rs`); the app installs only a zip whose SHA-512 is in a validly signed manifest, then swaps the .app after quitting.

## Not ported (engine or time limits)
- Chrome extensions / Web Store: need Chromium.
- DNS-over-HTTPS, proxy per profile, cookie policy, Do Not Track header, request log, certificate info / self-signed trust, HTTP status badges: no WKWebView API through wry.
- Blocked-tracker counter: WebKit content blockers do not report counts.
- Pixel network-error page, Glance, Zap, Almi pet, radio widget, Quick Search (⌥Space), Touch ID, import from Chrome, restore from backup, tab audio indicator.
- Autofill runs in the page's JS world (WKWebView via wry has no isolated world); filling is limited to the visible tab of the focused window.
- Apple Silicon only (Homebrew Rust has no x86_64 target); Windows/Linux not built.

## License
GPLv3. Ad blocker scriptlets are downloaded at run time from uBlock Origin Lite (GPLv3, Raymond Hill).
