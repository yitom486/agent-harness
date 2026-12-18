'use strict'
const { NativeCall, NativeShared } = require('./agent-harness.node')

async function invoke(call, start, signal) {
  signal?.throwIfAborted()
  const cancel = () => call.cancel()
  signal?.addEventListener('abort', cancel, { once: true })
  try {
    return JSON.parse(await start(call))
  } finally {
    signal?.removeEventListener('abort', cancel)
  }
}

class SharedAcp {
  #native
  #active = new Map()
  #closing

  constructor(path, options) {
    this.#native = new NativeShared(path, options)
  }

  async run(command, signal) {
    if (this.#closing) throw new Error('shared bridge closed')
    const call = NativeCall.create()
    const result = invoke(call, (token) => this.#native.execute(command, token), signal)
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

  run(command, signal) {
    return invoke(NativeCall.create(), (call) => call.execute(this.#path, command), signal)
  }

  shareAcp(options) {
    return new SharedAcp(this.#path, options)
  }
}

module.exports = { Harness }
