/* global api, loadSettings, excluded, reach, send, confirm, isolated, notify, browserContext, isTorrentUrl, fetchTorrent, wake, importScripts */
if (typeof importScripts === 'function') importScripts('common.js') // Chrome's service worker

const MENU_ID = 'download-with-twintunnel'
const CHECK_ALARM = 'check-twintunnel'
const ICON = { 16: 'icons/icon-16.png', 32: 'icons/icon-32.png' }
const ICON_OFF = { 16: 'icons/icon-off-16.png', 32: 'icons/icon-off-32.png' }
const openedAt = new Map()
const TAB_AGE = 30_000
const determining = api.downloads.onDeterminingFilename // Chromium only

async function showState(reached) {
  const { capture } = await loadSettings()
  const { notice } = await api.storage.local.get('notice')
  reached = reached ?? (await reach())
  const title = notice
    ? 'TwinTunnel: a download needs a look. Click for details.'
    : !capture
      ? 'TwinTunnel: capture is off'
      : reached === 'closed'
        ? 'TwinTunnel isn’t open: downloads stay in the browser'
        : reached === 'update'
          ? 'Update TwinTunnel to use this extension'
          : reached === 'pair'
            ? 'Pair with TwinTunnel in extension options'
            : 'TwinTunnel'
  await api.action.setIcon({ path: capture && reached === 'ok' ? ICON : ICON_OFF })
  await api.action.setTitle({ title })
  await api.action.setBadgeText({ text: notice ? '!' : '' })
}

/** The request for a link or a finished-looking download: a .torrent is fetched here (it needs the
 * browser's sign-in) and sent as a file; anything else goes as a link with its cookies. */
async function requestFor(url, urls, store, referer, extra) {
  if (/^magnet:/i.test(url)) return { url }
  if (isTorrentUrl(url)) {
    const torrent = await fetchTorrent(url)
    if (torrent) return { url, torrent }
  }
  return { url, browser: await browserContext(urls, store, referer), ...extra }
}

/** True when TwinTunnel took the download; otherwise the browser keeps it. */
async function capture(item) {
  const settings = await loadSettings()
  const url = item.finalUrl || item.url
  // blob: and data: downloads exist only inside the browser.
  if (!settings.capture || isolated(item) || !/^https?:/i.test(url)) return false
  if (excluded(settings.sites, [item.url, item.finalUrl, item.referrer])) return false

  const handoff = await send(() => requestFor(url, [item.url, item.finalUrl], item.cookieStoreId, item.referrer, {
    // the site that was clicked: a rule for it holds for wherever it led
    source: item.url,
    minBytes: settings.skipSmall ? settings.minMegabytes * 1024 * 1024 : undefined
  }))
  if (typeof handoff === 'string') {
    if (handoff !== 'kept') await showState(handoff)
    return false
  }
  // The browser keeps its download, held, until the app has said it's in its list: whatever goes
  // wrong before that, the browser carries on with it. Chromium holds a download by itself until
  // its file name is decided (below), so only Firefox needs hold() and release().
  const key = determining ? null : await hold(item.id)
  if (key === undefined) return false // it finished meanwhile
  const answer = await confirm(handoff)
  if (answer !== 'taken') {
    const notice = answer === 'unknown' ? 'unknown' : undefined
    if (key) await release(item.id, key, notice)
    else if (notice) await notify(notice)
    await showState()
    return false
  }
  if (key) await api.storage.local.set({ [key]: 'taken' }).catch(() => {})
  if (!(await discard(item.id, key))) {
    await notify('both')
    await showState('ok')
    return false
  }
  await closeEmptyTab([item.url, item.finalUrl])
  await showState('ok')
  return true
}

// Firefox gives downloads new ids when it restarts, so a held one is remembered by its start time,
// with 'asked' or 'taken' as the value. Nothing about what is downloaded is stored.
const HELD = 'held:'
const heldKey = (item) => HELD + item.startTime

/** Pauses a download, which Firefox has already started. Returns the key it's remembered by, or
 * undefined if it's complete or can't be paused, and so stays with the browser. */
async function hold(id) {
  await recovered
  const [before] = await api.downloads.search({ id })
  if (!before?.startTime || before.paused || isolated(before) || before.state !== 'in_progress') return
  const key = heldKey(before)
  await api.storage.local.set({ [key]: 'asked' }) // first, so that it's never paused and forgotten
  await api.downloads.pause(id).catch(() => {})
  const [now] = await api.downloads.search({ id }).catch(() => [])
  // Firefox calls a paused download "interrupted".
  if (now?.paused && now.state !== 'complete') return key
  await release(id, key)
}

/** The browser carries on with its download. If it can't, the user is told where to retry it. */
async function release(id, key, notice) {
  // Not waited for long: it may only resolve when the download is done.
  await Promise.race([api.downloads.resume(id).catch(() => {}), new Promise((r) => setTimeout(r, 1000))])
  const [now] = await api.downloads.search({ id }).catch(() => [])
  if (!now?.paused) await api.storage.local.remove(key) // still paused: tried again on the next start
  notice ??= now?.paused ? 'stuck' : now?.state === 'interrupted' ? 'stopped' : undefined
  if (notice) await notify(notice)
}

/** Drops the browser's copy of a download that the app has. False if it's still there: finished
 * after all, or not cancelled. */
async function discard(id, key) {
  await api.downloads.cancel(id).catch(() => {})
  try {
    const [now] = await api.downloads.search({ id })
    if (now && (now.state !== 'interrupted' || now.paused)) return false
  } catch {
    return false
  }
  await api.downloads.erase({ id }).catch(() => {})
  if (key) await api.storage.local.remove(key).catch(() => {})
  return true
}

/** Whatever is still remembered when this script starts was cut off by a restart. */
async function recover() {
  const saved = Object.entries(await api.storage.local.get(null)).filter(([key]) => key.startsWith(HELD))
  if (!saved.length) return
  const paused = await api.downloads.search({ paused: true })
  for (const [key, phase] of saved) {
    const matches = paused.filter((x) => heldKey(x) === key)
    // Timestamps can coincide. Never cancel or resume somebody else's paused item.
    if (matches.length > 1 || (matches.length === 1 && (!matches[0].startTime || isolated(matches[0])))) {
      await api.storage.local.remove(key)
      await notify('unknown')
      continue
    }
    const [item] = matches
    if (phase === 'taken') {
      if (!item) await api.storage.local.remove(key)
      else if (!(await discard(item.id, key))) await notify('both')
    } else if (item) {
      await release(item.id, key, 'unknown')
    } else {
      await api.storage.local.remove(key)
      await notify('unknown')
    }
  }
}
const recovered = determining ? undefined : recover().catch(() => {})

/** A link that opens a tab only to download leaves that tab empty once the app takes it. */
async function closeEmptyTab(urls) {
  const recently = Date.now() - TAB_AGE
  for (const tab of await api.tabs.query({})) {
    const shows = tab.pendingUrl ?? tab.url
    if (tab.id === undefined || shows === undefined || !urls.includes(shows)) continue
    if ((openedAt.get(tab.id) ?? 0) < recently) continue
    await api.tabs.remove(tab.id).catch(() => {})
  }
}

// Chromium: answering later holds back the browser's own Save As dialog until the app has
// decided, so the user is never asked twice. Firefox has no such event.
if (determining) {
  determining.addListener((item, suggest) => {
    capture(item)
      .then((taken) => taken || suggest())
      .catch(() => suggest())
    return true
  })
} else {
  api.downloads.onCreated.addListener((item) => void capture(item).catch(() => {}))
}

/** Sent whether or not capture is on, and the app is started if needed: the user asked for it. */
async function sendLink(info, tab) {
  const url = info.linkUrl
  if (!url) return
  // Without a tab there's no telling whose sign-in the link belongs to.
  if (!tab || isolated(tab)) return notify('isolated')
  const request = () => requestFor(url, [url], tab.cookieStoreId, info.pageUrl)
  let sent = await send(request)
  if (sent === 'closed' && (await wake())) sent = await send(request)
  const answer = typeof sent === 'string' ? 'refused' : await confirm(sent)
  if (answer !== 'taken') await notify(answer === 'unknown' ? 'unknown' : 'notsent')
  await showState(answer === 'taken' ? 'ok' : undefined)
}

// Run on install and on every browser start: menus and alarms don't always survive a restart.
function setUp() {
  api.contextMenus
    .removeAll()
    .then(() => api.contextMenus.create({ id: MENU_ID, title: 'Download with TwinTunnel', contexts: ['link'] }))
  api.alarms.create(CHECK_ALARM, { periodInMinutes: 0.5 })
  void showState()
}

api.runtime.onInstalled.addListener(setUp)
api.runtime.onStartup.addListener(setUp)
api.alarms.onAlarm.addListener((a) => {
  if (a.name === CHECK_ALARM) {
    const cutoff = Date.now() - TAB_AGE
    for (const [id, at] of openedAt) if (at < cutoff) openedAt.delete(id)
    void showState()
  }
})
api.contextMenus.onClicked.addListener((info, tab) => {
  if (info.menuItemId === MENU_ID) void sendLink(info, tab)
})
api.tabs.onCreated.addListener((tab) => {
  if (tab.id !== undefined) openedAt.set(tab.id, Date.now())
})
api.tabs.onRemoved.addListener((id) => openedAt.delete(id))
api.storage.onChanged.addListener((changes) => {
  if (changes.capture || changes.pairing || changes.notice) void showState()
})
api.runtime.onMessage.addListener((m) => {
  if (m?.check) void showState()
  if (m?.wake) void wake().then(() => showState())
})
