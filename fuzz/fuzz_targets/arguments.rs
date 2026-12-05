#![no_main]
//! Action argument binding (positional and named) and event parameter binding.
//!
//! The binder is what `#[oxwire::actions]` generates for every action and listener: `take` each declared
//! argument in order, then `finish`. Event calls (`__dispatch`) first split into a name and parameters.
//!
//! Checks:
//! - binding never panics, whatever the values;
//! - a successful bind consumed every argument: extra positional or named arguments are refused;
//! - named parameters never come from numeric keys (they would be positional in PHP);
//! - a missing required argument is refused, a missing optional one is `None`.

use std::collections::BTreeMap;

use arbitrary::Arbitrary;
use libfuzzer_sys::fuzz_target;
use oxwire::CallParams;
use oxwire::fuzzing::{Arguments, event_params};
use oxwire_fuzz::{Json, Text};
use serde::de::DeserializeOwned;
use serde_json::{Map, Value};

#[derive(Arbitrary, Debug)]
enum Params {
    Positional(Vec<Json>),
    Named(Vec<(Text, Json)>),
    /// `__dispatch` parameters: `[event, params]`, or anything else.
    Event(Vec<Json>),
}

fn params(input: &Params) -> CallParams {
    match input {
        Params::Positional(values) | Params::Event(values) => {
            CallParams::Positional(values.iter().map(Json::value).collect())
        }
        Params::Named(values) => CallParams::Named(
            values
                .iter()
                .map(|(k, v)| (k.as_str().to_owned(), v.value()))
                .collect::<Map<_, _>>(),
        ),
    }
}

fn len(params: &CallParams) -> usize {
    match params {
        CallParams::Positional(values) => values.len(),
        CallParams::Named(values) => values.len(),
    }
}

fn take<T: DeserializeOwned>(args: &mut Arguments, name: &str, optional: bool) -> Option<T> {
    args.take(name, optional).ok()
}

// Each signature mirrors a generated binder: `fn name(a: A, b: Option<B>, ...)`.
fn bind(params: CallParams, signature: u8) -> Option<usize> {
    let given = len(&params);
    let named = matches!(params, CallParams::Named(_));
    let mut args = Arguments::new(params.clone());
    let declared = match signature % 6 {
        0 => 0,
        1 => {
            take::<i64>(&mut args, "amount", false)?;
            take::<Option<String>>(&mut args, "note", true)?;
            2
        }
        2 => {
            take::<String>(&mut args, "value", false)?;
            1
        }
        3 => {
            take::<Vec<u32>>(&mut args, "ids", false)?;
            take::<bool>(&mut args, "flag", false)?;
            take::<Option<f64>>(&mut args, "ratio", true)?;
            3
        }
        4 => {
            take::<BTreeMap<String, i64>>(&mut args, "map", false)?;
            take::<Option<Value>>(&mut args, "rest", true)?;
            2
        }
        _ => {
            let missing: Option<u8> = take(&mut args, "absent", true)?;
            if named && let CallParams::Named(values) = &params {
                assert_eq!(
                    missing.is_some(),
                    values.get("absent").is_some_and(|v| !v.is_null())
                );
            }
            1
        }
    };
    args.finish().ok()?;
    assert!(given <= declared, "extra arguments were accepted");
    Some(declared)
}

fuzz_target!(|input: (Params, u8)| {
    let (input, signature) = input;
    let call = params(&input);
    if matches!(input, Params::Event(_)) {
        if let Ok((_, params)) = event_params(call) {
            if let CallParams::Named(values) = &params {
                assert!(values.keys().all(|key| key.parse::<i64>().is_err()));
            }
            bind(params, signature);
        }
    } else {
        bind(call, signature);
    }
});
