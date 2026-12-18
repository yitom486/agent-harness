// Real Pi CLI, local deterministic completions. No external provider account required.
const { test } = require('node:test')
const assert = require('node:assert/strict')
const { createServer } = require('node:http')
const { once } = require('node:events')
const { mkdtempSync, writeFileSync, rmSync } = require('node:fs')
const { tmpdir } = require('node:os')
const { join, resolve } = require('node:path')
const { Harness } = require('..')

test(
  'Pi executes JavaScript in Code Mode through the ACP bridge',
  { timeout: 45000 },
  async (t) => {
    const dir = mkdtempSync(join(tmpdir(), 'harness-pi-'))
    const rounds = []
    const model = createServer(async (req, res) => {
      const chunks = []
      for await (const chunk of req) chunks.push(chunk)
      const payload = JSON.parse(Buffer.concat(chunks).toString())
      const tools = payload.tools?.map((tool) => tool.function.name) ?? []
      const result = payload.messages.findLast((message) => message.role === 'tool')?.content
      rounds.push({ tools, result })
      const invoke = tools.includes('codemode') && rounds.length === 1
      const delta = invoke
        ? {
            role: 'assistant',
            tool_calls: [
              {
                index: 0,
                id: 'call_probe',
                type: 'function',
                function: {
                  name: 'codemode',
                  arguments: JSON.stringify({ code: 'text("verified-" + (19 * 23))' }),
                },
              },
            ],
          }
        : { role: 'assistant', content: 'end-of-probe' }
      res.writeHead(200, { 'Content-Type': 'text/event-stream' })
      for (const [part, finish] of [
        [delta, null],
        [{}, invoke ? 'tool_calls' : 'stop'],
      ]) {
        res.write(
          'data: ' +
            JSON.stringify({
              id: 'chatcmpl-probe',
              model: 'probe',
              object: 'chat.completion.chunk',
              created: Math.floor(Date.now() / 1000),
              choices: [{ index: 0, delta: part, finish_reason: finish }],
            }) +
            '\n\n',
        )
      }
      res.end('data: [DONE]\n\n')
    })
    t.after(() => {
      model.close()
      model.closeAllConnections()
      rmSync(dir, { recursive: true, force: true })
    })
    model.listen(0, '127.0.0.1')
    await once(model, 'listening')
    const baseUrl = 'http://127.0.0.1:' + model.address().port + '/v1'
    writeFileSync(
      join(dir, 'models.json'),
      JSON.stringify({
        providers: {
          probe: {
            api: 'openai-completions',
            baseUrl,
            apiKey: 'local-test-only',
            models: [{ id: 'probe', name: 'Probe' }],
          },
        },
      }),
    )
    writeFileSync(
      join(dir, 'settings.json'),
      JSON.stringify({
        defaultProvider: 'probe',
        defaultModel: 'probe',
        defaultThinkingLevel: 'off',
      }),
    )
    const db = new Harness(join(dir, 'db'))
    const key = { workspace: 'w', principal: 'p', channel: 'main', name: 'test' }
    const engine = {
      cwd: dir,
      program: 'node',
      args: [
        resolve(
          __dirname,
          '../../../tests/fixtures/node_modules/@yitom/acp-client/dist/sidecar.cjs',
        ),
      ],
      engineRuntime: 'pi-native',
      dataDir: join(dir, 'data'),
      codeMode: 'on',
      env: {
        PI_CODING_AGENT_DIR: dir,
        PI_SKIP_VERSION_CHECK: '1',
        PI_OFFLINE: '1',
        HOME: dir,
        NO_PROXY: '127.0.0.1,localhost',
      },
      timeouts: { handshakeMs: 12000, promptMs: 18000, closeMs: 3000 },
    }
    const answer = await db.run({
      op: 'ask',
      key,
      engine,
      profile: 'probe',
      request: 'id',
      input: 'Run the local probe.',
    })
    assert.equal(answer, 'end-of-probe')
    assert.ok(rounds[0].tools.includes('codemode'), JSON.stringify(rounds[0].tools))
    assert.equal(rounds.length, 2)
    assert.match(JSON.stringify(rounds[1].result), /verified-437/)
  },
)
