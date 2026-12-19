//! What a plugin's code declares, read from the component without running
//! it: its routes from the `rustrak:routes` custom section the SDK's route
//! macros write, its tasks and jobs from `rustrak:tasks` and `rustrak:jobs`,
//! the events it handles from `rustrak:events`, its database from whether
//! it imports `sql`, its use of Rustrak's issues from whether it imports
//! `issues`, the integrations it sends through from the ones it imports.

use wasmparser::{Parser, Payload};

use super::manifest::{EventSpec, JobSpec, McpTool, Route, Task};

#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub struct InspectError(String);

/// What the code declares.
#[derive(Debug, Default)]
pub struct Code {
    pub mcp_tools: Vec<McpTool>,
    pub routes: Vec<Route>,
    pub tasks: Vec<Task>,
    pub jobs: Vec<JobSpec>,
    pub events: Vec<EventSpec>,
    /// It imports its database.
    pub sql: bool,
    /// It imports `issues`: it calls `ctx.issues()`.
    pub issues: bool,
    /// The kinds of integration it imports (`slack`, `custom_webhook`...):
    /// it calls `ctx.slack(..)`, `ctx.custom_webhook(..)`...
    pub integrations: Vec<&'static str>,
}

/// Reads `wasm`, a component built with the `rustrak-plugin` SDK.
pub fn inspect(wasm: &[u8]) -> Result<Code, InspectError> {
    let mut code = Code::default();
    for payload in Parser::new(0).parse_all(wasm) {
        let payload =
            payload.map_err(|e| InspectError(format!("not a Rustrak plugin component: {e}")))?;
        match payload {
            Payload::CustomSection(section) if section.name() == "rustrak:routes" => {
                code.routes.extend(lines(section.name(), section.data())?);
            }
            Payload::CustomSection(section) if section.name() == "rustrak:tasks" => {
                code.tasks.extend(lines(section.name(), section.data())?);
            }
            Payload::CustomSection(section) if section.name() == "rustrak:jobs" => {
                code.jobs.extend(lines(section.name(), section.data())?);
            }
            Payload::CustomSection(section) if section.name() == "rustrak:events" => {
                code.events.extend(lines(section.name(), section.data())?);
            }
            Payload::CustomSection(section) if section.name() == "rustrak:mcp-tools" => {
                code.mcp_tools
                    .extend(lines(section.name(), section.data())?);
            }
            Payload::ComponentImportSection(imports) => {
                for import in imports {
                    let import =
                        import.map_err(|e| InspectError(format!("component imports: {e}")))?;
                    let name = import.name.name;
                    code.sql |= name.starts_with("rustrak:plugin/sql@");
                    code.issues |= name.starts_with("rustrak:plugin/issues@");
                    let kind = name
                        .strip_prefix("rustrak:plugin/")
                        .and_then(|n| n.split_once('@'))
                        .and_then(|(interface, _)| {
                            super::manifest::INTEGRATIONS
                                .iter()
                                .find(|k| k.replace('_', "-") == interface)
                        });
                    code.integrations.extend(kind);
                }
            }
            _ => {}
        }
    }
    Ok(code)
}

/// A section of JSON values one after another, as the SDK's macros write
/// them: one per line, or an author's own descriptor over several.
fn lines<T: serde::de::DeserializeOwned>(name: &str, data: &[u8]) -> Result<Vec<T>, InspectError> {
    serde_json::Deserializer::from_slice(data)
        .into_iter()
        .collect::<Result<_, _>>()
        .map_err(|e| InspectError(format!("{name}: {e}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_descriptor_written_over_several_lines_is_one_value() {
        let section = b"{\n  \"name\": \"a\"\n}\n{\"name\":\"b\"}\n";
        let read: Vec<serde_json::Value> = lines("rustrak:mcp-tools", section).unwrap();
        assert_eq!(
            read,
            [
                serde_json::json!({"name": "a"}),
                serde_json::json!({"name": "b"})
            ]
        );
    }
}
