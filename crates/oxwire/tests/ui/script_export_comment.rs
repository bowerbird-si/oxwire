#[oxwire::component(template = "<div></div><script>/* license */ export const x = 1;</script>")]
#[derive(Default, serde::Deserialize, serde::Serialize)]
struct ScriptExportComment {
    count: i32,
}

fn main() {}
