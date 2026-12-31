// One network's settings beyond its name: main or backup, a monthly data limit for its connection,
// speed limits, and hotspot battery saving.
import { useEffect, useState } from 'react'
import type { Link } from '../lib/api'
import { call, gb } from '../lib/api'
import { useAction } from '../lib/store'
import { Button, Dialog, Label, Select, Switch, Tip, cn, inputCls } from './ui'

const DAYS = Array.from({ length: 31 }, (_, i) => i + 1)

function ordinal(n: number) {
  const s = n % 100 >= 11 && n % 100 <= 13 ? 'th' : ['th', 'st', 'nd', 'rd'][n % 10] ?? 'th'
  return `${n}${s}`
}

export function resetText(ms: number) {
  return new Date(ms).toLocaleDateString(undefined, { month: 'short', day: 'numeric' })
}

export function NetworkSettingsDialog({ link, open, onOpenChange }: { link: Link; open: boolean; onOpenChange: (o: boolean) => void }) {
  const act = useAction()
  const b = link.budget
  const [backup, setBackup] = useState(link.priority === 'backup')
  const [limitOn, setLimitOn] = useState(!!b?.limit)
  const [limitGb, setLimitGb] = useState(b?.limit ? String(b.limit / 1e9) : '')
  const [resetDay, setResetDay] = useState(String(b?.resetDay ?? 1))
  const [down, setDown] = useState(link.downMbps ? String(link.downMbps) : '')
  const [up, setUp] = useState(link.upMbps ? String(link.upMbps) : '')
  const [hotspot, setHotspot] = useState(link.hotspot)
  const [healthTarget, setHealthTarget] = useState(link.healthTarget ?? '')
  const [busy, setBusy] = useState(false)

  // fresh values each time it opens
  useEffect(() => {
    if (!open) return
    setBackup(link.priority === 'backup')
    setLimitOn(!!link.budget?.limit)
    setLimitGb(link.budget?.limit ? String(link.budget.limit / 1e9) : '')
    setResetDay(String(link.budget?.resetDay ?? 1))
    setDown(link.downMbps ? String(link.downMbps) : '')
    setUp(link.upMbps ? String(link.upMbps) : '')
    setHotspot(link.hotspot)
    setHealthTarget(link.healthTarget ?? '')
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [open])

  const num = (v: string) => (v.trim() === '' ? 0 : Number(v))
  const limit = limitOn ? Number(limitGb) : null
  const limitBad = limit !== null && (!Number.isFinite(limit) || Math.round(limit * 1e9) < 1 || limit > 1_000_000)
  const speedBad = [down, up].some((v) => v.trim() !== '' && !(Number(v) >= 0.1 && Number(v) <= 100_000))

  async function save() {
    if (busy || limitBad || speedBad) return
    setBusy(true)
    const ok = await act(async () => {
      const limitBytes = limit === null ? null : Math.round(limit * 1e9)
      const budget = b && (limitBytes !== b.limit || Number(resetDay) !== b.resetDay)
        ? { limitGb: limit, resetDay: Number(resetDay) }
        : undefined
      await call('update_network', { id: link.id, priority: backup ? 'backup' : 'balanced', downMbps: num(down), upMbps: num(up), hotspot, healthTarget: healthTarget.trim(), ...(budget && { budget }) })
      return true
    }, `Saved ${link.name}`)
    setBusy(false)
    if (ok) onOpenChange(false)
  }

  return (
    <Dialog open={open} onOpenChange={onOpenChange} title={`${link.name} settings`}>
      <div className="space-y-6">
        <section>
          <Label help="Main networks share new connections between them. A backup network stands by and only carries traffic while no main network can (after a main one comes back, it has to stay up for 15 seconds first).">Role</Label>
          <div className="grid grid-cols-2 gap-1 rounded-lg bg-white/[0.04] p-1 ring-1 ring-inset ring-line">
            {[
              { v: false, label: 'Main', tip: 'Shares new connections with the other main networks.' },
              { v: true, label: 'Backup', tip: 'Stands by; used only while no main network can carry traffic.' },
            ].map((o) => (
              <Tip key={o.label} content={o.tip}>
                <button
                  type="button"
                  onClick={() => setBackup(o.v)}
                  className={cn('rounded-md py-1.5 text-sm transition-colors duration-150', backup === o.v ? 'bg-white/[0.1] text-fg shadow-sm' : 'text-muted hover:text-fg')}
                >
                  {o.label}
                </button>
              </Tip>
            ))}
          </div>
        </section>

        <section>
          <div className="flex items-center justify-between gap-3">
            <Label help="A monthly allowance for the connection this network uses, counted from TwinTunnel's own traffic (tunnels count their encrypted packets, headers included). At the limit, every network on that connection stops until the next reset or until you raise it. Traffic from apps that don't go through TwinTunnel isn't counted, so keep a margin below your plan.">
              Monthly data limit
            </Label>
            <Switch checked={limitOn} disabled={!b} onCheckedChange={setLimitOn} label="Monthly data limit" tip={b ? 'Turn the limit on or off. Usage counting continues either way.' : 'Connect this network once first, so TwinTunnel knows which connection the limit is for.'} />
          </div>
          {!b && <p className="text-xs text-faint">Connect this network once to set a limit for its connection.</p>}
          {b && (
            <>
              {limitOn && (
                <div className="mt-1 grid grid-cols-2 gap-3">
                  <Tip content="Decimal gigabytes (1 GB = 1000 MB), as carriers count.">
                    <div className="relative">
                      <input className={cn(inputCls, 'pr-10')} inputMode="decimal" value={limitGb} onChange={(e) => setLimitGb(e.target.value)} placeholder="10" aria-label="Limit in GB" />
                      <span className="pointer-events-none absolute right-3 top-1/2 -translate-y-1/2 text-xs text-faint">GB</span>
                    </div>
                  </Tip>
                  <Select
                    value={resetDay}
                    onValueChange={setResetDay}
                    placeholder="Resets on"
                    tip="The day of the month your plan starts over. In shorter months, a later day means the month's last day."
                    items={DAYS.map((d) => ({ value: String(d), label: `Resets on the ${ordinal(d)}` }))}
                  />
                </div>
              )}
              <div className="mt-2 flex items-center justify-between gap-3 text-xs text-faint">
                <span className="num">
                  {gb(b.used)} GB used this month{b.shared > 1 ? ` · shared by ${b.shared} networks on ${b.mobile ? 'mobile data on this phone' : 'this connection'}` : ''}
                </span>
                <Button
                  size="sm"
                  variant="ghost"
                  onClick={() => act(() => call('reset_budget', { id: link.id }), 'Counter reset')}
                  tip={b.broken ? 'The usage records couldn’t be read, so this connection is blocked. Reset the counter to start counting again from 0.' : 'Start this month’s count again from 0, for example after your carrier reset it early.'}
                >
                  Reset counter
                </Button>
              </div>
            </>
          )}
        </section>

        <section>
          <Label help="Caps what TwinTunnel sends over this network, shared by all its connections. Downloads are slowed at the source; UDP over the limit is dropped. Leave empty for no limit.">Speed limit</Label>
          <div className="grid grid-cols-2 gap-3">
            {[
              { v: down, set: setDown, label: 'Download', tip: 'Most this network may receive, in megabits per second.' },
              { v: up, set: setUp, label: 'Upload', tip: 'Most this network may send, in megabits per second.' },
            ].map((f) => (
              <Tip key={f.label} content={f.tip}>
                <div className="relative">
                  <input className={cn(inputCls, 'pr-16')} inputMode="decimal" value={f.v} onChange={(e) => f.set(e.target.value)} placeholder={`${f.label}: no limit`} aria-label={`${f.label} limit`} />
                  <span className="pointer-events-none absolute right-3 top-1/2 -translate-y-1/2 text-xs text-faint">Mbit/s</span>
                </div>
              </Tip>
            ))}
          </div>
        </section>

        <section className="flex items-center justify-between gap-4">
          <div>
            <div className="text-[13px] font-medium">Phone hotspot</div>
            <p className="mt-0.5 text-xs leading-relaxed text-faint">Check this connection less often while it’s idle, up to every 5 minutes, so the phone’s radio can rest.</p>
          </div>
          <Switch checked={hotspot} onCheckedChange={setHotspot} label="Phone hotspot" tip="On: health checks back off while nothing is using this network. Any traffic or change brings them back to normal." />
        </section>

        <section>
          <Label help="TwinTunnel tests whether the network can reach a server. A custom address replaces the default check.">Internet check</Label>
          <Tip content="Leave blank for the default check. Enter an IPv4 address and TCP port to check a different server through this network.">
            <input className={inputCls} aria-label="Internet check address and port" placeholder="Default" value={healthTarget} onChange={(e) => setHealthTarget(e.target.value)} maxLength={21} />
          </Tip>
        </section>

        <div className="flex justify-end gap-2 pt-1">
          <Button variant="ghost" onClick={() => onOpenChange(false)} tip="Close network settings.">Cancel</Button>
          <Button variant="primary" disabled={busy || limitBad || speedBad} onClick={save} tip={limitBad ? 'Enter a limit from 1 byte (0.000000001 GB) to 1,000,000 GB.' : speedBad ? 'Enter a speed from 0.1 to 100,000 Mbit/s, or leave it empty.' : 'Save these settings.'}>
            Save
          </Button>
        </div>
      </div>
    </Dialog>
  )
}
