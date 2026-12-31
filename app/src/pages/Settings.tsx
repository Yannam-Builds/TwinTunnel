import { useCallback, useEffect, useState } from 'react'
import { toast } from 'sonner'
import { ArchiveRestore, ArrowDownToLine, Check, CheckCircle2, Download, FolderOpen, Magnet, Plug, Power, ShieldCheck, Upload } from 'lucide-react'
import { call, elevate, inApp, pickBackup, pickFolder, pickSaveFile, restartApp, reveal, setMpv } from '../lib/api'
import { useAction, useStore } from '../lib/store'
import { desktopLanguage } from '../lib/locale'
import { Button, Card, Checkbox, Dialog, Label, Switch, Tip, cn, inputCls } from '../components/ui'
import type { State } from '../lib/api'
import { PageHeader } from '../components/PageHeader'

export function Settings() {
  const { s } = useStore()
  const act = useAction()
  const [listen, setListen] = useState('')
  const [dir, setDir] = useState('')
  const [installingMpv, setInstallingMpv] = useState(false)
  const [startupRevision, setStartupRevision] = useState(0)
  useEffect(() => {
    if (s) {
      setListen(s.settings.listen)
      setDir(s.settings.downloadDir)
    }
    // load once; the state refreshes every second
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [s === null])
  if (!s) return null
  const language = desktopLanguage(s.settings.uiLanguage)
  const languageLabel = language === 'es' ? 'Idioma' : 'Language'
  const languageHelp = language === 'es'
    ? 'Cambia la navegación y los títulos de las páginas. El resto del texto aparece en inglés.'
    : 'Changes navigation and page titles. Other text is shown in English.'
  const saveDir = async (d: string) => {
    if (d.trim() === s.settings.downloadDir) return
    const saved = await act(() => call<{ dir: string }>('set_download_dir', { dir: d.trim() || null }), 'Download folder saved')
    if (saved) setDir(current => current === d ? saved.dir : current)
  }
  const saveListen = () => {
    if (listen.trim() === s.settings.listen) return
    act(() => call('set_listen', { listen: listen.trim() }), 'Proxy address saved')
  }

  return (
    <>
      <PageHeader title="Settings" sub="Privacy rules, where and when downloads run, torrent limits, and the proxy for other apps." />
      <div className="space-y-4">
        <Card className="flex flex-wrap items-center justify-between gap-4 p-5" lang={language}>
          <div className="flex-1">
            <label htmlFor="desktop-language" className="text-sm font-medium">{languageLabel}</label>
            <p className="mt-1 text-xs text-muted">{languageHelp}</p>
          </div>
          <Tip content={languageHelp}>
            <select id="desktop-language" className="rounded bg-surface-2 p-2 text-sm" value={language}
              onChange={(event) => act(() => call('set_ui_language', { language: event.target.value }))}>
              <option value="en" lang="en">English</option>
              <option value="es" lang="es">Español</option>
            </select>
          </Tip>
        </Card>
        <Card className="flex items-center gap-4 p-5">
          <div className="flex-1">
            <div className="text-sm font-medium">Use networks without a VPN</div>
            <p className="mt-1 text-xs leading-relaxed text-muted">
              Off: automatic routing uses VPN networks when you have any configured. Program rules can still use a network without a VPN. On: automatic routing can also use networks that show your real address.
            </p>
            <DirectRuleExceptions s={s} />
          </div>
          <Switch
            checked={s.settings.allowDirect}
            onCheckedChange={(v) => act(() => call('set_allow_direct', { on: v }))}
            label="Use networks without a VPN"
            tip="Control direct traffic for automatic routing. Program rules can allow it separately."
          />
        </Card>

        <Card className="p-5">
          <Label help="Where finished files are saved. Each download can be moved afterwards like any file.">Download folder</Label>
          <div className="flex gap-2">
            <Tip content="Choose the default folder for new downloads. Leave it empty to reset it.">
              <input
                className={cn(inputCls, 'num text-xs')}
                value={dir}
                onChange={(e) => setDir(e.target.value)}
                onBlur={() => saveDir(dir)}
                onKeyDown={(e) => e.key === 'Enter' && saveDir(dir)}
              />
            </Tip>
            {inApp && (
              <Button type="button" onClick={async () => { const d = await act(() => pickFolder(dir)); if (d) { setDir(d); saveDir(d) } }} tip="Choose a folder. It's saved as soon as you pick it.">
                <FolderOpen className="size-4" />
              </Button>
            )}
            <SaveButton dirty={dir.trim() !== s.settings.downloadDir} onClick={() => saveDir(dir)} tip="Use this folder for new downloads. Also saves by itself when you leave the box." />
          </div>
        </Card>

        <Card className="flex items-center justify-between gap-4 p-5">
          <div className="text-sm font-medium">Ask where to save every time</div>
          <Switch checked={!!s.settings.askDownloadFolder} onCheckedChange={on => act(() => call('set_ask_download_folder', { on }))} label="Ask where to save every time" tip="Choose a destination before a download starts." />
        </Card>
        <DownloadOrganization key={s.settings.downloadCategories} settings={s.settings} />
        {s.system.platform === 'windows' && <Card className="space-y-4 p-5">
          <div className="flex items-center justify-between gap-4">
            <div className="text-sm font-medium">Keep the PC awake during downloads</div>
            <Switch checked={!!s.settings.preventSleep} onCheckedChange={on => act(() => call('set_prevent_sleep', { on }))} label="Prevent sleep during downloads" tip="Reset Windows’ idle sleep timer while a download is active." />
          </div>
          {inApp && <div className="flex items-center justify-between gap-4">
            <div className="text-sm font-medium">Play finished media with mpv</div>
            <Button disabled={installingMpv} tip="Enable local playback and use Windows Package Manager to install mpv if needed." onClick={async () => {
              setInstallingMpv(true)
              try { await act(() => setMpv(!s.settings.useMpv)) } finally { setInstallingMpv(false) }
            }}>{installingMpv ? 'Installing…' : s.settings.useMpv ? 'Disable mpv' : 'Enable mpv'}</Button>
          </div>}
        </Card>}
        <DownloadSettings />

        <BackupSettings />

        <StartupSettings revision={startupRevision} />

        <BrowserSettings />

        <AdminSettings onChange={() => setStartupRevision(n => n + 1)} />

        <TorrentSettings />

        <Card className="p-5">
          <Label help="Other apps connect here (see Other apps). Use a loopback address, such as 127.0.0.1:1080. Only this PC can use it. Changing it restarts the proxy.">Proxy address</Label>
          <div className="flex gap-2">
            <Tip content="Set the local address and port other apps use to connect.">
              <input
                className={cn(inputCls, 'num')}
                value={listen}
                onChange={(e) => setListen(e.target.value)}
                onBlur={saveListen}
                onKeyDown={(e) => e.key === 'Enter' && saveListen()}
              />
            </Tip>
            <SaveButton dirty={listen.trim() !== s.settings.listen} onClick={saveListen} tip="Restart the proxy on this address. Also saves by itself when you leave the box." />
          </div>
          {s.proxyError && <p className="mt-2 text-xs text-bad">{s.proxyError}</p>}
        </Card>

        <Card className="p-5 text-xs leading-relaxed text-muted">
          <div className="text-sm font-medium text-fg">About</div>
          <p className="mt-2">
            TwinTunnel 0.3.0 beta. Its tunnels are WireGuard (boringtun) with a TCP/IP stack in the app (smoltcp), so they need no extra adapters or admin rights. Torrents use librqbit; Whole PC mode uses Wintun via tun2proxy. Ideas from net-merge and Plexo.
          </p>
          <p className="mt-2">MIT licensed. The bundled libraries keep their own licenses (BSD-3-Clause, 0BSD, Apache-2.0, MIT; Wintun's license is in the app folder).</p>
        </Card>
      </div>
    </>
  )
}

export function DirectRuleExceptions({ s }: { s: State }) {
  if (s.settings.allowDirect || !s.links.some(l => l.vpn)) return null
  const direct = new Set(s.links.filter(l => !l.vpn && l.enabled && l.state.kind !== 'capped').map(l => l.id))
  const names = s.apps.filter(rule => rule.enabled && rule.networks.some(id => direct.has(id))).map(rule => rule.name || rule.path)
  return names.length ? <p className="mt-1 text-xs text-amber-300">Enabled program rules can use a network without a VPN for {names.join(', ')}.</p> : null
}

const kb = (b: number) => (b ? String(Math.round(b / 1024)) : '')

const DAY_NAMES = ['Monday', 'Tuesday', 'Wednesday', 'Thursday', 'Friday', 'Saturday', 'Sunday']
const hhmm = (m: number) => `${String(Math.floor(m / 60)).padStart(2, '0')}:${String(m % 60).padStart(2, '0')}`
const minutes = (v: string) => {
  if (!/^\d{2}:\d{2}$/.test(v)) return
  const [h, m] = v.split(':').map(Number)
  if (h < 24 && m < 60) return h * 60 + m
}

/** How many link downloads run at once, and the download window. */
function DownloadSettings() {
  const { s, scheduleDraft, saveSchedule } = useStore()
  const act = useAction()
  const [max, setMax] = useState('')
  useEffect(() => {
    if (s) setMax(String(s.settings.maxActiveHttp))
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [s === null])
  if (!s) return null
  const w = scheduleDraft ?? s.settings.schedule
  const saveMax = async () => {
    const v = Number(max)
    if (!/^\d*$/.test(max) || v > 32) {
      toast.error('Use a link download limit from 0 to 32')
      return
    }
    if (v === s.settings.maxActiveHttp || await act(() => call('set_download_settings', { maxActiveHttp: v }), 'Saved')) {
      setMax(current => current === max ? String(v) : current)
    }
  }
  const overnight = w.start > w.end
  const lastDay = w.days.filter(Boolean).length === 1
  return (
    <Card className="p-5">
      <div className="mb-4 flex items-center gap-2 text-sm font-medium"><ArrowDownToLine className="size-4 text-muted" /> Downloads</div>
      <div className="flex items-center gap-4">
        <div className="flex-1">
          <div className="text-[13px] font-medium">Link downloads at once</div>
          <p className="mt-0.5 text-xs text-muted">The rest wait in line. 0 means no limit. Torrents have their own limit below.</p>
        </div>
        <div className="w-24">
          <Tip content="Set how many link downloads can run at once. Use 0 for no limit, or 1 to 32.">
            <input className={cn(inputCls, 'num')} inputMode="numeric" value={max} onChange={(e) => setMax(e.target.value)} onBlur={saveMax} onKeyDown={(e) => e.key === 'Enter' && saveMax()} aria-label="Link downloads at once" />
          </Tip>
        </div>
      </div>
      <div className="mt-4 flex items-center gap-4 border-t border-line pt-4">
        <div className="flex-1">
          <div className="text-[13px] font-medium">Download window</div>
          <p className="mt-0.5 text-xs text-muted">Downloads run only on these days and hours, for example on a night-time data plan. Outside it they wait; Start now runs one anyway. Sharing finished torrents isn’t affected.</p>
        </div>
        <Switch checked={w.enabled} onCheckedChange={(v) => saveSchedule(current => ({ ...current, enabled: v }))} label="Download window" tip="On: downloads wait outside the window. Off: they run any time." />
      </div>
      {w.enabled && (
        <div className="mt-4 flex flex-wrap items-center gap-x-6 gap-y-3">
          <div className="flex gap-1">
            {DAY_NAMES.map((d, i) => (
              <Tip key={d} content={lastDay && w.days[i] ? 'Keep at least one day selected.' : `${w.days[i] ? 'Downloads may start' : 'No downloads'} on ${d}${overnight ? ' (the window runs into the next morning)' : ''}. Click to change.`}>
                <span className="inline-flex">
                  <button
                    type="button"
                    onClick={() => saveSchedule(current => ({ ...current, days: current.days.map((x, j) => (j === i ? !x : x)) }))}
                    className={cn('size-8 rounded-lg text-xs font-medium transition-colors disabled:pointer-events-none', w.days[i] ? 'bg-fg text-bg' : 'bg-white/[0.05] text-faint hover:text-fg')}
                    aria-label={d}
                    aria-pressed={w.days[i]}
                    disabled={lastDay && w.days[i]}
                  >
                    {d[0]}
                  </button>
                </span>
              </Tip>
            ))}
          </div>
          <div className="flex items-center gap-2 text-xs text-muted">
            <Tip content="When the window opens (your local time).">
              <input type="time" className={cn(inputCls, 'num w-28 [color-scheme:dark]')} value={hhmm(w.start)} onChange={(e) => { const start = minutes(e.target.value); if (start !== undefined) saveSchedule(current => ({ ...current, start })) }} aria-label="Window opens" />
            </Tip>
            to
            <Tip content="When it closes. Earlier than the start means it runs overnight; the same time as the start means all day.">
              <input type="time" className={cn(inputCls, 'num w-28 [color-scheme:dark]')} value={hhmm(w.end)} onChange={(e) => { const end = minutes(e.target.value); if (end !== undefined) saveSchedule(current => ({ ...current, end })) }} aria-label="Window closes" />
            </Tip>
            {w.start === w.end && <span className="text-faint">all day</span>}
            {overnight && <span className="text-faint">overnight</span>}
          </div>
        </div>
      )}
    </Card>
  )
}

function TorrentSettings() {
  const { s } = useStore()
  const act = useAction()
  const [down, setDown] = useState('')
  const [up, setUp] = useState('')
  const [max, setMax] = useState('')
  const [ratio, setRatio] = useState('1')
  const [defaultStatus, loadDefault] = useSettingStatus<{ isDefault: boolean }>('torrent_default_app')
  useEffect(() => {
    if (!s) return
    setDown(kb(s.settings.torrentDownLimit))
    setUp(kb(s.settings.torrentUpLimit))
    setMax(String(s.settings.maxActiveTorrents))
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [s === null])
  const savedRatio = s?.settings.seedRatio
  useEffect(() => {
    if (savedRatio != null) setRatio(String(savedRatio))
  }, [savedRatio])
  if (!s) return null
  const stop = s.settings.seedRatio != null
  const isDefault = defaultStatus && !(defaultStatus instanceof Error) ? defaultStatus.isDefault : null
  const num = (v: string) => v.replace(/\D/g, '')
  const want = (o: { stop?: boolean } = {}) => {
    const st = o.stop ?? stop
    return {
      downLimit: (parseInt(down) || 0) * 1024,
      upLimit: (parseInt(up) || 0) * 1024,
      maxActive: parseInt(max) || 0,
      seedRatio: st ? Number(ratio) : null,
    }
  }
  const cur = { downLimit: s.settings.torrentDownLimit, upLimit: s.settings.torrentUpLimit, maxActive: s.settings.maxActiveTorrents, seedRatio: s.settings.seedRatio }
  const dirty = JSON.stringify(want()) !== JSON.stringify(cur)
  // saved as soon as a box is left or the switch flips, so closing the app never loses a change
  const save = async (o: { stop?: boolean } = {}) => {
    const w = want(o)
    if (w.seedRatio !== null && (!/^(?:\d+(?:\.\d*)?|\.\d+)(?:e[+-]?\d+)?$/i.test(ratio.trim()) || !Number.isFinite(w.seedRatio) || w.seedRatio <= 0)) {
      toast.error('Enter a share ratio greater than zero')
      return
    }
    if (JSON.stringify(w) === JSON.stringify(cur) || await act(() => call('set_torrent_settings', w), 'Torrent settings saved')) {
      const shown = w.seedRatio ?? cur.seedRatio
      if (shown !== null) setRatio(current => current === ratio ? String(shown) : current)
    }
  }
  const field = (label: string, help: string, v: string, set: (x: string) => void, unit: string, ph: string) => (
    <div>
      <Label help={help}>{label}</Label>
      <div className="relative">
        <input className={cn(inputCls, 'num pr-14')} inputMode="numeric" value={v} onChange={(e) => set(num(e.target.value))} onBlur={() => save()} onKeyDown={(e) => e.key === 'Enter' && save()} placeholder={ph} />
        <span className="absolute right-3 top-1/2 -translate-y-1/2 text-xs text-faint">{unit}</span>
      </div>
    </div>
  )
  return (
    <Card className="p-5">
      <div className="mb-4 flex items-center gap-2 text-sm font-medium"><Magnet className="size-4 text-muted" /> Torrents</div>
      <div className="grid gap-4 sm:grid-cols-3">
        {field('Download limit', 'For all torrents together. Leave empty for no limit. Each torrent can also have its own (its details, Speed & sharing).', down, setDown, 'KB/s', 'No limit')}
        {field('Upload limit', 'How fast all torrents together may send to other peers. Leave empty for no limit.', up, setUp, 'KB/s', 'No limit')}
        {field('Download at once', 'How many torrents download at the same time; the rest wait their turn. 0 means no limit. Fewer at once finishes each one sooner.', max, setMax, 'torrents', '3')}
      </div>
      <div className="mt-4 flex items-center gap-4">
        <div className="flex-1">
          <div className="text-[13px] font-medium">Stop sharing at a ratio</div>
          <p className="mt-0.5 text-xs text-muted">Finished torrents keep sending to others until they have uploaded this many times their size. Off: they share until you stop them.</p>
        </div>
        <Tip content={stop ? 'Stop sharing after uploading this many times the torrent size.' : 'Turn on ratio stopping to change this value.'}>
          <div className={cn('w-24', !stop && 'opacity-40')}>
            <input className={cn(inputCls, 'num')} inputMode="decimal" disabled={!stop} value={ratio} onChange={(e) => setRatio(e.target.value)} onBlur={() => save()} onKeyDown={(e) => e.key === 'Enter' && save()} aria-label="Share ratio" />
          </div>
        </Tip>
        <Switch checked={stop} onCheckedChange={(v) => save({ stop: v })} label="Stop sharing at a ratio" tip="Turn on to stop sharing finished torrents once they reach the ratio." />
      </div>
      <div className="mt-4 flex justify-end">
        <SaveButton dirty={dirty} onClick={() => save()} tip="Apply these torrent settings now. They also save by themselves when you leave a box." />
      </div>
      {inApp && (
        <div className="mt-4 flex items-center gap-3 border-t border-line pt-4">
          <div className="flex-1">
            <div className="text-[13px] font-medium">Open magnet links and .torrent files</div>
            {isDefault === null ? <StatusMessage status={defaultStatus instanceof Error ? defaultStatus : null} load={loadDefault} /> : <p className="mt-0.5 text-xs text-muted">
              {isDefault
                ? 'Clicking a magnet link in your browser or opening a .torrent file brings it here, where you pick its files.'
                : 'Make TwinTunnel the default so magnet links and .torrent files open here.'}
            </p>}
          </div>
          {isDefault ? (
            <span className="flex items-center gap-1.5 text-xs text-ok"><CheckCircle2 className="size-4" /> TwinTunnel opens them</span>
          ) : isDefault === false && (
            <Button
              onClick={() => act(async () => { await call('set_torrent_default_app'); const r = await loadDefault(); if (!r) throw new Error('Could not check the default app'); if (!r.isDefault) throw new Error('Windows kept another app. Open Settings → Apps → Default apps → TwinTunnel and pick it for MAGNET and .torrent.') }, 'Magnet links and .torrent files now open in TwinTunnel')}
              tip="Register TwinTunnel for magnet links and .torrent files."
            >
              Make TwinTunnel the default
            </Button>
          )}
        </div>
      )}
    </Card>
  )
}

/** Save, or a quiet "Saved" once what's shown is what's stored. */
export function SaveButton({ dirty, onClick, tip }: { dirty: boolean; onClick: () => void; tip: string }) {
  return dirty ? (
    <Button variant="primary" onClick={onClick} tip={tip}>Save</Button>
  ) : (
    <Button variant="ghost" disabled tip="Everything here is saved.">
      <Check className="size-4" /> Saved
    </Button>
  )
}

function useSettingStatus<T>(command: string, revision = 0, interval?: number) {
  const [status, setStatus] = useState<T | Error | null>(null)
  const load = useCallback(async () => {
    try {
      const next = await call<T>(command)
      setStatus(next)
      return next
    } catch (e) {
      setStatus(e instanceof Error ? e : new Error(String(e)))
    }
  }, [command])
  useEffect(() => {
    if (!inApp) return
    void load()
    if (interval === undefined) return
    const timer = setInterval(load, interval)
    return () => clearInterval(timer)
  }, [load, revision, interval])
  return [status, load] as const
}

function StatusMessage({ status, load }: { status: Error | null; load: () => Promise<unknown> }) {
  return status ? (
    <div className="mt-2 flex items-center gap-2">
      <p className="text-xs text-bad" role="status">{status.message}</p>
      <Button size="sm" variant="ghost" onClick={load} tip="Check the status again.">Retry</Button>
    </div>
  ) : <p className="mt-1 text-xs text-muted" role="status">Checking status…</p>
}

type AdminStatus = { admin: boolean; askOnce: boolean; optedOut: boolean }

type StartupStatus = { enabled: boolean; admin: boolean; viaTask: boolean }

function StartupSettings({ revision }: { revision: number }) {
  const act = useAction()
  const [st, load] = useSettingStatus<StartupStatus>('startup_status', revision)
  if (!inApp) return null
  const ready = st && !(st instanceof Error)
  const blocked = ready && st.viaTask && !st.admin
  return (
    <Card className="p-5">
      <div className="flex items-center gap-4">
        <div className="flex-1">
          <div className="mb-1 flex items-center gap-2 text-sm font-medium"><Power className="size-4 text-muted" /> Start with Windows</div>
          <p className="text-xs leading-relaxed text-muted">
            Starts TwinTunnel in the tray after you sign in to Windows.
          </p>
          {!ready && <StatusMessage status={st instanceof Error ? st : null} load={load} />}
        </div>
        {ready && <Switch
          checked={st.enabled}
          disabled={!!blocked}
          onCheckedChange={(v) => act(async () => { try { await call('set_startup', { on: v }) } finally { await load() } }, v ? 'TwinTunnel will start when you sign in' : 'TwinTunnel won’t start by itself')}
          label="Start with Windows"
          tip={blocked ? 'Restart TwinTunnel as administrator to update the old sign-in task.' : 'Start TwinTunnel in the tray every time you sign in to Windows.'}
        />}
      </div>
    </Card>
  )
}

type BridgeStatus = { port: number; connected: boolean }
type ExtensionInfo = { path: string; firefox: string; chromeExists: boolean; firefoxExists: boolean }

function BrowserSettings() {
  const act = useAction()
  const [bridge, loadBridge] = useSettingStatus<BridgeStatus>('bridge_status', 0, 5000)
  const [extension, loadExtension] = useSettingStatus<ExtensionInfo>('extension_info')
  const br = bridge instanceof Error ? null : bridge
  const info = extension instanceof Error ? null : extension
  if (!inApp) return null
  return (
    <Card className="p-5">
      <div className="mb-1 flex items-center gap-2 text-sm font-medium">
        <Plug className="size-4 text-muted" /> Browser extension
        {br?.connected && <span className="text-xs font-normal text-ok">Connected</span>}
      </div>
      <p className="text-xs leading-relaxed text-muted">
        Sends downloads and .torrent files from Chrome, Edge, Brave or Firefox straight here, over all your networks. Chrome and Edge: open the extensions page, turn on Developer mode, press Load unpacked and pick the Chrome folder. Firefox: open about:debugging, This Firefox, Load Temporary Add-on, and pick manifest.json in the Firefox folder.
        {br && br.port === 0 && <span className="ml-1 text-bad">The ports it listens on are taken by other programs.</span>}
      </p>
      {(!bridge || bridge instanceof Error) && <StatusMessage status={bridge} load={loadBridge} />}
      {(!extension || extension instanceof Error) && <StatusMessage status={extension} load={loadExtension} />}
      <div className="mt-4 flex flex-wrap gap-2">
        <Button variant="ghost" disabled={!info?.chromeExists} onClick={() => info && act(() => reveal(info.path + '\\manifest.json'))} tip={info && !info.chromeExists ? 'The Chrome and Edge extension folder is missing.' : 'Show the Chrome and Edge extension folder in Explorer. Pick this folder in Load unpacked.'}>
          <FolderOpen className="size-4" /> Chrome / Edge folder
        </Button>
        <Button variant="ghost" disabled={!info?.firefoxExists} onClick={() => info && act(() => reveal(info.firefox + '\\manifest.json'))} tip={info && !info.firefoxExists ? 'The Firefox extension folder is missing.' : 'Show the Firefox extension folder in Explorer. Pick manifest.json in Load Temporary Add-on.'}>
          <FolderOpen className="size-4" /> Firefox folder
        </Button>
      </div>
    </Card>
  )
}

function AdminSettings({ onChange }: { onChange: () => void }) {
  const act = useAction()
  const [st, load] = useSettingStatus<AdminStatus>('admin_status')
  if (!inApp) return null
  if (!st || st instanceof Error) return (
    <Card className="p-5">
      <div className="mb-1 flex items-center gap-2 text-sm font-medium"><ShieldCheck className="size-4 text-muted" /> Administrator rights</div>
      <StatusMessage status={st} load={load} />
    </Card>
  )
  return (
    <Card className="p-5">
      <div className="mb-1 flex items-center gap-2 text-sm font-medium"><ShieldCheck className="size-4 text-muted" /> Administrator rights</div>
      <p className="text-xs leading-relaxed text-muted">
        {st.optedOut
          ? 'TwinTunnel asks for administrator rights when you turn on Whole PC mode.'
          : st.askOnce
          ? 'TwinTunnel uses saved administrator permission when Whole PC or program routing needs it.'
          : st.admin
            ? 'Running with administrator rights for now. Windows will ask again next time.'
            : 'Running without administrator rights. Whole PC mode will ask Windows for them when you turn it on.'}
        {st.admin && <span className="ml-1 text-ok">Running as administrator now.</span>}
      </p>
      {st.askOnce && (
        <>
          <div className="mt-4 flex justify-end">
            <Button
              variant="ghost"
              onClick={() => st.admin
                ? act(async () => { try { await call('remove_admin_tasks') } finally { await load(); onChange() } }, 'TwinTunnel will ask before using administrator rights for routing')
                : act(() => elevate())}
              tip={st.admin ? 'Remove saved administrator permission for routing.' : 'Restart as administrator so you can remove the saved routing permission.'}
            >
              {st.admin ? 'Remove saved permission' : 'Restart as administrator'}
            </Button>
          </div>
        </>
      )}
    </Card>
  )
}

type BackupInfo = { version: string; exported: number; networks: number; downloads: number; includesDownloads: boolean; recoveryOmissions: number }

function BackupSettings() {
  const act = useAction()
  const [withDownloads, setWithDownloads] = useState(true)
  const [pending, setPending] = useState<{ path: string; info: BackupInfo } | null>(null)
  const [busy, setBusy] = useState(false)
  if (!inApp) return null

  async function exportNow() {
    await act(async () => {
      const name = `TwinTunnel-settings-${new Date().toISOString().slice(0, 10)}.ttbackup`
      const path = await pickSaveFile(name)
      if (!path) return
      await call('export_settings', { path, includeDownloads: withDownloads })
      toast.success(`Saved ${path.split(/[\\/]/).pop()}`)
    })
  }

  async function chooseImport() {
    await act(async () => {
      const path = await pickBackup()
      if (path) setPending({ path, info: await call<BackupInfo>('inspect_backup', { path }) })
    })
  }

  async function importNow() {
    if (!pending) return
    setBusy(true)
    const result = await act(() => call('import_settings', { path: pending.path, recoveryOmissions: pending.info.recoveryOmissions }))
    if (result) setPending(null)
    setBusy(false)
  }

  return (
    <Card className="p-5">
      <div className="mb-1 flex items-center gap-2 text-sm font-medium"><ArchiveRestore className="size-4 text-muted" /> Back up and restore</div>
      <p className="text-xs leading-relaxed text-muted">
        Save your networks, VPN configs, settings and optional download list in one unencrypted file.
        It can contain VPN private keys and download details. Keep it private.
      </p>
      <div className="mt-4 flex flex-wrap items-center gap-3">
        <Button onClick={exportNow} tip="Save a backup file of your settings, networks and VPN configs.">
          <Download className="size-4" /> Export settings
        </Button>
        <Button onClick={chooseImport} tip="Pick a .ttbackup file and replace these settings with it. Your current ones are saved first.">
          <Upload className="size-4" /> Import settings
        </Button>
        <Tip content="Add the current download list to the backup.">
          <label className="ml-auto flex items-center gap-2 text-xs text-muted">
            <Checkbox checked={withDownloads} onCheckedChange={setWithDownloads} label="Include the download list" />
            Include the download list when exporting
          </label>
        </Tip>
      </div>
      <Dialog open={!!pending} onOpenChange={(o) => !o && !busy && setPending(null)} title="Restore this backup?">
        {pending && (
          <>
            <p className="text-sm leading-relaxed text-muted">
              From TwinTunnel {pending.info.version}, saved {new Date(pending.info.exported).toLocaleString()}:{' '}
              <span className="text-fg">{pending.info.networks} network{pending.info.networks === 1 ? '' : 's'}</span>
              {pending.info.includesDownloads && <> and <span className="text-fg">{pending.info.downloads} download{pending.info.downloads === 1 ? '' : 's'}</span></>}.
            </p>
            <p className="mt-3 text-sm leading-relaxed text-muted">
              It replaces your current networks and settings{pending.info.includesDownloads ? ' and your download list' : ' and keeps your download list'}, then TwinTunnel restarts. TwinTunnel first saves and verifies an unencrypted recovery copy in the app’s backups folder.
            </p>
            {pending.info.recoveryOmissions > 0 && (
              <p role="alert" className="mt-3 text-sm font-medium">
                Partial recovery only. The recovery copy will omit {pending.info.recoveryOmissions} current network(s) with missing or unreadable VPN configs.
              </p>
            )}
            <div className="mt-6 flex justify-end gap-2">
              <Button variant="ghost" onClick={() => setPending(null)} disabled={busy} tip="Keep the current settings.">Cancel</Button>
              <Button variant="primary" onClick={importNow} disabled={busy} tip="Replace the settings with this backup and restart.">
                {busy ? 'Restoring…' : 'Restore and restart'}
              </Button>
            </div>
          </>
        )}
      </Dialog>
    </Card>
  )
}

export function RestartRequired() {
  const { s } = useStore()
  const required = !!s?.restartRequired
  const [busy, setBusy] = useState(false)
  // set when the last start couldn't finish it either: then it waits for a click, not to go in circles
  const failed = !!s?.restoreNeedsRetry
  const [error, setError] = useState('')
  const restart = useCallback(async () => {
    setBusy(true)
    setError('')
    try {
      await restartApp()
    } catch (e) {
      setError((e as Error).message)
      setBusy(false)
    }
  }, [])
  useEffect(() => { if (required && !failed) void restart() }, [required, failed, restart])
  if (!required) return null
  return (
    <Dialog open dismissible={false} onOpenChange={() => {}} title="Restart required" description="Restart TwinTunnel to load the restored settings.">
      {(error || failed) && <p role="alert" className="text-sm text-bad">{error || 'The last start could not finish restoring the backup.'}</p>}
      <div className="mt-6 flex justify-end">
        <Button variant="primary" onClick={restart} disabled={busy} tip="Restart TwinTunnel and load the restored settings.">
          {busy ? 'Restarting…' : 'Restart now'}
        </Button>
      </div>
    </Dialog>
  )
}

function DownloadOrganization({ settings }: { settings: State['settings'] }) {
  const act = useAction()
  const [rules, setRules] = useState(settings.downloadCategories ?? '')
  const on = !!settings.organizeDownloads
  return (
    <Card className="space-y-3 p-5">
      <div className="flex items-center justify-between gap-4">
        <div>
          <div className="text-sm font-medium">Organize direct downloads by file type</div>
          <p className="text-xs text-muted">Applies to new downloads that use the default folder.</p>
        </div>
        <Switch checked={on} onCheckedChange={on => act(() => call('set_download_categories', { on }))}
          label="Organize direct downloads" tip="Put new downloads in folders such as Documents and Images." />
      </div>
      {on && <>
        <label className="text-sm font-medium" htmlFor="folder-rules">Custom extension rules</label>
        <textarea id="folder-rules" className={cn(inputCls, 'w-full')} value={rules} rows={3}
          placeholder="pdf=Manuals" title="Use one extension=Folder rule per line" onChange={event => setRules(event.target.value)} />
        <SaveButton dirty={rules !== (settings.downloadCategories ?? '')}
          onClick={() => act(() => call('set_download_categories', { on, rules }))}
          tip="Save custom folder rules for new downloads." />
      </>}
    </Card>
  )
}
