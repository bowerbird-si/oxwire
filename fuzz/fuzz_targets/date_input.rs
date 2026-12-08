#![no_main]
//! Date and time input parsing (`Date::parse`, `WireTime`, and the typed wire edit that browser input reaches).
//!
//! The first byte picks the time zone; the rest is the input text.
//!
//! Checks:
//! - no input panics, in any zone;
//! - an accepted date formats to an ATOM string that parses back to the same second and offset in every zone,
//!   and survives serde;
//! - a wire edit with the same text and zone agrees with `Date::parse`, and refuses what it refuses;
//! - an accepted time is `HH:MM[:SS]`, and formats to `HH:MM:SS` that parses back to the same time.

use jiff::tz::{Offset, TimeZone};
use libfuzzer_sys::fuzz_target;
use oxwire::{Date, IlluminateDate, Wire, WireTime, with_date_timezone};
use serde_json::Value;

fn zone(selector: u8) -> TimeZone {
    let named = |name| TimeZone::get(name).unwrap_or(TimeZone::UTC);
    match selector % 8 {
        0 => TimeZone::UTC,
        1 => named("Europe/Brussels"),
        2 => named("America/New_York"),
        3 => named("Asia/Kolkata"),
        4 => named("Australia/Lord_Howe"),
        5 => TimeZone::fixed(Offset::from_seconds(-12 * 3600 - 45 * 60).unwrap()),
        6 => named("Pacific/Apia"),
        _ => named("America/Sao_Paulo"),
    }
}

fuzz_target!(|data: &[u8]| {
    let Some((&selector, rest)) = data.split_first() else {
        return;
    };
    let Ok(text) = std::str::from_utf8(rest) else {
        return;
    };
    let zone = zone(selector);

    let parsed = Date::<IlluminateDate>::parse_with_kind(text, &zone);
    if let Ok(date) = &parsed {
        let atom = date.atom();
        for other in [&zone, &TimeZone::UTC] {
            let again = Date::<IlluminateDate>::parse_with_kind(&atom, other)
                .unwrap_or_else(|error| panic!("{text:?} formats to {atom:?}, which is refused: {error:?}"));
            assert_eq!(again.atom(), atom, "{text:?} does not format stably");
            assert_eq!(again.zoned().offset(), date.zoned().offset());
        }
        let json = serde_json::to_value(date).unwrap();
        let back: Date<IlluminateDate> = serde_json::from_value(json).unwrap();
        assert_eq!(back.zoned().timestamp(), date.zoned().timestamp());
    }

    let current = Date::new(jiff::Timestamp::UNIX_EPOCH.in_tz("UTC").unwrap());
    let edit = with_date_timezone(zone.clone(), || {
        current.edit(&[], Some(Value::String(text.to_owned())))
    });
    match (&parsed, edit) {
        (Ok(date), Ok(apply)) => {
            let mut state = current.clone();
            apply(&mut state);
            assert_eq!(state.atom(), date.atom(), "edit and parse disagree for {text:?}");
        }
        (Err(_), Err(_)) => {}
        (parsed, edit) => panic!(
            "edit and parse disagree for {text:?}: parse ok={}, edit ok={}",
            parsed.is_ok(),
            edit.is_ok()
        ),
    }

    if let Ok(time) = text.parse::<WireTime>() {
        assert!(matches!(text.len(), 5 | 8));
        let json = serde_json::to_value(time).unwrap();
        let formatted = json.as_str().unwrap();
        assert_eq!(formatted.len(), 8);
        assert_eq!(formatted.parse::<WireTime>().unwrap(), time);
        assert_eq!(serde_json::from_value::<WireTime>(json).unwrap(), time);
    }
});
