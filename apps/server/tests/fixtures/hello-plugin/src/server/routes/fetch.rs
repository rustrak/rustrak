use rustrak_plugin::prelude::*;
use serde::Deserialize;

#[derive(Deserialize)]
struct Call {
    url: String,
    #[serde(default = "get")]
    method: String,
    #[serde(default)]
    body: String,
    timeout_ms: Option<u64>,
}

fn get() -> String {
    "GET".into()
}

/// Calls `url` and answers `<status> <x-echo header> <body>`: proves a plugin
/// reaches the hosts it declares, and only those.
#[post("/fetch", instance)]
fn fetch(ctx: &Ctx, call: Json<Call>) -> Result<String> {
    let call = call.0;
    let mut request = ctx
        .fetch(&call.method, &call.url)
        .header("x-plugin", "hello")
        .body(call.body);
    if let Some(ms) = call.timeout_ms {
        request = request.timeout(std::time::Duration::from_millis(ms));
    }
    let response = request
        .send()
        .map_err(|e| Error::BadRequest(e.to_string()))?;
    Ok(format!(
        "{} {} {}",
        response.status,
        response.header("x-echo").unwrap_or("-"),
        response.text()
    ))
}
