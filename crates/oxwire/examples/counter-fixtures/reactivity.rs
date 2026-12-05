use oxwire::prelude::*;

#[oxwire::component(view = "counter-fixture::reactivity")]
#[derive(Serialize, Deserialize, Default)]
pub struct Reactivity {
    number: i32,
}

#[oxwire::actions]
impl Reactivity {
    pub fn increment(&mut self) {
        self.number += 1;
    }
}

#[oxwire::component(view = "counter-fixture::reactivity-child")]
#[derive(Serialize, Deserialize, Default)]
pub struct ReactivityChild {
    #[reactive]
    number: i32,
    before: i32,
    after: i32,
    own: i32,
}

#[oxwire::actions]
impl ReactivityChild {
    #[updating(number)]
    fn capture_old(&mut self) {
        self.before = self.number;
    }

    #[updated(number)]
    fn capture_new(&mut self) {
        self.after = self.number;
    }

    pub fn own_call(&mut self) {
        self.own += 1;
    }

    pub fn mutate(&mut self) {
        self.number += 100;
    }
}
