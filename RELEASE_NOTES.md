## 🔐 Bring your logins over from Almac Browser
Quit Almac Browruster, then run this once in Terminal:
```
open -a "Almac Browruster" --args --import-almac-cookies
```
macOS asks once for access to "Almac Browser Safe Storage" in the Keychain: click **Allow**. Your website logins (cookies) from every Almac Browser profile and container are copied into the same profile here. Reload your tabs and you're signed in.
- Everything stays on your Mac. Decrypted cookies are never written to disk.
- Sites that keep their login in local storage (WhatsApp Web, Telegram Web, Discord) still need you to sign in again.
