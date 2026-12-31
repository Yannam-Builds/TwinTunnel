
import { memo, useLayoutEffect, useRef, useState } from 'react'
import type { ReactNode } from 'react'

type Props<T> = {
  items: readonly T[]
  rowHeight: number
  itemKey: (item: T) => string | number
  render: (item: T) => ReactNode
}

// Keep the scrollbar and scroll position stable while the heavy controls outside the viewport
// are unmounted. Chunking keeps observer count low and leaves room to scroll between frames.
const CHUNK = 12

function ChunkContent<T>({ items, start, itemKey, render }: Omit<Props<T>, 'rowHeight'> & { start: number }) {
  return (
    <div>
      {items.slice(start, start + CHUNK).map(item => <div key={itemKey(item)}>{render(item)}</div>)}
    </div>
  )
}

const MemoChunkContent = memo(ChunkContent) as typeof ChunkContent

export function ViewportRows<T>({ items, rowHeight, itemKey, render }: Props<T>) {
  const root = useRef<HTMLDivElement>(null)
  const [near, setNear] = useState<Set<number>>(() => new Set([0]))
  const [focused, setFocused] = useState<number | null>(null)
  const heights = useRef(new Map<string, number>())
  const chunks = Math.ceil(items.length / CHUNK)

  useLayoutEffect(() => {
    const observer = new IntersectionObserver(entries => {
      setNear(previous => {
        const next = new Set(previous)
        for (const entry of entries) {
          const index = Number((entry.target as HTMLElement).dataset.chunk)
          if (entry.isIntersecting) next.add(index)
          else next.delete(index)
        }
        return next.size === previous.size && [...next].every(i => previous.has(i)) ? previous : next
      })
    }, { root: root.current?.closest('.scroll-area, [data-viewport-scroll]'), rootMargin: '360px 0px' })
    for (const child of root.current?.children ?? []) observer.observe(child)
    return () => observer.disconnect()
  }, [chunks])

  useLayoutEffect(() => {
    const keys = new Set(Array.from({ length: chunks }, (_, i) => String(itemKey(items[i * CHUNK]))))
    for (const key of heights.current.keys()) {
      if (!keys.has(key)) heights.current.delete(key)
    }
  }, [items, itemKey, chunks])

  useLayoutEffect(() => {
    const element = root.current
    if (!element) return
    const observer = new ResizeObserver(entries => {
      for (const entry of entries) {
        const key = (entry.target.parentElement as HTMLElement | null)?.dataset.chunkKey
        if (key !== undefined) heights.current.set(key, entry.borderBoxSize[0]?.blockSize ?? entry.target.getBoundingClientRect().height)
      }
    })
    for (const child of element.children) {
      if (child.firstElementChild) observer.observe(child.firstElementChild)
    }
    return () => observer.disconnect()
  }, [near, focused, chunks])

  return (
    <div ref={root}>
      {Array.from({ length: chunks }, (_, index) => {
        const start = index * CHUNK
        const count = Math.min(CHUNK, items.length - start)
        const key = String(itemKey(items[start]))
        const mounted = items.length <= CHUNK || near.has(index) || focused === index
        return (
          <div
            key={index}
            data-chunk={index}
            data-chunk-key={key}
            onFocusCapture={() => setFocused(index)}
            onBlurCapture={event => {
              if (event.relatedTarget instanceof Element && !event.currentTarget.contains(event.relatedTarget) &&
                  !event.relatedTarget.closest('[role=dialog], [role=menu]')) {
                setFocused(current => current === index ? null : current)
              }
            }}
            style={mounted ? undefined : { height: heights.current.get(key) ?? count * rowHeight }}
          >
            {mounted && <MemoChunkContent items={items} start={start} itemKey={itemKey} render={render} />}
          </div>
        )
      })}
    </div>
  )
}
