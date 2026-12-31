// One door to the engine: Tauri's `call` command inside the app, the dev server in a browser.

export type LinkStateKind = 'paused' | 'no_adapter' | 'connecting' | 'up' | 'no_internet' | 'capped' | 'error'
export type AdapterKind = 'ethernet' | 'wifi' | 'phone' | 'other'

export type Link = {
  id: string; name: string; adapter: string; adapterKind: AdapterKind | null; adapterIp: string | null
  vpn: boolean; provider: string; color: string; weight: number; enabled: boolean
  enabledInSettings: boolean; temporarilyPaused: boolean
  state: { kind: LinkStateKind; detail?: string }; usable: boolean
  active: number; total: number; failures: number; down: number; up: number; downTotal: number; upTotal: number
  endpoint: string | null; handshakeAgeSec: number | null
  priority: 'balanced' | 'backup'; downMbps: number | null; upMbps: number | null; hotspot: boolean
  healthTarget?: string | null
  budget: Budget | null
}
/** The data limit of the connection a network is on (shared by every network on it). */
export type Budget = {
  used: number; limit: number | null; resetDay: number; nextReset: number
  blocked: boolean; broken: boolean; shared: number; mobile: boolean
}
export type Route = { kind: 'auto' } | { kind: 'link'; id: string; fallback?: boolean } | { kind: 'same' }
export type Profile = { id: string; name: string; port: number; route: Route; listening: boolean; error: string | null }
export type Rule = { id: string; host: string; route: Route }
/** A program with networks of its own. `by`: open connections per network id ('' = the normal one). */
export type AppRoute = {
  protection?: 'disabled' | 'requested' | 'protected' | 'unavailable' | 'best_effort' | 'fallback'
  id: string; name: string; path: string; networks: string[]; fallback: boolean; children: boolean; enabled: boolean; folder?: boolean
  running: boolean; active: number; down: number; up: number; total: number; by: Record<string, number>; error: string | null
}
export type DownloadWindow = { enabled: boolean; days: boolean[]; start: number; end: number }
export type Adapter = { name: string; description: string; ipv4: string; kind: AdapterKind; gateway: boolean; used: boolean }
export type AppEvent = { id: number; kind: 'up' | 'down' | 'error' | 'info'; msg: string; at: number }
export type Sample = { t: number; down: Record<string, number>; up: Record<string, number> }
export type DownloadStatus = 'queued' | 'running' | 'stopping' | 'paused' | 'seeding' | 'done' | 'failed'
export type Download = {
  id: string; kind: 'http' | 'torrent'; name: string; source: string; dir: string; status: DownloadStatus
  error: string | null; total: number | null; done: number; rate: number; peers: number; eta_sec: number | null
  networks: string[]; per_link: Record<string, number>; ranges: boolean; added: number
  up_rate: number; uploaded: number; ratio: number; down_limit: number; up_limit: number
  ratio_limit: number | null; queue_pos: number | null
  wait: 'network' | 'quota' | 'schedule' | 'retry' | null; retry_in: number | null; attempts: number
  needs_link: boolean; sha256: string | null; checksum_failed: boolean; ratio_reached: boolean
  hold?: 'files' | 'folder' | null
}
export type TorrentFile = { index: number; path: string; size: number; done: number; priority: number }
export type TorrentPeer = { addr: string; client: string | null; downloaded: number; uploaded: number; down: number; up: number; pieces: number; via: string | null }
export type TorrentTracker = { url: string; status: string; peers: number | null; via: string | null; at: number | null }
export type TorrentDetail = {
  files: TorrentFile[]; peers: TorrentPeer[]; trackers: TorrentTracker[]
  pieces: number[] | null; pieceCount: number; pieceSize?: number; infoHash?: string; savePath?: string
  freeSpace?: number | null; done?: number
}
export type State = {
  restartRequired?: boolean
  links: Link[]; adapters: Adapter[]; adapterScanStale?: boolean
  settings: {
    uiLanguage?: 'en' | 'es'
    listen: string; allowDirect: boolean; downloadDir: string; askDownloadFolder?: boolean; organizeDownloads?: boolean; downloadCategories?: string; useMpv?: boolean; preventSleep?: boolean; temporarySpeed?: number | null; temporarySpeedUntil?: number | null; downloadFree?: number | null; systemWide: boolean
    torrentDownLimit: number; torrentUpLimit: number; maxActiveTorrents: number; seedRatio: number | null
    maxActiveHttp: number; schedule: DownloadWindow; slowMode: boolean; slowLimit: number; protectRealtime: boolean
  }
  restoreNeedsRetry?: boolean; backupInUse: boolean; profiles: Profile[]; rules: Rule[]; apps: AppRoute[]
  proxyError: string | null; events: AppEvent[]; history: Sample[]
  system: { on: boolean; admin: boolean; error: string | null; warning?: string | null; platform: string }
  downloads: Download[]
}

declare global {
  interface Window {
    __TAURI_INTERNALS__?: unknown
    __ttFixture?: { call: (cmd: string, args: Record<string, unknown>) => Promise<unknown> }
  }
}
export const inApp = typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window

const running = new Map<number, { cmd: string; at: number }>()
let seq = 0
/** The request that has been waiting longest right now, for the stall notes. */
export function slowest() {
  let worst = ''
  let ms = 0
  for (const { cmd, at } of running.values()) if (performance.now() - at > ms) { ms = performance.now() - at; worst = cmd }
  return worst && `${worst} ${Math.round(ms)}ms`
}

export async function call<T = { ok: true }>(cmd: string, args: Record<string, unknown> = {}): Promise<T> {
  const id = ++seq
  running.set(id, { cmd, at: performance.now() })
  try {
    return await ask<T>(cmd, args)
  } finally {
    running.delete(id)
  }
}

async function ask<T>(cmd: string, args: Record<string, unknown>): Promise<T> {
  if (inApp && window.__ttFixture) return await window.__ttFixture.call(cmd, args) as T
  if (inApp) {
    const { invoke } = await import('@tauri-apps/api/core')
    try {
      return await invoke<T>('call', { cmd, args })
    } catch (e) {
      throw new Error(String(e))
    }
  }
  const r = await fetch(`/api/${cmd}`, { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(args) })
  const j = await r.json().catch(() => ({}))
  if (!r.ok) throw new Error(j.error || `Request failed (${r.status})`)
  return j as T
}

/** Restarts the app with administrator rights (Windows asks first). */
export async function elevate(wholePc = false): Promise<void> {
  if (!inApp) throw new Error('Run the Windows app to use whole-PC mode')
  const { invoke } = await import('@tauri-apps/api/core')
  await invoke('elevate', { wholePc })
}

/** Opens a native NZB picker, then passes the selected file to local SABnzbd. */
export async function handoffNzb(address: string, key: string): Promise<boolean> {
  if (!inApp || window.__ttFixture) return false
  const { invoke } = await import('@tauri-apps/api/core')
  return invoke<boolean>('handoff_nzb', { address, key }).catch(e => { throw said(e) })
}

/** Shows a file or folder in Explorer. */
export async function reveal(path: string): Promise<void> {
  if (!inApp) return
  const { invoke } = await import('@tauri-apps/api/core')
  await invoke('reveal_item', { path }).catch(e => { throw said(e) })
}

/** Opens a web page in the default browser. */
export async function openUrl(url: string): Promise<void> {
  if (!inApp) { window.open(url, '_blank', 'noreferrer'); return }
  const { invoke } = await import('@tauri-apps/api/core')
  await invoke('open_web', { url }).catch(e => { throw said(e) })
}

/** Magnet links and .torrent files Windows handed to the app (clicked in the browser or Explorer). */
type PendingOpen = { id: number; source: string }

export async function nextOpen(): Promise<PendingOpen | null> {
  if (!inApp || window.__ttFixture) return null
  const { invoke } = await import('@tauri-apps/api/core')
  return invoke<PendingOpen | null>('next_open').catch(e => { throw said(e) })
}
export async function finishOpen(id: number): Promise<void> {
  const { invoke } = await import('@tauri-apps/api/core')
  await invoke('finish_open', { id }).catch(e => { throw said(e) })
}
export async function onOpens(f: () => void): Promise<() => void> {
  if (!inApp || window.__ttFixture) return () => {}
  const { listen } = await import('@tauri-apps/api/event')
  return listen('opens', f).catch(e => { throw said(e) })
}

const said = (e: unknown) => (e instanceof Error ? e : new Error(String(e)))

/** Windows' own "open file" window. Null when cancelled; throws when it can't be shown.
 *  (A page's hidden file input opens nothing while the app runs as administrator.) */
export async function pickFile(name: string, extensions: string[]): Promise<string | null> {
  const { open } = await import('@tauri-apps/plugin-dialog')
  const r = await open({ multiple: false, filters: [{ name, extensions }] }).catch(e => { throw said(e) })
  return typeof r === 'string' ? r : null
}

/** Lets the user choose a small text file (.conf, .json) and reads it. Null when cancelled. */
export async function pickText(name: string, extension: 'conf' | 'json'): Promise<string | null> {
  if (!inApp) {
    return new Promise((done, fail) => {
      const i = document.createElement('input')
      i.type = 'file'
      i.accept = `.${extension}`
      i.onchange = () => { const f = i.files?.[0]; if (f) f.text().then(done, fail); else done(null) }
      i.oncancel = () => done(null)
      i.click()
    })
  }
  const path = await pickFile(name, [extension])
  return path === null ? null : (await call<{ text: string }>('read_text_file', { path })).text
}

/** Asks where to save a small text file and writes it. False when cancelled. */
export async function saveText(file: string, name: string, extension: 'conf' | 'json', text: string): Promise<boolean> {
  if (!inApp) {
    const a = document.createElement('a')
    a.href = URL.createObjectURL(new Blob([text], { type: 'text/plain' }))
    a.download = file
    a.click()
    return true
  }
  const { save } = await import('@tauri-apps/plugin-dialog')
  const path = await save({ defaultPath: file, filters: [{ name, extensions: [extension] }] }).catch(e => { throw said(e) })
  if (!path) return false
  await call('save_text_file', { path, text })
  return true
}

export async function pickSaveFile(name: string): Promise<string | null> {
  if (!inApp) return null
  const { save } = await import('@tauri-apps/plugin-dialog')
  return save({ defaultPath: name, filters: [{ name: 'TwinTunnel backup', extensions: ['ttbackup'] }] }).catch(e => { throw said(e) })
}
export async function pickBackup(): Promise<string | null> {
  if (!inApp) return null
  return pickFile('TwinTunnel backup', ['ttbackup'])
}
export async function setMpv(on: boolean) {
  const { invoke } = await import('@tauri-apps/api/core')
  await invoke('set_mpv', { on }).catch(error => { throw new Error(String(error)) })
}
export async function playMedia(id: string, fromTorrent = false) {
  const { invoke } = await import('@tauri-apps/api/core')
  let selected: string | undefined
  if (fromTorrent) {
    const { path } = await call<{ path: string }>('download_path', { id })
    const { open } = await import('@tauri-apps/plugin-dialog')
    const file = await open({ defaultPath: path, filters: [{name: 'Media', extensions: ['mkv', 'mp4', 'webm', 'mov', 'avi', 'm4v', 'mp3', 'flac', 'ogg', 'wav', 'm4a'] }] })
    if (typeof file !== 'string') return
    selected = file
  }
  await invoke('play_media', { id, selected }).catch(error => { throw new Error(String(error)) })
}

export async function restartApp(): Promise<void> {
  if (!inApp) return
  const { invoke } = await import('@tauri-apps/api/core')
  await invoke('restart').catch(e => { throw said(e) })
}

export async function pickFolder(current?: string): Promise<string | null> {
  if (!inApp) return null
  const { open } = await import('@tauri-apps/plugin-dialog')
  const r = await open({ directory: true, defaultPath: current }).catch(e => { throw said(e) })
  return typeof r === 'string' ? r : null
}

export async function chooseDownloadFolder(id: string): Promise<void> {
  const { invoke } = await import('@tauri-apps/api/core')
  await invoke('choose_download_folder', { id }).catch(e => { throw said(e) })
}

export function rate(b: number) {
  if (b >= 1 << 20) return { v: (b / (1 << 20)).toFixed(b >= 100 << 20 ? 0 : 1), u: 'MB/s' }
  if (b >= 1 << 10) return { v: (b / (1 << 10)).toFixed(0), u: 'KB/s' }
  return { v: String(b), u: 'B/s' }
}
export function bytes(b: number) {
  if (b >= 1 << 30) return (b / (1 << 30)).toFixed(2) + ' GB'
  if (b >= 1 << 20) return (b / (1 << 20)).toFixed(1) + ' MB'
  if (b >= 1 << 10) return (b / (1 << 10)).toFixed(0) + ' KB'
  return b + ' B'
}
export function duration(s: number) {
  if (s < 60) return `${s}s`
  if (s < 3600) return `${Math.floor(s / 60)}m ${s % 60}s`
  return `${Math.floor(s / 3600)}h ${Math.floor((s % 3600) / 60)}m`
}
/** Decimal gigabytes, as carriers count data. */
export function gb(b: number) {
  const g = b / 1e9
  return g >= 100 ? g.toFixed(0) : g >= 10 ? g.toFixed(1) : g.toFixed(2)
}
export const PALETTE = ['#60a5fa', '#f472b6', '#34d399', '#fbbf24', '#a78bfa', '#fb923c']
