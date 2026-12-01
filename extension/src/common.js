// Shared by the background script, the popup and the options page. Plain JavaScript on purpose:
// no build step, nothing to install, a few kilobytes.
/* global chrome */
const api = globalThis.browser ?? chrome

// The app listens on the first free one of these (Plexo uses 19288-19290, so both can run).
const PORTS = [19488, 19489, 19490]
const API_VERSION = 1
const DEADLINE_MS = 8000

const DEFAULTS = { capture: true, sites: [], skipSmall: false, minMegabytes: 1 }

async function loadSettings() {
  return { ...DEFAULTS, ...(await api.storage.local.get(DEFAULTS)) }
}
const saveSettings = (patch) => api.storage.local.set(patch)

/** "https://Drive.Google.com/x" or "*.example.com" -> "drive.google.com" / "example.com", or null. */
function siteOf(input) {
  const text = String(input).trim().toLowerCase().replace(/^\*\./, '')
  try {
    const host = new URL(/^[a-z]+:\/\//.test(text) ? text : `https://${text}`).hostname
    return host.includes('.') || host === 'localhost' ? host : null
  } catch {
    return null
  }
}

function excluded(sites, urls) {
  return urls.some((url) => {
    if (!url) return false
    let host
    try {
      host = new URL(url).hostname
    } catch {
      return false
    }
    return sites.some((site) => host === site || host.endsWith(`.${site}`))
  })
}

let found = null

/** 'ok' | 'closed' | 'update'. Anything other than TwinTunnel on a port counts as closed. */
async function ask(port) {
  try {
    const r = await fetch(`http://127.0.0.1:${port}/ping`, { signal: AbortSignal.timeout(1500) })
    const ping = await r.json()
    if (!r.ok || ping.app !== 'twintunnel') return 'closed'
    return ping.api === API_VERSION ? 'ok' : 'update'
  } catch {
    return 'closed'
  }
}

async function reach() {
  const answers = await Promise.all(PORTS.map(ask))
  const at = answers.indexOf('ok')
  found = at >= 0 ? PORTS[at] : null
  return at >= 0 ? 'ok' : answers.includes('update') ? 'update' : 'closed'
}

async function post(port, path, body, ms) {
  return fetch(`http://127.0.0.1:${port}${path}`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify(body),
    signal: AbortSignal.timeout(ms)
  })
}

/** {port, token} once the app will take it (confirm after the browser's copy is gone),
 * 'kept' if the app said no or took too long, 'closed' if it isn't running. */
async function send(request) {
  // Asked first every time, so nothing is ever sent to a port another program has since taken.
  if ((await reach()) !== 'ok' || found === null) return 'closed'
  const port = found
  try {
    const r = await post(port, '/add', request, DEADLINE_MS + 2000)
    if (!r.ok) return 'kept'
    return { port, token: (await r.json()).token }
  } catch (e) {
    return e instanceof DOMException && e.name === 'TimeoutError' ? 'kept' : 'closed'
  }
}

async function confirm({ port, token }) {
  try {
    return (await post(port, '/confirm', { token }, 3000)).ok
  } catch {
    return false
  }
}

const storeOf = (s) => s.cookieStoreId ?? (s.incognito ? '1' : undefined)

function browserName() {
  const ua = navigator.userAgent
  if (/Firefox\//.test(ua)) return 'Firefox'
  if (/Edg\//.test(ua)) return 'Edge'
  if (/OPR\//.test(ua)) return 'Opera'
  if (/Vivaldi\//.test(ua)) return 'Vivaldi'
  if ('brave' in navigator) return 'Brave'
  return 'Chrome'
}

const hostOf = (u) => {
  try {
    return u ? [new URL(u).hostname] : []
  } catch {
    return []
  }
}

/** The cookies for where the download starts and where its redirects end. The app sends each
 * request only the ones that match it. */
async function browserContext(urls, storeId, referer) {
  const cookies = new Map()
  const hosts = [...urls, referer].flatMap(hostOf)
  for (const url of new Set(urls)) {
    if (!url || !/^https?:/i.test(url)) continue
    const list = await api.cookies
      .getAll({ url, storeId })
      // Firefox with first-party isolation wants firstPartyDomain; null reads every site's copy,
      // so keep only those of the download's own site or its page's. Chrome refuses the key.
      .catch(() =>
        api.cookies.getAll({ url, storeId, firstPartyDomain: null }).then((all) =>
          all.filter(({ firstPartyDomain: d }) => !d || hosts.some((h) => h === d || h.endsWith(`.${d}`)))
        )
      )
      .catch(() => [])
    for (const { name, value, domain, hostOnly, path, secure } of list) {
      cookies.set(`${domain}\n${path}\n${name}`, { name, value, domain, hostOnly, path, secure })
    }
  }
  return {
    cookies: [...cookies.values()],
    ...(referer && /^https?:/i.test(referer) && { referer }),
    userAgent: navigator.userAgent,
    name: browserName()
  }
}

const isTorrentUrl = (u) => {
  try {
    return /\.torrent$/i.test(new URL(u).pathname)
  } catch {
    return false
  }
}

/** A .torrent file as base64, fetched with the browser's own sign-in. null if it isn't one. */
async function fetchTorrent(url) {
  try {
    const r = await fetch(url, { credentials: 'include', signal: AbortSignal.timeout(6000) })
    if (!r.ok) return null
    const bytes = new Uint8Array(await r.arrayBuffer())
    // A .torrent is bencoded: it starts with "d". Anything else (a login page) isn't one.
    if (bytes.length === 0 || bytes.length > 4 * 1024 * 1024 || bytes[0] !== 0x64) return null
    let bin = ''
    for (let i = 0; i < bytes.length; i += 0x8000) bin += String.fromCharCode(...bytes.subarray(i, i + 0x8000))
    return btoa(bin)
  } catch {
    return null
  }
}

/** Starts TwinTunnel through its twintunnel:// link (the browser asks the user once). */
async function wake() {
  const tab = await api.tabs.create({ url: 'twintunnel://open' })
  let reached = false
  for (let i = 0; i < 20 && !reached; i++) {
    await new Promise((r) => setTimeout(r, 500))
    reached = (await reach()) === 'ok'
  }
  if (reached && tab.id !== undefined) await api.tabs.remove(tab.id).catch(() => {})
  return reached
}
