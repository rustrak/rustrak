//! The projects the plugin is active in, with `ctx.projects()`. No
//! permission needed: being active in them is what lets it see them.
//!
//! ```ignore
//! #[task("0 9 * * 1")]
//! fn weekly(ctx: &Ctx) -> Result<()> {
//!     for project in ctx.projects().list()? {
//!         let open = ctx.issues().list(project.id, &IssueQuery::default())?;
//!         // ...post open.total_count for project.name somewhere
//!     }
//!     Ok(())
//! }
//! ```

use crate::__private::bindings::rustrak::plugin::{core_types as wt, projects};
pub use crate::events::Project;
use crate::http::Error;
use crate::issues::error;

/// `ctx.projects()`.
pub struct Projects;

impl From<wt::Project> for Project {
    fn from(p: wt::Project) -> Self {
        Project {
            id: p.id,
            slug: p.slug,
            name: p.name,
        }
    }
}

impl Projects {
    /// Every project the plugin is active in.
    pub fn list(&self) -> Result<Vec<Project>, Error> {
        Ok(projects::list()
            .map_err(error)?
            .into_iter()
            .map(Into::into)
            .collect())
    }

    /// The project `id`; not found when the plugin is not active in it.
    pub fn get(&self, id: i64) -> Result<Project, Error> {
        Ok(projects::get(id).map_err(error)?.into())
    }
}
