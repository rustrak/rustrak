use rustrak_plugin::ToolInput;

#[derive(serde::Deserialize, ToolInput)]
enum Search {
    Text,
}

fn main() {}
