import { test } from 'node:test'
import assert from 'node:assert/strict'
import { mkdtempSync, rmSync } from 'node:fs'
import { join, resolve } from 'node:path'
import { tmpdir } from 'node:os'
import { createHost } from '@earendil-works/chord'
import { BACKGROUND_CONTEXT, withTelemetry, withCancel } from '@earendil-works/chord/context'
import { InMemoryTelemetryContext } from '@earendil-works/pi-telemetry'
import { Harness } from '../index.cjs'
import { Conversation, conversationFacet } from '../chord.mjs'

test(
  'real Chord host preserves a scoped reference across reload and checks live grants',
  { timeout: 15000 },
  async (t) => {
    const dir = mkdtempSync(join(tmpdir(), 'agent-chord-'))
    t.after(() => rmSync(dir, { recursive: true, force: true }))
    const fixtures = resolve(import.meta.dirname, '../../../tests/fixtures')
    const db = new Harness(join(dir, 'db'))
    const main = {
      workspace: 'app',
      principal: 'sensitive-identity',
      channel: 'main',
      name: 'main',
    }
    const topic = { ...main, channel: 'topic', name: 'reading' }
    const engine = {
      program: 'node',
      args: [join(fixtures, 'node_modules/@yitom/acp-client/dist/sidecar.cjs')],
      cwd: dir,
      engineRuntime: 'custom',
      customCommand: 'node',
      customArgs: [join(fixtures, 'agent.mjs'), dir],
      dataDir: join(dir, 'runtime'),
      timeouts: { handshakeMs: 5000, promptMs: 8000, closeMs: 2000 },
    }
    await db.run({
      op: 'ask',
      key: topic,
      profile: 'local',
      engine,
      request: 'one',
      input: 'sensitive-message',
    })
    await db.run({ op: 'remember', key: topic, request: 'one', text: 'sensitive-note' })
    await db.run({
      op: 'enqueue',
      key: main,
      profile: 'local',
      engine,
      request: 'two',
      input: 'sensitive-input',
    })
    const grant = { op: 'setMemoryAccess', key: main, source: topic, allow: true }
    const tool = {
      op: 'setToolAccess',
      key: main,
      server: 'agent-harness-memory',
      tool: 'memory_search',
      allow: true,
    }
    const errors = []
    const host = createHost({ onError: (error) => errors.push(error) })
    const plugin = () => ({ name: '@test/reader', facet: conversationFacet(db, main) })
    const ctx = BACKGROUND_CONTEXT
    const telemetry = new InMemoryTelemetryContext()
    await host.load([plugin()], ctx)
    try {
      const ref = await host.get(Conversation, {}, ctx)
      try {
        await telemetry.startSpan({ name: 'test' }, async (span) => {
          const trace = withTelemetry(span, ctx)
          const search = () => ref.search({ query: 'sensitive-note', limit: 5 }, trace)
          assert.equal((await ref.counts({}, trace)).queued, 1)
          await assert.rejects(search())
          await db.run(tool)
          assert.deepEqual(await search(), [])
          await db.run(grant)
          const [note] = await search()
          assert.equal(note.request, 'one')
          assert.equal(note.author, 'host')
          assert.equal(note.revision, 1)
          const reload = await host.reload([plugin()], ctx)
          assert.equal(reload.failed.length, 0)
          assert.equal((await ref.counts({}, trace)).queued, 1)
          await db.run({ ...grant, allow: false })
          assert.deepEqual(await search(), [])
          await db.run({ ...tool, allow: false })
          await assert.rejects(search())
          const stopped = withCancel(trace)
          stopped.cancel()
          await assert.rejects(ref.counts({}, stopped.context))
        })
      } finally {
        ref.release()
      }
    } finally {
      await host.close(ctx)
    }
    const spans = telemetry.getSpans()
    const methods = spans.filter((s) => s.name === 'chord.method' && s.parentId === spans[0].id)
    for (const name of ['harness.memory_search', 'harness.turn_counts']) {
      const calls = spans.filter((s) => s.name === name)
      assert.ok(calls.length > 0)
      assert.ok(calls.every((s) => methods.some((method) => method.id === s.parentId)))
    }
    assert.ok(spans.every((s) => s.settled))
    assert.ok(!JSON.stringify(spans).includes('sensitive-'))
    assert.deepEqual(errors, [])
  },
)
