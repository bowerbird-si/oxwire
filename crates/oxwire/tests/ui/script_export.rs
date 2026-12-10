#[oxwire::component(template = "<div></div><script>export function boot() {}</script>")]
#[derive(Default, serde::Deserialize, serde::Serialize)]
struct ScriptExport {
    count: i32,
}

fn main() {}
