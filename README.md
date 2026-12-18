<div align="center">

<img src="docs/icon.png" width="112" alt="Almac Browruster icon">

# Almac Browruster

**A pixel-art Mac browser in Rust: a 3 MB download, no bundled Chromium, and a Brave-style ad blocker built in.**

[![Release](https://img.shields.io/github/v/release/Alianama/almac-browruster?style=flat-square&color=f5c518)](https://github.com/Alianama/almac-browruster/releases/latest)
[![Downloads](https://img.shields.io/github/downloads/Alianama/almac-browruster/total?style=flat-square&color=2ea44f)](https://github.com/Alianama/almac-browruster/releases)
[![Platform](https://img.shields.io/badge/macOS-Apple%20Silicon-000?style=flat-square&logo=apple)](#install)
[![Made with Rust](https://img.shields.io/badge/made%20with-Rust-dea584?style=flat-square&logo=rust)](https://www.rust-lang.org)
[![License: GPL v3](https://img.shields.io/badge/license-GPLv3-blue?style=flat-square)](LICENSE)

[**Download**](https://github.com/Alianama/almac-browruster/releases/latest) · [Features](#features) · [Install](#install) · [Build from source](#build-from-source) · [FAQ](#faq)

<img src="docs/screenshot.png" width="860" alt="Almac Browruster new tab page in dark mode">

</div>

## Why

[Almac Browser](https://github.com/Alianama/almac-browser) runs on Electron, so every copy ships its own Chromium: almost 300 MB before you open a single tab.
Browruster keeps the same pixel UI, profiles and password vault, and renders pages with the WebKit engine that already comes with macOS.

|                     | Almac Browser (Electron) | **Almac Browruster** |
| ------------------- | ------------------------ | -------------------- |
| Download (zip)      | 122 MB                   | **3.2 MB**           |
| App on disk         | 294 MB                   | **7.4 MB**           |
| Web engine          | Bundled Chromium         | System WebKit        |
| Ad blocking         | Ghostery, in JavaScript  | Inside WebKit's network process |
| Written in          | JavaScript               | Rust                 |

## Features

### 🛡️ Ad blocker in the style of Brave
- Brave's default filter lists: **EasyList, EasyPrivacy, uBlock Origin** (ads, privacy, badware, quick fixes, unbreak), **Brave** lists and **ABPindo** for Indonesian sites. About 156,000 rules.
- The rules compile to WebKit content rule lists, so blocking happens inside WebKit itself and pages don't pay a per-request cost.
- **uBlock Origin Lite scriptlets** run before the page's own scripts and defuse anti-adblock walls.
- **YouTube:** ads are muted and skipped the moment they can be. Blocking them outright only brings up YouTube's "ad blocker" wall.
- Did a site break? ⌘K › **Pause / resume ad blocker on this site**.
- Lists refresh weekly. If a download fails halfway, last week's set stays in use, so exceptions never go missing.

### 📸 Page screenshots with a browser frame
Press **⌘⇧2**. You get the visible page inside a dark browser window (tab, address bar, padlock), copied to the clipboard and saved to your macOS screenshot folder. A thumbnail slides in at the bottom right, like macOS's own screenshots. Click it to open the file.

### 🗂️ Tabs the way you use them
Vertical tab sidebar, pinned tabs that stay on their site, split view, tab groups, drag to reorder, reopen closed tabs. Tabs you aren't using go to sleep and give their memory back.

### 👤 Profiles, containers and private browsing
Each profile has its own cookie jar. Containers keep work and personal logins apart inside one profile. Disposable tabs, private mode with auto-wipe, and temporary profiles.

### 🔑 Almac Passwords
An encrypted vault (AES-256-GCM, PBKDF2-SHA256 with 600,000 rounds) with autofill, a save prompt, groups, a spreadsheet-style table view, CSV import/export and auto-lock. It reads the same vault file as Almac Browser, including one kept in Google Drive.

### ✨ And more
⌘K command palette · HTTPS-Only with http fallback · tracking-parameter removal · look-alike domain warning · focus mode · hide YouTube Shorts · per-site CSS/JS "Boosts" · reader mode · translate · picture in picture · per-site zoom · find in page · themes and skins · signed in-app updates.

## Install

1. Download the latest **`.dmg`** from [Releases](https://github.com/Alianama/almac-browruster/releases/latest) (Apple Silicon Macs).
2. Open it and drag **Almac Browruster** to **Applications**.
3. Apple hasn't notarized the app, so macOS blocks the first launch ("damaged" or "cannot be opened"). Run this once:
   ```sh
   xattr -dr com.apple.quarantine "/Applications/Almac Browruster.app"
   ```
   Or open **System Settings › Privacy & Security** and click **Open Anyway**.

Already using Almac Browser? On first launch, Browruster copies your tabs, bookmarks, history, settings and encrypted passwords from it. Your Almac Browser data stays where it is.

**Updates:** Almac Browruster menu › **Check for Updates…**. The app also checks on its own every 6 hours.

## Keyboard shortcuts

| Action | Keys | Action | Keys |
| --- | --- | --- | --- |
| Command palette | ⌘K | Screenshot page | ⌘⇧2 |
| New tab | ⌘T | Reopen closed tab | ⌘⇧T |
| Private tab | ⌘⇧N | Disposable tab | ⌘⌥N |
| Address bar | ⌘L | Pin / unpin tab | ⌘⇧D |
| Toggle sidebar | ⌘⇧S | Reader mode | ⌘⌥R |
| Picture in picture | ⌘⌥P | Boost this site | ⌘⌥K |
| Next / previous tab | ⌘⌥→ / ⌘⌥← | Developer tools | ⌘⌥I |

All of them: ⌘/ inside the app.

## Build from source

You need Rust (stable) on a Mac.

```sh
git clone https://github.com/Alianama/almac-browruster.git
cd almac-browruster
cargo run --release                     # run it
cargo test                              # vault, look-alike check, ad blocker, updater
ALMAC_TEST_DATA=/tmp/almac cargo run    # use a throwaway data folder
scripts/bundle.sh                       # build dist/Almac Browruster.app
```

<details>
<summary><b>How it works</b></summary>

- **Window and pages:** [tao](https://github.com/tauri-apps/tao) + [wry](https://github.com/tauri-apps/wry). The pixel UI (`ui/`) runs in one web view; each awake tab is its own WKWebView on top. `src/js/ui-shim.js` gives the UI the `window.almac` API (`cmd` / `ask` / `on*`) over IPC.
- **Data:** `~/Library/Application Support/Almac Browruster`, plain JSON files written atomically. A damaged file is set aside instead of being replaced with empty data.
- **Ad blocker:** `src/adblock.rs` converts the filter lists with [adblock-rust](https://github.com/brave/adblock-rust) (the engine Brave uses) and splits them into lists of at most 145k rules, with every exception repeated in each list because WebKit applies exceptions only within their own list.
- **Updates:** `src/updater.rs`. Each release holds `almac-update.json` and an Ed25519 signature. The app installs a zip only if its SHA-512 is in a validly signed manifest, so a hijacked GitHub account can't push a fake update. Releases are made with `scripts/release.sh`.

</details>

## FAQ

<details>
<summary><b>Do I have to sign in to websites again?</b></summary>

Mostly not. Quit Browruster and run this once in Terminal:

```sh
open -a "Almac Browruster" --args --import-almac-cookies
```

macOS asks once for access to "Almac Browser Safe Storage" in the Keychain (click **Allow**). Browruster then copies the website logins (cookies) from every Almac Browser profile and container into the matching profile. Nothing leaves your Mac. Sites that keep their login in local storage (WhatsApp Web, Telegram Web, Discord) still need you to sign in once.
</details>

<details>
<summary><b>Can I use Chrome extensions?</b></summary>

No. They need Chromium. The ad blocker, password manager and Boosts are built in instead.
</details>

<details>
<summary><b>Intel Macs? Windows?</b></summary>

Not yet. Releases are built for Apple Silicon only. You can build from source on an Intel Mac. Windows still has [Almac Browser](https://github.com/Alianama/almac-browser).
</details>

<details>
<summary><b>What's missing compared to Almac Browser?</b></summary>

DNS-over-HTTPS, proxy per profile, the request log, certificate details, Glance, the Almi pet, Quick Search (⌥Space), Touch ID and import from Chrome. Most need APIs that WKWebView doesn't expose.
</details>

## Credits

- Pixel UI from [Almac Browser](https://github.com/Alianama/almac-browser).
- [adblock-rust](https://github.com/brave/adblock-rust) by Brave; filter lists by [EasyList](https://easylist.to), [uBlock Origin](https://github.com/uBlockOrigin/uAssets), [Brave](https://github.com/brave/adblock-lists) and [ABPindo](https://github.com/ABPindo/indonesianadblockrules).
- Scriptlets from [uBlock Origin Lite](https://github.com/uBlockOrigin/uBOL-home) by Raymond Hill (GPLv3), downloaded at run time.
- [Silkscreen](https://fonts.google.com/specimen/Silkscreen) font (OFL).

## License

[GPLv3](LICENSE) © Alianama
