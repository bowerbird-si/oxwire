//! Compile-time component API diagnostics.

#[test]
fn rejects_unsupported_signatures() {
    trybuild::TestCases::new().compile_fail("tests/ui/*.rs");
}
