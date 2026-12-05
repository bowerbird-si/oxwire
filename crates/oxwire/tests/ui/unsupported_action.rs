struct Example;

#[oxwire::actions]
impl Example {
    pub fn by_reference(&mut self, value: &str) {}
}

fn main() {}
