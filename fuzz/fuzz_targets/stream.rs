#![no_main]
//! Stream chunk encoding and the final streamed payload.
//!
//! Checks:
//! - every chunk is one line of ASCII JSON, ending in a single newline, that decodes to the frame written;
//! - the final payload is ASCII, decodes to the same JSON, and never contains the client's stream marker,
//!   so returned data can't pose as an HTML-bearing stream frame.

use arbitrary::Arbitrary;
use libfuzzer_sys::fuzz_target;
use oxwire::StreamTarget;
use oxwire::fuzzing::{stream_final_payload, stream_frame};
use oxwire_fuzz::{Json, Text};
use serde_json::{Value, json};

#[derive(Arbitrary, Debug)]
struct Input {
    id: Text,
    target: u8,
    name: Text,
    content: Text,
    replace: bool,
    body: Json,
    raw: String,
}

const MARKER: &str = r#"{"stream":true"#;

fuzz_target!(|input: Input| {
    let name = input.name.as_str();
    let target = match input.target % 3 {
        0 => StreamTarget::Name(name),
        1 => StreamTarget::Element(name),
        _ => StreamTarget::Ref(name),
    };
    let mode = if input.replace { "replace" } else { "default" };
    let chunk = stream_frame(input.id.as_str(), &target, input.content.as_str(), mode);
    assert!(chunk.is_ascii(), "non-ASCII chunk");
    let line = chunk.strip_suffix('\n').expect("chunk ends with a newline");
    assert!(!line.contains(['\n', '\r']), "chunk spans lines");
    let frame: Value = serde_json::from_str(line).expect("chunk is JSON");
    assert_eq!(frame["stream"], json!(true));
    assert_eq!(frame["endStream"], json!(true));
    assert_eq!(frame["body"]["id"], json!(input.id.as_str()));
    assert_eq!(frame["body"]["content"], json!(input.content.as_str()));
    assert_eq!(frame["body"]["mode"], json!(mode));

    let body = json!({"components": [{"snapshot": "{}", "effects": {"returns": [input.body.value()]}}]});
    let text = body.to_string();
    let payload = stream_final_payload(&text);
    assert!(payload.is_ascii(), "non-ASCII payload");
    assert!(
        !payload.contains(MARKER),
        "returned data looks like a stream frame"
    );
    assert!(!payload.contains(['\n', '\r']));
    // serde_json's own reader reserves these keys; the browser does not.
    if !text.contains("$serde_json::private::") {
        assert_eq!(serde_json::from_str::<Value>(&payload).unwrap(), body);
    }

    let payload = stream_final_payload(&input.raw);
    assert!(payload.is_ascii() && !payload.contains(MARKER));
});
