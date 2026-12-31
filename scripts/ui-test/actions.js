
(() => {
  const pages = ['Overview', 'Networks', 'Downloads', 'Search', 'Whole PC', 'Other apps', 'Settings']
  const sleep = ms => new Promise(resolve => setTimeout(resolve, ms))
  const buttons = root => [...document.querySelectorAll(root)]
  async function until(fn, timeout = 4000) {
    const expires = performance.now() + timeout
    do {
      const result = fn()
      if (result) return result
      await sleep(12)
    } while (performance.now() < expires)
    throw new Error('Expected UI did not appear')
  }
  function button(selector, label) {
    return buttons(selector).find(el => (el.getAttribute('aria-label') || el.textContent.trim()).startsWith(label))
  }
  async function navigate(page) {
    if (!pages.includes(page)) throw new Error('Unknown page')
    const control = await until(() => buttons('nav button[data-page-name]').find(el => el.dataset.pageName === page))
    const start = performance.now()
    control.click()
    await until(() => document.querySelector('main')?.dataset.pageName === page && document.querySelector('main h1'))
    return Math.round(performance.now() - start)
  }
  function snapshot() {
    return { page: document.querySelector('main h1')?.textContent.trim(), nodes: document.querySelectorAll('*').length,
      buttons: buttons('main button, [role=dialog] button').slice(0, 40).map(b => (b.getAttribute('aria-label') || b.textContent).trim()).filter(Boolean),
      peerRows: document.querySelectorAll('[aria-label="Torrent peers"] [role=row]').length,
      peerCount: Number(document.querySelector('[aria-label="Torrent peers"]')?.getAttribute('aria-rowcount') ?? 0) - 1,
      fixture: { ...window.__ttFixture.counts } }
  }
  function stats(list) {
    if (!list.length) return null
    const sorted = [...list].sort((a, b) => a - b)
    return { count: list.length, p50: +sorted[Math.ceil(list.length * 0.5) - 1].toFixed(1),
      p95: +sorted[Math.ceil(list.length * 0.95) - 1].toFixed(1), max: +sorted.at(-1).toFixed(1),
      over34ms: list.filter(n => n > 34).length }
  }
  async function stress(scenario) {
    if (scenario === 'schedule') {
      await navigate('Settings')
      await click('Download window')
      await until(() => button('main button', 'Monday'))
      for (const day of ['Monday', 'Tuesday', 'Wednesday', 'Thursday', 'Friday', 'Saturday']) await click(day)
      await window.__ttFlushSchedule()
      return window.__ttFixture.counts
    }
    if (!['navigation', 'downloads', 'torrent', 'search', 'networks', 'slow_state'].includes(scenario)) throw new Error('Unknown stress scenario')
    await navigate({ navigation: 'Overview', downloads: 'Downloads', torrent: 'Downloads', search: 'Search', networks: 'Networks', slow_state: 'Overview' }[scenario])
    if (scenario === 'torrent') {
      const torrent = await until(() => button('main button', 'Fixture download 0000'))
      torrent.click()
      await until(() => document.querySelector('[role=dialog]')?.textContent.includes('Fixture download 0000'))
      await until(() => button('[role=dialog] button', 'Peers')).then(control => control.click())
      await until(() => document.querySelector('[aria-label="Torrent peers"] [role=cell]'))
    }
    // @personal-begin
    if (scenario === 'search') {
      const field = await until(() => document.querySelector('input[placeholder="Search torrents"]'))
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value').set.call(field, 'offline fixture')
      field.dispatchEvent(new Event('input', { bubbles: true }))
      await until(() => field.form?.querySelector('button[type=submit]:not(:disabled)')).then(button => button.click())
      await until(() => document.querySelector('main')?.textContent.includes('Search fixture result 0'))
    }
    // @personal-end
    for (const key of Object.keys(window.__ttFixture.counts)) window.__ttFixture.counts[key] = 0
    const delays = [], frames = [], tasks = []
    const observer = new PerformanceObserver(list => tasks.push(...list.getEntries().map(e => e.duration)))
    if (PerformanceObserver.supportedEntryTypes.includes('longtask')) observer.observe({ type: 'longtask' })
    let last = 0
    let frame
    const sample = t => { if (last) frames.push(t - last); last = t; frame = requestAnimationFrame(sample) }
    frame = requestAnimationFrame(sample)
    const control = setInterval(() => { delays.push(performance.now() - expected); expected = performance.now() + 16 }, 16)
    let expected = performance.now() + 16
    let nodes
    try {
      if (scenario === 'navigation') {
        const timings = []
        for (const page of [...pages.slice(1), ...pages]) timings.push(await navigate(page))
        return { navigationMs: stats(timings), ...metrics() }
      }
      if (scenario === 'downloads' || scenario === 'torrent' || scenario === 'search') {
        const root = scenario === 'torrent' ? document.querySelector('[role=dialog]') : document.querySelector('main')
        const scroller = [root, ...root.querySelectorAll('div')].find(el =>
          el.clientHeight > 70 && el.scrollHeight > el.clientHeight + 20 && /auto|scroll/.test(getComputedStyle(el).overflowY))
        if (!scroller) throw new Error('Expected scrollable list for ' + scenario)
        for (let i = 0; i < 100; i++) {
          scroller.scrollTop = i < 50 ? i * 130 : (100 - i) * 130
          await sleep(30)
        }
        nodes = root.querySelectorAll('*').length
        if (scenario === 'torrent') document.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true }))
      } else {
        if (scenario === 'slow_state') window.__ttFixture.setDelay(1450)
        await sleep(5200)
      }
      return metrics()
    } finally {
      clearInterval(control)
      cancelAnimationFrame(frame)
      observer.disconnect()
      window.__ttFixture.setDelay(0)
    }
    function metrics() {
      return { scenario, frames: stats(frames), timerDrift: stats(delays), longTasks: stats(tasks),
        nodes: nodes ?? document.querySelectorAll('*').length, fixture: { ...window.__ttFixture.counts } }
    }
  }
  async function click(label) {
    if (typeof label !== 'string' || !label.trim()) throw new Error('Button label required')
    const el = buttons('[role=dialog] button, main button, aside button').find(b =>
      (b.getAttribute('aria-label') || b.textContent).trim() === label.trim() && !b.disabled)
    if (!el) throw new Error('Enabled button not found')
    el.click()
    return snapshot()
  }
  function scroll(position) {
    const dialog = document.querySelector('[role=dialog]')
    const root = dialog ?? document.querySelector('main')
    const area = [root, ...root.querySelectorAll('div')].find(el =>
      el.clientHeight > 70 && el.scrollHeight > el.clientHeight + 20 && /auto|scroll/.test(getComputedStyle(el).overflowY))
    if (!area) throw new Error('No scrollable area')
    if (position === 'top') area.scrollTop = 0
    else if (position === 'bottom') area.scrollTop = area.scrollHeight
    else area.scrollTop += position === 'next' ? area.clientHeight : -area.clientHeight
    return { top: area.scrollTop, total: area.scrollHeight, height: area.clientHeight }
  }
  function type(args) {
    const candidates = [...document.querySelectorAll('main input, main textarea, [role=dialog] input')]
    const input = candidates.find(el =>
      [el.getAttribute('aria-label'), el.placeholder, el.closest('label')?.firstChild?.textContent?.trim()].includes(args.label) &&
      !el.disabled && !el.readOnly && (el instanceof HTMLTextAreaElement || el.type === 'text' || el.type === 'search'))
    if (!input) throw new Error('Editable text field not found')
    Object.getOwnPropertyDescriptor(input instanceof HTMLTextAreaElement ? HTMLTextAreaElement.prototype : HTMLInputElement.prototype, 'value').set.call(input, args.text)
    input.dispatchEvent(new Event('input', { bubbles: true }))
    return { label: args.label }
  }
  window.__ttUi = { navigate, snapshot, click, stress, scroll, type }
})()
