import { Harness, type Key, type Engine, type Memory, type State } from '..'
const db = new Harness('/private/harness.sqlite')
const key: Key = { workspace: 'a', principal: 'b', channel: 'topic', name: 'one' }
const engine: Engine = { cwd: '/private', engineRuntime: 'pi-native', codeMode: 'on' }
const reply: Promise<string> = db.run({
  op: 'ask',
  key,
  profile: 'a',
  engine,
  request: '1',
  input: 'hello',
})
const status: Promise<State | null> = db.run({ op: 'status', key, request: '1' })
const notes: Promise<Memory[]> = db.run({ op: 'searchMemory', key, query: 'topic', limit: 5 })
const revision: Promise<number | null> = db.run({
  op: 'reviseMemory', key, request: '1', id: 'n', revision: 1, text: 'corrected',
})
// @ts-expect-error deletion by revision requires the expected version
db.run({ op: 'forgetRevision', key, id: 'n' })
// @ts-expect-error missing request id
db.run({ op: 'ask', key, engine, profile: 'a', input: 'hello' })
// @ts-expect-error missing source identity
db.run({ op: 'setMemoryAccess', key, allow: true })
// @ts-expect-error unsupported mode
db.run({ op: 'runNext', key, profile: 'a', engine: { ...engine, codeMode: 'guess' } })

const shared = db.shareAcp({
  workspace: 'a',
  principal: 'b',
  profile: 'local',
  engine: { cwd: '/private', engineRuntime: 'custom' },
})
const response: Promise<string> = shared.run({ op: 'ask', key, request: 'x', input: 'hello' })
const queued: Promise<State> = shared.run({ op: 'enqueue', key, request: 'y', input: 'hello' })
// @ts-expect-error a shared handle cannot change its engine
shared.run({ op: 'runNext', key, engine })
// @ts-expect-error only ACP execution methods belong to the shared handle
shared.run({ op: 'history', key })
const closed: Promise<void> = shared.close()
const run = { key, run: 'r' }
const started: Promise<null> = db.run({ op: 'startWorkflow', ...run, steps: [{ id: 'x', input: 'a' }] })
const claim: Promise<import('..').StepClaim | null> = db.run({ op: 'claimStep', ...run })
db.run({ op: 'updateStep', ...run, ticket: 'opaque', action: { complete: { output: 'saved' } } })
// @ts-expect-error no unconditional retry
db.run({ op: 'updateStep', ...run, ticket: 'opaque', action: 'retry' })
const tasks = [{ id: 'plan', input: 'source', dependsOn: [] }]
db.run({ op: 'startGraph', ...run, parallelism: 2, tasks })
db.run({ op: 'updateStep', ...run, ticket: 'opaque', action: { expand: { output: 'ok', tasks } } })
const pending: Promise<import('..').PendingStep[]> = db.run({ op: 'pendingSteps', ...run })
// @ts-expect-error graph limits must be explicit
db.run({ op: 'startGraph', ...run, tasks })
const usage: Promise<import('..').WorkflowUsage> = db.run({ op: 'workflowUsage', ...run })
db.run({
  op: 'startGraph', ...run, tasks, parallelism: 2,
  policy: {
    maxSteps: 4, maxAttempts: 2, maxDispatches: 6, timeoutMs: 2000,
    backoffMs: 100, maxBackoffMs: 500, tokens: { total: 100, perAttempt: 50 },
  },
})
db.run({
  op: 'ask', key, profile: 'a', engine, request: 'img', input: 'Read',
  images: [{ mimeType:'image/png', data:'base64' }],
}, undefined, {
  onEvent: event => { const request: string = event.request },
  onPermission: async permission => permission.options.find(o=>o.kind==='reject_once')?.optionId ?? null,
})

db.run({
  op: 'ask', key, profile: 'a', engine, request: 'audio', input: 'Listen',
  audio: [{ mimeType: 'audio/wav', data: 'base64' }],
}, undefined, { autoApprovePermissions: true })
const active: Promise<string> = db.runSession(
  { key, profile: 'sdk', request: 'follow', input: 'Explain' },
  async resume => ({ sessionId: resume ?? 'new', steer: (text: string) => text }),
  async (session, input) => session.steer(input),
)
