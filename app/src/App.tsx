import { useEffect, useState } from 'react'
import { toast } from 'sonner'
import { call, inApp, onOpens, nextOpen, finishOpen, pickFolder } from './lib/api'
import { ChooseFilesProvider, useChooseFiles } from './components/TorrentDialogs'

// @personal-begin
import { ArrowDownToLine, Gauge, Monitor, Network, Plug, Search as SearchIcon, Settings as Cog } from 'lucide-react'
// @personal-end
// @public: import { ArrowDownToLine, Gauge, Monitor, Network, Plug, Settings as Cog } from 'lucide-react'
import { Toaster } from 'sonner'
import { StoreProvider, useStore } from './lib/store'
import { useAddMagnet } from './lib/magnets'
import { desktopLanguage, pageTitle } from './lib/locale'
import { cn, Confirm, Tip, TipHost } from './components/ui'
import { Logo } from './components/Logo'
import { TitleBar } from './components/TitleBar'
import { SlowMode } from './components/SlowMode'
import { Overview } from './pages/Overview'
import { Networks } from './pages/Networks'
import { Downloads } from './pages/Downloads'
// @personal-begin
import { Search } from './pages/Search'
// @personal-end
import { WholePc } from './pages/WholePc'
import { hasRouteDraft, OtherApps } from './pages/OtherApps'
import { RestartRequired, Settings } from './pages/Settings'

// @personal-begin
export type Page = 'overview' | 'networks' | 'search' | 'downloads' | 'wholepc' | 'apps' | 'settings'
// @personal-end
// @public: export type Page = 'overview' | 'networks' | 'downloads' | 'wholepc' | 'apps' | 'settings'

const NAV: { id: Page; label: string; icon: typeof Gauge; tip: string }[] = [
  { id: 'overview', label: 'Overview', icon: Gauge, tip: 'Combined speed, which networks are up, and what just happened.' },
  { id: 'networks', label: 'Networks', icon: Network, tip: 'Your connections (college Ethernet, phone tethering…) and the VPN tunnel each one uses.' },
  // @personal-begin
  { id: 'search', label: 'Search', icon: SearchIcon, tip: 'Find torrents on the sites you choose, then download them here.' },
  // @personal-end
  { id: 'downloads', label: 'Downloads', icon: ArrowDownToLine, tip: 'Download files and torrents split across your networks.' },
  { id: 'wholepc', label: 'Whole PC', icon: Monitor, tip: 'Set up routing for PC traffic.' },
  { id: 'apps', label: 'Other apps', icon: Plug, tip: 'Use the tunnels from qBittorrent or any app with a SOCKS5 proxy, give apps their own route, and send sites through a chosen network.' },
  { id: 'settings', label: 'Settings', icon: Cog, tip: 'Privacy rules, download folder and window, torrent limits, proxy address.' },
]

function Shell() {
  const [page, setPage] = useState<Page>(() => hasRouteDraft() ? 'apps' : 'overview')
  const { s, offline, refresh } = useStore()
  const choose = useChooseFiles()
  const addMagnet = useAddMagnet()
  const ready = s !== null && !s.restartRequired
  const language = desktopLanguage(s?.settings.uiLanguage)
  const currentLabel = NAV.find(n => n.id === page)?.label ?? ''

  // Hiding the window (close goes to the tray) while typing in a box: leave the box first, so
  // its "save when you leave it" runs before the window disappears.
  useEffect(() => {
    const f = () => { if (document.visibilityState === 'hidden') (document.activeElement as HTMLElement | null)?.blur?.() }
    document.addEventListener('visibilitychange', f)
    const listener = inApp ? import('@tauri-apps/api/event')
      .then(({ listen }) => listen('closing', () => (document.activeElement as HTMLElement | null)?.blur?.()))
      .catch(() => undefined) : undefined
    return () => { document.removeEventListener('visibilitychange', f); void listener?.then(off => off?.()) }
  }, [])

  useEffect(() => {
    if (!inApp || window.__ttFixture) return
    const listener = import('@tauri-apps/api/event').then(({ listen }) => listen<string>('download-error', event => toast.error(event.payload)))
    return () => { void listener.then(off => off()) }
  }, [])

  // magnet links clicked in the browser and .torrent files opened from Explorer
  useEffect(() => {
    if (!ready) return
    let busy = false
    let pending = false
    let disposed = false
    const drain = async () => {
      pending = true
      if (busy || disposed) return
      busy = true
      try {
        do {
          pending = false
          while (!disposed) {
            const item = await nextOpen()
            if (!item || disposed) break
            let t: string | number | undefined
            let restarting = false
            try {
              const { settings, restartRequired } = await call<{ settings: { askDownloadFolder?: boolean; downloadDir: string }; restartRequired?: boolean }>('state')
              restarting = !!restartRequired
              if (disposed || restarting) return
              setPage('downloads')
              const dir = settings.askDownloadFolder ? await pickFolder(settings.downloadDir) : undefined
              if (disposed) return
              if (dir === null) continue
              if (item.source.startsWith('magnet:')) {
                await addMagnet(item.source, { dir })
              } else {
                t = toast.loading('Opening the torrent…')
                const r = await call<{ id: string }>('add_torrent_path', { path: item.source, chooseFiles: true, dir })
                toast.dismiss(t)
                choose(r.id)
                await refresh()
              }
            } catch (e) {
              toast.error((e as Error).message, { id: t })
            } finally {
              if (!disposed && !restarting) await finishOpen(item.id)
            }
          }
        } while (pending && !disposed)
      } catch (e) {
        toast.error((e as Error).message)
      } finally {
        busy = false
      }
    }
    let off = () => {}
    onOpens(drain).then((f) => {
      if (disposed) { f(); return }
      off = f
      void drain()
    }).catch(e => toast.error((e as Error).message))
    return () => { disposed = true; off() }
  }, [choose, refresh, addMagnet, ready])
  const up = s?.links.filter((l) => l.usable).length ?? 0
  const dl = s?.downloads.filter((d) => d.status === 'running').length ?? 0

  return (
    <div className="flex h-full">
      <TitleBar />
      <aside className="flex w-[200px] shrink-0 flex-col border-r border-line bg-[#0c0c0e] px-3 py-4 max-sm:w-[60px] max-sm:px-2">
        <div data-tauri-drag-region className="mb-6 flex items-center gap-2.5 px-2 pt-1 max-sm:justify-center max-sm:px-0">
          <Logo className="pointer-events-none size-8 text-fg" />
          <div className="pointer-events-none text-[15px] font-semibold tracking-tight max-sm:sr-only">TwinTunnel</div>
        </div>
        <nav aria-label="Main" className="space-y-0.5">
          {NAV.map((n) => {
            const active = page === n.id
            const badge = n.id === 'downloads' && dl > 0 ? dl : n.id === 'networks' && s ? `${up}/${s.links.length}` : null
            return (
              <Tip key={n.id} content={n.tip} side="right">
                <button
                  onClick={() => setPage(n.id)}
                  aria-label={pageTitle(n.label, language)}
                  lang={language}
                  data-page-name={n.label}
                  aria-description={n.id === 'downloads' && badge !== null ? `${dl} running`
                    : n.id === 'networks' && s ? `${up} of ${s.links.length} up` : undefined}
                  aria-current={active ? 'page' : undefined}
                  className={cn(
                    'flex w-full items-center gap-2.5 rounded-lg px-2.5 py-2 text-[13.5px] transition-colors duration-150 max-sm:justify-center max-sm:px-0',
                    active ? 'bg-white/[0.07] text-fg' : 'text-muted hover:bg-white/[0.04] hover:text-fg',
                  )}
                >
                  <n.icon className="size-4 shrink-0" />
                  <span className="max-sm:sr-only">{pageTitle(n.label, language)}</span>
                  {badge !== null && <span className="num ml-auto text-[11px] text-muted max-sm:hidden">{badge}</span>}
                </button>
              </Tip>
            )
          })}
        </nav>
        <div className="mt-auto space-y-2 px-1 max-sm:px-0">
          <SlowMode />
          {s?.system.on && (
            <Tip content="Whole-PC mode is on: every app's traffic goes through your networks and their tunnels." side="right">
              <div className="flex items-center gap-2 rounded-lg bg-ok/10 px-2.5 py-2 text-xs text-ok ring-1 ring-inset ring-ok/20 max-sm:justify-center">
                <Monitor className="size-3.5 shrink-0" /> <span className="max-sm:sr-only">Whole PC routed</span>
              </div>
            </Tip>
          )}
          <Tip content={offline ? 'The engine is not answering.' : `${up} network${up === 1 ? '' : 's'} can carry traffic right now.`} side="right">
            <div className="flex items-center gap-2 px-1.5 text-xs text-muted max-sm:justify-center">
              <span className={cn('size-1.5 rounded-full', offline ? 'bg-bad' : up > 0 ? 'bg-ok' : 'bg-amber-300')} />
              <span className="max-sm:sr-only">{offline ? 'Engine not responding' : up > 0 ? `${up} network${up === 1 ? '' : 's'} up` : 'No network up'}</span>
            </div>
          </Tip>
        </div>
      </aside>

      <main key={page} data-page-name={currentLabel} className="scroll-area min-w-0 flex-1">
        <div className="mx-auto max-w-[1100px] px-6 pb-12 pt-11 lg:px-8 max-sm:px-4">
          {
            // @personal-begin
            !s && page !== 'search' ? (
            // @personal-end
            // @public: !s ? (
            <>
              <h1 className="text-xl font-semibold tracking-tight" lang={language}>{pageTitle(currentLabel, language)}</h1>
              <p className="mt-4 text-sm text-muted" role="status">{offline ? 'Waiting for the engine to respond…' : 'Loading…'}</p>
            </>
          ) : (
            <>
              {page === 'overview' && <Overview go={setPage} />}
              {page === 'networks' && <Networks />}
              {
                // @personal-begin
                page === 'search' && <Search go={setPage} />
                // @personal-end
                // @public: null
              }
              {page === 'downloads' && <Downloads go={setPage} />}
              {page === 'wholepc' && <WholePc go={setPage} />}
              {page === 'apps' && <OtherApps />}
              {page === 'settings' && <Settings />}
            </>
          )}
        </div>

      </main>
    </div>
  )
}

function PairingPrompt() {
  const { s } = useStore()
  const [pairing, setPairing] = useState<{ code: string; decide: (approved: boolean) => void }>()
  useEffect(() => {
    if (!inApp || window.__ttFixture) return
    let disposed = false
    let shown: string | undefined
    let timeout: ReturnType<typeof setTimeout> | undefined
    const report = (error: unknown) => toast.error(String(error))
    const listener = Promise.all([import('@tauri-apps/api/event'), import('@tauri-apps/api/core')]).then(async ([{ listen }, { invoke }]) => {
      if (disposed) return
      const receive = async () => {
        const prompt = await invoke<{ id: string; code: string; expiresIn: number } | null>('next_pairing')
        if (disposed || !prompt || prompt.id === shown) return
        clearTimeout(timeout)
        shown = prompt.id
        let decided = false
        const decide = (approved: boolean) => {
          if (decided || shown !== prompt.id) return
          decided = true
          clearTimeout(timeout)
          setPairing(undefined)
          void invoke('finish_pairing', { id: prompt.id, approved }).catch(report)
        }
        timeout = setTimeout(() => decide(false), prompt.expiresIn)
        setPairing({ code: prompt.code, decide })
      }
      const off = await listen('pairing', () => { void receive().catch(report) })
      if (!disposed) void receive().catch(report)
      return off
    }).catch(report)
    return () => {
      disposed = true
      clearTimeout(timeout)
      void listener.then(off => { if (typeof off === 'function') off() })
    }
  }, [])
  if (!pairing || s?.restartRequired) return null
  return <Confirm
    open
    title="Pair this browser?"
    body={`Approve only if the extension shows ${pairing.code}.`}
    confirm="Pair"
    confirmTip="Allow this browser to send download links and sign-in cookies."
    onConfirm={() => pairing.decide(true)}
    onOpenChange={(open) => { if (!open) pairing.decide(false) }}
  />
}

export default function App() {
  return (
    <>
      <TipHost />
      <StoreProvider>
        <Toaster theme="dark" position="bottom-right" toastOptions={{ className: '!bg-surface-2 !ring-1 !ring-line-strong !border-0 !text-fg !font-sans' }} />
        <ChooseFilesProvider>
          <Shell />
        </ChooseFilesProvider>
        <PairingPrompt />
        <RestartRequired />
      </StoreProvider>
    </>
  )
}
