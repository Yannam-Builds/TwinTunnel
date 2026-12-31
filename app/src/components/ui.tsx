// Building blocks. Every control takes a `tip`: hovering it says what the control does, so the
// whole app explains itself. IconButton requires one (it has no text of its own).

import * as React from 'react'
import * as DialogP from '@radix-ui/react-dialog'
import * as AlertP from '@radix-ui/react-alert-dialog'
import * as SwitchP from '@radix-ui/react-switch'
import * as SelectP from '@radix-ui/react-select'
import { createPortal } from 'react-dom'
import * as MenuP from '@radix-ui/react-dropdown-menu'
import * as PopoverP from '@radix-ui/react-popover'
import * as CheckboxP from '@radix-ui/react-checkbox'
import { Check, Minus, ChevronDown, CircleHelp, X } from 'lucide-react'
import clsx from 'clsx'

export const cn = clsx

type Side = 'top' | 'bottom' | 'left' | 'right'
type Hint = { owner: object; el: HTMLElement; side: Side; content: React.ReactNode; keyboard: boolean; pinned?: boolean }

// One tooltip for the whole window. Every control has a tip, and a tooltip each (with its own
// timers, portal and positioning) made lists slow to scroll; this way a tip costs a few handlers.
let hint: Hint | null = null
let timer: ReturnType<typeof setTimeout> | undefined
let hiddenAt = 0
const watchers = new Set<() => void>()
const setHint = (h: Hint | null) => {
  if (hint && !h) hiddenAt = performance.now()
  if (hint !== h) hint?.el.removeAttribute('aria-describedby')
  hint = h
  h?.el.setAttribute('aria-describedby', 'tt-tip')
  watchers.forEach(f => f())
}
const hideHint = () => { clearTimeout(timer); if (hint) setHint(null) }

type Handlers = {
  onPointerEnter?: (e: React.PointerEvent<HTMLElement>) => void
  onPointerLeave?: (e: React.PointerEvent<HTMLElement>) => void
  onPointerDown?: (e: React.PointerEvent<HTMLElement>) => void
  onFocus?: (e: React.FocusEvent<HTMLElement>) => void
  onBlur?: (e: React.FocusEvent<HTMLElement>) => void
  onClick?: (e: React.MouseEvent<HTMLElement>) => void
}

export function Tip({ children, content, side = 'top', click = false }: { children: React.ReactElement; content?: React.ReactNode; side?: Side; click?: boolean }) {
  // also what identifies this tip, and holds its latest words for when it's on screen
  const own = React.useRef(content)
  own.current = content
  React.useEffect(() => {
    if (hint?.owner !== own) return
    if (!content) hideHint()
    else if (hint.content !== content) setHint({ ...hint, content })
  })
  React.useEffect(() => () => { if (hint?.owner === own) hideHint() }, [])
  if (!content) return children
  const p = children.props as Handlers
  const open = (el: HTMLElement, wait: number, keyboard: boolean) => {
    clearTimeout(timer)
    timer = setTimeout(() => { if (el.isConnected && own.current) setHint({ owner: own, el, side, content: own.current, keyboard }) }, wait)
  }
  return React.cloneElement(children as React.ReactElement<Handlers>, {
    onPointerEnter: e => {
      p.onPointerEnter?.(e)
      // moving from one control to the next shows the next one's right away
      if (e.pointerType !== 'touch' && !(hint?.owner === own && hint.pinned)) open(e.currentTarget, hint || performance.now() - hiddenAt < 300 ? 0 : 350, false)
    },
    onPointerLeave: e => { p.onPointerLeave?.(e); if (!(hint?.owner === own && hint.pinned)) hideHint() },
    onPointerDown: e => { p.onPointerDown?.(e); if (!click) hideHint() },
    onFocus: e => {
      p.onFocus?.(e)
      if (e.target instanceof HTMLElement && e.currentTarget.contains(e.target) && e.target.matches(':focus-visible')) open(e.target, 0, true)
    },
    onBlur: e => { p.onBlur?.(e); hideHint() },
    ...(click && { onClick: (e: React.MouseEvent<HTMLElement>) => {
      p.onClick?.(e)
      clearTimeout(timer)
      if (hint?.owner === own && hint.pinned) hideHint()
      else setHint({ owner: own, el: e.currentTarget, side, content, keyboard: false, pinned: true })
    } }),
  })
}

/** Where the tooltip is drawn; once, next to the app. */
export function TipHost() {
  const h = React.useSyncExternalStore(f => { watchers.add(f); return () => { watchers.delete(f) } }, () => hint)
  const box = React.useRef<HTMLDivElement>(null)
  React.useLayoutEffect(() => {
    const el = box.current
    if (!h || !el) return
    const r = h.el.getBoundingClientRect(), t = { w: el.offsetWidth, h: el.offsetHeight }
    const gap = 7, pad = 10, W = innerWidth, H = innerHeight
    const room = { top: r.top, bottom: H - r.bottom, left: r.left, right: W - r.right }
    const need = h.side === 'top' || h.side === 'bottom' ? t.h + gap + pad : t.w + gap + pad
    const across = { top: 'bottom', bottom: 'top', left: 'right', right: 'left' } as const
    const side = room[h.side] < need && room[across[h.side]] >= need ? across[h.side] : h.side
    let x = r.left + r.width / 2 - t.w / 2, y = r.top + r.height / 2 - t.h / 2
    if (side === 'top') y = r.top - gap - t.h
    if (side === 'bottom') y = r.bottom + gap
    if (side === 'left') x = r.left - gap - t.w
    if (side === 'right') x = r.right + gap
    el.style.left = `${Math.round(Math.max(pad, Math.min(x, W - t.w - pad)))}px`
    el.style.top = `${Math.round(Math.max(pad, Math.min(y, H - t.h - pad)))}px`
  }, [h])
  React.useEffect(() => {
    if (!h) return
    const key = (e: KeyboardEvent) => { if (e.key === 'Escape') hideHint() }
    // what it points at may have moved from under it, or gone
    const gone = () => { if (!h.el.isConnected || (!h.keyboard && !h.pinned && !h.el.matches(':hover'))) hideHint() }
    const outside = (e: PointerEvent) => { if (h.pinned && e.target instanceof Node && !h.el.contains(e.target)) hideHint() }
    window.addEventListener('scroll', hideHint, true)
    window.addEventListener('blur', hideHint)
    window.addEventListener('keydown', key)
    window.addEventListener('pointerdown', outside)
    const check = setInterval(gone, 500)
    return () => {
      window.removeEventListener('scroll', hideHint, true)
      window.removeEventListener('blur', hideHint)
      window.removeEventListener('keydown', key)
      window.removeEventListener('pointerdown', outside)
      clearInterval(check)
    }
  }, [h])
  if (!h) return null
  return createPortal(
    <div ref={box} id="tt-tip" role="tooltip" className="pointer-events-none fixed left-0 top-0 z-[60] w-max max-w-72 rounded-lg bg-surface-2 px-3 py-2 text-xs leading-relaxed text-muted shadow-xl ring-1 ring-line-strong animate-[fade-in_120ms_ease-out]">
      {h.content}
    </div>,
    document.body,
  )
}

/** A small "?" that explains the thing next to it. */
export function Help({ children }: { children: React.ReactNode }) {
  return (
    <Tip content={children} click>
      <button type="button" aria-label="What is this?" className="inline-flex text-faint transition-colors hover:text-fg">
        <CircleHelp className="size-3.5" />
      </button>
    </Tip>
  )
}

type BtnProps = React.ButtonHTMLAttributes<HTMLButtonElement> & {
  variant?: 'primary' | 'secondary' | 'ghost' | 'danger'
  size?: 'sm' | 'md' | 'icon'
  tip?: React.ReactNode
}
export const Button = React.forwardRef<HTMLButtonElement, BtnProps>(function Button({ variant = 'secondary', size = 'md', className, tip, ...p }, ref) {
  const btn = (
    <button
      ref={ref}
      {...p}
      className={cn(
        'inline-flex shrink-0 items-center justify-center gap-2 rounded-lg font-medium select-none',
        'transition-[background-color,transform,opacity,color] duration-150 ease-out active:scale-[0.97]',
        'disabled:pointer-events-none disabled:opacity-40',
        size === 'sm' && 'h-8 px-3 text-[13px]',
        size === 'md' && 'h-9 px-4 text-sm',
        size === 'icon' && 'size-8',
        variant === 'primary' && 'bg-fg text-bg hover:bg-white/85',
        variant === 'secondary' && 'bg-white/[0.06] text-fg ring-1 ring-inset ring-line hover:bg-white/[0.1]',
        variant === 'ghost' && 'text-muted hover:bg-white/[0.06] hover:text-fg',
        variant === 'danger' && 'bg-bad/15 text-bad hover:bg-bad/25',
        className,
      )}
    />
  )
  // A disabled button gets no pointer events, so its tip hangs on a wrapper.
  if (tip && p.disabled) return <Tip content={tip}><span className="inline-flex">{btn}</span></Tip>
  return <Tip content={tip}>{btn}</Tip>
})

export const IconButton = React.forwardRef<HTMLButtonElement, Omit<BtnProps, 'tip' | 'size'> & { tip: string }>(function IconButton({ tip, variant = 'ghost', ...p }, ref) {
  return <Button ref={ref} size="icon" variant={variant} tip={tip} aria-label={tip} {...p} />
})

export function Switch(p: { checked: boolean; onCheckedChange: (v: boolean) => void; label: string; tip?: React.ReactNode; disabled?: boolean }) {
  // The tip hangs on a wrapper: a tooltip trigger sets its own data-state, which would replace
  // the switch's "checked" and leave it looking off.
  return (
    <Tip content={p.tip}>
      <span className="inline-flex">
      <SwitchP.Root
        checked={p.checked}
        onCheckedChange={p.onCheckedChange}
        aria-label={p.label}
        disabled={p.disabled}
        className="relative h-5 w-9 shrink-0 rounded-full bg-white/10 transition-colors duration-200 disabled:opacity-40 data-[state=checked]:bg-fg"
      >
        <SwitchP.Thumb className="block size-4 translate-x-0.5 rounded-full bg-white shadow transition-transform duration-200 ease-[var(--ease-out-quint)] data-[state=checked]:translate-x-[18px] data-[state=checked]:bg-bg" />
      </SwitchP.Root>
      </span>
    </Tip>
  )
}

export function Checkbox(p: { checked: boolean | 'indeterminate'; onCheckedChange: (v: boolean) => void; label: string; disabled?: boolean }) {
  return (
    <CheckboxP.Root
      checked={p.checked}
      onCheckedChange={(v) => p.onCheckedChange(v === true)}
      aria-label={p.label}
      disabled={p.disabled}
      className="grid size-4 shrink-0 place-items-center rounded-[5px] ring-1 ring-inset ring-line-strong transition-colors data-[state=checked]:bg-fg data-[state=checked]:ring-fg data-[state=indeterminate]:bg-fg/70 data-[state=indeterminate]:ring-fg/70"
    >
      <CheckboxP.Indicator>
        {p.checked === 'indeterminate' ? <Minus className="size-3 text-bg" strokeWidth={3} /> : <Check className="size-3 text-bg" strokeWidth={3} />}
      </CheckboxP.Indicator>
    </CheckboxP.Root>
  )
}

export function Card({ className, ...p }: React.HTMLAttributes<HTMLDivElement>) {
  return <div {...p} className={cn('rounded-2xl bg-surface ring-1 ring-inset ring-line', className)} />
}

export function Label({ children, hint, help }: { children: React.ReactNode; hint?: React.ReactNode; help?: React.ReactNode }) {
  return (
    <div className="mb-1.5 flex items-baseline justify-between gap-3">
      <span className="flex items-center gap-1.5 text-[13px] font-medium text-fg">
        {children}
        {help && <Help>{help}</Help>}
      </span>
      {hint && <span className="text-xs text-faint">{hint}</span>}
    </div>
  )
}

export const inputCls =
  'w-full rounded-lg bg-white/[0.04] px-3 py-2 text-sm text-fg ring-1 ring-inset ring-line placeholder:text-faint outline-none transition-shadow focus:ring-2 focus:ring-line-strong'

export function Dialog(p: { open: boolean; onOpenChange: (o: boolean) => void; title: string; description?: string; children: React.ReactNode; wide?: boolean; xl?: boolean; dismissible?: boolean }) {
  return (
    <DialogP.Root open={p.open} onOpenChange={(open) => { if (open || p.dismissible !== false) p.onOpenChange(open) }}>
      <DialogP.Portal>
        <DialogP.Overlay className="fixed inset-0 z-40 bg-black/65 data-[state=open]:animate-[fade-in_180ms_ease-out]" />
        <DialogP.Content
          // focus the dialog itself, not its close button (that would pop the button's tooltip)
          onOpenAutoFocus={(e) => { e.preventDefault(); (e.currentTarget as HTMLElement).focus() }}
          onEscapeKeyDown={e => { if (p.dismissible === false) e.preventDefault() }}
          onInteractOutside={e => { if (p.dismissible === false) e.preventDefault() }}
          className={cn(
            'fixed left-1/2 top-1/2 z-50 max-h-[88vh] -translate-x-1/2 -translate-y-1/2 overflow-y-auto rounded-2xl bg-surface p-6 shadow-2xl ring-1 ring-line-strong outline-none data-[state=open]:animate-[pop-in_220ms_var(--ease-out-quint)]',
            p.xl ? 'w-[min(880px,95vw)]' : p.wide ? 'w-[min(640px,94vw)]' : 'w-[min(520px,94vw)]',
          )}
        >
          <div className="mb-5 flex items-start justify-between gap-4">
            <div>
              <DialogP.Title className="text-base font-semibold tracking-tight">{p.title}</DialogP.Title>
              {p.description && <DialogP.Description className="mt-1 text-sm leading-relaxed text-muted">{p.description}</DialogP.Description>}
            </div>
            {p.dismissible !== false && <DialogP.Close asChild>
              <IconButton tip="Close" className="-mr-2 -mt-1">
                <X className="size-4" />
              </IconButton>
            </DialogP.Close>}
          </div>
          {p.children}
        </DialogP.Content>
      </DialogP.Portal>
    </DialogP.Root>
  )
}

/** "Are you sure?" for things that can't be undone. */
export function Confirm(p: { open: boolean; onOpenChange: (o: boolean) => void; title: string; body: React.ReactNode; confirm: string; confirmTip?: string; onConfirm: () => void; children?: React.ReactNode }) {
  return (
    <AlertP.Root open={p.open} onOpenChange={p.onOpenChange}>
      <AlertP.Portal>
        <AlertP.Overlay className="fixed inset-0 z-40 bg-black/60 data-[state=open]:animate-[fade-in_160ms_ease-out]" />
        <AlertP.Content className="fixed left-1/2 top-1/2 z-50 w-[min(420px,92vw)] -translate-x-1/2 -translate-y-1/2 rounded-2xl bg-surface p-6 shadow-2xl ring-1 ring-line-strong data-[state=open]:animate-[pop-in_200ms_var(--ease-out-quint)]">
          <AlertP.Title className="text-base font-semibold">{p.title}</AlertP.Title>
          <AlertP.Description className="mt-2 text-sm leading-relaxed text-muted">{p.body}</AlertP.Description>
          {p.children}
          <div className="mt-6 flex justify-end gap-2">
            <AlertP.Cancel asChild>
              <Button variant="ghost" tip="Close without confirming.">Cancel</Button>
            </AlertP.Cancel>
            <AlertP.Action asChild>
              <Button variant="danger" onClick={p.onConfirm} tip={p.confirmTip}>{p.confirm}</Button>
            </AlertP.Action>
          </div>
        </AlertP.Content>
      </AlertP.Portal>
    </AlertP.Root>
  )
}

export function Select(p: {
  value: string; onValueChange: (v: string) => void; placeholder: string; tip?: React.ReactNode
  items: { value: string; label: string; hint?: string; icon?: React.ReactNode; disabled?: boolean }[]
}) {
  return (
    <SelectP.Root value={p.value} onValueChange={p.onValueChange}>
      <Tip content={p.tip}>
        <span className="block">
          <SelectP.Trigger className={cn(inputCls, 'flex items-center justify-between gap-2 text-left data-[placeholder]:text-faint')}>
            <SelectP.Value placeholder={p.placeholder} />
            <SelectP.Icon>
              <ChevronDown className="size-4 text-faint" />
            </SelectP.Icon>
          </SelectP.Trigger>
        </span>
      </Tip>
      <SelectP.Portal>
        <SelectP.Content position="popper" sideOffset={6} className="z-50 flex max-h-[var(--radix-select-content-available-height)] w-[var(--radix-select-trigger-width)] flex-col overflow-hidden rounded-xl bg-surface-2 p-1 shadow-2xl ring-1 ring-line-strong data-[state=open]:animate-[pop-in_160ms_var(--ease-out-quint)]">
          <SelectP.Viewport className="min-h-0 overflow-y-auto">
            {p.items.map((it) => (
              <SelectP.Item key={it.value} value={it.value} disabled={it.disabled} className="relative flex cursor-default items-center gap-2 rounded-lg py-2 pl-8 pr-3 text-sm outline-none data-[disabled]:opacity-40 data-[highlighted]:bg-white/[0.07]">
                <SelectP.ItemIndicator className="absolute left-2.5">
                  <Check className="size-3.5" />
                </SelectP.ItemIndicator>
                {it.icon}
                <SelectP.ItemText>{it.label}</SelectP.ItemText>
                {it.hint && <span className="num ml-auto pl-3 text-xs text-faint">{it.hint}</span>}
              </SelectP.Item>
            ))}
          </SelectP.Viewport>
        </SelectP.Content>
      </SelectP.Portal>
    </SelectP.Root>
  )
}

export const Popover = {
  Root: PopoverP.Root,
  Trigger: PopoverP.Trigger,
  Content: ({ className, ...p }: React.ComponentProps<typeof PopoverP.Content>) => (
    <PopoverP.Portal>
      <PopoverP.Content
        sideOffset={6}
        collisionPadding={10}
        {...p}
        className={cn('z-50 rounded-xl bg-surface-2 p-2 shadow-2xl ring-1 ring-line-strong outline-none data-[state=open]:animate-[pop-in_160ms_var(--ease-out-quint)]', className)}
      />
    </PopoverP.Portal>
  ),
}

export const Menu = {
  Root: MenuP.Root,
  Trigger: MenuP.Trigger,
  RadioGroup: MenuP.RadioGroup,
  RadioItem: ({ className, tip, ...p }: React.ComponentProps<typeof MenuP.RadioItem> & { tip: string }) => (
    <Tip content={tip} side="left">
      <MenuP.RadioItem {...p} className={cn('outline-none data-[highlighted]:outline data-[highlighted]:outline-2 data-[highlighted]:outline-offset-2', className)} />
    </Tip>
  ),
  Content: (p: React.ComponentProps<typeof MenuP.Content>) => (
    <MenuP.Portal>
      <MenuP.Content align="end" sideOffset={6} collisionPadding={10} {...p} className="z-50 min-w-52 rounded-xl bg-surface-2 p-1 shadow-2xl ring-1 ring-line-strong data-[state=open]:animate-[pop-in_160ms_var(--ease-out-quint)]" />
    </MenuP.Portal>
  ),
  /** Menu entries explain themselves on hover too (`tip`, shown to the side). */
  Item: ({ className, tip, ...p }: React.ComponentProps<typeof MenuP.Item> & { tip?: React.ReactNode }) => (
    <Tip content={tip} side="left">
      <MenuP.Item {...p} className={cn('flex cursor-default items-center gap-2 rounded-lg px-2.5 py-1.5 text-sm outline-none data-[highlighted]:bg-white/[0.07]', className)} />
    </Tip>
  ),
  Label: (p: { children: React.ReactNode }) => <MenuP.Label className="px-2.5 pb-1 pt-1.5 text-xs text-faint">{p.children}</MenuP.Label>,
  Sep: () => <MenuP.Separator className="my-1 h-px bg-line" />,
}

export function Spinner({ className }: { className?: string }) {
  return <span className={cn('inline-block size-3.5 rounded-full border-2 border-current border-r-transparent', className)} style={{ animation: 'spin 700ms linear infinite' }} />
}
