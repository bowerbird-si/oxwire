//! Compile-pass checks for names shadowed at a downstream macro call site.
#![allow(dead_code)]

use oxwire::{Rules, Wire};

type String = ::std::boxed::Box<str>;
struct Box;
struct Option;
struct Result;
struct Vec;
struct Default;
struct Some;
struct None;
struct Ok;
struct Err;

#[derive(serde::Serialize, serde::Deserialize, Wire)]
struct Row {
    count: i32,
}

#[derive(oxwire::BackedEnum)]
enum Status {
    #[wire(value = "ready")]
    Ready,
}

#[oxwire::form]
#[derive(serde::Serialize, serde::Deserialize, ::core::default::Default)]
struct Form {
    count: i32,
}

#[derive(serde::Serialize, Rules)]
struct Input {
    #[rules(required)]
    count: i32,
}

#[oxwire::component(template = "<div>hygiene</div>")]
#[derive(serde::Serialize, serde::Deserialize, ::core::default::Default)]
struct Component {
    #[url]
    count: i32,
    #[session]
    saved: i32,
}

#[oxwire::actions]
impl Component {
    #[computed]
    fn doubled(&self) -> i32 {
        self.count * 2
    }

    #[js]
    fn expression(&self) -> &'static str {
        "return 1"
    }

    pub fn increment(&mut self) {
        self.count += 1;
    }
}

#[test]
fn wire_derive_does_not_capture_the_callers_string_alias() {
    assert_eq!(
        Row { count: 7 }.read(&["count"]),
        ::core::result::Result::Ok(7.into())
    );
}
