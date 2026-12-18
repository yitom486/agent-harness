'use strict'

// Only the host may supply the handle, running state and tool registrations.
// Never pass a caller-selected session ID to a second connection.
module.exports = function bind(prepare) {
  function planControl(state, command) {
    try {
      return JSON.parse(prepare(JSON.stringify(state), JSON.stringify(command)))
    } catch (error) {
      throw new TypeError(String(error))
    }
  }
  async function controlSession(handle, command, host = {}) {
    const state = {
      sessionId: handle.sessionId, controls: handle.controls,
      modes: handle.modes, availableCommands: handle.availableCommands ?? [],
      registeredTools: host.registeredTools ?? [], active: host.active ?? false,
    }
    const { method, params } = planControl(state, command)
    const { sessionId, ...args } = params
    if (sessionId !== handle.sessionId) throw new Error('session changed')
    switch (method) {
      case 'session/capabilities': return {ok:true,value:state}
      case 'session/commands': return {ok:true,value:state.availableCommands}
      case 'session/quota': return {ok:true,value:await handle.getQuota()}
      case 'session/steer': return handle.steer(args.promptText)
      case 'session/prompt': return handle.prompt(args.promptText)
      case 'session/fork': return handle.fork(args)
      case 'session/compact': return handle.compact(args)
      case 'session/rewind': return handle.rewind(args)
      case 'session/set_mode': return handle.setMode(args.modeId)
      case 'session/set_config': return handle.setConfigOption(args.configId, args.value)
      case 'session/set_permission_mode': return handle.setPermissionMode(args.permissionMode)
      case 'session/set_trusted_mcp_tools': return handle.setTrustedMcpTools(args.trustedMcpTools)
      case 'session/cancel': return handle.cancel()
      default: throw new Error('unknown control')
    }
  }
  return { planControl, controlSession }
}
