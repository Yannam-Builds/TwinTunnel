// Slow mode, at the bottom of the sidebar: one switch to keep downloads and torrents out of the
// way, with its speed and call/game protection one click away.
import { Turtle } from 'lucide-react'
import { call } from '../lib/api'
import { useAction, useStore } from '../lib/store'
import { Popover, Switch, Tip, cn } from './ui'

const SPEEDS = [250_000, 500_000, 1_000_000, 2_000_000, 5_000_000]

function speed(b: number) {
  return b >= 1_000_000 ? `${+(b / 1_000_000).toFixed(1)} MB/s` : `${Math.round(b / 1000)} KB/s`
}

export function SlowMode() {
  const { s } = useStore()
  const act = useAction()
  if (!s) return null
  const on = s.settings.slowMode
  const limit = s.settings.slowLimit
  const protect = s.settings.protectRealtime
  return (
    <div className={cn('flex items-center gap-2.5 rounded-lg px-2.5 py-2 ring-1 ring-inset transition-colors duration-150 max-sm:flex-col max-sm:px-1', on ? 'bg-white/[0.05] ring-line-strong' : 'ring-line')}>
      <Turtle className={cn('size-4 shrink-0 transition-colors max-sm:hidden', on ? 'text-fg' : 'text-faint')} />
      <Popover.Root>
        <Tip content="Slow mode keeps downloads and torrents under a speed limit so browsing, calls and games stay quick. Click for its speed and call protection." side="right">
          <Popover.Trigger asChild>
            <button className="min-w-0 flex-1 text-left max-sm:grid max-sm:size-7 max-sm:place-items-center">
              <Turtle className="hidden size-4 max-sm:block" aria-hidden="true" />
              <div className="text-[13px] leading-tight max-sm:sr-only">Slow mode</div>
              <div className="num text-[11px] text-muted max-sm:sr-only">{on ? `Downloads ≤ ${speed(limit)}` : protect ? 'Protecting calls' : 'Off'}</div>
            </button>
          </Popover.Trigger>
        </Tip>
        <Popover.Content side="top" align="start" alignOffset={-34} onOpenAutoFocus={(e) => e.preventDefault()} className="w-72 p-3">
          <div className="text-[13px] font-medium">Slow mode speed</div>
          <p className="mt-0.5 text-xs leading-relaxed text-faint">Link downloads and torrents together stay under this while Slow mode is on.</p>
          <div className="mt-2.5 grid grid-cols-5 gap-1">
            {SPEEDS.map((v) => (
              <Tip key={v} content={`Downloads and torrents together at most ${speed(v)}.`}>
                <button
                  onClick={() => act(() => call('set_slow_mode', { limit: v }))}
                  className={cn('num rounded-md py-1.5 text-[11px] transition-colors', limit === v ? 'bg-fg text-bg' : 'bg-white/[0.05] text-muted hover:text-fg')}
                >
                  {v >= 1_000_000 ? `${v / 1_000_000}M` : `${v / 1000}K`}
                </button>
              </Tip>
            ))}
          </div>
          <div className="my-3 h-px bg-line" />
          <div className="flex items-start gap-3">
            <div className="flex-1">
              <div className="text-[13px] font-medium">Protect calls and games</div>
              <p className="mt-0.5 text-xs leading-relaxed text-faint">
                Notices a call or game on a network from the rhythm of its traffic (never its contents) and moves downloads to your other networks while it lasts.
              </p>
            </div>
            <Switch
              checked={protect}
              onCheckedChange={(v) => act(() => call('set_protect_realtime', { on: v }))}
              label="Protect calls and games"
              tip="On: while a call or game runs over a network, downloads ease off it. Off: nothing is watched."
            />
          </div>
        </Popover.Content>
      </Popover.Root>
      <Switch
        checked={on}
        onCheckedChange={(v) => act(() => call('set_slow_mode', { on: v }))}
        label="Slow mode"
        tip={on ? `On: downloads and torrents stay under ${speed(limit)}. Switch off for full speed.` : 'Off: downloads use full speed. Switch on to keep them out of the way of browsing, calls and games.'}
      />
    </div>
  )
}
