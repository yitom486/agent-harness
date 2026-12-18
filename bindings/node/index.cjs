'use strict'
const { NativeCall } = require('./agent-harness.node')

class Harness {
  #path

  constructor(path) {
    this.#path = path
  }

  async run(command, signal) {
    signal?.throwIfAborted()
    const call = NativeCall.create()
    const cancel = () => call.cancel()
    signal?.addEventListener('abort', cancel, { once: true })
    try {
      return JSON.parse(await call.execute(this.#path, command))
    } finally {
      signal?.removeEventListener('abort', cancel)
    }
  }
}

module.exports = { Harness }
