use rustrak_plugin::ToolInput;

#[derive(serde::Deserialize, ToolInput)]
struct Search {
    pair: (String, String),
}

fn main() {}
