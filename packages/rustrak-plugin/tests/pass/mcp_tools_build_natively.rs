// A plugin's own unit tests build it natively: its MCP tools must compile
// there too, on macOS included, whose sections need a `segment,section` name.
rustrak_plugin::mcp_tool!(
    r#"{"name":"query","description":"Query","route":"/query","input_schema":{"type":"object"}}"#
);

fn main() {}
