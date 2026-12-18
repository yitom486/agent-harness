#[path = "../../../src/session_controls.rs"]
mod controls;
use wasm_bindgen::prelude::*;

#[wasm_bindgen]
pub fn prepare(state: &str, op: &str) -> Result<String, JsValue> {
    let parse =
        |s: &str| serde_json::from_str(s).map_err(|_| JsValue::from_str("invalid control input"));
    controls::dispatch::<_, &str>(&parse(state)?, parse(op)?, |method, params| {
        Ok(serde_json::json!({"method":method,"params":params}).to_string())
    })
    .map_err(JsValue::from_str)
}
