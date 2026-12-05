#![no_main]

use libfuzzer_sys::fuzz_target;
use oxwire::{Path, Wire};
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Deserialize, Serialize, Wire)]
#[wire(key = "id")]
struct Item {
    id: u64,
    #[locked]
    #[serde(default)]
    protected: u64,
    text: String,
}

#[derive(Debug, Deserialize, Serialize, Wire)]
struct State {
    list: Vec<Item>,
    counter: Option<i64>,
    #[wire(skip)]
    #[serde(skip)]
    cache: String,
}

fuzz_target!(|input: &str| {
    let (path, value) = input.split_once('\n').unwrap_or((input, ""));
    let Ok(path) = Path::parse(path) else {
        return;
    };
    let mut state = State {
        list: vec![Item {
            id: 1,
            protected: 42,
            text: String::new(),
        }],
        counter: None,
        cache: "secret".to_owned(),
    };
    let value = serde_json::from_str(value).unwrap_or_else(|_| Value::String(value.to_owned()));
    let before = serde_json::to_value(&state).unwrap();
    if state.set(&path, value).is_err() {
        assert_eq!(serde_json::to_value(&state).unwrap(), before);
    }
    let item = state.list.iter().find(|item| item.id == 1).unwrap();
    assert_eq!(item.protected, 42);
    assert_eq!(state.cache, "secret");
    assert!(state.list.iter().filter(|item| item.id == 1).count() == 1);
});
