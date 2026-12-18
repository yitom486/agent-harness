const {test} = require('node:test')
const assert = require('node:assert/strict')
const {controlSession, planControl} = require('../../target/controls')
test('dispatches to the original handle, without silently dropping checkpoints', async () => {
  const calls = []
  const handle = {
    sessionId:'s', controls:{steering:'inject', fork:'checkpoint',checkpoint:'message',rewind:'files'},
    fork: async args=>({ok:true,value:{sessionId:'fork',args}}),
    steer: async text => calls.push(text),
    setTrustedMcpTools: rules => calls.push(rules)
  }
  const branch = await controlSession(handle,{op:'fork',checkpoint:'checkpoint'})
  assert.deepEqual(branch.value.args,{upToMessageId:'checkpoint'})
  await assert.rejects(controlSession(handle,{op:'rewind',numTurns:1}))
  await assert.rejects(controlSession(handle,{op:'steer',text:'ignored'}))
  await controlSession(handle,{op:'steer',text:'go'},{active:true})
  await controlSession(handle,{op:'setTrust',rules:[]})
  assert.deepEqual(calls,['go',[]])
  assert.throws(()=>planControl(handle,{op:'fork',sessionId:'victim'}))
})
