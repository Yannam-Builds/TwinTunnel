/* global api, loadSettings, excluded, reach, send, confirm, storeOf, browserContext, isTorrentUrl, fetchTorrent, wake, importScripts */
if (typeof importScripts === 'function') importScripts('common.js') // Chrome's service worker

const MENU_ID = 'download-with-twintunnel'
const CHECK_ALARM = 'check-twintunnel'
const ICON = { 16: 'icons/icon-16.png', 32: 'icons/icon-32.png' }
const ICON_OFF = { 16: 'icons/icon-off-16.png', 32: 'icons/icon-off-32.png' }
const openedAt = new Map()

async function showState(reached) {
  const { capture } = await loadSettings()
  reached = reached ?? (await reach())
  const title = !capture
    ? 'TwinTunnel: capture is off'
    : reached === 'closed'
      ? 'TwinTunnel isn’t open: downloads stay in the browser'
      : reached === 'update'
        ? 'Update TwinTunnel to use this extension'
        : 'TwinTunnel'
  await api.action.setIcon({ path: capture && reached === 'ok' ? ICON : ICON_OFF })
  await api.action.setTitle({ title })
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
  if (!settings.capture || !/^https?:/i.test(url)) return false
  if (excluded(settings.sites, [item.url, item.finalUrl, item.referrer])) return false

  const request = await requestFor(url, [item.url, item.finalUrl], storeOf(item), item.referrer, {
    minBytes: settings.skipSmall ? settings.minMegabytes * 1024 * 1024 : undefined
  })
  const handoff = await send(request)
  if (typeof handoff === 'string') {
    if (handoff === 'closed') await showState('closed')
    return false
  }
  // The app shows the download only once the browser's copy is gone. Firefox can't hold a
  // download while the app checks it, so a small one may have finished meanwhile: then the
  // browser keeps it rather than both ending up with it.
  await api.downloads.cancel(item.id).catch(() => {})
  const [after] = await api.downloads.search({ id: item.id }).catch(() => [])
  if (after?.state === 'complete') return false
  await api.downloads.erase({ id: item.id }).catch(() => {})
  const shown = await confirm(handoff)
  await closeEmptyTab([item.url, item.finalUrl])
  await showState(shown ? 'ok' : undefined)
  return true
}

/** A link that opens a tab only to download leaves that tab empty once the app takes it. */
async function closeEmptyTab(urls) {
  const recently = Date.now() - 30_000
  for (const tab of await api.tabs.query({})) {
    const shows = tab.pendingUrl ?? tab.url
    if (tab.id === undefined || shows === undefined || !urls.includes(shows)) continue
    if ((openedAt.get(tab.id) ?? 0) < recently) continue
    await api.tabs.remove(tab.id).catch(() => {})
  }
}

// Chromium: answering later holds back the browser's own Save As dialog until the app has
// decided, so the user is never asked twice. Firefox has no such event.
const determining = api.downloads.onDeterminingFilename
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

/** Sent whatever the settings say, and the app is started if needed: the user asked for it. */
async function sendLink(info, tab) {
  const url = info.linkUrl
  if (!url) return
  const request = await requestFor(url, [url], tab && storeOf(tab), info.pageUrl, { pageUrl: info.pageUrl })
  let sent = await send(request)
  if (sent === 'closed' && (await wake())) sent = await send(request)
  const shown = typeof sent !== 'string' && (await confirm(sent))
  await showState(shown ? 'ok' : undefined)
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
  if (a.name === CHECK_ALARM) void showState()
})
api.contextMenus.onClicked.addListener((info, tab) => {
  if (info.menuItemId === MENU_ID) void sendLink(info, tab)
})
api.tabs.onCreated.addListener((tab) => {
  if (tab.id !== undefined) openedAt.set(tab.id, Date.now())
})
api.storage.onChanged.addListener(() => void showState())
api.runtime.onMessage.addListener((m) => {
  if (m?.check) void showState()
  if (m?.wake) void wake().then((ok) => showState(ok ? 'ok' : 'closed'))
})
