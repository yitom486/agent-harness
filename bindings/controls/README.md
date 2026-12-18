# TurnForge session controls

Use the portable release tarball with Node or Bun when the host already owns an `@yitom/acp-client` 0.4.10+ handle. It embeds the same Rust control checks as the native bindings. No additional process or filesystem lookup is necessary.

```js
const {controlSession} = require('turnforge-controls')
const result = await controlSession(handle, {op:'steer', text:'Focus on the last paragraph'}, {active:true})
if (!result.ok) throw Error(result.error.message)
```

Only a trusted host can decide the operation and supply the current handle, active flag and registered tools. Never expose this interface to a model or arbitrary RPC input. Invalid commands reject before dispatch. Check SDK outcomes separately. The caller owns each successful fork and must close it. A file rewind changes workspace files, so confirm that separately. Empty trust rules revoke the list. For a sidecar, use planControl with a fresh session/capabilities result and dispatch on the same connection. Existing workflows and history remain host-owned.

To build from the repository install Rust's wasm32-unknown-unknown target and wasm-bindgen-cli 0.2.129. Run npm run build --prefix bindings/controls and npm pack ./target/controls.
