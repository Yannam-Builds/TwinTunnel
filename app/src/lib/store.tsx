import { createContext, useCallback, useContext, useEffect, useRef, useState } from 'react'
import { toast } from 'sonner'
import type { State } from './api'
import { call } from './api'

type Store = { s: State | null; offline: boolean; refresh: () => Promise<void> }
const Ctx = createContext<Store>({ s: null, offline: false, refresh: async () => {} })

export function StoreProvider({ children }: { children: React.ReactNode }) {
  const [s, setS] = useState<State | null>(null)
  const [offline, setOffline] = useState(false)
  const lastEvent = useRef<number | null>(null)

  const refresh = useCallback(async () => {
    try {
      const st = await call<State>('state')
      setOffline(false)
      // The engine's events become notifications (skipping the backlog on first load).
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
      setS(st)
    } catch {
      setOffline(true)
    }
  }, [])

  useEffect(() => {
    refresh()
    const id = setInterval(refresh, 1000)
    return () => clearInterval(id)
  }, [refresh])

  return <Ctx.Provider value={{ s, offline, refresh }}>{children}</Ctx.Provider>
}

export const useStore = () => useContext(Ctx)

/** Runs an action, shows its error as a notification, refreshes the state. */
export function useAction() {
  const { refresh } = useStore()
  return useCallback(
    async <T,>(fn: () => Promise<T>, success?: string): Promise<T | undefined> => {
      try {
        const r = await fn()
        if (success) toast.success(success)
        await refresh()
        return r
      } catch (e) {
        toast.error((e as Error).message)
        return undefined
      }
    },
    [refresh],
  )
}
