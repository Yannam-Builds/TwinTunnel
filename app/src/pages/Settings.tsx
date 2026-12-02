import { useEffect, useState } from 'react'
import { ArchiveRestore, Check, CheckCircle2, Download, FolderOpen, Magnet, Plug, Power, ShieldCheck, Upload } from 'lucide-react'
import { call, inApp, pickBackup, pickFolder, pickSaveFile, restartApp, reveal } from '../lib/api'
import { useAction, useStore } from '../lib/store'
import { Button, Card, Checkbox, Dialog, Label, Switch, cn, inputCls } from '../components/ui'
import { PageHeader } from '../components/PageHeader'

export function Settings() {
  const { s } = useStore()
  const act = useAction()
  const [listen, setListen] = useState('')
  const [dir, setDir] = useState('')
  useEffect(() => {
    if (s) {
      setListen(s.settings.listen)
      setDir(s.settings.downloadDir)
    }
    // load once; the state refreshes every second
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [s === null])
  if (!s) return null
  const saveDir = (d: string) => {
    if (d.trim() === s.settings.downloadDir) return
    act(() => call('set_download_dir', { dir: d.trim() || null }), 'Download folder saved')
  }
  const saveListen = () => {
    if (listen.trim() === s.settings.listen) return
    act(() => call('set_listen', { listen: listen.trim() }), 'Proxy address saved')
  }

  return (
    <>
      <PageHeader title="Settings" sub="Privacy rules, where downloads go, torrent limits, and the proxy for other apps." />
      <div className="space-y-4">
        <Card className="flex items-center gap-4 p-5">
          <div className="flex-1">
            <div className="text-sm font-medium">Use networks without a VPN</div>
            <p className="mt-1 text-xs leading-relaxed text-muted">
              Off (recommended): once any network has a VPN, traffic only ever leaves through a tunnel. Networks without one stay unused, even if you pause the VPN ones. On: they are used too, with your real address.
            </p>
          </div>
          <Switch
            checked={s.settings.allowDirect}
            onCheckedChange={(v) => act(() => call('set_allow_direct', { on: v }))}
            label="Use networks without a VPN"
            tip="Controls whether networks without a VPN carry traffic while you have VPN networks."
          />
        </Card>

        <Card className="p-5">
          <Label help="Where finished files are saved. Each download can be moved afterwards like any file.">Download folder</Label>
          <div className="flex gap-2">
            <input
              className={cn(inputCls, 'num text-xs')}
              value={dir}
              onChange={(e) => setDir(e.target.value)}
              onBlur={() => saveDir(dir)}
              onKeyDown={(e) => e.key === 'Enter' && saveDir(dir)}
            />
            {inApp && (
              <Button type="button" onClick={async () => { const d = await pickFolder(dir); if (d) { setDir(d); saveDir(d) } }} tip="Choose a folder. It's saved as soon as you pick it.">
                <FolderOpen className="size-4" />
              </Button>
            )}
            <SaveButton dirty={dir.trim() !== s.settings.downloadDir} onClick={() => saveDir(dir)} tip="Use this folder for new downloads. Also saves by itself when you leave the box." />
          </div>
        </Card>

        <BackupSettings />

        <StartupSettings />

        <BrowserSettings />

        <AdminSettings />

        <TorrentSettings />

        <Card className="p-5">
          <Label help="Other apps connect here (see Other apps). Keep it on 127.0.0.1 so only this PC can use your tunnels. Changing it restarts the proxy.">Proxy address</Label>
          <div className="flex gap-2">
            <input
              className={cn(inputCls, 'num')}
              value={listen}
              onChange={(e) => setListen(e.target.value)}
              onBlur={saveListen}
              onKeyDown={(e) => e.key === 'Enter' && saveListen()}
            />
            <SaveButton dirty={listen.trim() !== s.settings.listen} onClick={saveListen} tip="Restart the proxy on this address. Also saves by itself when you leave the box." />
          </div>
          {s.proxyError && <p className="mt-2 text-xs text-bad">{s.proxyError}</p>}
        </Card>

        <Card className="p-5 text-xs leading-relaxed text-muted">
          <div className="text-sm font-medium text-fg">About</div>
          <p className="mt-2">
            TwinTunnel 0.1.1. Its tunnels are WireGuard (boringtun) with a TCP/IP stack in the app (smoltcp), so they need no extra adapters or admin rights. Torrents use librqbit; Whole PC mode uses Wintun via tun2proxy. Ideas from net-merge and Plexo.
          </p>
          <p className="mt-2">MIT licensed. The bundled libraries keep their own licenses (BSD-3-Clause, 0BSD, Apache-2.0, MIT; Wintun's license is in the app folder).</p>
        </Card>
      </div>
    </>
  )
}

const kb = (b: number) => (b ? String(Math.round(b / 1024)) : '')

function TorrentSettings() {
  const { s } = useStore()
  const act = useAction()
  const [down, setDown] = useState('')
  const [up, setUp] = useState('')
  const [max, setMax] = useState('')
  const [stop, setStop] = useState(false)
  const [ratio, setRatio] = useState('1')
  const [isDefault, setIsDefault] = useState<boolean | null>(null)
  useEffect(() => {
    if (!s) return
    setDown(kb(s.settings.torrentDownLimit))
    setUp(kb(s.settings.torrentUpLimit))
    setMax(String(s.settings.maxActiveTorrents))
    setStop(s.settings.seedRatio != null)
    if (s.settings.seedRatio != null) setRatio(String(s.settings.seedRatio))
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [s === null])
  useEffect(() => {
    call<{ isDefault: boolean }>('torrent_default_app').then((r) => setIsDefault(r.isDefault)).catch(() => setIsDefault(null))
  }, [])
  if (!s) return null
  const num = (v: string) => v.replace(/\D/g, '')
  const want = (o: { stop?: boolean } = {}) => {
    const st = o.stop ?? stop
    return {
      downLimit: (parseInt(down) || 0) * 1024,
      upLimit: (parseInt(up) || 0) * 1024,
      maxActive: parseInt(max) || 0,
      seedRatio: st ? Math.max(0, parseFloat(ratio) || 0) || 0.01 : null,
    }
  }
  const cur = { downLimit: s.settings.torrentDownLimit, upLimit: s.settings.torrentUpLimit, maxActive: s.settings.maxActiveTorrents, seedRatio: s.settings.seedRatio }
  const dirty = JSON.stringify(want()) !== JSON.stringify(cur)
  // saved as soon as a box is left or the switch flips, so closing the app never loses a change
  const save = (o: { stop?: boolean } = {}) => {
    const w = want(o)
    if (JSON.stringify(w) === JSON.stringify(cur)) return
    act(() => call('set_torrent_settings', w), 'Torrent settings saved')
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
        <div className={cn('w-24', !stop && 'pointer-events-none opacity-40')}>
          <input className={cn(inputCls, 'num')} inputMode="decimal" value={ratio} onChange={(e) => setRatio(e.target.value.replace(/[^\d.]/g, ''))} onBlur={() => save()} onKeyDown={(e) => e.key === 'Enter' && save()} aria-label="Share ratio" />
        </div>
        <Switch checked={stop} onCheckedChange={(v) => { setStop(v); save({ stop: v }) }} label="Stop sharing at a ratio" tip="Turn on to stop sharing finished torrents once they reach the ratio." />
      </div>
      <div className="mt-4 flex justify-end">
        <SaveButton dirty={dirty} onClick={() => save()} tip="Apply these torrent settings now. They also save by themselves when you leave a box." />
      </div>
      {inApp && (
        <div className="mt-4 flex items-center gap-3 border-t border-line pt-4">
          <div className="flex-1">
            <div className="text-[13px] font-medium">Open magnet links and .torrent files</div>
            <p className="mt-0.5 text-xs text-muted">
              {isDefault
                ? 'Clicking a magnet link in your browser or opening a .torrent file brings it here, where you pick its files.'
                : 'Another app opens them now. Make TwinTunnel the one, so they always go through your tunnels.'}
            </p>
          </div>
          {isDefault ? (
            <span className="flex items-center gap-1.5 text-xs text-ok"><CheckCircle2 className="size-4" /> TwinTunnel opens them</span>
          ) : (
            <Button
              onClick={() => act(async () => { await call('set_torrent_default_app'); const r = await call<{ isDefault: boolean }>('torrent_default_app'); setIsDefault(r.isDefault); if (!r.isDefault) throw new Error('Windows kept another app. Open Settings → Apps → Default apps → TwinTunnel and pick it for MAGNET and .torrent.') }, 'Magnet links and .torrent files now open in TwinTunnel')}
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

type AdminStatus = { admin: boolean; askOnce: boolean; startAtSignin: boolean }

type StartupStatus = { enabled: boolean; admin: boolean; viaTask: boolean }

function StartupSettings() {
  const act = useAction()
  const [st, setSt] = useState<StartupStatus | null>(null)
  const load = () => call<StartupStatus>('startup_status').then(setSt).catch(() => {})
  useEffect(() => { load() }, [])
  if (!inApp || !st) return null
  const blocked = st.viaTask && !st.admin
  return (
    <Card className="p-5">
      <div className="flex items-center gap-4">
        <div className="flex-1">
          <div className="mb-1 flex items-center gap-2 text-sm font-medium"><Power className="size-4 text-muted" /> Start with Windows</div>
          <p className="text-xs leading-relaxed text-muted">
            Opens quietly in the tray when you sign in, so your tunnels, downloads and the browser extension are ready before anything else connects.
          </p>
        </div>
        <Switch
          checked={st.enabled}
          disabled={blocked}
          onCheckedChange={(v) => act(async () => { await call('set_startup', { on: v }); await load() }, v ? 'TwinTunnel will start when you sign in' : 'TwinTunnel won’t start by itself')}
          label="Start with Windows"
          tip={blocked ? 'Restart TwinTunnel first, so it has administrator rights to change this.' : 'Start TwinTunnel in the tray every time you sign in to Windows.'}
        />
      </div>
    </Card>
  )
}

type BridgeStatus = { port: number; connected: boolean }
type ExtensionInfo = { path: string; firefox: string; exists: boolean }

function BrowserSettings() {
  const act = useAction()
  const [br, setBr] = useState<BridgeStatus | null>(null)
  const [info, setInfo] = useState<ExtensionInfo | null>(null)
  useEffect(() => {
    const load = () => call<BridgeStatus>('bridge_status').then(setBr).catch(() => {})
    load()
    call<ExtensionInfo>('extension_info').then(setInfo).catch(() => {})
    const t = setInterval(load, 5000)
    return () => clearInterval(t)
  }, [])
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
      <div className="mt-4 flex flex-wrap gap-2">
        <Button variant="ghost" disabled={!info?.exists} onClick={() => info && act(() => reveal(info.path + '\\manifest.json'))} tip="Show the Chrome and Edge extension folder in Explorer. Pick this folder in Load unpacked.">
          <FolderOpen className="size-4" /> Chrome / Edge folder
        </Button>
        <Button variant="ghost" disabled={!info?.exists} onClick={() => info && act(() => reveal(info.firefox + '\\manifest.json'))} tip="Show the Firefox extension folder in Explorer. Pick manifest.json in Load Temporary Add-on.">
          <FolderOpen className="size-4" /> Firefox folder
        </Button>
      </div>
    </Card>
  )
}

function AdminSettings() {
  const act = useAction()
  const [st, setSt] = useState<AdminStatus | null>(null)
  const load = () => call<AdminStatus>('admin_status').then(setSt).catch(() => {})
  useEffect(() => { load() }, [])
  if (!inApp || !st) return null
  return (
    <Card className="p-5">
      <div className="mb-1 flex items-center gap-2 text-sm font-medium"><ShieldCheck className="size-4 text-muted" /> Administrator rights</div>
      <p className="text-xs leading-relaxed text-muted">
        {st.askOnce
          ? 'TwinTunnel always starts with administrator rights, without asking. Windows asked once, when this was set up.'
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
              disabled={!st.admin}
              onClick={() => act(async () => { await call('remove_admin_tasks'); await load() }, 'From the next start, TwinTunnel only asks for administrator rights when Whole PC mode needs them')}
              tip="Stop starting with administrator rights. Whole PC mode will then ask Windows each time it's turned on."
            >
              Stop using administrator rights
            </Button>
          </div>
        </>
      )}
    </Card>
  )
}

type BackupInfo = { version: string; exported: number; networks: number; downloads: number }

function BackupSettings() {
  const act = useAction()
  const [withDownloads, setWithDownloads] = useState(true)
  const [pending, setPending] = useState<{ path: string; info: BackupInfo } | null>(null)
  const [busy, setBusy] = useState(false)
  if (!inApp) return null

  async function exportNow() {
    const name = `TwinTunnel-settings-${new Date().toISOString().slice(0, 10)}.ttbackup`
    const path = await pickSaveFile(name)
    if (!path) return
    await act(async () => {
      const r = await call<{ networks: number; downloads: number }>('export_settings', { path, includeDownloads: withDownloads })
      return r
    }, `Saved ${path.split(/[\\/]/).pop()}`)
  }

  async function chooseImport() {
    const path = await pickBackup()
    if (!path) return
    const info = await act(() => call<BackupInfo>('inspect_backup', { path }))
    if (info) setPending({ path, info })
  }

  async function importNow() {
    if (!pending) return
    setBusy(true)
    const r = await act(() => call<{ previous: string }>('import_settings', { path: pending.path }))
    if (r) {
      await restartApp().catch(() => {})
    }
    setBusy(false)
  }

  return (
    <Card className="p-5">
      <div className="mb-1 flex items-center gap-2 text-sm font-medium"><ArchiveRestore className="size-4 text-muted" /> Back up and restore</div>
      <p className="text-xs leading-relaxed text-muted">
        Saves your networks with their VPN configs, every setting here, and your download list to one file. Restore it after reinstalling or on another PC.
        The file holds your VPN keys, so keep it private.
      </p>
      <div className="mt-4 flex flex-wrap items-center gap-3">
        <Button onClick={exportNow} tip="Save a backup file of your settings, networks and VPN configs.">
          <Download className="size-4" /> Export settings
        </Button>
        <Button onClick={chooseImport} tip="Pick a .ttbackup file and replace these settings with it. Your current ones are saved first.">
          <Upload className="size-4" /> Import settings
        </Button>
        <label className="ml-auto flex items-center gap-2 text-xs text-muted">
          <Checkbox checked={withDownloads} onCheckedChange={setWithDownloads} label="Include the download list" />
          Include the download list when exporting
        </label>
      </div>
      <Dialog open={!!pending} onOpenChange={(o) => !o && !busy && setPending(null)} title="Restore this backup?">
        {pending && (
          <>
            <p className="text-sm leading-relaxed text-muted">
              From TwinTunnel {pending.info.version}, saved {new Date(pending.info.exported).toLocaleString()}:{' '}
              <span className="text-fg">{pending.info.networks} network{pending.info.networks === 1 ? '' : 's'}</span>
              {pending.info.downloads > 0 && <> and <span className="text-fg">{pending.info.downloads} download{pending.info.downloads === 1 ? '' : 's'}</span></>}.
            </p>
            <p className="mt-3 text-sm leading-relaxed text-muted">
              It replaces your current networks and settings, then TwinTunnel restarts. Your current settings are saved as a backup first (in the app's folder, under backups), so this can be undone.
            </p>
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
