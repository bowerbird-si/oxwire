struct Example;

#[oxwire::actions]
impl Example {
    #[computed(cache, tags = ["inventory"])]
    fn total(&self) -> u32 {
        0
    }
}

fn main() {}
