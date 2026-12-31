
import { createContext, useCallback, useContext, useEffect, useMemo, useRef, useState } from 'react'
import { toast } from 'sonner'
import type { DownloadWindow, State } from './api'
import { call, inApp, slowest } from './api'

type Store = {
  s: State | null; offline: boolean; refresh: () => Promise<void>
  scheduleDraft?: DownloadWindow
  saveSchedule: (change: (current: DownloadWindow) => DownloadWindow) => void
}
const Ctx = createContext<Store>({ s: null, offline: false, refresh: async () => {}, saveSchedule: () => {} })
// Its own context: it never changes, so using it doesn't redraw anything when the state does.
const RefreshCtx = createContext<() => Promise<void>>(async () => {})

declare global {
  interface Window { __ttFlushSchedule?: () => Promise<void> | null }
}

/** `next`, reusing every part of `prev` that is the same. The engine sends its whole state each
 * second; this way only what really changed looks changed, and only that is drawn again. */
export function share<T>(prev: T, next: T): T {
  if (Object.is(prev, next)) return prev
  if (typeof prev !== 'object' || typeof next !== 'object' || prev === null || next === null) return next
  if (Array.isArray(prev) !== Array.isArray(next)) return next
  if (Array.isArray(prev) && Array.isArray(next)) {
    // lists of things with an id keep each one's identity when others come, go or move
    const byId = next.length > 0 && typeof next[0] === 'object' && next[0] !== null && 'id' in next[0]
      ? new Map(prev.map(x => [(x as { id: unknown }).id, x])) : null
    let same = prev.length === next.length
    const out = next.map((x, i) => {
      const v = share(byId ? byId.get((x as { id: unknown }).id) : prev[i], x)
      if (v !== prev[i]) same = false
      return v
    })
    return (same ? prev : out) as T
  }
  const a = prev as Record<string, unknown>, b = next as Record<string, unknown>
  const keys = Object.keys(b)
  let same = keys.length === Object.keys(a).length
  const out: Record<string, unknown> = {}
  for (const k of keys) {
    out[k] = share(a[k], b[k])
    if (out[k] !== a[k] || !(k in a)) same = false
  }
  return (same ? prev : out) as T
}

/** Notes hitches in the app's log: a frame that came late while the window was in use, with what
 * the page was doing. At most a few a minute. */
function watchStalls() {
  if (!inApp || window.__ttFixture) return () => {}
  let last = 0, frame = 0, reported = 0
  const tick = (now: number) => {
    const gap = now - last
    if (last && gap > 120 && gap < 30_000 && now - reported > 10_000) {
      reported = now
      const at = document.querySelector('[role=dialog]') ? 'dialog' : document.querySelector('main h1')?.textContent ?? ''
      void call('ui_stall', { ms: Math.round(gap), at, busy: slowest() }).catch(() => {})
    }
    last = now
    frame = requestAnimationFrame(tick)
  }
  const reset = () => {
    cancelAnimationFrame(frame)
    last = 0
    if (!document.hidden && document.hasFocus()) frame = requestAnimationFrame(tick)
  }
  reset()
  document.addEventListener('visibilitychange', reset)
  window.addEventListener('focus', reset)
  window.addEventListener('blur', reset)
  return () => {
    cancelAnimationFrame(frame)
    document.removeEventListener('visibilitychange', reset)
    window.removeEventListener('focus', reset)
    window.removeEventListener('blur', reset)
  }
}

export function StoreProvider({ children }: { children: React.ReactNode }) {
  const [s, setS] = useState<State | null>(null)
  const [offline, setOffline] = useState(false)
  const lastEvent = useRef<number | null>(null)
  const pending = useRef<Promise<void> | null>(null)

  const poll = useCallback(() => {
    if (pending.current) return pending.current
    const request = call<State>('state').then(st => {
      setOffline(false)
      const maxId = st.events.at(-1)?.id ?? 0
      if (lastEvent.current !== null) {
        for (const ev of st.events) {
          if (ev.id <= lastEvent.current) continue
          if (ev.kind === 'up') toast.success(ev.msg)
          else if (ev.kind === 'down' || ev.kind === 'error') toast.error(ev.msg)
          else toast(ev.msg)
        }
      }
      lastEvent.current = maxId
      setS(previous => previous ? share(previous, st) : st)
    }).catch(() => setOffline(true))
      .finally(() => { pending.current = null })
    pending.current = request
    return request
  }, [])

  // An action may finish while a pre-action snapshot is still loading.
  const refresh = useCallback(async () => {
    if (pending.current) await pending.current
    await poll()
  }, [poll])

  useEffect(() => {
    let timer: ReturnType<typeof setTimeout> | undefined
    let visible = false
    let disposed = false
    let off: (() => void) | undefined
    const tick = async () => {
      timer = undefined
      await poll()
      if (visible && !disposed && timer === undefined) timer = setTimeout(tick, 1000)
    }
    const show = (next: boolean) => {
      if (disposed || next === visible) return
      visible = next
      if (visible) void tick()
      else {
        clearTimeout(timer)
        timer = undefined
      }
    }
    const onVisibility = () => show(!!window.__ttFixture || document.visibilityState !== 'hidden')
    onVisibility()
    document.addEventListener('visibilitychange', onVisibility)
    if (inApp) {
      void import('@tauri-apps/api/event')
        .then(({ listen }) => listen<boolean>('visible', event => show(event.payload)))
        .then(unlisten => { if (disposed) unlisten(); else off = unlisten })
        .catch(() => {})
    }
    return () => {
      disposed = true
      clearTimeout(timer)
      document.removeEventListener('visibilitychange', onVisibility)
      off?.()
    }
  }, [poll])

  useEffect(watchStalls, [])

  const [scheduleDraft, setScheduleDraft] = useState<DownloadWindow>()
  const latestSchedule = useRef<DownloadWindow | undefined>(undefined)
  const scheduleSave = useRef<Promise<void> | null>(null)
  useEffect(() => {
    window.__ttFlushSchedule = () => scheduleSave.current
    return () => { delete window.__ttFlushSchedule }
  }, [])
  const saveSchedule = useCallback((change: (current: DownloadWindow) => DownloadWindow) => {
    const current = latestSchedule.current ?? s?.settings.schedule
    if (!current) return
    const next = change(current)
    if (!next.days.some(Boolean)) return
    latestSchedule.current = next
    setScheduleDraft(next)
    if (scheduleSave.current) return
    scheduleSave.current = (async () => {
      while (latestSchedule.current) {
        const writing = latestSchedule.current
        try {
          await call('set_download_settings', { schedule: writing })
        } catch (e) {
          toast.error(e instanceof Error ? e.message : String(e))
        }
        if (latestSchedule.current !== writing) continue
        void refresh().then(() => {
          if (latestSchedule.current === writing) {
            latestSchedule.current = undefined
            setScheduleDraft(undefined)
          }
        })
        break
      }
      scheduleSave.current = null
    })()
  }, [s?.settings.schedule, refresh])
  const value = useMemo(() => ({ s, offline, refresh, scheduleDraft, saveSchedule }), [s, offline, refresh, scheduleDraft, saveSchedule])
  return <RefreshCtx.Provider value={refresh}><Ctx.Provider value={value}>{children}</Ctx.Provider></RefreshCtx.Provider>
}

export const useStore = () => useContext(Ctx)
export const useRefresh = () => useContext(RefreshCtx)
export function useAction() {
  const refresh = useRefresh()
  return useCallback(
    async <T,>(fn: () => Promise<T>, success?: string): Promise<T | undefined> => {
      try {
        const r = await fn()
        if (success) toast.success(success)
        await refresh()
        return r
      } catch (e) {
        toast.error(e instanceof Error ? e.message : String(e))
        return undefined
      }
    },
    [refresh],
  )
}
