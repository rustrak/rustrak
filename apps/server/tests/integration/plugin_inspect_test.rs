//! `inspect`: what a plugin's code declares, read from the component
//! without running it: the routes its macros wrote into `rustrak:routes`,
//! and whether it imports its database.

use rustrak::plugins::inspect::inspect;

use crate::common::plugins::hello_wasm;

#[test]
fn routes_are_read_from_every_file_of_the_code() {
    let mut routes: Vec<String> = inspect(hello_wasm())
        .unwrap()
        .routes
        .iter()
        .map(|r| {
            serde_json::to_string(r)
                .unwrap()
                .replace(['{', '}', '"'], "")
        })
        .collect();
    routes.sort();
    assert_eq!(
        routes,
        [
            "method:DELETE,path:/hits,auth:user,scope:project,requires:hits:delete",
            "method:GET,path:/config,auth:user,scope:project,requires:null",
            "method:GET,path:/count,auth:user,scope:project,requires:stats:read",
            "method:GET,path:/greet,auth:user,scope:project,requires:null",
            "method:GET,path:/hits,auth:user,scope:project,requires:hits:read",
            "method:GET,path:/nap,auth:user,scope:instance,requires:null",
            "method:GET,path:/received,auth:user,scope:project,requires:stats:read",
            "method:GET,path:/sleep,auth:user,scope:instance,requires:null",
            "method:GET,path:/spin,auth:user,scope:instance,requires:null",
            "method:POST,path:/core,auth:user,scope:project,requires:null",
            "method:POST,path:/echo,auth:user,scope:project,requires:null",
            "method:POST,path:/fetch,auth:user,scope:instance,requires:null",
            "method:POST,path:/hit,auth:public,scope:project,requires:null",
            "method:POST,path:/hits,auth:user,scope:project,requires:null",
            "method:POST,path:/instance-echo,auth:user,scope:instance,requires:instance-echo:read,mcp:name:instance_echo,description:Echo an instance request,input_schema:properties:project_id:type:string,required:[project_id],type:object",
            "method:POST,path:/integrations,auth:user,scope:project,requires:null",
            "method:POST,path:/later,auth:user,scope:project,requires:null",
            "method:POST,path:/mcp-echo,auth:user,scope:project,requires:stats:read,mcp:name:echo,description:Echo the given message,input_schema:additionalProperties:false,properties:message:description:What to send back.,type:string,required:[message],type:object",
        ]
    );
}

#[test]
fn scheduled_tasks_are_read_with_their_crontabs() {
    let mut tasks: Vec<String> = inspect(hello_wasm())
        .unwrap()
        .tasks
        .iter()
        .map(|t| {
            format!(
                "{} {}",
                t.name,
                t.cron.as_deref().or(t.setting.as_deref()).unwrap()
            )
        })
        .collect();
    tasks.sort();
    assert_eq!(
        tasks,
        [
            "broken * * * * *",
            "digest digestSchedule",
            "heartbeat * * * * *",
            "slow * * * * *",
            "yearly 0 0 1 1 *",
        ]
    );
}

#[test]
fn jobs_are_read_by_name() {
    let mut jobs: Vec<_> = inspect(hello_wasm())
        .unwrap()
        .jobs
        .into_iter()
        .map(|j| j.name)
        .collect();
    jobs.sort();
    assert_eq!(jobs, ["flaky", "record"]);
}

#[test]
fn event_handlers_are_read_with_their_versions() {
    let mut events: Vec<_> = inspect(hello_wasm())
        .unwrap()
        .events
        .into_iter()
        .map(|e| (e.kind, e.version))
        .collect();
    events.sort();
    assert_eq!(
        events,
        [
            ("issue.created".to_string(), 1),
            ("issue.unresolved".to_string(), 1),
            ("monitor.failed".to_string(), 1),
            ("release.created".to_string(), 1),
        ]
    );
}

#[test]
fn its_database_is_whether_it_imports_it() {
    assert!(
        inspect(hello_wasm()).unwrap().sql,
        "hello uses its database"
    );
}

#[test]
fn the_integrations_it_sends_through_are_the_ones_it_imports() {
    let mut kinds = inspect(hello_wasm()).unwrap().integrations;
    kinds.sort();
    assert_eq!(
        kinds,
        [
            "custom_webhook",
            "direct",
            "email",
            "github",
            "gitlab",
            "slack",
            "webhook"
        ]
    );
}

#[test]
fn something_that_is_not_a_plugin_is_refused() {
    let err = inspect(b"not wasm").unwrap_err();
    assert!(err.to_string().contains("not a Rustrak plugin"), "{err}");
}
