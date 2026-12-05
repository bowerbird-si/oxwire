struct Example;

#[oxwire::actions]
impl Example {
    pub fn generic<T>(&mut self, value: T) {}
}

fn main() {}
