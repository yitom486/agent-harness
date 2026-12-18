// Small deterministic ACP peer. The history file is the peer's memory across launches.
import { createInterface } from 'node:readline';
import { appendFileSync, readFileSync, writeFileSync } from 'node:fs';
import { randomUUID } from 'node:crypto';
import { join } from 'node:path';
const dir = process.argv[2];
const send = packet => console.log(JSON.stringify({jsonrpc: '2.0', ...packet}));
let sessionId;
let messages;
let waiting;
for await (const line of createInterface({input: process.stdin})) {
  const {id, method, params} = JSON.parse(line);
  if (method === 'session/cancel' && waiting) {
    appendFileSync(join(dir, 'calls'), method + '\n');
    if (id !== undefined) send({id, result:{}});
    send({id:waiting.id, result:{stopReason:waiting.reason}});
    waiting = undefined;
    continue;
  }
  if (id === undefined) continue;
  const reply = result => send({id, result});
  appendFileSync(join(dir, 'calls'), method + '\n');
  switch (method) {
    case 'initialize':
      reply({protocolVersion: 1, agentCapabilities: {loadSession: true,
        ...(process.argv[3] === 'ptc' ? {_meta:{toolsMode:{values:['native','ptc']}}} : {}),
        sessionCapabilities: {close: {}}}, authMethods: []});
      break;
    case 'session/new':
      writeFileSync(join(dir, 'mode'), params._meta?.toolsMode ?? 'native');
      sessionId = randomUUID();
      writeFileSync(join(dir, 'latest'), sessionId);
      messages = [];
      writeFileSync(join(dir, sessionId), JSON.stringify(messages));
      reply({sessionId});
      break;
    case 'session/load':
      sessionId = params.sessionId;
      if (!/^[0-9a-f-]{36}$/.test(sessionId)) throw new Error('unexpected session');
      try {
        messages = JSON.parse(readFileSync(join(dir, sessionId), 'utf8'));
        reply({});
      } catch {
        send({id, error: {code: -32000, message: 'session missing'}});
      }
      break;
    case 'session/prompt': {
      if (params.sessionId !== sessionId) throw new Error('wrong session');
      const text = params.prompt.find(block => block.type === 'text').text;
      if (text === 'wait' || text === 'late') {
        waiting = {id, reason: text === 'wait' ? 'cancelled' : 'end_turn'};
        writeFileSync(join(dir, 'waiting'), 'ready');
        break;
      }
      messages.push(text);
      writeFileSync(join(dir, sessionId), JSON.stringify(messages));
      send({method:'session/update', params:{sessionId, update:{
        sessionUpdate:'agent_message_chunk', content:{type:'text', text:messages.join('|')}
      }}});
      reply({stopReason: text === 'truncate' ? 'max_tokens' : 'end_turn'});
      break;
    }
    case 'session/close':
      reply({});
      break;
    default:
      send({id, error: {code: -32601, message: 'unsupported method'}});
  }
}
