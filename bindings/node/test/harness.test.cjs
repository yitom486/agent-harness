const { test } = require('node:test')
const assert = require('node:assert/strict')
const { mkdtempSync, existsSync, readFileSync, rmSync } = require('node:fs')
const { tmpdir } = require('node:os')
const { resolve, join } = require('node:path')
const { setTimeout: delay } = require('node:timers/promises')
const { Harness, controlSession } = require('..')

function setup(t, capability = 'ptc', codeMode = 'on') {
  const dir = mkdtempSync(join(tmpdir(), 'turnforge-'))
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
    server: 'turnforge-memory',
    tool: 'memory_search',
    allow: true,
  })
  assert.deepEqual(await reader.run(query), [])
  const grant = { op: 'setMemoryAccess', key: main, source: key, allow: true }
  await db.run(grant)
  const [note] = await reader.run(query)
  assert.equal(note.id, id)
  assert.equal(note.author, 'host')
  assert.equal(note.revision, 1)
  assert.ok(note.createdAtMs > 0)
  const edit = { op: 'reviseMemory', key, request: 'one', id, revision: 1, text: '日本語 note' }
  assert.equal(await db.run(edit), 2)
  assert.equal(await reader.run(edit), null)
  const [updated] = await reader.run({ ...query, query: 'note 日本語', allTerms: true })
  assert.equal(updated.revision, 2)
  assert.equal(updated.updatedRequest, 'one')
  assert.ok(updated.updatedAtMs >= note.createdAtMs)
  assert.equal(await db.run({ op: 'forgetRevision', key, id, revision: 1 }), false)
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

function sharedOptions({ key, engine, profile }) {
  return { workspace: key.workspace, principal: key.principal, profile, engine }
}

async function waitFor(condition) {
  for (let i = 0; i < 250; i++) {
    if (condition()) return
    await delay(20)
  }
  assert.fail('condition not met within five seconds')
}

function processes(dir) {
  return readFileSync(join(dir, 'processes'), 'utf8')
    .trim()
    .split('\n')
    .map((line) => JSON.parse(line))
}
function alive(pid) {
  try {
    process.kill(pid, 0)
    return true
  } catch (error) {
    if (error.code === 'ESRCH') return false
    throw error
  }
}

test('shared bridge isolates concurrent turns and cancellation, then shuts down', async (t) => {
  const { db, agent, key, dir } = setup(t)
  const shared = db.shareAcp(sharedOptions(agent))
  t.after(() => shared.close())
  const controller = new AbortController()
  const blocked = assert.rejects(
    shared.run({ op: 'ask', key, request: 'a', input: 'wait' }, controller.signal),
    /cancelled/,
  )
  await waitFor(() => existsSync(join(dir, 'waiting')))
  const other = { ...key, name: 'different' }
  const prompt = { op: 'ask', key: other, request: 'a', input: 'first' }
  assert.equal(await shared.run(prompt), 'first')
  controller.abort()
  await blocked
  assert.equal((await db.run({ op: 'status', key, request: 'a' })).kind, 'cancelled')
  assert.equal(await shared.run(prompt), 'first')
  await shared.run({ op: 'enqueue', key: other, request: 'b', input: 'next' })
  assert.equal((await shared.run({ op: 'runNext', key: other })).output, 'first|next')
  assert.equal(await shared.run({ op: 'ask', key, request: 'b', input: 'clean' }), 'clean')
  const pids = processes(dir)
  assert.equal(pids.length, 1)
  assert.equal(readFileSync(join(dir, 'calls'), 'utf8').match(/session\/prompt/g).length, 4)
  assert.ok(alive(pids[0].bridge))
  await Promise.all([shared.close(), shared.close()])
  await assert.rejects(shared.run(prompt), /closed/)
  await waitFor(() => !alive(pids[0].bridge) && !alive(pids[0].agent))
})

test('shared handles reject mismatched owners and unsupported runtimes', async (t) => {
  const { db, key, agent, dir } = setup(t)
  const options = sharedOptions(agent)
  assert.throws(
    () => db.shareAcp({ ...options, engine: { ...agent.engine, engineRuntime: 'pi-native' } }),
    /pi-native/,
  )
  const shared = db.shareAcp(options)
  t.after(() => shared.close())
  for (const changed of [{ principal: 'other' }, { workspace: 'other' }]) {
    await assert.rejects(
      shared.run({ op: 'ask', key: { ...key, ...changed }, request: 'x', input: 'text' }),
      /denied/,
    )
  }
  await assert.rejects(shared.run({ op: 'ask', ...agent, request: 'x', input: 'text' }), /invalid/)
  assert.equal(existsSync(join(dir, 'processes')), false)
  assert.deepEqual(await db.run({ op: 'history', key }), [])
})

test('closing an active shared handle cancels and drains work', async (t) => {
  const { db, key, agent, dir } = setup(t)
  const shared = db.shareAcp(sharedOptions(agent))
  t.after(() => shared.close())
  const result = assert.rejects(
    shared.run({ op: 'ask', key, request: 'a', input: 'wait' }),
    /cancelled/,
  )
  await waitFor(() => existsSync(join(dir, 'waiting')))
  await shared.close()
  await result
  assert.equal((await db.run({ op: 'status', key, request: 'a' })).kind, 'cancelled')
  await waitFor(() => !alive(processes(dir)[0].bridge))
})

test('matching engine settings do not pool across distinct owners', async (t) => {
  const { db, agent, key, dir } = setup(t)
  const alice = db.shareAcp(sharedOptions(agent))
  const bob = db.shareAcp({ ...sharedOptions(agent), principal: 'other' })
  const other = { ...key, principal: 'other' }
  try {
    const prompt = { op: 'ask', request: 'a' }
    assert.equal(await alice.run({ ...prompt, key, input: 'one' }), 'one')
    assert.equal(await bob.run({ ...prompt, key: other, input: 'two' }), 'two')
    const [first, second] = processes(dir)
    assert.notEqual(first.bridge, second.bridge)
    await alice.close()
    assert.ok(alive(second.bridge))
    const next = { op: 'ask', request: 'b', key: other, input: 'three' }
    assert.equal(await bob.run(next), 'two|three')
    assert.equal(processes(dir).length, 2)
  } finally {
    await Promise.all([alice.close(), bob.close()])
  }
})

test('workflow recovers a completed ACP receipt without another prompt', async (t) => {
  const { db, key, dir, agent } = setup(t)
  const scope = { key, run: 'import' }
  const steps = [{ id: 'extract', input: 'page' }, { id: 'save', input: 'page-id' }]
  await db.run({ op: 'startWorkflow', ...scope, steps })
  const { ticket, step, effectId } = await db.run({ op: 'claimStep', ...scope })
  await db.run({ op: 'updateStep', ...scope, ticket, action: 'dispatch' })
  await db.run({ op: 'ask', ...agent, request: effectId, input: step.input })

  // Simulate a host restart after the ACP reply, before checkpointing.
  const reopened = new Harness(join(dir, 'db'))
  const pending = await reopened.run({ op: 'pendingStep', ...scope })
  assert.equal(pending.dispatched, true)
  assert.equal(pending.effectId, effectId)
  await assert.rejects(reopened.run({ op: 'claimStep', ...scope }))
  const state = await reopened.run({ op: 'status', key, request: pending.effectId })
  assert.deepEqual(state, { kind: 'done', output: 'page' })
  await reopened.run({ op: 'updateStep', ...scope, ticket: pending.ticket,
    action: { complete: { output: state.output } } })
  assert.deepEqual(await db.run({ op: 'workflow', ...scope }), [
    { id: 'extract', state }, { id: 'save', state: { kind: 'queued' } },
  ])
  assert.equal((await db.run({ op: 'history', key })).length, 1)
  await db.run({ op: 'cancelWorkflow', ...scope })
  const { workspace, principal, channel } = key
  assert.deepEqual(await db.run({ op: 'unfinishedWorkflows', workspace, principal, channel }), [])
})

test('graph expansion and concurrent claims share one persisted limit', async (t) => {
  const { db, key, dir } = setup(t)
  const job = { key, run: 'graph' }
  const task = (id, dependsOn = []) => ({ id, input: id, dependsOn })
  const ops = (op) => ({ op, ...job })
  const update = (ticket, action) => db.run({ ...ops('updateStep'), ticket, action })
  await db.run({ ...ops('startGraph'), parallelism: 2, tasks: [task('plan'), task('join', ['plan'])] })
  const { ticket } = await db.run(ops('claimStep'))
  await update(ticket, 'dispatch')
  await update(ticket, { expand: { output: 'plan', tasks: ['x', 'y', 'z'].map(id => task(id)) } })
  const attempts = await Promise.allSettled(Array.from({ length: 5 }, () =>
    new Harness(join(dir, 'db')).run(ops('claimStep'))))
  assert.equal(attempts.filter(x => x.status === 'fulfilled').length, 2)
  const pending = await db.run(ops('pendingSteps'))
  assert.deepEqual(pending.map(p => p.id), ['x', 'y'])
  await assert.rejects(db.run(ops('pendingStep')), /multiple active/)
  for (const p of pending) {
    await update(p.ticket, 'dispatch')
    await update(p.ticket, { complete: { output: p.id } })
  }
  const last = await db.run(ops('claimStep'))
  assert.equal(last.step.id, 'z')
  await assert.rejects(db.run(ops('claimStep')), /unresolved/)
  await update(last.ticket, 'dispatch')
  await update(last.ticket, { complete: { output: 'z' } })
  assert.equal((await db.run(ops('claimStep'))).step.id, 'join')
})

test('workflow reservations and backoff are durable across native handles', async (t) => {
  const { db, dir, key } = setup(t)
  const job = { key, run: 'limited' }
  const policy = {
    maxSteps: 2, maxDispatches: 3, maxAttempts: 2,
    timeoutMs: 5000, backoffMs: 60000, maxBackoffMs: 90000,
    tokens: { total: 900, perAttempt: 300 },
    costMicros: { total: 3000, perAttempt: 1500 },
  }
  const steps = [{ id: 'first', input: 'input' }]
  await db.run({ op: 'startWorkflow', ...job, steps, policy })
  const claim = await db.run({ op: 'claimStep', ...job })
  assert.equal(claim.attempt, 1)
  assert.deepEqual(claim.policy, policy)
  const update = { op: 'updateStep', ...job, ticket: claim.ticket }
  await db.run({ ...update, action: 'dispatch' })
  await db.run({ ...update, action: 'retryAfterNoEffect' })
  const other = new Harness(join(dir, 'db'))
  const usage = await other.run({ op: 'workflowUsage', ...job })
  assert.equal(usage.traceId, claim.traceId)
  assert.equal(usage.dispatches, 1)
  assert.equal(usage.reservedTokens, 300)
  assert.equal(usage.reservedCostMicros, 1500)
  assert.ok(usage.nextRetryAtMs > Date.now())
  await assert.rejects(other.run({ op: 'claimStep', ...job }), /retry deferred/)
  await assert.rejects(other.run({ op: 'startWorkflow', ...job, steps }), /different plan/)
})

const image = {
  mimeType: 'image/png',
  data: 'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=',
}

test('queued image survives reopen and cannot be replayed as text', async (t) => {
  const { db, dir, key, agent } = setup(t)
  const prompt = { ...agent, request: 'page', input: 'photo', images: [image] }
  await db.run({ op: 'enqueue', ...prompt })
  const reopened = new Harness(join(dir, 'db'))
  const turn = await reopened.run({ op: 'runNext', ...agent })
  assert.equal(turn.output, image.data)
  assert.equal(turn.images[0].mimeType, image.mimeType)
  assert.equal(turn.images[0].sha256.length, 64)
  assert.equal(turn.images[0].data, undefined)
  assert.deepEqual((await db.run({ op: 'history', key }))[0].images, turn.images)
  assert.equal(await db.run({ op: 'ask', ...prompt }), image.data)
  await assert.rejects(db.run({ op: 'ask', ...prompt, images: [] }), /different input/)
  await assert.rejects(db.run({ op: 'ask', ...prompt, request: 'bad', images: [{ ...image, mimeType: 'image/jpeg' }] }))
  assert.equal(await db.run({ op: 'status', key, request: 'bad' }), null)
})

test('live events arrive before approval and completed replay emits no events', { timeout: 12000 }, async (t) => {
  const { db, agent } = setup(t)
  const command = { op: 'ask', ...agent, request: 'approval', input: 'approve' }
  const events = []
  const hooks = {
    onEvent: e => events.push(e),
    onPermission: async p => {
      assert.equal(p.request, 'approval')
      assert.equal(p.toolCall.title, 'Review')
      assert.ok(events.some(e => e.kind === 'text_delta' && e.text === 'before:'))
      return 'yes'
    },
    permissionTimeoutMs: 1500,
  }
  assert.equal(await db.run(command, undefined, hooks), 'before:yes')
  assert.ok(events.some(e => e.kind === 'turn_started'))
  assert.ok(events.some(e => e.kind === 'turn_ended'))
  assert.equal(events.filter(e => e.kind === 'text_delta').map(e => e.text).join(''), 'before:yes')
  events.length = 0
  assert.equal(await db.run(command, undefined, hooks), 'before:yes')
  assert.deepEqual(events, [])
})

test('shared approvals are scoped, one-time, and expire without blocking other sessions', { timeout: 14000 }, async (t) => {
  const { db, agent, key } = setup(t)
  const { workspace, principal } = key
  const shared = db.shareAcp({ workspace, principal, engine: agent.engine, profile: agent.profile })
  t.after(() => shared.close())
  const command = (name) => ({op: 'ask', key: {...key,name}, request:name, input:'approve'})
  let release
  const decision = new Promise(resolve => { release = resolve })
  let entered
  const prompt = new Promise(resolve => { entered = resolve })
  const first = shared.run(command('first'), undefined, {
    permissionTimeoutMs: 4000,
    onPermission(p) {
      assert.equal(p.request, 'first')
      entered()
      return decision
    },
  })
  await prompt
  assert.equal(await shared.run(command('other'), undefined, { onPermission: () => 'no' }), 'before:no')
  release('yes')
  assert.equal(await first, 'before:yes')
  assert.equal(await shared.run(command('closed')), 'before:denied')
  assert.equal(await shared.run(command('forged'), undefined, { onPermission: () => 'invalid' }), 'before:denied')
  assert.equal(await shared.run(command('timeout'), undefined, {
    permissionTimeoutMs: 50, onPermission: () => new Promise(() => {}),
  }), 'before:denied')
})

test('image-only shared ask supports multiple snapshots in order', async (t) => {
  const { db, agent, key } = setup(t)
  const shared = db.shareAcp({ workspace:key.workspace, principal:key.principal, engine:agent.engine, profile:agent.profile })
  t.after(() => shared.close())
  const gif = {mimeType:'image/gif',data:'R0lGODlhAQABAIAAAAAAAP///ywAAAAAAQABAAACAUwAOw=='}
  const cmd={op:'ask', key, request:'images',input:'', images:[image,gif]}
  assert.equal(await shared.run(cmd), image.data + '|' + gif.data)
  await assert.rejects(shared.run({...cmd,images:[gif,image]}), /different input/)
})

test('live stream delivers tool, usage, and partial text before confirmed cancellation', {timeout:12000}, async t => {
  const {db,agent,key} = setup(t)
  const controller = new AbortController()
  const events=[]
  await assert.rejects(db.run({op:'ask',...agent,request:'cancel',input:'stream'},controller.signal,{
    onEvent(e){
      events.push(e)
      if(e.text==='partial') controller.abort()
    },
  }), /cancelled/)
  assert.ok(events.some(e=>e.kind==='tool_call'), JSON.stringify(events))
  assert.ok(events.some(e=>e.kind==='tool_call_update'), JSON.stringify(events))
  assert.ok(events.some(e=>e.kind==='usage' && e.data), JSON.stringify(events))
  assert.ok(events.some(e=>e.kind==='cancelled'), JSON.stringify(events))
  assert.deepEqual(await db.run({op:'history',key}),[])
  assert.equal((await db.run({op:'status',key,request:'cancel'})).kind,'cancelled')
})

test('late approvals cannot authorize the following request', {timeout:12000}, async t => {
  const {db,agent} = setup(t)
  let stale
  const ask = (request, hooks) => db.run({op:'ask', ...agent,request,input:'approve'},undefined,hooks)
  assert.equal(await ask('expired', {
    onPermission: () => new Promise(resolve => { stale=resolve }),
    permissionTimeoutMs: 150,
  }), 'before:denied')
  assert.equal(await ask('next', {
    onPermission: async p => {
      assert.deepEqual(p.key,agent.key)
      stale('yes')
      await delay(20)
      return 'no'
    },
  }), 'before:no')
})

test('automatic approval is a host choice and never leaks to the next call', async (t) => {
  const { db, agent, key } = setup(t)
  const command = { op: 'ask', ...agent, request: 'auto', input: 'approve' }
  const hooks = { autoApprovePermissions: true, onPermission: () => assert.fail('unexpected prompt') }
  assert.equal(await db.run(command, undefined, hooks), 'before:yes')
  assert.equal(await db.run({ ...command, request: 'manual' }, undefined, {
    onPermission: () => 'no',
  }), 'before:no')
  const { workspace, principal } = key
  const shared = db.shareAcp({ workspace, principal, engine: agent.engine, profile: agent.profile })
  t.after(() => shared.close())
  assert.equal(await shared.run({ op: 'ask', key: { ...key, name: 'auto' }, request: 'shared', input: 'approve' },
    undefined, { autoApprovePermissions: true }), 'before:yes')
})

test('queued audio survives reopen and arrives as an audio block', async (t) => {
  const { db, agent, dir, key } = setup(t)
  const audio = { mimeType: 'audio/wav', data: 'UklGRiYAAABXQVZFZm10IBAAAAABAAEAQB8AAIA+AAACABAAZGF0YQIAAAAAAA==' }
  const prompt = { ...agent, request: 'listen', input: 'listen', audio: [audio] }
  await db.run({ ...prompt, op: 'enqueue' })
  const turn = await new Harness(join(dir, 'db')).run({ op: 'runNext', ...agent })
  assert.equal(turn.output, audio.data)
  assert.equal(turn.audio[0].mimeType, audio.mimeType)
  assert.equal(turn.audio[0].sha256.length, 64)
  assert.equal(turn.images, undefined)
  assert.deepEqual((await db.run({ op: 'history', key }))[0].audio, turn.audio)
  await assert.rejects(db.run({ ...prompt, op: 'ask', audio: [] }), /different input/)
  await assert.rejects(db.run({ ...prompt, request: 'fake', op: 'ask', audio: [{...audio, data: image.data}] }), /invalid/i)
})

test('host-owned SDK session can steer in flight and replay without reopening', { timeout: 12000 }, async (t) => {
  const { db, key, dir } = setup(t)
  const fixture = resolve(__dirname, '../../../tests/fixtures')
  const { createRequire } = require('node:module')
  const { AcpClient, DEFAULT_RUNTIME_REGISTRY } = createRequire(join(fixture, 'package.json'))('@yitom/acp-client')
  const pi = DEFAULT_RUNTIME_REGISTRY.get('pi-native')
  const client = new AcpClient({
    workspaceRoot: dir,
    runtime: {
      ...pi,
      spawn: { resolveCommand: () => ({ command: 'node', args: [join(fixture, 'steering.mjs')] }) },
    },
  })
  t.after(() => client.disconnect())
  const turn = { key, request: 'sdk-1', input: 'start', profile: 'local-pi' }
  const open = async (resume) => {
    assert.equal(resume, null)
    assert.equal((await client.connect()).ok, true)
    const opened = await client.createSession()
    assert.equal(opened.ok, true)
    return opened.value
  }
  const run = async (session, input) => {
    let output = ''
    let steering
    const info = await controlSession(session, {op:'capabilities'})
    assert.equal(info.value.controls.steering, 'inject')
    assert.equal(info.value.controls.fork, false)
    await assert.rejects(controlSession(session, {op:'fork'}))
    const unsubscribe = session.subscribe((event) => {
      if (event.type !== 'message_delta' || event.role !== 'agent') return
      output += event.text
      if (!steering) steering = controlSession(session, {op:'steer', text:'focus'}, {active:true})
    })
    try {
      const result = await session.prompt(input, { timeoutMs: 5000 })
      assert.equal(result.ok, true)
      assert.equal((await steering).ok, true)
      return output
    } finally {
      unsubscribe()
    }
  }
  await assert.rejects(db.runSession({ ...turn, audio: [] }, assert.fail, assert.fail), /invalid/)
  assert.equal(await db.runSession(turn, open, run), 'started:focus')
  assert.equal(await db.runSession(turn, assert.fail, assert.fail), 'started:focus')
  await assert.rejects(db.runSession({ ...turn, request: 'bad' }, async (resume) => {
    assert.equal(resume, 'native-pi-session')
    return { sessionId: 'wrong' }
  }, assert.fail), /native thread changed/)
  assert.equal(await db.run({ op: 'pending', key }), null)
  const start = await db.run({ ...turn, op: 'beginExternal', request: 'isolation' })
  await assert.rejects(db.run({ op: 'bindExternal', key: { ...key, principal: 'other' },
    ticket: start.ticket, thread: 'native-pi-session' }), /stale ticket/)
  assert.equal((await db.run({ op: 'pending', key })).dispatched, false)
  await db.run({ op: 'recover', key, ticket: start.ticket, action: 'release' })
  await assert.rejects(db.runSession({ ...turn, request: 'uncertain' }, async sessionId => ({ sessionId }),
    async () => { throw new Error('connection lost') }), /connection lost/)
  assert.equal((await db.run({ op: 'pending', key })).dispatched, true)
})
