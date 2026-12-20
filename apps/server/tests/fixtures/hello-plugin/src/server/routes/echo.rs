use rustrak_plugin::prelude::*;
use serde::{Deserialize, Serialize};

#[derive(Deserialize, Serialize, ToolInput)]
#[serde(deny_unknown_fields)]
struct Echo {
    /// What to send back.
    message: String,
}

#[post("/echo")]
fn plain_echo(body: Json<Echo>) -> Json<Echo> {
    body
}

// Its body refuses unknown fields, so the host's `project_id` must not
// reach it.
#[post("/mcp-echo", requires = crate::Perm::Stats.read(), mcp = "Echo the given message")]
fn echo(body: Json<Echo>) -> Json<Echo> {
    body
}

#[derive(Deserialize, Serialize, ToolInput)]
struct InstanceEcho {
    project_id: String,
}

// An instance tool's `project_id` is the plugin's own argument, kept whole.
#[post("/instance-echo", instance, requires = crate::Perm::InstanceEcho.read(), mcp = "Echo an instance request")]
fn instance_echo(body: Json<InstanceEcho>) -> Json<InstanceEcho> {
    body
}
