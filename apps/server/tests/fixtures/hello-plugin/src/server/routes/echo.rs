use rustrak_plugin::prelude::*;
use serde::{Deserialize, Serialize};

#[derive(Deserialize, Serialize)]
struct Echo {
    message: String,
}

#[post("/echo")]
fn echo(body: Json<Echo>) -> Json<Echo> {
    body
}

// Written over several lines, as an author formats it; the body is echoed
// whole, so the host's `project_id` must not be in it.
rustrak_plugin::mcp_tool!(
    r#"{
        "name": "echo",
        "description": "Echo the given message",
        "route": "/mcp-echo",
        "input_schema": {
            "type": "object",
            "properties": {"message": {"type": "string"}},
            "required": ["message"],
            "additionalProperties": false
        },
        "read_only": true
    }"#
);

#[post("/mcp-echo", requires = crate::Perm::Stats.read())]
fn mcp_echo(body: Json<serde_json::Value>) -> Json<serde_json::Value> {
    body
}

rustrak_plugin::mcp_tool!(
    r#"{"name":"instance-echo","description":"Echo an instance request","route":"/instance-echo","input_schema":{"type":"object","properties":{"project_id":{"type":"string"}}},"read_only":true}"#
);

#[post("/instance-echo", instance, requires = crate::Perm::InstanceEcho.read())]
fn instance_echo(body: Json<serde_json::Value>) -> Json<serde_json::Value> {
    body
}
