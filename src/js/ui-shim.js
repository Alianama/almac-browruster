// window.almac for the shared UI (ui/index.html), same API as preload.js in the Electron version, over wry IPC
(() => {
  const handlers = {}, pending = new Map()
  let seq = 0
  const post = m => window.ipc.postMessage(JSON.stringify(m))
  const on = ch => fn => { (handlers[ch] ||= []).push(fn) }
  window.__almacEmit = (ch, arg) => (handlers[ch] || []).forEach(fn => { try { fn(arg) } catch (e) { console.error(e) } })
  window.__almacReply = (id, ok, v) => { const p = pending.get(id); pending.delete(id); if (p) ok ? p[0](v) : p[1](new Error(v)) }
  const events = { onState: 'state', onFocusUrl: 'focus-url', onOpenImport: 'open-import', onBookmarkCurrent: 'bookmark-current',
    onOpenFind: 'open-find', onFindNext: 'find-next', onFindPrev: 'find-prev', onFindResult: 'find-result', onDownloadStarted: 'download-started', onDownloadDone: 'download-done',
    onPermRequest: 'perm-request', onOpenPalette: 'open-palette', onOpenPasswords: 'open-passwords', onOpenUpdate: 'open-update',
    onOpenShortcuts: 'open-shortcuts', onOpenStats: 'open-stats', onScreenPick: 'screen-pick', onPwSave: 'pw-save', onPwUnlock: 'pw-unlock',
    onToast: 'toast', onTabCrashed: 'tab-crashed', onGlance: 'glance', onOpenBoost: 'open-boost', onChromePage: 'chrome-page',
    onWhatsNew: 'whats-new', onAuthRequest: 'auth-request', onOpenRequestLog: 'open-request-log', onOpenSiteInfo: 'open-site-info' }
  window.almac = {
    platform: 'darwin',
    cmd: (type, arg) => post({ k: 'cmd', type, arg }),
    ask: (type, arg) => new Promise((res, rej) => { const id = ++seq; pending.set(id, [res, rej]); post({ k: 'ask', id, type, arg }) }),
    ...Object.fromEntries(Object.entries(events).map(([k, ch]) => [k, on(ch)])),
  }
})()

// -webkit-app-region is Chromium-only: WebKit drops it, so read the drag / no-drag selectors from the CSS files
// and let the native side move the window (double-click = zoom, like a macOS title bar)
addEventListener('DOMContentLoaded', async () => {
  const drag = [], noDrag = ['button', 'input', 'select', 'textarea', 'a', '[contenteditable]']
  for (const l of document.querySelectorAll('link[rel=stylesheet]')) {
    const css = await fetch(l.href).then(r => r.text()).catch(() => '')
    for (const [, sel, body] of css.replace(/\/\*[\s\S]*?\*\//g, '').matchAll(/([^{}]+)\{([^{}]*)\}/g)) {
      const m = /-webkit-app-region\s*:\s*(no-drag|drag)/.exec(body)
      if (m) (m[1] === 'drag' ? drag : noDrag).push(sel.trim())
    }
  }
  if (!drag.length) return
  const dragSel = drag.join(','), noSel = noDrag.join(',')
  addEventListener('mousedown', e => {
    if (e.button !== 0 || !e.target.closest?.(dragSel) || e.target.closest(noSel)) return
    window.ipc.postMessage(JSON.stringify({ k: e.detail === 2 ? 'zoom' : 'drag' }))
  })
})

// Screenshot (⌘⇧2): the page snapshot framed as a dark incognito browser window (tabs, address bar), copied as PNG.
// Drawn here because the canvas has text rendering; Rust only snapshots the page and writes the clipboard.
;(() => {
  const roundRect = (c, x, y, w, h, r) => { c.beginPath(); c.roundRect(x, y, w, h, r) }
  const fit = (c, text, max) => {
    if (c.measureText(text).width <= max) return text
    while (text && c.measureText(text + '…').width > max) text = text.slice(0, -1)
    return text + '…'
  }
  const incognitoIcon = (c, x, y, s, color) => { // hat + glasses, 18pt box
    c.fillStyle = c.strokeStyle = color
    c.beginPath(); c.moveTo(x + 4 * s, y + 7 * s); c.lineTo(x + 6 * s, y + 1.5 * s); c.lineTo(x + 12 * s, y + 1.5 * s); c.lineTo(x + 14 * s, y + 7 * s); c.closePath(); c.fill()
    c.fillRect(x + 1 * s, y + 7.5 * s, 16 * s, 1.6 * s)
    c.lineWidth = 1.6 * s
    for (const cx of [5.5, 12.5]) { c.beginPath(); c.arc(x + cx * s, y + 13.5 * s, 2.8 * s, 0, Math.PI * 2); c.stroke() }
    c.beginPath(); c.moveTo(x + 8.3 * s, y + 13 * s); c.quadraticCurveTo(x + 9 * s, y + 12 * s, x + 9.7 * s, y + 13 * s); c.stroke()
  }
  const lock = (c, x, y, s, color) => {
    c.strokeStyle = c.fillStyle = color; c.lineWidth = 1.4 * s
    c.beginPath(); c.arc(x + 5 * s, y + 5 * s, 3 * s, Math.PI, 0); c.stroke()
    roundRect(c, x + 1 * s, y + 5 * s, 8 * s, 7 * s, 1.5 * s); c.fill()
  }
  const draw = async ({ png, url, title }) => {
    const img = new Image()
    img.src = 'data:image/png;base64,' + png
    await img.decode()
    const s = Math.max(1, Math.round(window.devicePixelRatio || 2)), W = img.width
    const STRIP = 42 * s, BAR = 46 * s, TOP = STRIP + BAR, R = 12 * s
    const cv = document.createElement('canvas')
    cv.width = W; cv.height = img.height + TOP
    const c = cv.getContext('2d')
    const font = (px, weight = 400) => `${weight} ${px * s}px -apple-system, system-ui, sans-serif`
    const C = { strip: '#202124', tab: '#35363a', box: '#202124', text: '#e8eaed', dim: '#9aa0a6', icon: '#c4c7c5' }
    // window with rounded corners
    roundRect(c, 0, 0, W, cv.height, R); c.save(); c.clip()
    c.fillStyle = C.strip; c.fillRect(0, 0, W, STRIP)
    ;['#ff5f57', '#febc2e', '#28c840'].forEach((col, i) => { c.fillStyle = col; c.beginPath(); c.arc((20 + i * 20) * s, STRIP / 2, 6 * s, 0, Math.PI * 2); c.fill() })
    // active tab
    const tx = 84 * s, tw = Math.min(250 * s, W - 140 * s)
    c.fillStyle = C.tab; roundRect(c, tx, 8 * s, tw, STRIP - 8 * s + 1, [10 * s, 10 * s, 0, 0]); c.fill()
    c.fillStyle = C.dim; c.beginPath(); c.arc(tx + 18 * s, 8 * s + 17 * s, 7 * s, 0, Math.PI * 2); c.fill()
    c.fillStyle = C.text; c.font = font(12); c.textBaseline = 'middle'
    c.fillText(fit(c, title || url, tw - 64 * s), tx + 32 * s, 25 * s)
    c.fillStyle = C.icon; c.font = font(14); c.fillText('×', tx + tw - 22 * s, 24 * s)
    c.font = font(18, 300); c.fillText('+', tx + tw + 12 * s, 25 * s)
    // toolbar: back, forward, reload, address bar, incognito badge, menu
    c.fillStyle = C.tab; c.fillRect(0, STRIP, W, BAR)
    c.fillStyle = C.icon; c.font = font(16)
    ;['←', '→', '↻'].forEach((g, i) => c.fillText(g, (14 + i * 32) * s, STRIP + BAR / 2))
    const badgeW = 118 * s, bx = 112 * s, bw = W - bx - badgeW - 40 * s, by = STRIP + 7 * s, bh = BAR - 14 * s
    c.fillStyle = C.box; roundRect(c, bx, by, bw, bh, bh / 2); c.fill()
    const secure = url.startsWith('https:')
    if (secure) lock(c, bx + 14 * s, by + bh / 2 - 6.5 * s, s, C.icon)
    let shown = url.replace(/^https:\/\//, '').replace(/^www\./, '').replace(/\/$/, '')
    const host = shown.split(/[/?#]/)[0]
    c.font = font(14); let x = bx + (secure ? 34 : 16) * s
    const rest = fit(c, shown, bw - (x - bx) - 16 * s).slice(host.length)
    c.fillStyle = C.text; c.fillText(fit(c, host, bw - (x - bx) - 16 * s), x, by + bh / 2)
    x += c.measureText(host).width
    c.fillStyle = C.dim; c.fillText(rest, x, by + bh / 2)
    const ix = W - badgeW - 28 * s
    c.fillStyle = '#5f6368'; roundRect(c, ix, by, badgeW - 8 * s, bh, bh / 2); c.fill()
    incognitoIcon(c, ix + 10 * s, by + bh / 2 - 9 * s, s, C.text)
    c.fillStyle = C.text; c.font = font(13, 500); c.fillText('Incognito', ix + 34 * s, by + bh / 2)
    c.fillStyle = C.icon; c.font = font(16, 700); c.fillText('⋮', W - 22 * s, STRIP + BAR / 2)
    c.drawImage(img, 0, TOP)
    c.restore()
    const d = new Date(), z = n => String(n).padStart(2, '0') // macOS name: Screenshot 2026-12-18 at 22.30.05.png
    const name = `Screenshot ${d.getFullYear()}-${z(d.getMonth() + 1)}-${z(d.getDate())} at ${z(d.getHours())}.${z(d.getMinutes())}.${z(d.getSeconds())}.png`
    const th = document.createElement('canvas') // small copy for the floating thumbnail
    th.width = 480; th.height = Math.round(480 * cv.height / cv.width)
    th.getContext('2d').drawImage(cv, 0, 0, th.width, th.height)
    window.almac.cmd('copyPng', { png: cv.toDataURL('image/png'), thumb: th.toDataURL('image/jpeg', 0.85), name })
  }
  window.__almacEmit = (orig => (ch, arg) => ch === 'screenshot' ? draw(arg).catch(() => window.almac.cmd('copyPng', {})) : orig(ch, arg))(window.__almacEmit)
})()
