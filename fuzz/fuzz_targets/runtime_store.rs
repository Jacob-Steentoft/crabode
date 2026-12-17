#![no_main]

use std::fs;
use std::path::PathBuf;

use crabode_fuzz::run;
use crabode_runtime::jiff::Timestamp;
use crabode_runtime::{Store, StoreError};
use libfuzzer_sys::fuzz_target;
use serde_json::Value;

const KEYS: [&str; 4] = ["a", "b/c", "flag", "when"];

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!("crabode-fuzz-store-{}", std::process::id()));
        fs::create_dir_all(&path).expect("a scratch directory");
        Self(path)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        drop(fs::remove_dir_all(&self.0));
    }
}

fn read_all(store: &Store) {
    for key in KEYS {
        drop(store.contains(key));
        drop(store.get::<Value>(key));
        drop(store.get::<String>(key));
        drop(store.get::<u64>(key));
        drop(store.get::<Option<bool>>(key));
        drop(store.get::<Vec<f64>>(key));
        drop(store.get::<Timestamp>(key));
        drop(store.scoped("x").get::<Value>(key));
    }
}

fuzz_target!(|bytes: &[u8]| {
    let scratch = Scratch::new();
    let path = scratch.0.join("store.json");
    fs::write(&path, bytes).expect("the file");
    let Ok(store) = Store::open(&path) else {
        assert_eq!(fs::read(&path).expect("the file"), bytes);
        return;
    };
    read_all(&store);
    run(async {
        let marker = serde_json::json!({"n": 1.5, "t": "text"});
        store.set("flag", &marker).await.expect("a set");
        store.scoped("x").set("a", &true).await.expect("a set");
        assert!(store.remove("flag").await.expect("a remove"));
        store
            .set("when", &Timestamp::UNIX_EPOCH)
            .await
            .expect("a set");
    });
    drop(store);

    let again = Store::open(&path).expect("what the store wrote can be read");
    assert_eq!(
        again.get::<Timestamp>("when").expect("readable"),
        Some(Timestamp::UNIX_EPOCH)
    );
    assert_eq!(
        again.scoped("x").get::<bool>("a").ok().flatten(),
        Some(true)
    );
    assert!(matches!(
        again.get::<Value>("flag"),
        Ok(None) | Err(StoreError::Decode { .. })
    ));
    read_all(&again);
});
