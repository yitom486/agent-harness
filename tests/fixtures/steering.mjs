// Deterministic Pi RPC peer. It never completes a prompt without a live steer.
import { createInterface } from 'node:readline'

const send = (frame) => console.log(JSON.stringify(frame))
const delta = (text) => send({
  type: 'message_update',
  assistantMessageEvent: { type: 'text_delta', delta: text },
})
let active = false
for await (const line of createInterface({ input: process.stdin })) {
  const { type, id, message } = JSON.parse(line)
  const data = type === 'get_state' ? { sessionId: 'native-pi-session' } : {}
  send({ type: 'response', command: type, id, success: true, data })
  if (type === 'prompt') {
    active = true
    delta('started:')
  } else if (type === 'steer' && active) {
    active = false
    delta(message)
    send({ type: 'agent_end' })
  }
}
