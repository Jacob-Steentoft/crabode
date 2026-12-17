//! The persistent store, on real files in a scratch directory under Cargo's `target`.
//! Every name and value is made up.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::float_cmp
)]

use std::collections::BTreeMap;
use std::fs;
use std::future::Future;
use std::io;
use std::path::{Path, PathBuf};
use std::pin::pin;
use std::sync::atomic::{AtomicU32, Ordering};
use std::task::{Context, Poll, Waker};
use std::time::Duration;

use crabode_runtime::store::{Store, StoreError};
use crabode_runtime::{Error, Timestamp};
use serde_json::{Value, json};

/// A directory of its own for one test, removed afterwards.
struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let name = format!(
            "store-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        );
        let path = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
        fs::create_dir_all(&path).expect("a scratch directory");
        Self(path)
    }

    /// The file of the store.
    fn file(&self) -> PathBuf {
        self.0.join("store.json")
    }

    fn temporary(&self) -> PathBuf {
        self.0.join("store.json.tmp")
    }

    fn open(&self) -> Store {
        Store::open(self.file()).expect("opening the store")
    }

    /// What is in the file.
    fn content(&self) -> String {
        fs::read_to_string(self.file()).expect("the file of the store")
    }

    /// What is in the file, parsed.
    fn json(&self) -> Value {
        serde_json::from_str(&self.content()).expect("JSON in the file")
    }

    /// The names of the files in the directory, sorted.
    fn names(&self) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(&self.0)
            .expect("the scratch directory")
            .map(|entry| {
                let name = entry.expect("an entry").file_name();
                name.into_string().expect("a name")
            })
            .collect();
        names.sort();
        names
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// The time a test gets.
const LIMIT: Duration = Duration::from_secs(60);

/// Runs a test with a time limit, so that a regression fails instead of hanging.
async fn within<T>(test: impl Future<Output = T>) -> T {
    tokio::time::timeout(LIMIT, test)
        .await
        .expect("the test did not finish in time")
}

/// Stores a value of each of several types. [`read_some`] reads them back.
async fn store_some(store: &Store) {
    store.set("flag", &true).await.expect("set");
    store.set("count", &-42_i64).await.expect("set");
    store.set("big", &u64::MAX).await.expect("set");
    store.set("temperature", &17.5_f64).await.expect("set");
    store.set("name", "Porch").await.expect("set");
    store.set("owned", &"Attic".to_owned()).await.expect("set");
    store
        .set("rooms", &vec!["porch".to_owned(), "attic".to_owned()])
        .await
        .expect("set");
    store.set("pair", &(3_u8, "three")).await.expect("set");
    store.set("nothing", &None::<i64>).await.expect("set");
    store.set("something", &Some(7_i64)).await.expect("set");
    let levels: BTreeMap<String, f64> = [("porch".to_owned(), 0.5), ("attic".to_owned(), 1.0)]
        .into_iter()
        .collect();
    store.set("levels", &levels).await.expect("set");
    let seen: Timestamp = "2026-12-01T06:30:00Z".parse().expect("a time");
    store.set("seen", &seen).await.expect("set");
    store
        .set("anything", &json!({"a": [1, "two", null]}))
        .await
        .expect("set");
}

fn read_some(store: &Store) {
    assert_eq!(store.get::<bool>("flag").expect("get"), Some(true));
    assert_eq!(store.get::<i64>("count").expect("get"), Some(-42));
    assert_eq!(store.get::<u64>("big").expect("get"), Some(u64::MAX));
    assert_eq!(store.get::<f64>("temperature").expect("get"), Some(17.5));
    assert_eq!(
        store.get::<String>("name").expect("get").as_deref(),
        Some("Porch")
    );
    assert_eq!(
        store.get::<String>("owned").expect("get").as_deref(),
        Some("Attic")
    );
    assert_eq!(
        store.get::<Vec<String>>("rooms").expect("get"),
        Some(vec!["porch".to_owned(), "attic".to_owned()])
    );
    assert_eq!(
        store.get::<(u8, String)>("pair").expect("get"),
        Some((3, "three".to_owned()))
    );
    // A stored `null` is a value: `None` inside, not "no such key".
    assert_eq!(
        store.get::<Option<i64>>("nothing").expect("get"),
        Some(None)
    );
    assert!(store.contains("nothing"));
    assert_eq!(
        store.get::<Option<i64>>("something").expect("get"),
        Some(Some(7))
    );
    assert_eq!(store.get::<i64>("something").expect("get"), Some(7));
    let levels = store
        .get::<BTreeMap<String, f64>>("levels")
        .expect("get")
        .expect("the levels");
    assert_eq!(levels["porch"], 0.5);
    assert_eq!(levels["attic"], 1.0);
    let seen: Timestamp = "2026-12-01T06:30:00Z".parse().expect("a time");
    assert_eq!(store.get::<Timestamp>("seen").expect("get"), Some(seen));
    assert_eq!(
        store.get::<Value>("anything").expect("get"),
        Some(json!({"a": [1, "two", null]}))
    );
    // And what was never stored.
    assert_eq!(store.get::<bool>("no_such_key").expect("get"), None);
    assert!(!store.contains("no_such_key"));
}

#[tokio::test]
async fn values_of_several_types_come_back_as_they_were_stored() {
    within(async {
        let memory = Store::in_memory();
        assert_eq!(memory.path(), None);
        store_some(&memory).await;
        read_some(&memory);

        let scratch = Scratch::new();
        let store = scratch.open();
        assert_eq!(store.path(), Some(scratch.file().as_path()));
        store_some(&store).await;
        read_some(&store);
        // A clone is the same store.
        read_some(&store.clone());
    })
    .await;
}

#[tokio::test]
async fn what_was_stored_is_there_after_the_store_is_opened_again() {
    within(async {
        let scratch = Scratch::new();
        let store = scratch.open();
        store_some(&store).await;
        store.set("flag", &false).await.expect("set");
        store.set("flag", &true).await.expect("set");
        assert!(store.remove("owned").await.expect("remove"));
        assert_eq!(store.get::<String>("owned").expect("get"), None);
        drop(store);

        let store = scratch.open();
        assert_eq!(store.get::<String>("owned").expect("get"), None);
        store.set("owned", "Attic").await.expect("set");
        read_some(&store);
        drop(store);
        read_some(&scratch.open());
    })
    .await;
}

#[tokio::test]
async fn the_file_is_readable_json_with_sorted_keys() {
    within(async {
        let scratch = Scratch::new();
        let store = scratch.open();
        store.set("zone", "home").await.expect("set");
        store
            .scoped("porch_light")
            .set("armed", &true)
            .await
            .expect("set");
        store
            .scoped("garage")
            .set("door", &json!({"open": false, "closed_at": 1_797_500_000}))
            .await
            .expect("set");
        store.set("answer", &42).await.expect("set");
        assert_eq!(
            scratch.content(),
            r#"{
  "answer": 42,
  "garage/door": {
    "closed_at": 1797500000,
    "open": false
  },
  "porch_light/armed": true,
  "zone": "home"
}
"#
        );
        // The store, its lock, and no temporary file.
        assert_eq!(scratch.names(), ["store.json", "store.json.lock"]);

        store.remove("answer").await.expect("remove");
        store.scoped("garage").remove("door").await.expect("remove");
        store.remove("zone").await.expect("remove");
        store
            .scoped("porch_light")
            .remove("armed")
            .await
            .expect("remove");
        assert_eq!(scratch.content(), "{}\n");
    })
    .await;
}

#[tokio::test]
async fn a_file_that_was_edited_by_hand_is_read() {
    within(async {
        let scratch = Scratch::new();
        // Another layout, Windows line ends, a byte order mark, a key twice.
        fs::write(
            scratch.file(),
            "\u{feff}{\"porch_light/armed\": true,\r\n\r\n   \"count\":1, \"count\" : 2}\r\n",
        )
        .expect("written");
        let store = scratch.open();
        assert_eq!(
            store
                .scoped("porch_light")
                .get::<bool>("armed")
                .expect("get"),
            Some(true)
        );
        assert_eq!(store.get::<i64>("count").expect("get"), Some(2));
        store.set("count", &3).await.expect("set");
        assert_eq!(
            scratch.content(),
            "{\n  \"count\": 3,\n  \"porch_light/armed\": true\n}\n"
        );
    })
    .await;
}

#[tokio::test]
async fn views_keep_their_keys_apart() {
    within(async {
        for store in [Store::in_memory(), Scratch::new().open()] {
            let porch = store.scoped("porch_light");
            let garage = store.scoped("garage");
            store.set("armed", &1).await.expect("set");
            porch.set("armed", &2).await.expect("set");
            garage.set("armed", &3).await.expect("set");
            garage.scoped("door").set("armed", &4).await.expect("set");
            assert_eq!(store.get::<i64>("armed").expect("get"), Some(1));
            assert_eq!(porch.get::<i64>("armed").expect("get"), Some(2));
            assert_eq!(garage.get::<i64>("armed").expect("get"), Some(3));
            assert_eq!(
                garage.scoped("door").get::<i64>("armed").expect("get"),
                Some(4)
            );

            // The same name is the same view, whichever handle it was made from.
            assert_eq!(
                store
                    .clone()
                    .scoped("porch_light")
                    .get::<i64>("armed")
                    .expect("get"),
                Some(2)
            );
            assert_eq!(
                store
                    .scoped("garage")
                    .scoped("door")
                    .get::<i64>("armed")
                    .expect("get"),
                Some(4)
            );
            assert_eq!(porch.path(), store.path());

            // Removing in one view leaves the others.
            assert!(porch.remove("armed").await.expect("remove"));
            assert!(!porch.remove("armed").await.expect("remove"));
            assert!(!porch.contains("armed"));
            assert_eq!(store.get::<i64>("armed").expect("get"), Some(1));
            assert_eq!(garage.get::<i64>("armed").expect("get"), Some(3));

            // A key that looks like a view's is not one, and the other way round.
            store.set("garage/armed", &5).await.expect("set");
            assert_eq!(garage.get::<i64>("armed").expect("get"), Some(3));
            assert_eq!(store.get::<i64>("garage/armed").expect("get"), Some(5));
            garage.set("door/armed", &6).await.expect("set");
            assert_eq!(
                garage.scoped("door").get::<i64>("armed").expect("get"),
                Some(4)
            );
            let odd = store.scoped("a/b");
            odd.set("c", &7).await.expect("set");
            assert_eq!(
                store.scoped("a").scoped("b").get::<i64>("c").expect("get"),
                None
            );
            assert_eq!(store.scoped("a").get::<i64>("b/c").expect("get"), None);
            assert_eq!(store.get::<i64>("a/b/c").expect("get"), None);
            assert_eq!(odd.get::<i64>("c").expect("get"), Some(7));
            // Escaping is not undone by text that looks escaped.
            store.set("a%2Fb/c", &8).await.expect("set");
            store.scoped("a%2Fb").set("c", &9).await.expect("set");
            assert_eq!(odd.get::<i64>("c").expect("get"), Some(7));
            assert_eq!(store.get::<i64>("a%2Fb/c").expect("get"), Some(8));
            assert_eq!(store.scoped("a%2Fb").get::<i64>("c").expect("get"), Some(9));
            // An empty name and an empty key are names and keys like any other.
            store.scoped("").set("", &10).await.expect("set");
            store.set("", &11).await.expect("set");
            assert_eq!(store.scoped("").get::<i64>("").expect("get"), Some(10));
            assert_eq!(store.get::<i64>("").expect("get"), Some(11));
        }
    })
    .await;
}

#[tokio::test]
async fn the_keys_of_views_in_the_file() {
    within(async {
        let scratch = Scratch::new();
        let store = scratch.open();
        store.set("garage/armed", &1).await.expect("set");
        store.scoped("garage").set("armed", &2).await.expect("set");
        store
            .scoped("garage")
            .scoped("door")
            .set("50% open", &3)
            .await
            .expect("set");
        store.scoped("a/b").set("c", &4).await.expect("set");
        assert_eq!(
            scratch.json(),
            json!({
                "garage%2Farmed": 1,
                "garage/armed": 2,
                "garage/door/50%25 open": 3,
                "a%2Fb/c": 4,
            })
        );
    })
    .await;
}

#[tokio::test]
async fn a_missing_file_is_an_empty_store_and_is_made_by_the_first_write() {
    within(async {
        let scratch = Scratch::new();
        let store = scratch.open();
        assert_eq!(store.get::<bool>("flag").expect("get"), None);
        // Opening wrote nothing but the lock.
        assert_eq!(scratch.names(), ["store.json.lock"]);
        // Removing what is not there writes nothing either.
        assert!(!store.remove("flag").await.expect("remove"));
        assert_eq!(scratch.names(), ["store.json.lock"]);

        store.set("flag", &true).await.expect("set");
        assert_eq!(scratch.names(), ["store.json", "store.json.lock"]);
        assert_eq!(scratch.json(), json!({"flag": true}));
    })
    .await;
}

#[tokio::test]
async fn a_missing_directory_is_an_error_that_says_so() {
    within(async {
        let scratch = Scratch::new();
        let path = scratch.0.join("no_such_directory").join("store.json");
        let error = Store::open(&path).expect_err("no directory");
        assert_eq!(
            error,
            StoreError::MissingDirectory {
                path: path.clone(),
                directory: scratch.0.join("no_such_directory"),
            }
        );
        let message = error.to_string();
        assert!(message.contains("no_such_directory"), "{message}");
        assert!(message.contains("does not exist"), "{message}");
        // Nothing was made.
        assert_eq!(scratch.names(), [] as [String; 0]);

        // A file where the directory should be.
        fs::write(scratch.0.join("a_file"), "x").expect("written");
        let error = Store::open(scratch.0.join("a_file").join("store.json")).expect_err("a file");
        assert!(matches!(error, StoreError::MissingDirectory { .. }));

        // A path that names no file.
        let error = Store::open(scratch.0.join("..")).expect_err("no file name");
        assert!(
            matches!(&error, StoreError::Io { kind, .. } if *kind == io::ErrorKind::InvalidInput),
            "{error:?}"
        );
    })
    .await;
}

#[tokio::test]
async fn a_file_that_cannot_be_parsed_is_an_error_and_is_left_alone() {
    within(async {
        let cases: [(&str, &[u8]); 6] = [
            ("cut off", b"{\"flag\": tr"),
            ("not JSON", b"flag = true\n"),
            ("empty", b""),
            ("an array", b"[1, 2, 3]\n"),
            ("a string", b"\"flag\"\n"),
            ("not text", &[0xff, 0xfe, 0x00, 0x7b]),
        ];
        for (what, content) in cases {
            let scratch = Scratch::new();
            fs::write(scratch.file(), content).expect("written");

            let error = Store::open(scratch.file()).expect_err(what);
            let StoreError::Corrupt { path, reason } = &error else {
                panic!("{what}: {error:?}");
            };
            assert_eq!(path, &scratch.file());
            assert_ne!(reason, "");
            // The message names the file.
            let message = error.to_string();
            assert!(
                message.contains(&scratch.file().display().to_string()),
                "{message}"
            );
            // The file is as it was, and nothing was put next to it but the lock.
            assert_eq!(
                fs::read(scratch.file()).expect("the file"),
                content,
                "{what}"
            );
            assert_eq!(scratch.names(), ["store.json", "store.json.lock"]);
            // The same again: failing did not change anything.
            assert_eq!(Store::open(scratch.file()).expect_err(what), error);

            // Once it is repaired, it opens.
            fs::write(scratch.file(), "{\"flag\": true}").expect("written");
            let store = scratch.open();
            assert_eq!(store.get::<bool>("flag").expect("get"), Some(true));
        }
    })
    .await;
}

#[tokio::test]
async fn a_value_of_another_type_is_an_error_for_its_key_only() {
    within(async {
        let scratch = Scratch::new();
        let store = scratch.open();
        let porch = store.scoped("porch_light");
        porch.set("armed", "yes").await.expect("set");
        porch.set("count", &3).await.expect("set");

        let error = porch.get::<bool>("armed").expect_err("not a bool");
        let StoreError::Decode {
            key,
            expected,
            reason,
        } = &error
        else {
            panic!("{error:?}");
        };
        // The key as it is in the file, and the type that was asked for.
        assert_eq!(key, "porch_light/armed");
        assert_eq!(*expected, "bool");
        assert!(reason.contains("expected a boolean"), "{reason}");
        assert_eq!(
            error.to_string(),
            format!("the value of `porch_light/armed` in the store is not a `bool`: {reason}")
        );

        // The value is still there, the other key reads, and the file is whole.
        assert_eq!(
            porch.get::<String>("armed").expect("get").as_deref(),
            Some("yes")
        );
        assert_eq!(porch.get::<i64>("count").expect("get"), Some(3));
        assert!(porch.get::<Vec<i64>>("count").is_err());
        assert_eq!(
            scratch.json(),
            json!({"porch_light/armed": "yes", "porch_light/count": 3})
        );
        // Storing the right type puts it right.
        porch.set("armed", &true).await.expect("set");
        assert_eq!(porch.get::<bool>("armed").expect("get"), Some(true));

        // A number that JSON cannot hold is stored as `null`.
        porch.set("level", &f64::NAN).await.expect("set");
        assert!(matches!(
            porch.get::<f64>("level"),
            Err(StoreError::Decode { .. })
        ));
        assert_eq!(porch.get::<Option<f64>>("level").expect("get"), Some(None));
    })
    .await;
}

#[tokio::test]
async fn a_value_that_is_not_json_is_refused_and_nothing_changes() {
    within(async {
        let scratch = Scratch::new();
        let store = scratch.open();
        store.set("levels", &1).await.expect("set");
        let before = scratch.content();

        // JSON has text for keys and nothing else.
        let by_pair: BTreeMap<(u8, u8), u8> = [((1, 2), 3)].into_iter().collect();
        let error = store
            .scoped("attic")
            .set("levels", &by_pair)
            .await
            .expect_err("not JSON");
        let StoreError::Encode { key, reason } = &error else {
            panic!("{error:?}");
        };
        assert_eq!(key, "attic/levels");
        assert_ne!(reason, "");
        assert!(!store.scoped("attic").contains("levels"));
        assert_eq!(scratch.content(), before);
    })
    .await;
}

#[tokio::test]
async fn a_temporary_file_left_by_a_crash_does_not_matter() {
    within(async {
        let scratch = Scratch::new();
        let store = scratch.open();
        store.set("flag", &true).await.expect("set");
        drop(store);
        // The program died between writing the temporary file and renaming it.
        fs::write(scratch.temporary(), b"{\n  \"flag\": false,\n  \"cou").expect("written");

        let store = scratch.open();
        // The file is what counts, not the leftover.
        assert_eq!(store.get::<bool>("flag").expect("get"), Some(true));
        assert_eq!(store.get::<i64>("count").expect("get"), None);
        assert!(scratch.temporary().exists());

        store.set("count", &1).await.expect("set");
        assert_eq!(scratch.json(), json!({"flag": true, "count": 1}));
        assert_eq!(scratch.names(), ["store.json", "store.json.lock"]);
    })
    .await;
}

#[tokio::test]
async fn a_write_that_fails_leaves_the_old_file_and_the_old_memory() {
    within(async {
        let scratch = Scratch::new();
        let store = scratch.open();
        store.set("flag", &true).await.expect("set");
        let before = scratch.content();

        // Something is in the way of the temporary file: no write can get anywhere.
        fs::create_dir(scratch.temporary()).expect("a directory");
        let error = store.set("count", &1).await.expect_err("the write fails");
        let StoreError::Io { path, action, .. } = &error else {
            panic!("{error:?}");
        };
        assert_eq!(path, &scratch.file());
        assert_eq!(*action, "create the temporary file");
        assert!(
            error
                .to_string()
                .contains("could not create the temporary file"),
            "{error}"
        );
        // The file is exactly as it was.
        assert_eq!(scratch.content(), before);
        // Nor is the value in memory.
        assert_eq!(store.get::<i64>("count").expect("get"), None);

        // Still failing: so does every write, also a removal; nothing changes.
        assert!(store.set("count", &1).await.is_err());
        assert!(store.set("flag", &false).await.is_err());
        assert!(store.remove("flag").await.is_err());
        assert_eq!(scratch.content(), before);
        assert_eq!(store.get::<bool>("flag").expect("get"), Some(true));

        // The disk is fine again.
        fs::remove_dir(scratch.temporary()).expect("removed");
        store.set("name", "Porch").await.expect("set");
        assert_eq!(scratch.json(), json!({"flag": true, "name": "Porch"}));
        drop(store);
        let store = scratch.open();
        assert_eq!(store.get::<i64>("count").expect("get"), None);
        assert_eq!(store.get::<bool>("flag").expect("get"), Some(true));
    })
    .await;
}

#[tokio::test]
async fn storing_what_is_stored_already_does_not_write() {
    within(async {
        let scratch = Scratch::new();
        let store = scratch.open();
        store.set("flag", &true).await.expect("set");

        // No write can get anywhere now, and none is tried.
        fs::create_dir(scratch.temporary()).expect("a directory");
        store.set("flag", &true).await.expect("nothing to write");
        assert!(!store.remove("count").await.expect("nothing to write"));

        // A new value is written, and fails.
        assert!(store.set("count", &1).await.is_err());
        fs::remove_dir(scratch.temporary()).expect("removed");
        store.set("count", &1).await.expect("set");
        assert_eq!(scratch.json(), json!({"flag": true, "count": 1}));
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn many_tasks_storing_at_once_leave_a_whole_file_with_every_key() {
    within(async {
        const TASKS: usize = 16;
        const KEYS: usize = 25;
        let scratch = Scratch::new();
        let store = scratch.open();

        let mut tasks = Vec::new();
        for task in 0..TASKS {
            let store = store.clone();
            tasks.push(tokio::spawn(async move {
                let own = store.scoped(&format!("task_{task:02}"));
                for key in 0..KEYS {
                    own.set(&format!("key_{key:02}"), &(task * 1000 + key))
                        .await
                        .expect("set");
                    // On disk when `set` returns; a counter that all of them write, too.
                    store.set("last", &task).await.expect("set");
                }
            }));
        }
        for task in tasks {
            task.await.expect("the task");
        }

        let check = |store: &Store| {
            for task in 0..TASKS {
                let own = store.scoped(&format!("task_{task:02}"));
                for key in 0..KEYS {
                    assert_eq!(
                        own.get::<usize>(&format!("key_{key:02}")).expect("get"),
                        Some(task * 1000 + key)
                    );
                }
            }
            assert!(store.get::<usize>("last").expect("get").expect("last") < TASKS);
        };
        check(&store);
        // The file is whole and has all of it.
        let file = scratch.json();
        assert_eq!(file.as_object().expect("an object").len(), TASKS * KEYS + 1);
        assert_eq!(file["task_07/key_11"], json!(7011));
        assert_eq!(scratch.names(), ["store.json", "store.json.lock"]);
        drop(store);
        check(&scratch.open());
    })
    .await;
}

/// Unix only: there a rename swaps the file under a reader in one step. On Windows the
/// swap is one step as well, but a reader that opens the file in that instant may be
/// turned away, which is not what this test is about.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_file_is_whole_at_every_moment_while_it_is_written() {
    within(async {
        let scratch = Scratch::new();
        let store = scratch.open();
        store.set("count", &0).await.expect("set");

        let writer = {
            let store = store.clone();
            tokio::spawn(async move {
                for count in 1..=200 {
                    store.set("count", &count).await.expect("set");
                    // Each one is in the file when `set` has returned.
                }
            })
        };
        // A reader that looks at the file all the while never sees half of one.
        let file = scratch.file();
        let reader = tokio::task::spawn_blocking(move || {
            let mut last = 0;
            let mut looks = 0_u32;
            while last < 200 {
                let content = fs::read_to_string(&file).expect("the file is there");
                let value: Value = serde_json::from_str(&content)
                    .unwrap_or_else(|error| panic!("half a file: {error}: {content:?}"));
                let count = value["count"].as_i64().expect("a count");
                assert!(count >= last, "the file went back from {last} to {count}");
                last = count;
                looks += 1;
            }
            looks
        });
        writer.await.expect("the writer");
        assert!(reader.await.expect("the reader") > 0);
        assert_eq!(scratch.json(), json!({"count": 200}));
    })
    .await;
}

#[tokio::test]
async fn one_file_is_one_store_at_a_time() {
    within(async {
        let scratch = Scratch::new();
        let store = scratch.open();
        store.set("flag", &true).await.expect("set");

        let error = Store::open(scratch.file()).expect_err("open twice");
        assert_eq!(
            error,
            StoreError::Locked {
                path: scratch.file()
            }
        );
        assert!(error.to_string().contains("in use"), "{error}");
        // The first one is not disturbed.
        store.set("count", &1).await.expect("set");

        // Every handle counts: a view keeps the store, and the file, open.
        let view = store.scoped("porch_light");
        drop(store);
        assert!(matches!(
            Store::open(scratch.file()),
            Err(StoreError::Locked { .. })
        ));
        drop(view);
        let store = scratch.open();
        assert_eq!(store.get::<i64>("count").expect("get"), Some(1));

        // Another file in the same directory is another store.
        let other = Store::open(scratch.0.join("other.json")).expect("another store");
        other.set("flag", &false).await.expect("set");
        assert_eq!(store.get::<bool>("flag").expect("get"), Some(true));
    })
    .await;
}

#[tokio::test]
async fn a_relative_path_is_taken_from_where_the_program_was_when_it_opened() {
    within(async {
        let scratch = Scratch::new();
        // Relative to the working directory of the tests, which nothing here changes.
        let here = std::env::current_dir().expect("a working directory");
        let Ok(relative) = scratch.file().strip_prefix(&here).map(Path::to_path_buf) else {
            // The scratch directory is elsewhere (another target directory): nothing to
            // check.
            return;
        };
        assert!(relative.is_relative());
        let store = Store::open(&relative).expect("opening");
        assert_eq!(store.path(), Some(scratch.file().as_path()));
        store.set("flag", &true).await.expect("set");
        assert_eq!(scratch.json(), json!({"flag": true}));
    })
    .await;
}

#[tokio::test]
async fn a_set_that_nobody_waits_for_is_stored_all_the_same() {
    within(async {
        let scratch = Scratch::new();
        let store = scratch.open();

        // Never polled: nothing happens.
        drop(store.set("never", &1));
        assert!(!store.contains("never"));

        // Polled once and dropped: the write was handed to the blocking thread, and is done.
        {
            let mut set = pin!(store.set("dropped", &2));
            let mut context = Context::from_waker(Waker::noop());
            assert!(set.as_mut().poll(&mut context).is_pending());
        }
        store.set("next", &3).await.expect("set");
        while !store.contains("dropped") {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert_eq!(store.get::<i64>("dropped").expect("get"), Some(2));
        assert_eq!(scratch.json(), json!({"dropped": 2, "next": 3}));
    })
    .await;
}

/// A store in memory needs no Tokio runtime: its futures are done at the first poll.
#[test]
fn a_store_in_memory_works_without_a_runtime() {
    let store = Store::in_memory();
    let mut context = Context::from_waker(Waker::noop());
    let set = pin!(store.set("flag", &true));
    assert_eq!(set.poll(&mut context), Poll::Ready(Ok(())));
    assert_eq!(store.get::<bool>("flag").expect("get"), Some(true));
    let remove = pin!(store.remove("flag"));
    assert_eq!(remove.poll(&mut context), Poll::Ready(Ok(true)));
    assert!(!store.contains("flag"));
}

/// A store and its futures can be handed to another thread, and the futures do not borrow
/// the key or the value.
#[test]
fn the_store_and_its_futures_are_send() {
    fn assert_send_sync<T: Send + Sync>(_: &T) {}
    fn assert_send<T: Send + 'static>(_: &T) {}
    let store = Store::in_memory();
    assert_send_sync(&store);
    let set = {
        let key = String::from("flag");
        let value = vec![1, 2, 3];
        store.set(&key, &value)
    };
    assert_send(&set);
    let remove = {
        let key = String::from("flag");
        store.remove(&key)
    };
    assert_send(&remove);
}

/// The errors of the store are errors of the runtime, so `?` works in an automation.
#[test]
fn a_store_error_is_a_runtime_error() {
    fn read(store: &Store) -> Result<Option<bool>, Error> {
        Ok(store.get::<bool>("flag")?)
    }
    let store = Store::in_memory();
    assert_eq!(read(&store), Ok(None));
    let mut context = Context::from_waker(Waker::noop());
    assert!(pin!(store.set("flag", "yes")).poll(&mut context).is_ready());
    let error = read(&store).expect_err("not a bool");
    assert!(matches!(&error, Error::Store(StoreError::Decode { key, .. }) if key == "flag"));
    assert!(error.to_string().contains("`flag`"), "{error}");
}
