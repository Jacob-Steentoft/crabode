# Moving an older test onto the kit

For tests of automations that were written against `FakeHa` and `FakeBroker` directly. Old and new
tests can live in one file; the fakes are the same.

| In an old test | With the kit |
|---|---|
| `within(DAY, async { .. }).await` | gone: `start()` arms the watchdog |
| `let fake = FakeHa::new(); fake.set_state(E, "on", json!({}))` | `Scenario::new().state(E, on())` |
| `fake.on_call(..)` that makes lamps follow commands | `.devices_obey()` (own rules: `.home_reacts(..)`) |
| `start(&fake, NAME, run, false).await` | `.automation(NAME, run).start().await` |
| `running.shut_down().await` | `run.finish().await` |
| `tokio::time::sleep(d).await; fake.settle().await;` | `run.advance(d).await` |
| `fake.update_state(E, "off"); fake.settle().await;` | `run.set(E, off()).await` |
| `fake.batch(\|h\| ..); fake.settle().await;` | `run.set_together(\|h\| ..).await` |
| `assert_eq!(names(&fake.take_calls()), ["light.turn_on"]); assert_eq!(calls[0].target, json!(..))` | `run.expect_call(&LAMP.turn_on())` |
| `assert!(fake.calls().is_empty())` | `run.expect_no_calls()` |
| a `Log` / `capture()` helper and `log.count(&["text"])` | `run.expect_log(Level::WARN, ["text", "more"])`, `run.log_lines_with([..])`; without a scenario `capture_log()` |
| `fake.restart(); fake.mark_restored(E); ...` | `run.restart_home_assistant([E])`, `home_assistant_running()`, `integration_loaded(E)` |
| `fake.drop_connection(); sleep; settle` | `run.lose_connection().await` (stay away: `break_connection()` and `restore_connection()`) |
| `broker.publish(Publish::text(t, p)); broker.settle(); fake.settle()` | `run.mqtt().publish(t, p).await` |
| `broker.retained(t)` and a UTF-8 conversion | `run.mqtt().retained(t)` |
| `for dry in report() { run.expect_dry_call(&dry) }` after `expect_no_calls()` | `run.expect_only_dry_calls(report())` |
| `"{node}/{id}/set"` and `"{node}/{id}/state"` written by hand | `run.mqtt().command(&handle, payload)` and `run.mqtt().state_of(&handle)` |
| a `tokio` feature line (`test-util`, `macros`) in `[dev-dependencies]` just for the kit | gone: the kit turns the features on |

Move a test when you touch it,
and expect `finish` to point out the calls and warnings the old test never mentioned: that is
the strict mode doing its job (use `lenient()` for a test that is about something else).
