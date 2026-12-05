//! Sign, verify and hydrate a component's state without a framework.

use oxwire::{Memo, Path, SnapshotKeys, Wire, dehydrate};
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Wire)]
struct Counter {
    count: i32,
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut counter = Counter { count: 0 };
    counter.set(&Path::parse("count")?, serde_json::json!("5"))?;

    let keys = SnapshotKeys::new(&[7; 32], &[])?;
    let snapshot = keys.sign(&Memo::default(), &Default::default(), &dehydrate(&counter)?)?;
    let restored: Counter = keys.verify(&snapshot)?.hydrate()?;
    assert_eq!(restored.count, 5);
    Ok(())
}
