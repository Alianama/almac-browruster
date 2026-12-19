// YouTube ad skipper + recovery from the "ad blocker" wall. Ported from Almac Browser (Electron) media-preload.js.
(() => {
    if (!/(^|\.)youtube(-nocookie)?\.com$/.test(location.hostname)) return
    // banner, feed and sidebar ads; only while ad blocking is on (app.rs sets the attribute)
    const ads = ['#masthead-ad', '#player-ads', 'ytd-ad-slot-renderer', 'ytd-in-feed-ad-layout-renderer', 'ytd-banner-promo-renderer',
      'ytd-statement-banner-renderer', 'ytd-promoted-sparkles-web-renderer', 'ytd-promoted-video-renderer', 'ytd-display-ad-renderer',
      'ytd-companion-slot-renderer', 'ytd-action-companion-ad-renderer', 'ytd-player-legacy-desktop-watch-ads-renderer',
      'ytd-merch-shelf-renderer', '.ytp-ad-overlay-container', 'ytd-rich-item-renderer:has(ytd-ad-slot-renderer)',
      'ytd-rich-section-renderer:has(ytd-statement-banner-renderer)', 'ytd-reel-video-renderer:has(ytd-ad-slot-renderer)']
    const style = document.createElement('style')
    style.textContent = ads.map(a => 'html[almac-skip-ads] ' + a).join(',\n') + ' { display: none !important }'
    document.documentElement.append(style)

    let saved = null // user's mute and speed before the ad
    setInterval(() => {
      const p = document.querySelector('#movie_player'), v = p?.querySelector('video')
      if (!v) return
      if (p.classList.contains('ad-showing') && document.documentElement.hasAttribute('almac-skip-ads')) {
        saved ||= { muted: v.muted, rate: v.playbackRate }
        v.muted = true
        v.playbackRate = 16 // unskippable ads run out in a second or two; safe with server-stitched ads, unlike seeking
        p.querySelector('.ytp-skip-ad-button, .ytp-ad-skip-button-modern, .ytp-ad-skip-button')?.click()
      } else if (saved) { v.muted = saved.muted; v.playbackRate = saved.rate; saved = null }
    }, 250)

    // Tembok "Pemblokir iklan" (akun yang sudah ditandai, juga saat adblock mati): minta ulang data player dengan konteks
    // lain lalu muat ulang video, maks 2x per video. Hanya request /youtubei/v1/player saat pemulihan yang diubah, respons
    // tidak disentuh (stream SSAP/SABR tetap utuh). Teknik dari scriptlet komunitas Brave "v6" (brave-browser#58360, 2026-08).
    let rescue = null // { id, step, at }
    const isPlayer = url => { try { const u = new URL(url, location.href); return /(^|\.)youtube\.com$/.test(u.hostname) && u.pathname === '/youtubei/v1/player' } catch { return false } }
    const referers = o => { for (const k in o) if (k === 'referer' && typeof o[k] === 'string' && !o[k].includes('#reloadxhr')) o[k] += '#reloadxhr'; else if (o[k] && typeof o[k] === 'object') referers(o[k]) }
    const rewrite = body => {
      if (!rescue || typeof body !== 'string') return body
      try {
        const o = JSON.parse(body)
        if (o.videoId !== rescue.id) return body
        if (rescue.step === 1) { o.params = '8AUB'; ((o.playbackContext ||= {}).contentPlaybackContext ||= {}).lactMilliseconds = String(Date.now()) }
        else if (o.context?.client?.clientName === 'WEB') o.context.client.clientScreen = 'CHANNEL'
        referers(o)
        return JSON.stringify(o)
      } catch { return body }
    }
    // body request player kini gzip (flag wug_networking_gzip_request): buka, ubah, kemas ulang. Gagal/tak berubah -> request asli.
    const pipe = (buf, Stream) => new Response(new Blob([buf]).stream().pipeThrough(new Stream('gzip'))).arrayBuffer()
    const patchBody = async raw => {
      const bytes = typeof raw === 'string' ? null : new Uint8Array(raw instanceof ArrayBuffer ? raw : await new Response(raw).arrayBuffer())
      const zip = bytes?.[0] === 0x1f && bytes[1] === 0x8b
      const text = bytes ? new TextDecoder().decode(zip ? await pipe(bytes, DecompressionStream) : bytes) : raw
      const out = rewrite(text)
      return out === text ? null : zip ? pipe(new TextEncoder().encode(out), CompressionStream) : out
    }
    const fetch0 = window.fetch
    window.fetch = function (input, init) {
      const url = input instanceof Request ? input.url : String(input)
      if (!rescue || !isPlayer(url) || !(init?.body || input instanceof Request)) return fetch0.call(this, input, init)
      return (init?.body ? patchBody(init.body).then(b => b && [input, { ...init, body: b }])
        : input.clone().arrayBuffer().then(patchBody).then(b => b && [new Request(input, { body: b })]))
        .catch(() => null).then(args => fetch0.apply(this, args || [input, init]))
    }
    const xhrUrl = new WeakMap(), open0 = XMLHttpRequest.prototype.open, send0 = XMLHttpRequest.prototype.send
    XMLHttpRequest.prototype.open = function (method, url) { xhrUrl.set(this, String(url)); return open0.apply(this, arguments) }
    XMLHttpRequest.prototype.send = function (body) { return send0.call(this, rescue && isPlayer(xhrUrl.get(this)) ? rewrite(body) : body) }

    let hidden = null // tembok yang disembunyikan karena video tetap jalan di baliknya
    setInterval(() => {
      const p = document.querySelector('#movie_player'), id = location.pathname === '/watch' && (p?.getVideoData?.().video_id || new URLSearchParams(location.search).get('v')) // id dari player: URL bisa beda dengan video yang dimuat
      if (!p || !id) return
      if (rescue && rescue.id !== id) { rescue = null; hidden?.style.removeProperty('display'); hidden = null }
      const wall = [...document.querySelectorAll('ytd-enforcement-message-view-model, yt-enforcement-message-view-model')].find(e => e.getClientRects().length)
      const ps = p.getPlayerResponse?.()?.playabilityStatus
      if (!wall && !(ps && ps.status !== 'OK' && JSON.stringify(ps).includes('answer/3037019'))) return // 3037019 = halaman bantuan "pemblokir iklan"
      const v = p.querySelector('video')
      if (wall && v && !v.paused && v.readyState >= 2) { wall.style.setProperty('display', 'none', 'important'); hidden = wall; return }
      if (rescue?.step >= 2 || Date.now() - (rescue?.at || 0) < 3500) return
      rescue = { id, step: (rescue?.step || 0) + 1, at: Date.now() }
      const flags = window.ytcfg?.get?.('EXPERIMENT_FLAGS') // network machine mengirim request player lewat jalur yang tidak melewati hook di atas
      if (flags) flags.all_web_enable_network_machine = flags.all_web_network_machine_raw_request = false
      p.loadVideoById?.(id, Math.floor(v?.currentTime || 0))
    }, 1000)
})()
