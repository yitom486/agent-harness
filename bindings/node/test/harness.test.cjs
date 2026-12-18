const { test } = require('node:test')
const assert = require('node:assert/strict')
const { mkdtempSync, existsSync, readFileSync, rmSync } = require('node:fs')
const { tmpdir } = require('node:os')
const { resolve, join } = require('node:path')
const { setTimeout: delay } = require('node:timers/promises')
const { Harness } = require('..')

function setup(t, capability = 'ptc', codeMode = 'on') {
  const dir = mkdtempSync(join(tmpdir(), 'agent-harness-'))
  t.after(() => rmSync(dir, { recursive: true, force: true }))
  const fixtures = resolve(__dirname, '../../../tests/fixtures')
  const engine = {
    program: 'node',
    args: [join(fixtures, 'node_modules/@yitom/acp-client/dist/sidecar.cjs')],
    cwd: dir,
    engineRuntime: 'custom',
    customCommand: 'node',
    customArgs: [join(fixtures, 'agent.mjs'), dir, capability],
    dataDir: join(dir, 'runtime'),
    codeMode,
    timeouts: { handshakeMs: 5000, promptMs: 8000, closeMs: 2000 },
  }
  const key = { workspace: 'w', principal: 'user', channel: 'topic', name: 'reading' }
  const db = new Harness(join(dir, 'db'))
  return { dir, db, key, agent: { engine, key, profile: 'demo' } }
}

for (const [support, mode, expected] of [
  ['ptc', 'on', 'ptc'],
  ['ptc', 'off', 'native'],
  ['none', 'on', 'native'],
]) {
  test('capability ' + support + ' with mode ' + mode, async (t) => {
    const { dir, db, agent } = setup(t, support, mode)
    assert.equal(await db.run({ op: 'ask', ...agent, request: 'one', input: 'hello' }), 'hello')
    assert.equal(readFileSync(join(dir, 'mode'), 'utf8'), expected)
  })
}

test('persisted queue and live memory permissions across handles', async (t) => {
  const { dir, db, key, agent } = setup(t)
  const reader = new Harness(join(dir, 'db'))
  const prompt = { ...agent, request: 'one', input: 'hello' }
  assert.equal((await db.run({ op: 'enqueue', ...prompt })).kind, 'queued')
  assert.equal((await reader.run({ op: 'runNext', ...agent })).output, 'hello')
  assert.equal(await db.run({ op: 'ask', ...prompt }), 'hello')
  assert.equal((await db.run({ op: 'history', key })).length, 1)
  assert.equal(await db.run({ op: 'runNext', ...agent }), null)
  const id = await db.run({ op: 'remember', key, request: 'one', text: 'note' })
  const main = { ...key, channel: 'main' }
  const query = { op: 'searchMemory', key: main, query: 'note', limit: 5 }
  await assert.rejects(reader.run(query), /denied/)
  await db.run({
    op: 'setToolAccess',
    key: main,
    server: 'agent-harness-memory',
    tool: 'memory_search',
    allow: true,
  })
  assert.deepEqual(await reader.run(query), [])
  const grant = { op: 'setMemoryAccess', key: main, source: key, allow: true }
  await db.run(grant)
  assert.equal((await reader.run(query))[0].id, id)
  await db.run({ ...grant, allow: false })
  assert.deepEqual(await reader.run(query), [])
  await assert.rejects(db.run({ op: 'history', key, untrusted: 'oops' }), /invalid/)
  await assert.rejects(
    db.run({ op: 'runNext', ...agent, engine: { ...agent.engine, autoApprovePermissions: true } }),
    /unsupported/,
  )
})

test('abort reaches the active engine', async (t) => {
  const { dir, db, key, agent } = setup(t)
  const ctl = new AbortController()
  const outcome = assert.rejects(
    db.run({ op: 'ask', ...agent, request: 'stop', input: 'wait' }, ctl.signal),
    /cancelled/,
  )
  for (let i = 0; i < 250 && !existsSync(join(dir, 'waiting')); i++) await delay(20)
  ctl.abort()
  await outcome
  assert.equal((await db.run({ op: 'status', key, request: 'stop' })).kind, 'cancelled')
})
