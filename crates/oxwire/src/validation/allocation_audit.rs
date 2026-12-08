//! Flag changes to common allocation spellings in the validation sources.
//! Matching exact trimmed lines and counts is a review prompt, not proof
//! that the nearby reservation still exists, is adequate, or runs first.
//! This scan cannot see allocations in dependencies, helpers elsewhere,
//! different spellings or code beyond the first inline test module.
//! The counting allocator exercises key paths through the real validator.

use std::{collections::BTreeMap, fs, path::Path};

#[test]
fn validation_allocation_edges_are_audited() {
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let patterns = regex::Regex::new(concat!(
        r"\b(?:format|write|writeln|vec|json)!\s*[\[({]|",
        r"\.(?:push(?:_str)?|insert|entry|extend\w*|append|clone|cloned|collect|to_owned|to_string|to_vec|into_owned|into|",
        r"replace\w*|join|repeat|resize\w*|reserve\w*|with_capacity|to_(?:upper|lower)case|sample_string)\s*(?:\(|::)|",
        r"\b(?:str|String|Vec|Box|Arc|Cow|Props|InputValue)::(?:from\w*|new|with_capacity)\s*(?:\(|::)|",
        r"\b(?:serde_json::(?:to_value|from_slice|from_value|to_writer))\s*\(|\.(?:message|label|other_label)\s*\(",
    ))
    .unwrap();

    let mut actual = BTreeMap::<String, usize>::new();
    let mut audit = |file: &str| {
        let contents = fs::read_to_string(source.join(file)).unwrap();
        let production = contents.split("#[cfg(test)]\nmod tests {").next().unwrap();
        for line in production.lines().map(str::trim) {
            if !line.starts_with("//") && patterns.is_match(line) {
                *actual.entry(format!("{file}|{line}")).or_default() += 1;
            }
        }
    };
    audit("validation.rs");
    for entry in fs::read_dir(source.join("validation")).unwrap() {
        let name = entry.unwrap().file_name().into_string().unwrap();
        if name.ends_with(".rs")
            && name != "allocation_audit.rs"
            && !include_str!("../validation.rs")
                .contains(&format!("#[cfg(test)]\nmod {};", name.trim_end_matches(".rs")))
        {
            audit(&format!("validation/{name}"));
        }
    }

    let expected = include_str!("allocation.allow")
        .lines()
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .map(|line| {
            let (count, edge) = line.split_once('|').unwrap();
            (edge.to_owned(), count.parse::<usize>().unwrap())
        })
        .collect::<BTreeMap<_, _>>();
    let differences = actual
        .keys()
        .chain(expected.keys())
        .filter(|edge| actual.get(*edge) != expected.get(*edge))
        .map(|edge| (edge, expected.get(edge), actual.get(edge)))
        .collect::<std::collections::BTreeSet<_>>();
    assert!(
        differences.is_empty(),
        "review allocation edges (source, allowed, actual): {differences:#?}"
    );
}
