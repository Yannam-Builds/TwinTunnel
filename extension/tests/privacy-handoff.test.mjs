// Runs the extension's scripts against a simulated browser. No network: fetch always fails.
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { test } from 'node:test'
import vm from 'node:vm'

const read = (path) => readFileSync(new URL(`../${path}`, import.meta.url), 'utf8')
const START = '2030-01-01T00:00:00.000Z'
const URL_ = 'https://files.example/a.bin'

function browser({ store = {}, items = [], chromium = false, broken = [] } = {}) {
  const listeners = {}
  const event = (name) => ({ addListener: (f) => { listeners[name] = f } })
  const change = (name, patch) => async (id) => {
    const item = items.find((x) => x.id === id)
    if (!item || broken.includes(name)) throw Error(`${name} failed`)
    Object.assign(item, patch)
  }
  const api = {
    storage: {
      onChanged: event('changed'),
      local: {
        get: async (keys) => {
          if (keys === null) return { ...store }
          const wanted = typeof keys === 'string' ? { [keys]: undefined } : keys
          return Object.fromEntries(Object.entries({ ...wanted, ...store }).filter(([k, v]) => k in wanted && v !== undefined))
        },
        set: async (patch) => void Object.assign(store, patch),
        remove: async (key) => void delete store[key]
      }
    },
    downloads: {
      onCreated: event('created'),
      ...(chromium && { onDeterminingFilename: event('determining') }),
      search: async (q) => items.filter((x) => (q.id === undefined || x.id === q.id) && (q.paused === undefined || x.paused === q.paused)).map((x) => ({ ...x })),
      // Firefox reports a paused download as interrupted
      pause: change('pause', { paused: true, state: 'interrupted' }),
      resume: change('resume', { paused: false, state: 'in_progress' }),
      cancel: change('cancel', { paused: false, state: 'interrupted' }),
      erase: async ({ id }) => void items.splice(items.findIndex((x) => x.id === id), 1)
    },
    action: { setIcon: async () => {}, setTitle: async () => {}, setBadgeText: async () => {} },
    tabs: { query: async () => [], remove: async () => {}, onCreated: event('tab'), onRemoved: event('untab') },
    contextMenus: { onClicked: event('menu') },
    alarms: { onAlarm: event('alarm') },
    runtime: { onInstalled: event('installed'), onStartup: event('startup'), onMessage: event('message') },
    cookies: { getAll: async () => [] }
  }
  const ctx = vm.createContext({
    browser: api, URL, TextEncoder, TextDecoder, AbortSignal, crypto, btoa, atob,
    navigator: { userAgent: 'Firefox/130' },
    setTimeout: (f) => setTimeout(f, 0),
    fetch: async () => { throw Error('no network in tests') }
  })
  vm.runInContext(read('src/common.js'), ctx)
  return { ctx, store, items, listeners, run: (code) => vm.runInContext(code, ctx) }
}

/** The background script, with an app that offers a token and answers `answer`. */
function background(options = {}) {
  const b = browser(options)
  b.sent = 0
  b.ctx.reach = async () => 'ok'
  b.ctx.send = async () => { b.sent++; return { token: 't' } }
  b.ctx.confirm = async () => { b.atConfirm = b.items.map((x) => ({ ...x })); return options.answer ?? 'taken' }
  b.run(read('src/background.js'))
  return b
}
const download = (more) => ({ id: 1, url: URL_, startTime: START, state: 'in_progress', paused: false, incognito: false, ...more })
const heldKeys = (store) => Object.keys(store).filter((k) => k.startsWith('held:'))

test('capture is off until chosen, and an explicit choice is kept', async () => {
  assert.equal((await browser().ctx.loadSettings()).capture, false)
  assert.equal((await browser({ store: { capture: true } }).ctx.loadSettings()).capture, true)
  const b = background({ items: [download()] })
  assert.equal(await b.ctx.capture(download()), false)
  assert.equal(b.sent, 0)
})

test('private and container downloads stay in the browser, .torrent files included', async () => {
  for (const where of [{ incognito: true }, { cookieStoreId: 'firefox-private' }, { cookieStoreId: 'firefox-container-2' }]) {
    for (const url of [URL_, 'https://files.example/a.torrent']) {
      const item = download({ url, ...where })
      const b = background({ store: { capture: true }, items: [item] })
      assert.equal(await b.ctx.capture(item), false)
      assert.equal(b.sent, 0)
      assert.equal(item.paused, false)
    }
  }
  const b = background({ store: { capture: true }, items: [download()] })
  assert.equal(await b.ctx.capture(download({ cookieStoreId: 'firefox-default' })), true)
})

test('the context menu refuses private, container and unknown tabs, and says so', async () => {
  for (const tab of [{ incognito: true }, { cookieStoreId: 'firefox-container-1' }, undefined]) {
    const b = background()
    await b.ctx.sendLink({ linkUrl: URL_ }, tab)
    assert.equal(b.sent, 0)
    assert.equal(b.store.notice, 'isolated')
  }
  const b = background()
  await b.ctx.sendLink({ linkUrl: URL_ }, { incognito: false })
  assert.equal(b.sent, 1)
  assert.equal(b.store.notice, undefined)
})

test('a taken download is held while the app decides, then removed from Firefox', async () => {
  const b = background({ store: { capture: true }, items: [download()] })
  assert.equal(await b.ctx.capture(download()), true)
  assert.equal(b.atConfirm[0].paused, true)
  assert.equal(b.items.length, 0)
  assert.deepEqual(heldKeys(b.store), [])
  assert.equal(b.store.notice, undefined)
})

test('a refused download carries on quietly, and an unknown answer is reported', async () => {
  for (const [answer, notice] of [['refused', undefined], ['unknown', 'unknown']]) {
    const b = background({ store: { capture: true }, items: [download()], answer })
    assert.equal(await b.ctx.capture(download()), false)
    assert.equal(b.items[0].state, 'in_progress')
    assert.equal(b.store.notice, notice)
    assert.deepEqual(heldKeys(b.store), [])
  }
})

test('a download that cannot resume is reported and remembered', async () => {
  const b = background({ store: { capture: true }, items: [download()], answer: 'refused', broken: ['resume'] })
  await b.ctx.capture(download())
  assert.equal(b.store.notice, 'stuck')
  assert.deepEqual(heldKeys(b.store), [`held:${START}`])
})

test('a failed cancel is reported, not resumed, and tried again after a restart', async () => {
  const b = background({ store: { capture: true }, items: [download()], broken: ['cancel'] })
  await b.ctx.capture(download())
  assert.equal(b.store.notice, 'both')
  assert.equal(b.items[0].paused, true)
  assert.equal(b.store[`held:${START}`], 'taken')

  const again = background({ store: b.store, items: [{ ...b.items[0], id: 9 }] })
  await again.run('recovered')
  assert.equal(again.items.length, 0)
  assert.deepEqual(heldKeys(again.store), [])
})

test('a restart resumes only the download that was held, whatever its new id', async () => {
  const mine = download({ id: 7, state: 'interrupted', paused: true })
  const users = download({ id: 1, state: 'interrupted', paused: true, startTime: '2029-01-01T00:00:00.000Z' })
  const b = background({ store: { [`held:${START}`]: 'asked' }, items: [users, mine] })
  await b.run('recovered')
  assert.equal(mine.paused, false)
  assert.equal(users.paused, true)
  assert.equal(b.store.notice, 'unknown')
  assert.deepEqual(heldKeys(b.store), [])
})

test('Chromium lets a download go on, and says so, if it cannot be cancelled', async () => {
  const b = background({ store: { capture: true }, items: [download()], chromium: true, broken: ['cancel'] })
  await new Promise((suggest) => b.listeners.determining(download(), suggest))
  assert.equal(b.store.notice, 'both')
  assert.deepEqual(heldKeys(b.store), [])
})

test('confirm tells an absent app from a lost answer', async () => {
  const outcome = async (proofs, answers) => {
    const { ctx } = browser()
    ctx.prove = async () => proofs.shift() ?? null
    ctx.exchange = async () => {
      const code = answers.shift()
      if (!code) throw Error('lost')
      return { code }
    }
    return ctx.confirm({ token: 't' })
  }
  assert.equal(await outcome([], []), 'refused') // never asked: the app can't have it
  assert.equal(await outcome([{}], [200]), 'taken')
  assert.equal(await outcome([{}], [410]), 'refused')
  assert.equal(await outcome([{}, {}], [0, 200]), 'taken')
  assert.equal(await outcome([{}, {}], [0, 410]), 'unknown') // the app restarted in between
  assert.equal(await outcome([{}, {}, {}], []), 'unknown')
})

test('unpairing drops the key here only after the app says it dropped its own', async () => {
  const pairing = { id: 'synthetic', key: 'synthetic' }
  const attempt = async (server, exchange) => {
    const { ctx, store } = browser({ store: { pairing } })
    ctx.connection = async () => server
    ctx.exchange = exchange
    return [await ctx.unpairBridge(), 'pairing' in store]
  }
  let path
  assert.deepEqual(await attempt({}, async (_, p) => { path = p; return { code: 200 } }), ['ok', false])
  assert.equal(path, '/unpair')
  assert.deepEqual(await attempt({}, async () => ({ code: 503 })), ['unknown', true])
  assert.deepEqual(await attempt({}, async () => { throw Error('lost') }), ['unknown', true])
  assert.deepEqual(await attempt('closed'), ['closed', true])
  assert.deepEqual(await attempt('pair'), ['pair', true])
})

test('pairing starts from an unticked consent box, and every control has a tip', () => {
  const options = read('src/options.html')
  assert.match(options, /<input type="checkbox" id="consent" \/>/)
  assert.match(options, /<button[^>]*id="pair" disabled/)
  for (const html of [options, read('src/popup.html')]) {
    // a control inside a label shows the label's tip
    const loose = html.replace(/<label[^>]*\stitle="[^"]+"[^>]*>[\s\S]*?<\/label>/g, '')
    for (const [control] of loose.matchAll(/<(?:button|input|select)\b[^>]*>/g)) assert.match(control, /\stitle="[^"]+"/)
  }
})

test('the manifest asks only for what is used', () => {
  assert.deepEqual(JSON.parse(read('manifest.base.json')).permissions, ['alarms', 'downloads', 'contextMenus', 'cookies', 'storage'])
})

test('recovery leaves ambiguous, private and container downloads paused', async () => {
  for (const phase of ['asked', 'taken']) {
    for (const cases of [[{}, { id: 2 }], [{ incognito: true }], [{ cookieStoreId: 'firefox-container-1' }]]) {
      const items = cases.map((extra) => download({ ...extra, paused: true, state: 'interrupted' }))
      const b = background({ store: { ['held:' + START]: phase }, items })
      await b.run('recovered')
      assert.equal(items.length, cases.length)
      assert.ok(items.every((x) => x.paused))
      assert.equal(b.store.notice, 'unknown')
      assert.deepEqual(heldKeys(b.store), [])
    }
  }
})
