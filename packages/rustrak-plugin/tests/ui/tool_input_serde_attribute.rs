use rustrak_plugin::ToolInput;

#[derive(serde::Deserialize, ToolInput)]
struct Search {
    #[serde(flatten)]
    rest: serde_json::Value,
}

fn main() {}
