import { useEffect, useState } from 'react'
import { toast } from 'sonner'
import { call, inApp, onOpens, takeOpens } from './lib/api'
import { ChooseFilesProvider, useChooseFiles } from './components/TorrentDialogs'
import { AnimatePresence, motion } from 'motion/react'
import { ArrowDownToLine, Gauge, Monitor, Network, Plug, Settings as Cog } from 'lucide-react'
import { Toaster } from 'sonner'
import { TooltipProvider } from '@radix-ui/react-tooltip'
import { StoreProvider, useStore } from './lib/store'
import { cn, Tip } from './components/ui'
import { Logo } from './components/Logo'
import { TitleBar } from './components/TitleBar'
import { Overview } from './pages/Overview'
import { Networks } from './pages/Networks'
import { Downloads } from './pages/Downloads'
import { WholePc } from './pages/WholePc'
import { OtherApps } from './pages/OtherApps'
import { Settings } from './pages/Settings'

export type Page = 'overview' | 'networks' | 'downloads' | 'wholepc' | 'apps' | 'settings'

const NAV: { id: Page; label: string; icon: typeof Gauge; tip: string }[] = [
  { id: 'overview', label: 'Overview', icon: Gauge, tip: 'Combined speed, which networks are up, and what just happened.' },
  { id: 'networks', label: 'Networks', icon: Network, tip: 'Your connections (college Ethernet, phone tethering…) and the VPN tunnel each one uses.' },
  { id: 'downloads', label: 'Downloads', icon: ArrowDownToLine, tip: 'Download files and torrents split across your networks.' },
  { id: 'wholepc', label: 'Whole PC', icon: Monitor, tip: 'Send every app on this PC (browser, games, Steam) through your networks and tunnels.' },
  { id: 'apps', label: 'Other apps', icon: Plug, tip: 'Use the tunnels from qBittorrent or any app that supports a SOCKS5 proxy.' },
  { id: 'settings', label: 'Settings', icon: Cog, tip: 'Privacy rules, download folder, torrent limits, proxy address.' },
]

function Shell() {
  const [page, setPage] = useState<Page>('overview')
  const { s, offline, refresh } = useStore()
  const choose = useChooseFiles()

  // Hiding the window (close goes to the tray) while typing in a box: leave the box first, so
  // its "save when you leave it" runs before the window disappears.
  useEffect(() => {
    const f = () => { if (document.visibilityState === 'hidden') (document.activeElement as HTMLElement | null)?.blur?.() }
    document.addEventListener('visibilitychange', f)
    let off = () => {}
    if (inApp) import('@tauri-apps/api/event').then(({ listen }) => listen('closing', () => (document.activeElement as HTMLElement | null)?.blur?.()).then((u) => (off = u)))
    return () => { document.removeEventListener('visibilitychange', f); off() }
  }, [])

  // magnet links clicked in the browser and .torrent files opened from Explorer
  useEffect(() => {
    let busy = false
    const drain = async () => {
      if (busy) return
      busy = true
      try {
        for (const src of await takeOpens()) {
          setPage('downloads')
          const t = toast.loading(src.startsWith('magnet:') ? 'Getting the torrent’s file list…' : 'Opening the torrent…')
          try {
            const r = src.startsWith('magnet:')
              ? await call<{ id: string }>('add_download', { source: src, paused: true })
              : await call<{ id: string }>('add_torrent_path', { path: src, paused: true })
            toast.dismiss(t)
            await refresh()
            choose(r.id)
          } catch (e) {
            toast.error((e as Error).message, { id: t })
          }
        }
      } finally {
        busy = false
      }
    }
    drain()
    let off = () => {}
    onOpens(drain).then((f) => (off = f))
    return () => off()
  }, [choose, refresh])
  const up = s?.links.filter((l) => l.usable).length ?? 0
  const dl = s?.downloads.filter((d) => d.status === 'running').length ?? 0

  return (
    <div className="flex h-full">
      <TitleBar />
      <aside className="flex w-[218px] shrink-0 flex-col border-r border-line bg-[#0c0c0e] px-3 py-4">
        <div data-tauri-drag-region className="mb-6 flex items-center gap-2.5 px-2 pt-1">
          <Logo className="pointer-events-none size-8 text-fg" />
          <div className="pointer-events-none text-[15px] font-semibold tracking-tight">TwinTunnel</div>
        </div>
        <nav className="space-y-0.5">
          {NAV.map((n) => {
            const active = page === n.id
            const badge = n.id === 'downloads' && dl > 0 ? dl : n.id === 'networks' && s ? `${up}/${s.links.length}` : null
            return (
              <Tip key={n.id} content={n.tip} side="right">
                <button
                  onClick={() => setPage(n.id)}
                  className={cn(
                    'relative flex w-full items-center gap-2.5 rounded-lg px-2.5 py-2 text-[13.5px] transition-colors duration-150',
                    active ? 'bg-white/[0.07] text-fg' : 'text-muted hover:bg-white/[0.04] hover:text-fg',
                  )}
                >
                  {active && <motion.span layoutId="nav" className="absolute inset-y-1.5 left-0 w-[3px] rounded-full bg-fg" transition={{ duration: 0.2, ease: [0.23, 1, 0.32, 1] }} />}
                  <n.icon className="size-4" />
                  {n.label}
                  {badge !== null && <span className="num ml-auto rounded-md bg-white/[0.06] px-1.5 py-px text-[11px] text-muted">{badge}</span>}
                </button>
              </Tip>
            )
          })}
        </nav>
        <div className="mt-auto space-y-2 px-1">
          {s?.system.on && (
            <Tip content="Whole-PC mode is on: every app's traffic goes through your networks and their tunnels." side="right">
              <div className="flex items-center gap-2 rounded-lg bg-ok/10 px-2.5 py-2 text-xs text-ok ring-1 ring-inset ring-ok/20">
                <Monitor className="size-3.5" /> Whole PC routed
              </div>
            </Tip>
          )}
          <Tip content={offline ? 'The engine is not answering.' : `${up} network${up === 1 ? '' : 's'} can carry traffic right now.`} side="right">
            <div className="flex items-center gap-2 px-1.5 text-xs text-faint">
              <span className={cn('size-1.5 rounded-full', offline ? 'bg-bad' : up > 0 ? 'bg-ok' : 'bg-amber-300')} />
              {offline ? 'Engine not responding' : up > 0 ? `${up} network${up === 1 ? '' : 's'} up` : 'No network up'}
            </div>
          </Tip>
        </div>
      </aside>

      <main className="scroll-area flex-1">
        <AnimatePresence mode="wait">
          <motion.div key={page} initial={{ opacity: 0, y: 6 }} animate={{ opacity: 1, y: 0 }} exit={{ opacity: 0 }} transition={{ duration: 0.16, ease: [0.23, 1, 0.32, 1] }} className="mx-auto max-w-[1100px] px-8 pb-16 pt-11">
            {page === 'overview' && <Overview go={setPage} />}
            {page === 'networks' && <Networks />}
            {page === 'downloads' && <Downloads go={setPage} />}
            {page === 'wholepc' && <WholePc go={setPage} />}
            {page === 'apps' && <OtherApps />}
            {page === 'settings' && <Settings />}
          </motion.div>
        </AnimatePresence>
      </main>
    </div>
  )
}

export default function App() {
  return (
    <TooltipProvider>
      <StoreProvider>
        <Toaster theme="dark" position="bottom-right" toastOptions={{ className: '!bg-surface-2 !ring-1 !ring-line-strong !border-0 !text-fg !font-sans' }} />
        <ChooseFilesProvider>
          <Shell />
        </ChooseFilesProvider>
      </StoreProvider>
    </TooltipProvider>
  )
}
