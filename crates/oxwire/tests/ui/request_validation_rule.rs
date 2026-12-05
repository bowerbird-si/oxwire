#[derive(serde::Serialize, oxwire::Rules)]
struct Form {
    #[rules(current_password)]
    password: String,
}

fn main() {}
