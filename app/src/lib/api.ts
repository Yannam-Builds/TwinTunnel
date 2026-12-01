// One door to the engine: Tauri's `call` command inside the app, the dev server in a browser.

export type LinkStateKind = 'paused' | 'no_adapter' | 'connecting' | 'up' | 'no_internet' | 'error'
export type AdapterKind = 'ethernet' | 'wifi' | 'phone' | 'other'

export type Link = {
  id: string; name: string; adapter: string; adapterKind: AdapterKind | null; adapterIp: string | null
  vpn: boolean; provider: string; color: string; weight: number; enabled: boolean
  state: { kind: LinkStateKind; detail?: string }; usable: boolean
  active: number; total: number; failures: number; down: number; up: number; downTotal: number; upTotal: number
  endpoint: string | null; handshakeAgeSec: number | null
}
export type Adapter = { name: string; description: string; ipv4: string; kind: AdapterKind; gateway: boolean; used: boolean }
export type AppEvent = { id: number; kind: 'up' | 'down' | 'error' | 'info'; msg: string; at: number }
export type Sample = { t: number; down: Record<string, number>; up: Record<string, number> }
export type DownloadStatus = 'queued' | 'running' | 'paused' | 'seeding' | 'done' | 'failed'
export type Download = {
  id: string; kind: 'http' | 'torrent'; name: string; source: string; dir: string; status: DownloadStatus
  error: string | null; total: number | null; done: number; rate: number; peers: number; eta_sec: number | null
  networks: string[]; per_link: Record<string, number>; ranges: boolean; added: number
  up_rate: number; uploaded: number; ratio: number; down_limit: number; up_limit: number
  ratio_limit: number | null; queue_pos: number | null
}
export type TorrentFile = { index: number; path: string; size: number; done: number; priority: number }
export type TorrentPeer = { addr: string; client: string | null; downloaded: number; uploaded: number; down: number; up: number; pieces: number; via: string | null }
export type TorrentTracker = { url: string; status: string; peers: number | null; via: string | null; at: number | null }
export type TorrentDetail = {
  files: TorrentFile[]; peers: TorrentPeer[]; trackers: TorrentTracker[]
  pieces: number[] | null; pieceCount: number; pieceSize?: number; infoHash?: string; savePath?: string
}
export type State = {
  links: Link[]; adapters: Adapter[]
  settings: {
    listen: string; allowDirect: boolean; downloadDir: string; systemWide: boolean
    torrentDownLimit: number; torrentUpLimit: number; maxActiveTorrents: number; seedRatio: number | null
  }
  proxyError: string | null; events: AppEvent[]; history: Sample[]
  system: { on: boolean; admin: boolean; error: string | null; platform: string }
  downloads: Download[]
}

declare global {
  interface Window { __TAURI_INTERNALS__?: unknown }
}
export const inApp = typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window

export async function call<T = { ok: true }>(cmd: string, args: Record<string, unknown> = {}): Promise<T> {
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
export async function elevate(): Promise<void> {
  if (!inApp) throw new Error('Run the Windows app to use whole-PC mode')
  const { invoke } = await import('@tauri-apps/api/core')
  await invoke('elevate')
}

/** Shows a file or folder in Explorer. */
export async function reveal(path: string): Promise<void> {
  if (!inApp) return
  const { revealItemInDir } = await import('@tauri-apps/plugin-opener')
  await revealItemInDir(path)
}

/** Magnet links and .torrent files Windows handed to the app (clicked in the browser or Explorer). */
export async function takeOpens(): Promise<string[]> {
  if (!inApp) return []
  const { invoke } = await import('@tauri-apps/api/core')
  return invoke<string[]>('take_opens')
}
export async function onOpens(f: () => void): Promise<() => void> {
  if (!inApp) return () => {}
  const { listen } = await import('@tauri-apps/api/event')
  return listen('opens', f)
}

export async function pickSaveFile(name: string): Promise<string | null> {
  if (!inApp) return null
  const { save } = await import('@tauri-apps/plugin-dialog')
  return save({ defaultPath: name, filters: [{ name: 'TwinTunnel backup', extensions: ['ttbackup'] }] })
}
export async function pickBackup(): Promise<string | null> {
  if (!inApp) return null
  const { open } = await import('@tauri-apps/plugin-dialog')
  const r = await open({ multiple: false, filters: [{ name: 'TwinTunnel backup', extensions: ['ttbackup'] }] })
  return typeof r === 'string' ? r : null
}
export async function restartApp(): Promise<void> {
  if (!inApp) return
  const { invoke } = await import('@tauri-apps/api/core')
  await invoke('restart')
}

export async function pickFolder(current?: string): Promise<string | null> {
  if (!inApp) return null
  const { open } = await import('@tauri-apps/plugin-dialog')
  const r = await open({ directory: true, defaultPath: current })
  return typeof r === 'string' ? r : null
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
export const PALETTE = ['#60a5fa', '#f472b6', '#34d399', '#fbbf24', '#a78bfa', '#fb923c']
