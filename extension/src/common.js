// Shared by the background script, the popup and the options page. Plain JavaScript on purpose:
// no build step, nothing to install, a few kilobytes.
/* global chrome */
const api = globalThis.browser ?? chrome

// The app listens on the first free one of these (Plexo uses 19288-19290, so both can run).
const PORTS = [19488, 19489, 19490]
const API_VERSION = 2
const DEADLINE_MS = 8000

// Capture is off until the user turns it on. A choice saved earlier wins over this.
const DEFAULTS = { capture: false, sites: [], skipSmall: false, minMegabytes: 1 }

// What the popup says about a download that needs the user. Only the name is stored, never the link.
const NOTICES = {
  unknown: 'TwinTunnel didn’t confirm whether it took a download. Check its list and your browser’s downloads, and keep only one copy.',
  both: 'TwinTunnel took a download, but the browser’s own copy couldn’t be cancelled. Remove it from your browser’s downloads if you don’t want both.',
  stuck: 'A download is still paused in your browser. Resume it from the browser’s downloads.',
  stopped: 'TwinTunnel didn’t take a download, and the browser’s own copy stopped. Retry it from the browser’s downloads.',
  isolated: 'Links in private windows and containers aren’t sent to TwinTunnel. Use the browser’s own Save Link As.',
  notsent: 'TwinTunnel didn’t take that link. Check that it’s open and paired, or use the browser’s own Save Link As.'
}
const notify = (notice) => api.storage.local.set({ notice })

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

const utf8 = new TextEncoder()
const hexBytes = (bytes) => Array.from(new Uint8Array(bytes), (b) => b.toString(16).padStart(2, '0')).join('')
const fromHex = (s, size) => {
  if (typeof s !== 'string' || s.length !== 2 * size || !/^[0-9a-f]+$/.test(s)) throw Error('Invalid bridge data')
  return Uint8Array.from(s.match(/../g), (b) => parseInt(b, 16))
}
const randomHex = (size) => hexBytes(crypto.getRandomValues(new Uint8Array(size)))
const hash = async (bytes) => hexBytes(await crypto.subtle.digest('SHA-256', bytes))
const hmacKey = (bytes) => crypto.subtle.importKey('raw', bytes, { name: 'HMAC', hash: 'SHA-256' }, false, ['sign', 'verify'])
const mac = (key, message) => crypto.subtle.sign('HMAC', key, utf8.encode(message))
const verifies = (key, message, proof) => crypto.subtle.verify('HMAC', key, fromHex(proof, 32), utf8.encode(message))

const bridgeFetch = (port, path, init, ms) => fetch(`http://127.0.0.1:${port}${path}`, {
  ...init,
  redirect: 'error',
  cache: 'no-store',
  credentials: 'omit',
  referrerPolicy: 'no-referrer',
  signal: AbortSignal.timeout(ms)
})

async function bridgeJson(r) {
  return JSON.parse(new TextDecoder().decode(await boundedBytes(r, 4096)))
}

async function discover(port) {
  try {
    const r = await bridgeFetch(port, `/ping?api=${API_VERSION}`, {}, 1500)
    if (!r.ok) return 'closed'
    const ping = await bridgeJson(r)
    if (ping.app !== 'twintunnel') return 'closed'
    return ping.api === API_VERSION ? 'ok' : 'update'
  } catch {
    return 'closed'
  }
}

async function post(port, path, body, ms) {
  return bridgeFetch(port, path, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify(body)
  }, ms)
}

async function prove(port, id, key) {
  try {
    const nonce = randomHex(16)
    const r = await post(port, '/probe', { id, nonce, proof: hexBytes(await mac(key, `client:${nonce}`)) }, 1500)
    if (!r.ok) return null
    const { ticket, proof } = await bridgeJson(r)
    fromHex(ticket, 12)
    return await verifies(key, `server:${nonce}:${ticket}`, proof) ? { port, id, key, ticket, at: Date.now() } : null
  } catch {
    return null
  }
}

async function connection(allowLegacy = false) {
  const { pairing } = await api.storage.local.get('pairing')
  // Earlier versions did not record explicit permission to share request context.
  if (pairing && !allowLegacy && pairing.contextConsent !== true) return 'pair'
  if (pairing) {
    try {
      const key = await hmacKey(fromHex(pairing.key, 32))
      const answers = await Promise.all(PORTS.map((port) => prove(port, pairing.id, key)))
      const server = answers.find(Boolean)
      if (server) return server
    } catch { /* Pair again if the saved pairing is damaged. */ }
  }
  const answers = await Promise.all(PORTS.map(discover))
  return answers.includes('ok') ? 'pair' : answers.includes('update') ? 'update' : 'closed'
}

async function reach() {
  const server = await connection()
  return typeof server === 'string' ? server : 'ok'
}

async function pairBridge(showCode) {
  const candidates = await Promise.all(PORTS.map(discover))
  const at = candidates.indexOf('ok')
  if (at < 0) throw Error(candidates.includes('update') ? 'Update TwinTunnel first.' : 'Open TwinTunnel first.')
  const port = PORTS[at]
  const algorithm = { name: 'ECDH', namedCurve: 'P-256' }
  const { privateKey, publicKey } = await crypto.subtle.generateKey(algorithm, false, ['deriveBits'])
  const publicBytes = await crypto.subtle.exportKey('raw', publicKey)
  const start = await post(port, '/pair', { commitment: await hash(publicBytes) }, 3000)
  if (start.status === 409) throw Error('A pairing request is already open.')
  if (!start.ok) throw Error('Could not start pairing.')
  const { id, commitment } = await bridgeJson(start)
  fromHex(id, 16)
  fromHex(commitment, 32)
  const revealed = await post(port, '/pair/reveal', { id, public: hexBytes(publicBytes) }, 3000)
  if (revealed.status === 503) throw Error('TwinTunnel could not show the pairing prompt. Try again.')
  if (!revealed.ok) throw Error('Could not start pairing.')
  const { public: publicKeyHex, expiresIn = 90_000 } = await bridgeJson(revealed)
  const until = Date.now() + Math.min(expiresIn, 90_000)
  const peer = fromHex(publicKeyHex, 65)
  if (await hash(peer) !== commitment) throw Error('Could not verify TwinTunnel.')
  const serverKey = await crypto.subtle.importKey('raw', peer, algorithm, false, [])
  const shared = await crypto.subtle.deriveBits({ name: 'ECDH', public: serverKey }, privateKey, 256)
  const secret = await mac(await hmacKey(shared), 'TwinTunnel bridge v2')
  const key = await hmacKey(secret)
  showCode(hexBytes((await mac(key, 'pair code')).slice(0, 4)).toUpperCase())
  while (Date.now() < until) {
    await new Promise((resolve) => setTimeout(resolve, Math.min(750, Math.max(0, until - Date.now()))))
    const remaining = until - Date.now()
    if (remaining <= 0) break
    let proof
    try {
      const r = await post(port, '/pair/status', { id }, Math.min(2500, remaining))
      if (r.status === 403 || r.status === 410) break
      if (r.status !== 200) continue
      proof = (await bridgeJson(r)).proof
    } catch { continue }
    if (!(await verifies(key, `paired:${id}`, proof))) {
      throw Error('Could not verify pairing.')
    }
    await api.storage.local.set({ pairing: { id, key: hexBytes(secret), contextConsent: true } })
    return
  }
  throw Error('Pairing was cancelled or expired.')
}

async function cipherKey(key, label, usage) {
  return crypto.subtle.importKey('raw', await mac(key, label), 'AES-GCM', false, [usage])
}

async function exchange({ port, id, key, ticket }, path, body, ms) {
  const algorithm = { name: 'AES-GCM', iv: fromHex(ticket, 12), additionalData: utf8.encode(path) }
  const sealed = await crypto.subtle.encrypt(algorithm, await cipherKey(key, 'request', 'encrypt'), utf8.encode(JSON.stringify(body)))
  const r = await post(port, path, { id, ticket, box: toBase64(new Uint8Array(sealed)) }, ms)
  if (!r.ok) throw Error('TwinTunnel did not answer')
  const reply = Uint8Array.from(atob((await bridgeJson(r)).box), (c) => c.charCodeAt(0))
  const plain = await crypto.subtle.decrypt(algorithm, await cipherKey(key, 'response', 'decrypt'), reply)
  return JSON.parse(new TextDecoder().decode(plain))
}

async function send(makeRequest) {
  let server = await connection()
  if (typeof server === 'string') return server
  try {
    const request = await makeRequest()
    if (Date.now() - server.at > 6000) server = await prove(server.port, server.id, server.key)
    if (!server) return 'kept'
    const { code, out } = await exchange(server, '/add', request, DEADLINE_MS + 2000)
    if (code !== 200 || typeof out?.token !== 'string') return 'kept'
    return { port: server.port, id: server.id, key: server.key, token: out.token }
  } catch {
    return 'kept'
  }
}

/** Safe to repeat with a new ticket if the first answer was lost. 'unknown' means the app was asked
 * but its answer never came: it may have the download. */
async function confirm({ port, id, key, token }) {
  let asked = false
  for (let i = 0; i < 3; i++) {
    try {
      const server = await prove(port, id, key)
      if (server) {
        const again = asked
        asked = true
        const { code } = await exchange(server, '/confirm', { token }, 20000)
        if (code === 200) return 'taken'
        // An app that restarted in between has forgotten what it answered the first time.
        return again && code === 410 ? 'unknown' : 'refused'
      }
    } catch { /* The browser still has the download. */ }
    if (i < 2) await new Promise((r) => setTimeout(r, 400 * (i + 1)))
  }
  return asked ? 'unknown' : 'refused'
}

/** Removes this browser's key from the app, and then here. 'ok' only when the app said its key is
 * gone. Otherwise the pairing is kept, so it can be tried again. */
async function unpairBridge() {
  const server = await connection(true)
  if (typeof server === 'string') return server
  try {
    if ((await exchange(server, '/unpair', {}, 10_000)).code !== 200) return 'unknown'
    await forgetPairing()
    return 'ok'
  } catch {
    return 'unknown'
  }
}
const forgetPairing = () => api.storage.local.remove('pairing')

/** From a private window or a Firefox container. Its sign-in is separate from the one this extension
 * fetches with, and private downloads shouldn't end up in another app's list: the browser keeps them. */
const isolated = (s) => Boolean(s.incognito) || (s.cookieStoreId ?? 'firefox-default') !== 'firefox-default'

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

async function boundedBytes(r, limit) {
  if (!r.body || Number(r.headers.get('Content-Length')) > limit) {
    void r.body?.cancel().catch(() => {})
    throw Error('Response is too large or empty')
  }
  const reader = r.body.getReader()
  let bytes = new Uint8Array(0)
  let length = 0
  try {
    for (;;) {
      const { done, value } = await reader.read()
      if (done) return bytes.subarray(0, length)
      if (value.length > limit - length) throw Error('Response is too large')
      if (length + value.length > bytes.length) {
        const next = new Uint8Array(Math.min(limit, Math.max(length + value.length, 2 * bytes.length)))
        next.set(bytes)
        bytes = next
      }
      bytes.set(value, length)
      length += value.length
    }
  } finally {
    void reader.cancel().catch(() => {})
    reader.releaseLock()
  }
}

function toBase64(bytes) {
  let bin = ''
  for (let i = 0; i < bytes.length; i += 0x8000) bin += String.fromCharCode(...bytes.subarray(i, i + 0x8000))
  return btoa(bin)
}

/** A .torrent file as base64, fetched with the browser's own sign-in. null if it isn't one. */
async function fetchTorrent(url) {
  try {
    const r = await fetch(url, { credentials: 'include', referrerPolicy: 'no-referrer', signal: AbortSignal.timeout(6000) })
    if (!r.ok) return null
    const bytes = await boundedBytes(r, 4 * 1024 * 1024)
    // A .torrent is bencoded: it starts with "d". Anything else (a login page) isn't one.
    return bytes[0] === 0x64 ? toBase64(bytes) : null
  } catch {
    return null
  }
}

/** Starts TwinTunnel through its twintunnel:// link (the browser asks the user once). */
async function wake() {
  const tab = await api.tabs.create({ url: 'twintunnel://open' })
  let reached = false
  const until = Date.now() + 10_000
  while (Date.now() < until && !reached) {
    await new Promise((r) => setTimeout(r, 500))
    reached = (await Promise.all(PORTS.map(discover))).some((state) => state !== 'closed')
  }
  if (reached && tab.id !== undefined) await api.tabs.remove(tab.id).catch(() => {})
  return reached
}
