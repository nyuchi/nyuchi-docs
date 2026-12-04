//! RS256 signature verification with the runtime's WebCrypto, so no RSA code ships in the Worker.
#![cfg(target_arch = "wasm32")]

use js_sys::{Array, Function, Promise, Reflect, Uint8Array};
use serde_json::{json, Value};
use wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_futures::JsFuture;

/// The message of a thrown JavaScript value, or a fixed text when it is not an `Error`.
pub fn js_message(e: &JsValue) -> String {
    Reflect::get(e, &JsValue::from_str("message"))
        .ok()
        .and_then(|m| m.as_string())
        .unwrap_or_else(|| "tool execution failed".to_owned())
}

fn parse_json(text: &str) -> Result<JsValue, String> {
    js_sys::JSON::parse(text).map_err(|e| js_message(&e))
}

fn subtle() -> Result<JsValue, String> {
    let crypto = Reflect::get(&js_sys::global(), &JsValue::from_str("crypto"))
        .map_err(|e| js_message(&e))?;
    Reflect::get(&crypto, &JsValue::from_str("subtle")).map_err(|e| js_message(&e))
}

async fn call(subtle: &JsValue, method: &str, args: &Array) -> Result<JsValue, String> {
    let f: Function = Reflect::get(subtle, &JsValue::from_str(method))
        .map_err(|e| js_message(&e))?
        .dyn_into()
        .map_err(|_| format!("{method} is not a function"))?;
    let promise: Promise = f
        .apply(subtle, args)
        .map_err(|e| js_message(&e))?
        .dyn_into()
        .map_err(|_| "expected a promise".to_owned())?;
    JsFuture::from(promise).await.map_err(|e| js_message(&e))
}

/// Verify an RS256 (RSASSA-PKCS1-v1_5 with SHA-256) signature against a public RSA JWK.
pub async fn verify_rs256(
    jwk: &Value,
    signing_input: &[u8],
    signature: &[u8],
) -> Result<bool, String> {
    let subtle = subtle()?;
    let mut key = jwk.clone();
    if let Some(o) = key.as_object_mut() {
        o.insert("alg".to_owned(), json!("RS256"));
        o.insert("ext".to_owned(), json!(true));
        o.remove("use");
        o.remove("key_ops");
    }
    let algo = parse_json(&json!({"name": "RSASSA-PKCS1-v1_5", "hash": "SHA-256"}).to_string())?;
    let usages = parse_json("[\"verify\"]")?;
    let import_args = Array::of5(
        &JsValue::from_str("jwk"),
        &parse_json(&key.to_string())?,
        &algo,
        &JsValue::FALSE,
        &usages,
    );
    let crypto_key = call(&subtle, "importKey", &import_args).await?;
    let verify_args = Array::of4(
        &JsValue::from_str("RSASSA-PKCS1-v1_5"),
        &crypto_key,
        &Uint8Array::from(signature).into(),
        &Uint8Array::from(signing_input).into(),
    );
    Ok(call(&subtle, "verify", &verify_args)
        .await?
        .as_bool()
        .unwrap_or(false))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)] // tests assert with unwrap by design
mod tests {
    //! Run with `cargo test --target wasm32-unknown-unknown -p docs-webcrypto` (needs wasm-bindgen-test-runner and Node):
    //! the WebCrypto path against tokens signed by jose in the recorded traffic.
    use super::*;
    use base64::Engine as _;
    use wasm_bindgen_test::wasm_bindgen_test;

    fn golden() -> Value {
        serde_json::from_str(include_str!("../../../parity/golden.json")).unwrap()
    }

    fn parts(token: &str) -> (String, Vec<u8>) {
        let (input, sig) = token.rsplit_once('.').unwrap();
        (
            input.to_owned(),
            base64::engine::general_purpose::URL_SAFE_NO_PAD
                .decode(sig)
                .unwrap(),
        )
    }

    #[wasm_bindgen_test]
    async fn accepts_a_token_signed_with_the_published_key() {
        let g = golden();
        let (input, sig) = parts(g["tokens"]["valid"].as_str().unwrap());
        assert!(verify_rs256(&g["jwk"], input.as_bytes(), &sig)
            .await
            .unwrap());
    }

    #[wasm_bindgen_test]
    async fn rejects_a_token_signed_with_another_key() {
        let g = golden();
        let (input, sig) = parts(g["tokens"]["bad-signature"].as_str().unwrap());
        assert!(!verify_rs256(&g["jwk"], input.as_bytes(), &sig)
            .await
            .unwrap());
    }

    #[wasm_bindgen_test]
    async fn rejects_a_tampered_payload() {
        let g = golden();
        let (input, sig) = parts(g["tokens"]["valid"].as_str().unwrap());
        let tampered = input.replacen('.', ".x", 1);
        assert!(!verify_rs256(&g["jwk"], tampered.as_bytes(), &sig)
            .await
            .unwrap());
    }
}
