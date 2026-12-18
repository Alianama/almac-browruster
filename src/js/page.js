// Runs in every web page (main frame). Reports what WKWebView has no native event for: favicon, SPA url changes,
// app badges (Gmail, WhatsApp) and camera/mic use. Find-in-page helper for ⌘F. Exposes no data to the page.
(() => {
  if (window.__almacPage) return
  Object.defineProperty(window, '__almacPage', { value: true })
  const post = m => { try { window.ipc.postMessage(JSON.stringify(m)) } catch {} }
  const meta = () => {
    const l = [...document.querySelectorAll('link[rel~="icon"], link[rel="shortcut icon"], link[rel="apple-touch-icon"]')].find(l => l.href)
    post({ k: 'meta', favicon: l ? l.href : location.origin + '/favicon.ico' })
  }
  addEventListener('DOMContentLoaded', () => { post({ k: 'dom' }); meta() })
  for (const f of ['pushState', 'replaceState']) {
    const orig = history[f]
    history[f] = function (...a) { const r = orig.apply(this, a); post({ k: 'url' }); return r }
  }
  addEventListener('popstate', () => post({ k: 'url' }))
  addEventListener('hashchange', () => post({ k: 'url' }))
  // Badging API: count goes to the tab, not the Dock icon
  const badge = n => { post({ k: 'badge', n }); return Promise.resolve() }
  navigator.setAppBadge = n => badge(n === undefined ? -1 : Math.max(0, Math.floor(Number(n)) || 0))
  navigator.clearAppBadge = () => badge(0)
  // camera/mic live -> tab is never put to sleep during a meeting
  const md = navigator.mediaDevices
  if (md?.getUserMedia) {
    const streams = new Set()
    let live = false, timer = 0
    const check = () => {
      for (const s of streams) if (!s.getTracks().some(t => t.readyState === 'live')) streams.delete(s)
      if (live !== streams.size > 0) { live = !live; post({ k: 'capture', live }) }
      if (!live) { clearInterval(timer); timer = 0 }
    }
    const gum = md.getUserMedia.bind(md)
    md.getUserMedia = c => gum(c).then(s => { streams.add(s); check(); timer ||= setInterval(check, 5000); return s })
  }
  // ⌘F: window.find moves the selection; the count comes from a text walk (case-insensitive)
  let findText = '', findIndex = 0
  Object.defineProperty(window, '__almacFind', { value: (text, forward, next) => {
    if (!text) { getSelection().removeAllRanges(); findText = ''; return post({ k: 'find', active: 0, matches: 0 }) }
    const lower = text.toLowerCase()
    let matches = 0
    const w = document.createTreeWalker(document.body || document.documentElement, NodeFilter.SHOW_TEXT)
    for (let n; (n = w.nextNode());) { const s = n.data.toLowerCase(); for (let i = s.indexOf(lower); i >= 0; i = s.indexOf(lower, i + lower.length)) matches++ }
    if (text !== findText || !next) { findText = text; findIndex = 0; getSelection().removeAllRanges() }
    const found = window.find(text, false, !forward, true)
    if (found && matches) findIndex = forward ? findIndex % matches + 1 : (findIndex + matches - 2) % matches + 1
    post({ k: 'find', active: found ? findIndex : 0, matches })
  } })
})()
