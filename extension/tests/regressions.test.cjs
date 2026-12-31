const assert = require('node:assert/strict')
const { createCipheriv, createDecipheriv, createECDH, createHash, createHmac, webcrypto } = require('node:crypto')
const fs = require('node:fs')
const path = require('node:path')
const test = require('node:test')
const vm = require('node:vm')

function extension(fetch, browser = { storage: { local: { get: async () => ({}) } } }) {
  const context = vm.createContext({
    fetch, browser, crypto: webcrypto, TextEncoder, TextDecoder, URL, AbortSignal,
    Uint8Array, atob, btoa, setTimeout, Date
  })
  const run = (source) => vm.runInContext(source, context)
  run(fs.readFileSync(path.join(__dirname, '../src/common.js'), 'utf8'))
  return run
}

test('a process that only imitates the app never gets the download', async () => {
  const run = extension(async (url, opts) => {
    assert.equal(opts.redirect, 'error')
    if (new URL(url).pathname === '/probe') {
      return Response.json({ ticket: '0'.repeat(24), proof: '0'.repeat(64) })
    }
    assert.equal(new URL(url).pathname, '/ping')
    return Response.json({ app: 'twintunnel', api: 2 })
  }, { storage: { local: { get: async () => ({ pairing: { contextConsent: true, id: '1'.repeat(32), key: '2'.repeat(64) } }) } } })
  assert.equal(await run('send(() => { throw Error("The browser data must stay local") })'), 'pair')
})

test('pairing displays the shared code and survives temporary status failures', async () => {
  const peer = createECDH('prime256v1')
  const publicKey = peer.generateKeys()
  const digest = (data) => createHash('sha256').update(data).digest('hex')
  const id = '1'.repeat(32)
  let committed
  let secret
  let code
  let saved
  let polls = 0
  const run = extension(async (url, opts) => {
    const { port, pathname } = new URL(url)
    if (port !== '19488') return new Response(null, { status: 404 })
    if (pathname === '/ping') return Response.json({ app: 'twintunnel', api: 2 })
    const message = JSON.parse(opts.body)
    if (pathname === '/pair') {
      committed = message.commitment
      return Response.json({ id, commitment: digest(publicKey) })
    }
    assert.equal(message.id, id)
    if (pathname === '/pair/reveal') {
      const client = Buffer.from(message.public, 'hex')
      assert.equal(digest(client), committed)
      secret = createHmac('sha256', peer.computeSecret(client)).update('TwinTunnel bridge v2').digest()
      return Response.json({ public: publicKey.toString('hex') })
    }
    assert.equal(pathname, '/pair/status')
    assert.equal(saved, undefined)
    assert.equal(code, createHmac('sha256', secret).update('pair code').digest('hex').slice(0, 8).toUpperCase())
    if (++polls === 1) throw Error('Status request timed out')
    if (polls === 2) return new Response(null, { status: 503 })
    return Response.json({ proof: createHmac('sha256', secret).update(`paired:${id}`).digest('hex') })
  }, { storage: { local: { set: async ({ pairing }) => { saved = pairing } } } })
  await run('pairBridge')((shown) => { code = shown })
  assert.equal(saved.contextConsent, true)
  assert.equal(saved.id, id)
  assert.equal(saved.key, secret.toString('hex'))
  assert.equal(polls, 3)
})

test('bridge requests and receipts stay authenticated after the app proves its identity', async () => {
  const secret = Buffer.alloc(32, 7)
  const id = '1'.repeat(32)
  const mac = (message) => createHmac('sha256', secret).update(message).digest()
  let probes = 0
  let opened = 0
  let fakeReceipt = true
  const run = extension(async (url, opts) => {
    const { port, pathname } = new URL(url)
    if (port !== '19488') return new Response(null, { status: 403 })
    assert.equal(opts.redirect, 'error')
    const wire = JSON.parse(opts.body)
    assert.equal(wire.id, id)
    if (pathname === '/probe') {
      assert.equal(wire.proof, mac(`client:${wire.nonce}`).toString('hex'))
      const ticket = (++probes).toString(16).padStart(24, '0')
      return Response.json({ ticket, proof: mac(`server:${wire.nonce}:${ticket}`).toString('hex') })
    }
    const iv = Buffer.from(wire.ticket, 'hex')
    const bytes = Buffer.from(wire.box, 'base64')
    const request = createDecipheriv('aes-256-gcm', mac('request'), iv)
    request.setAAD(Buffer.from(pathname))
    request.setAuthTag(bytes.subarray(-16))
    const body = JSON.parse(Buffer.concat([request.update(bytes.subarray(0, -16)), request.final()]))
    if (pathname === '/add') assert.equal(body.url, 'https://example.invalid/private')
    else {
      assert.equal(pathname, '/confirm')
      assert.equal(body.token, 'test-offer')
      opened++
    }
    // A replacement process cannot forge an accepted offer.
    if (fakeReceipt) return Response.json({ code: 200, out: { token: 'test-offer' } })
    const cipher = createCipheriv('aes-256-gcm', mac('response'), iv)
    cipher.setAAD(Buffer.from(pathname))
    const out = Buffer.concat([cipher.update(JSON.stringify({ code: 200, out: { token: 'test-offer' } })), cipher.final(), cipher.getAuthTag()])
    return Response.json({ box: out.toString('base64') })
  }, { storage: { local: { get: async () => ({ pairing: { contextConsent: true, id, key: secret.toString('hex') } }) } } })
  const request = 'send(() => ({ url: "https://example.invalid/private" }))'
  assert.equal(await run(request), 'kept')
  fakeReceipt = false
  assert.equal(await run(`(async () => confirm(await ${request}))()`), 'taken')
  assert.equal(opened, 1)
  assert.equal(probes, 3)
})

test('a torrent stream without a length is cancelled at the size limit', async () => {
  let produced = 0
  let cancelled = false
  const run = extension(async () => new Response(new ReadableStream({
    pull(controller) {
      produced++
      const data = new Uint8Array(1024 * 1024)
      data[0] = 0x64
      controller.enqueue(data)
    },
    cancel() { cancelled = true }
  })))
  assert.equal(await run('fetchTorrent("https://example.invalid/large.torrent")'), null)
  assert.ok(produced <= 6)
  assert.ok(cancelled)
})

test('closed and expired tabs leave the captured tab table', async () => {
  const events = {}
  const event = (name) => ({ addListener: (listener) => { events[name] = listener } })
  const browser = {
    action: { setBadgeText: async () => {}, setIcon: async () => {}, setTitle: async () => {} },
    alarms: { onAlarm: event('alarm') },
    contextMenus: { onClicked: event('menu') },
    downloads: { onCreated: event('download') },
    runtime: { onInstalled: event('install'), onStartup: event('startup'), onMessage: event('message') },
    storage: { onChanged: event('storage'), local: { get: async () => ({}) } },
    tabs: { onCreated: event('created'), onRemoved: event('removed') }
  }
  const run = extension(async () => new Response(null, { status: 404 }), browser)
  run(fs.readFileSync(path.join(__dirname, '../src/background.js'), 'utf8'))
  events.created({ id: 1 })
  events.created({ id: 2 })
  events.created({ id: 3 })
  events.removed(1)
  run('openedAt.set(2, Date.now() - 31_000)')
  events.alarm({ name: 'check-twintunnel' })
  assert.equal(run('openedAt.size'), 1)
  assert.equal(run('openedAt.has(3)'), true)
})

test('legacy pairings cannot collect any browser context until approved', async () => {
  let touched = false
  const run = extension(async () => { touched = true }, {
    storage: { local: { get: async () => ({ pairing: { id: 'old' } }) } }
  })
  assert.equal(await run('send')(() => { touched = true }), 'pair')
  assert.equal(touched, false)
})
