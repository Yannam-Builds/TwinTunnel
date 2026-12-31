import { desktopLanguage, pageTitle } from '../lib/locale'
import { useStore } from '../lib/store'

export function PageHeader({ title, sub, children }: { title: string; sub?: string; children?: React.ReactNode }) {
  const { s } = useStore()
  const language = desktopLanguage(s?.settings.uiLanguage)
  return (
    <div className="mb-6 flex items-end justify-between gap-6">
      <div className="min-w-0">
        <h1 className="text-xl font-semibold tracking-tight" lang={language}>{pageTitle(title, language)}</h1>
        {sub && <p className="mt-1 max-w-2xl text-sm leading-relaxed text-muted">{sub}</p>}
      </div>
      {children && <div className="flex shrink-0 items-center gap-2">{children}</div>}
    </div>
  )
}
