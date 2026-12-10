#[oxwire::component(template = "<div></div><script>setup(); export\r\n{};</script>")]
#[derive(Default, serde::Deserialize, serde::Serialize)]
struct ScriptExportMultilineCrlf {
    count: i32,
}

fn main() {}
