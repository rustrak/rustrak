use std::sync::Arc;

use actix_web::HttpResponse;
use futures_util::TryStreamExt;
use rmcp::model::{JsonObject, Tool, ToolAnnotations};
use serde_json::json;

use super::RustrakMcp;
use crate::error::{AppError, AppResult};
use crate::models::rbac::{Action, ProjectScope, Resource, Scope};
use crate::plugins::host::Installed;
use crate::plugins::manifest::{McpTool, Method, Route};
use crate::plugins::runtime::Request;
use crate::routes::plugins::{BUDGET, MAX_BODY, check_project_route, check_requires, respond};

const PREFIX: &str = "plugin_";

fn name(plugin: &Installed, tool: &McpTool) -> String {
    format!("{PREFIX}{}__{}", plugin.manifest.plugin.id, tool.name)
}

fn definition(plugin: &Installed, tool: &McpTool, route: &Route) -> Option<Tool> {
    let mut schema = tool.schema(route.scope).ok()?;
    if route.scope == Scope::Project {
        schema
            .entry("properties".to_owned())
            .or_insert_with(|| json!({}))
            .as_object_mut()?
            .insert(
                "project_id".to_owned(),
                json!({"type":"integer","minimum":1,"maximum":i32::MAX}),
            );
        schema
            .entry("required".to_owned())
            .or_insert_with(|| json!([]))
            .as_array_mut()?
            .push(json!("project_id"));
    }
    Some(
        Tool::new(name(plugin, tool), tool.description.clone(), schema)
            .with_annotations(ToolAnnotations::new().read_only(tool.read_only)),
    )
}

fn route(plugin: &Installed, tool: &McpTool) -> Option<Route> {
    plugin
        .manifest
        .routes
        .iter()
        .find(|r| r.method == Method::Post && r.path == tool.route)
        .cloned()
}

impl RustrakMcp {
    pub(super) fn plugin_tool(&self, name: &str) -> Option<(Arc<Installed>, McpTool, Route)> {
        let (id, name) = name.strip_prefix(PREFIX)?.split_once("__")?;
        let plugin = self.plugins.get(id)?;
        let tool = plugin
            .manifest
            .mcp_tools
            .iter()
            .find(|tool| tool.name == name)?
            .clone();
        let route = route(&plugin, &tool)?;
        Some((plugin, tool, route))
    }

    pub(super) fn plugin_tool_definition(&self, name: &str) -> Option<Tool> {
        let (plugin, tool, route) = self.plugin_tool(name)?;
        definition(&plugin, &tool, &route)
    }

    pub(super) async fn available_plugin_tools(&self) -> AppResult<Vec<Tool>> {
        let mut tools = Vec::new();
        let visible = self.actor.visible_projects();
        let mut ids: Vec<_> = self.plugins.installed_versions().into_keys().collect();
        ids.sort_unstable();
        for id in ids {
            let Some(plugin) = self.plugins.get(&id) else {
                continue;
            };
            let mut project_tools = Vec::new();
            for tool in &plugin.manifest.mcp_tools {
                let Some(route) = route(&plugin, tool) else {
                    continue;
                };
                match route.scope {
                    Scope::Instance => {
                        if check_requires(&self.actor, &plugin, &route, None).is_ok()
                            && let Some(tool) = definition(&plugin, tool, &route)
                        {
                            tools.push(tool);
                        }
                    }
                    Scope::Project => project_tools.push((tool, route)),
                }
            }
            if project_tools.is_empty() {
                continue;
            }
            // A caller without a route's permission anywhere cannot discover it.
            project_tools.retain(|(_, route)| {
                route
                    .requires
                    .as_deref()
                    .and_then(|req| req.split_once(':'))
                    .and_then(|(resource, action)| {
                        Action::parse(action).map(|action| (resource, action))
                    })
                    .is_some_and(|(resource, action)| {
                        self.actor.access.holds_plugin_somewhere(
                            &crate::models::rbac::plugin_key(&id, resource),
                            action,
                        )
                    })
            });
            if project_tools.is_empty() {
                continue;
            }
            let mut query = sqlx::QueryBuilder::<crate::db::Db>::new(
                "SELECT project.id FROM plugins p CROSS JOIN projects project WHERE p.id = ",
            );
            query.push_bind(&id).push(
                " AND p.state = 'enabled' AND project.deleted_at IS NULL \
                 AND (p.all_projects OR EXISTS (SELECT 1 FROM plugin_projects pp \
                 WHERE pp.plugin_id = p.id AND pp.project_id = project.id))",
            );
            if let ProjectScope::Only(ids) = &visible {
                if ids.is_empty() {
                    continue;
                }
                // Integers resolved by the access layer, so literals are safe and
                // avoid the database's parameter limit for a large project list.
                query
                    .push(" AND project.id IN (")
                    .push(ids.iter().map(i32::to_string).collect::<Vec<_>>().join(","))
                    .push(")");
            }
            let mut projects = query.build_query_scalar::<i32>().fetch(self.pool.get_ref());
            // Keep at most one definition for each tool, regardless of project count.
            while !project_tools.is_empty() {
                let Some(project_id) = projects.try_next().await? else {
                    break;
                };
                let project_id = Some(project_id);
                if self
                    .actor
                    .require(Resource::Project, Action::Read, project_id)
                    .is_err()
                {
                    continue;
                }
                project_tools.retain(|(tool, route)| {
                    if check_requires(&self.actor, &plugin, route, project_id).is_err() {
                        return true;
                    }
                    if let Some(tool) = definition(&plugin, tool, route) {
                        tools.push(tool);
                    }
                    false
                });
            }
        }
        tools.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(tools)
    }

    pub(super) async fn call_plugin_tool(
        &self,
        plugin: Arc<Installed>,
        route: Route,
        arguments: Option<JsonObject>,
    ) -> AppResult<HttpResponse> {
        let mut arguments = arguments.unwrap_or_default();
        let project_id = match route.scope {
            Scope::Instance => None,
            Scope::Project => {
                let id = arguments
                    .remove("project_id")
                    .and_then(|id| id.as_i64())
                    .and_then(|id| i32::try_from(id).ok())
                    .filter(|id| *id > 0)
                    .ok_or_else(|| {
                        AppError::Validation("project_id must be a positive project ID".into())
                    })?;
                check_project_route(&self.pool, &self.actor, &plugin, &route, id).await?;
                Some(id)
            }
        };
        if project_id.is_none() {
            check_requires(&self.actor, &plugin, &route, None)?;
        }
        let body = serde_json::to_vec(&arguments)
            .map_err(|error| AppError::Validation(error.to_string()))?;
        if body.len() > MAX_BODY {
            return Err(AppError::Validation(
                "MCP tool arguments are too large".into(),
            ));
        }
        let call = Request {
            method: route.method.as_str().to_owned(),
            path: route.path,
            body,
            query: String::new(),
            headers: vec![("content-type".into(), "application/json".into())],
            project_id: project_id.map(|id| id as u64),
            client_ip: None,
        };
        let actor = self.actor();
        respond(
            self.plugins
                .call_http(
                    &self.pool,
                    plugin,
                    call,
                    BUDGET,
                    Some((actor.user, actor.access)),
                )
                .await?,
        )
    }
}
