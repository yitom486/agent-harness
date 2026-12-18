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
// @ts-expect-error missing request id
db.run({ op: 'ask', key, engine, profile: 'a', input: 'hello' })
// @ts-expect-error missing source identity
db.run({ op: 'setMemoryAccess', key, allow: true })
// @ts-expect-error unsupported mode
db.run({ op: 'runNext', key, profile: 'a', engine: { ...engine, codeMode: 'guess' } })
