## 🔒 Sites with a self-signed certificate open again
- Routers, NAS boxes, VPN panels and other `https://<ip>:port` pages with a self-signed or expired certificate no longer load forever. Almac shows **"Your connection is not private"**, and you can go on with **Proceed (unsafe)** and choose to remember that certificate.
- A remembered certificate is trusted only while it stays the same. If it changes, Almac warns you again.
- Pages that can't load (no internet, unknown address, connection refused) now show an error page instead of a blank tab, and a site without HTTPS offers its http version right away.

## 🔑 Password autofill on sign-in pages reached through a redirect
- Company sign-in pages that put the cursor in the username field by themselves (for example after an AWS or other SSO redirect) now show your saved logins. Clicking that field also opens the list.
