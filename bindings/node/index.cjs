'use strict'
const { NativeCall, NativeShared, prepareControl } = require('./turnforge.node')

function createCall(hooks) {
  if (!hooks) return NativeCall.create()
  const ms = hooks.onPermission ? (hooks.permissionTimeoutMs ?? 30000) : 0
  if (!Number.isInteger(ms) || ms < 0 || ms > 0xffffffff)
    throw new RangeError('invalid permission timeout')
  if (hooks.autoApprovePermissions !== undefined && typeof hooks.autoApprovePermissions !== 'boolean')
    throw new TypeError('autoApprovePermissions must be a boolean')
  return NativeCall.create(ms, hooks.autoApprovePermissions === true)
}

async function invoke(call, start, signal, hooks) {
  signal?.throwIfAborted()
  const cancel = () => call.cancel()
  signal?.addEventListener('abort', cancel, { once: true })
  let failure
  let finished = false
  const fail = (error) => {
    failure ??= error ?? new Error('event handler failed')
    cancel()
  }
  const pump = () => {
    try {
      for (const e of call.drain()) {
        if (failure) return
        if (e.kind === 'permission') {
          if (finished || signal?.aborted) continue
          const answer = hooks.onPermission({ ...e.data, request: e.request })
          Promise.resolve(answer)
            .then((option) => {
              if (!finished && !signal?.aborted && !failure)
                call.respond(e.data.id, typeof option === 'string' ? option : undefined)
            })
            .catch((error) => {
              if (!finished) fail(error)
            })
        } else {
          const task = hooks.onEvent?.(e)
          if (task?.then)
            Promise.resolve(task).catch((error) => {
              if (!finished) fail(error)
            })
        }
      }
    } catch (error) {
      fail(error)
    }
  }
  const timer = hooks && setInterval(pump, 10)
  try {
    const raw = await start(call)
    return JSON.parse(raw)
  } finally {
    finished = true
    if (timer) {
      clearInterval(timer)
      pump()
    }
    signal?.removeEventListener('abort', cancel)
    if (failure) throw failure
  }
}

class SharedAcp {
  #native
  #active = new Map()
  #closing

  constructor(path, options) {
    this.#native = new NativeShared(path, options)
  }

  async run(command, signal, hooks) {
    if (this.#closing) throw new Error('shared bridge closed')
    const call = createCall(hooks)
    const result = invoke(call, (token) => this.#native.execute(command, token), signal, hooks)
    this.#active.set(call, result)
    try {
      return await result
    } finally {
      this.#active.delete(call)
    }
  }

  close() {
    if (!this.#closing) {
      this.#closing = Promise.allSettled(this.#active.values()).then(() => this.#native.close())
      for (const call of this.#active.keys()) call.cancel()
    }
    return this.#closing
  }
}

class Harness {
  #path

  constructor(path) {
    this.#path = path
  }

  run(command, signal, hooks) {
    return invoke(createCall(hooks), (call) => call.execute(this.#path, command), signal, hooks)
  }

  // Host owns the SDK client and all its sessions. Never send before binding.
  async runSession(turn, open, execute) {
    const payload = { ...turn, op: 'beginExternal', key: { ...turn.key } }
    const start = await this.run(payload)
    if (start.kind === 'replay') return start.output
    const receipt = { key: payload.key, ticket: start.ticket }
    let session
    try {
      session = await open(start.resume)
      await this.run({ op: 'bindExternal', ...receipt, thread: session.sessionId })
    } catch (error) {
      await this.run({ op: 'recover', ...receipt, action: 'release' })
      throw error
    }
    // Once sent, an error is ambiguous. Keep the ticket for explicit recovery.
    const output = await execute(session, payload.input)
    await this.run({ op: 'recover', ...receipt, action: { complete: { output } } })
    return output
  }

  shareAcp(options) {
    return new SharedAcp(this.#path, options)
  }
}

module.exports = { Harness, ...require('./controls.cjs')(prepareControl) }
