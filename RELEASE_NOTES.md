## 🦀 Almac Browruster 1.0
Almac rebuilt in Rust on the Mac's own web engine (WebKit) instead of Electron + Chromium. The app is about 7 MB instead of 250 MB and uses much less memory.
- **First launch** copies your tabs, bookmarks, history, settings and encrypted passwords from Almac Browser. You need to sign in to websites again (cookies can't move between engines).
- **Ad blocker like Brave**: EasyList, EasyPrivacy, uBlock Origin, Brave and Indonesian (ABPindo) lists, blocked inside WebKit, plus uBlock Origin Lite scriptlets against anti-adblock. ⌘K › "Pause / resume ad blocker on this site" when a site breaks.
- **YouTube**: ads are muted and skipped as soon as they can be.
- **Screenshot** (⌘⇧2): the page in a dark browser frame with tab and address bar, copied to the clipboard and saved to your macOS screenshot folder.
- **Google sign-in** shows the current Google page.
- **In-app updates**: Almac Browruster menu › Check for Updates…

Not in this version: Chrome extensions, DNS-over-HTTPS, proxy per profile, request log, certificate details, Glance, Almi pet, Quick Search (⌥Space), Touch ID, import from Chrome. Apple Silicon Macs only for now.
