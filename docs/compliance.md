# Compliance

How the crates follow the specifications they implement, item by item. Audited at commit `1607036`.

## Sources

| Source | Version read |
|---|---|
| [HA WebSocket API](https://developers.home-assistant.io/docs/api/websocket) | `developers.home-assistant.io` commit `50b5188` (2026-10-16), `docs/api/websocket.md` |
| HA Core, `websocket_api` and `mqtt` components (behaviour behind the docs) | tag `2026.12.2` |
| [home-assistant-js-websocket](https://github.com/home-assistant/home-assistant-js-websocket) | commit `8c16f25` (2026-12-17), version 9.11.0, `lib/` |
| [Entity docs](https://developers.home-assistant.io/docs/core/entity/) | `developers.home-assistant.io` commit `50b5188`, `docs/core/entity/*.md` |
| [HA MQTT integration](https://www.home-assistant.io/integrations/mqtt/) and per-platform pages | `home-assistant.io` commit `55b37c5` (2026-12-16), `source/_integrations/*.mqtt.markdown` |
| [OASIS MQTT 3.1.1](https://docs.oasis-open.org/mqtt/mqtt/v3.1.1/os/mqtt-v3.1.1-os.html) | OASIS Standard, 29 October 2014 (139 normative statements) |
| [HA add-on ("app") docs](https://developers.home-assistant.io/docs/add-ons/) | `developers.home-assistant.io` commit `50b5188`, `docs/apps/*.md`, `docs/api/supervisor/endpoints.md` |
| Supervisor WebSocket proxy | `home-assistant/supervisor` commit `6ebc26e` (2026-12-16), `supervisor/api/proxy.py`, `supervisor/api/__init__.py` |

## Reading the tables

- **tested**: implemented, and a test that `cargo test --workspace --all-features` runs checks it.
  A test marked *(real)* is `#[ignore]`d: it needs a throwaway Home Assistant or broker and does
  not run in CI (`crates/crabode-runtime/tests/real_home_assistant.rs`, `real_commands.rs`,
  `crates/crabode-mqtt/tests/real_broker.rs`).
- **untested**: implemented, no test checks it.
- **partial**: some of the item is implemented.
- **missing**: not implemented. For a WebSocket command, "raw only" means it can be sent through
  `Client::call`/`Client::subscribe` without a typed API or a test of its own.
- **not applicable**: with the reason.

Tests are named `file::test`. Paths are relative to `crates/`.

## 1. Home Assistant WebSocket API

| Spec item | Status | Where | Note |
|---|---|---|---|
| [Endpoint `/api/websocket`](https://developers.home-assistant.io/docs/api/websocket) | tested | `crabode-client/src/url.rs`; `url::tests::http_urls_become_websocket_urls`, `websocket_urls_are_kept`, `other_urls_are_rejected` | `http(s)://` becomes `ws(s)://`; a path that ends in `/api/websocket` is kept, one that ends in `/api` gets `/websocket`, any other gets `/api/websocket`; the Supervisor proxy paths are kept (section 6). |
| [Server states](https://developers.home-assistant.io/docs/api/websocket#server-states): `auth_required` → `auth` → `auth_ok` | tested | `crabode-client/src/connection.rs` `authenticate`; `client::connects_and_authenticates`; every *(real)* test | Long-lived access token only. |
| `auth_invalid` | tested | `client::an_invalid_token_is_reported`; `runtime::a_rejected_token_ends_the_run_after_one_attempt` | `ConnectError::AuthInvalid` with the message; the runtime stops retrying. |
| `api_password` in `auth` | not applicable | | Legacy; Core still accepts it, the client sends `access_token` only. |
| `ha_version` in `auth_required` / `auth_ok` | tested | `client::connects_and_authenticates` | Taken from `auth_ok`, else from `auth_required`. |
| Unexpected message or close during authentication | tested | `client::a_peer_that_is_not_home_assistant_is_a_protocol_error`, `a_connection_that_closes_during_authentication_is_reported` | |
| [Message format](https://developers.home-assistant.io/docs/api/websocket#message-format): integer `id` on every command, increasing | tested | `connection.rs` `queue`; `client::concurrent_calls_are_matched_by_id` | Ids start at 1 and only increase within a connection. |
| [Feature enablement](https://developers.home-assistant.io/docs/api/websocket#feature-enablement-phase): `supported_features` with `"id": 1`, `coalesce_messages` | tested | `connection.rs` `Connection::run`; `client.rs` test helper `FakeHa::authenticate` asserts the frame | Sent unconditionally; HA before 2022.9 answers `unknown_command`, which is ignored. |
| Coalesced messages (a JSON array per frame) | tested | `connection.rs` `on_frame`; `client::a_coalesced_frame_can_mix_results_and_events`; `live::coalesced_frames_are_applied_in_order` | |
| [Command phase](https://developers.home-assistant.io/docs/api/websocket#command-phase): `result` with `success: true` | tested | `client::call_returns_the_result` | |
| [Error handling](https://developers.home-assistant.io/docs/api/websocket#error-handling): `success: false`, `error.code`, `error.message` | tested | `client::a_refused_call_carries_code_and_message`; `call::a_refusal_comes_back_with_its_code_and_message`; `commands::a_refusal_keeps_the_code_the_message_and_the_translation` | `CallError::Refused(Refusal)`; the runtime's `ServiceErrorKind::Refused`, `TriggerError::Refused` and `CommandErrorKind::Refused` carry the same `Refusal`. |
| [Error translation fields](https://developers.home-assistant.io/docs/api/websocket#error-handling-during-service-action-calls-and-translations): `translation_key`, `translation_domain`, `translation_placeholders` | tested | `error.rs` `Refusal::from_error`; `commands::a_refusal_keeps_the_code_the_message_and_the_translation`; `real_commands::an_unknown_service_is_refused_with_its_translation` *(real)* | `Refusal::translation` (`None` without `translation_key`; Core then sends neither of the others). `FakeHa` sends them for an unknown service, as Core does. |
| Error codes (Core `websocket_api/const.py`: `id_reuse`, `invalid_format`, `not_allowed`, `not_found`, `not_supported`, `home_assistant_error`, `service_validation_error`, `unknown_command`, `unknown_error`, `unauthorized`, `timeout`, `template_error`) | tested | `crabode-client/src/error.rs` `ErrorCode`; `commands::error_codes_are_the_ones_of_home_assistant_and_any_other`; `fetch::only_an_unknown_command_makes_an_optional_command_empty` | A `#[non_exhaustive]` enum of the twelve, and `Other(String)` for a code Core adds later. Codes compare by name, so `Other("not_found")` equals `NotFound` (the same for `Assistant`). |
| A `result` without a boolean `success` | tested | `client::a_result_that_does_not_say_whether_it_succeeded_is_a_protocol_error` | Ends the connection: the outcome is unknown. |
| Unknown message types and ids | tested | `client::unknown_messages_are_ignored` | Ignored, also inside a coalesced array. |
| [`subscribe_events`](https://developers.home-assistant.io/docs/api/websocket#subscribe-to-events), with and without `event_type` | tested | `client.rs` `Client::subscribe`; `command::SubscribeEvents`, `HaEvent`; `client::a_subscription_delivers_events_in_order`; `runtime::while_home_assistant_is_starting_no_automation_runs`; `commands::a_fired_event_reaches_subscribers_and_is_recorded_and_counts_as_own`; `real_commands::a_fired_event_and_a_script_carry_their_context` *(real)* | The runtime subscribes to `homeassistant_started`; a refusal (non-admin) falls back to polling `get_config`: `runtime::the_end_of_the_startup_is_noticed_by_asking_when_the_event_is_not_allowed`. `Ha::subscribe_to` for any typed subscription. |
| `event` messages carry the subscription's id | tested | `client::a_subscription_delivers_events_in_order`, `a_slow_subscriber_does_not_hold_up_the_rest` | |
| [`subscribe_trigger`](https://developers.home-assistant.io/docs/api/websocket#subscribe-to-trigger), one trigger or a list, `variables` | tested | `crabode-runtime/src/trigger.rs`; `trigger::a_list_of_triggers_is_one_subscription`, `variables_are_sent_along`, `a_token_that_is_not_an_admin_is_told_so`; `real_home_assistant::a_state_trigger_fires_for_a_real_change` *(real)* | The doc text says the message type is `trigger`; its example and Core send `event`, which is what is handled. |
| [`unsubscribe_events`](https://developers.home-assistant.io/docs/api/websocket#unsubscribing-from-events) | tested | `connection.rs` `unsubscribe`; `client::dropping_a_subscription_unsubscribes`, `an_abandoned_subscribe_is_unsubscribed`, `a_subscribe_dropped_after_its_answer_is_unsubscribed` | Sent when a `Subscription` is dropped; the answer is not awaited. |
| [`fire_event`](https://developers.home-assistant.io/docs/api/websocket#fire-an-event) | tested | `command::FireEvent`, `EventFired`; `Ha::fire_event`, `Caller::act`; `commands::a_fired_event_reaches_subscribers_and_is_recorded_and_counts_as_own`, `in_dry_run_mode_an_act_is_only_logged_and_a_command_is_sent`; `real_commands::a_fired_event_and_a_script_carry_their_context` *(real)* | Admin only. Only logged in dry-run mode; the context counts as the program's own (`is_own`). |
| [`call_service`](https://developers.home-assistant.io/docs/api/websocket#calling-a-service-action): `domain`, `service`, `service_data`, `target`, `return_response` | tested | `crabode-runtime/src/service.rs` `to_command`, `call.rs`; `call::a_typed_call_is_one_call_service_frame_and_returns_its_context`, `target_data_and_return_response_are_only_in_the_frame_when_there_is_something`, `the_answer_of_a_service_is_asked_for_and_returned` | `return_response` over WebSocket needs HA 2023.12 or later. |
| `call_service` result: `context`, `response` | tested | `call.rs` `Reply::read`; `call::a_reply_without_a_context_or_without_the_answer` | The doc says `response` is always present; Core 2026.12.2 adds it only when `return_response` is true. Both are read. |
| [`get_states`](https://developers.home-assistant.io/docs/api/websocket#fetching-states) | tested | `crabode-codegen/src/fetch.rs`; `fetch::a_fetch_gives_the_same_snapshot_as_the_fixture_on_disk` | Codegen only; the runtime uses `subscribe_entities`. |
| [`get_config`](https://developers.home-assistant.io/docs/api/websocket#fetching-config) | tested | `crabode-runtime/src/runtime.rs` `running`; `command::GetConfig`, `Config`; `fake_ha::get_config_says_how_far_home_assistant_is`; `runtime::while_home_assistant_is_starting_no_automation_runs`; `fetch::a_home_assistant_that_is_still_starting_is_refused_by_the_snapshot`; `commands::the_config_has_every_key_of_home_assistant`; `real_commands::every_reading_command_reads_into_its_type` *(real)* | The runtime reads `state` and `time_zone`. |
| [`get_services`](https://developers.home-assistant.io/docs/api/websocket#fetching-service-actions) | tested | `fetch.rs`; `fetch::a_fetch_gives_the_same_snapshot_as_the_fixture_on_disk` | Codegen only. |
| [`get_panels`](https://developers.home-assistant.io/docs/api/websocket#fetching-panels) | tested | `command::GetPanels`, `Panel`; `commands::results_are_read_as_home_assistant_sends_them`; `real_commands::every_reading_command_reads_into_its_type` *(real)* | The docs show a list; Core returns an object keyed by `url_path`, which is what is read. `show_in_sidebar` and `default_visible` (newer) are kept in `Panel::other`. |
| [`ping` / `pong`](https://developers.home-assistant.io/docs/api/websocket#pings-and-pongs) | tested | `connection.rs` `drive`; `client::an_unanswered_ping_closes_the_connection`, `answered_pings_keep_the_connection_open`, `any_frame_counts_as_a_sign_of_life`, `a_pong_for_another_id_does_not_answer_the_ping`, `without_a_ping_interval_there_is_no_heartbeat` | Every 30 s by default; 10 s of silence after a ping closes the connection. |
| [`validate_config`](https://developers.home-assistant.io/docs/api/websocket#validate-config) | tested | `command::ValidateConfig`, `ValidationResults`; `commands::every_command_is_the_frame_home_assistant_expects`; `real_commands::every_reading_command_reads_into_its_type` *(real)* | The docs say `trigger`, `condition`, `action`; Core 2026.12.2 takes and answers `triggers`, `conditions`, `actions`, which is what is sent. `errors` (a list with paths) from 2026.12; `error` before. |
| [`extract_from_target`](https://developers.home-assistant.io/docs/api/websocket#extract-from-target) | tested | `command::ExtractFromTarget`, `TargetSelector`, `ExtractedTarget`; `commands::a_target_reads_one_id_or_a_list`, `commands::an_exclusion_is_taken_out_of_the_target_and_its_services` (runtime); `real_commands::every_reading_command_reads_into_its_type` *(real)* | `expand_group`, and `primary_entities_only` (2026.5). The target `exclude` block (2026.11) and `explain_target` (2026.11) too; `FakeHa` takes what an exclusion comes to out of the entities, devices and areas, as `helpers/target.py`. The runtime's `service::Target` converts into a `TargetSelector`. |
| [`get_triggers_for_target`, `get_conditions_for_target`, `get_services_for_target`](https://developers.home-assistant.io/docs/api/websocket#get-triggersconditionsservices-for-target) | tested | `command::GetTriggersForTarget`, `GetConditionsForTarget`, `GetServicesForTarget`; `real_commands::every_reading_command_reads_into_its_type` *(real)* | |
| [`config/entity_registry/list_for_display`](https://developers.home-assistant.io/docs/api/websocket#get-entity-registry-entries-for-display) | tested | `command::ListEntitiesForDisplay`, `DisplayEntities`; `commands::results_are_read_as_home_assistant_sends_them`, `commands::the_display_list_and_the_manifests_are_answered_under_their_real_names` (runtime); `real_commands::every_reading_command_reads_into_its_type` *(real)* | Read from Core's source (`helpers/entity_registry.py`): `ei`, `pl` and `lb` are always sent, `np` (`area` or `device`) from 2026.11, when `hn` went; fields this type does not name stay in `other`. `entity_ids` and the include/exclude filter (2026.12). |
| [`homeassistant/expose_entity/list`, `homeassistant/expose_entity`](https://developers.home-assistant.io/docs/api/websocket#manage-exposed-entities) | tested | `command::ListExposedEntities`, `ExposeEntities`, `Assistant`; `commands::exposure_validation_and_slugs_are_answered_as_home_assistant_does`; `real_commands::an_entity_is_exposed_and_unexposed_again` *(real)* | Admin only. The docs show `false` values; Core lists only `true` ones. The result is `null` before 2026.11 and `{changed_entity_ids}` from it. |
| Command batching from the client (Core accepts a JSON array of commands) | not applicable | | Not in the docs; Core `http.py` and the Supervisor proxy accept it. The client sends one command per frame. |

### `FakeHa` against Home Assistant Core 2026.12.2

`crabode-runtime/src/testing.rs`. Each line is drift that conformance fixtures have to catch.

| Behaviour | Core | `FakeHa` |
|---|---|---|
| `supported_features` | Validates `features` as `{str: int}`; coalesces when the key `coalesce_messages` is present, whatever its value | No validation; coalesces only when the value is `1` |
| `subscribe_entities` for a non-admin | Sees only the entities the user may read | Sees every entity |
| `subscribe_entities` snapshot | Leaves out states that cannot be serialised | Never does |
| `state_changed` events | Sent for every state change | Never sent |
| `subscribe_trigger` | Validates the trigger schema | Checks only object-or-list; fires only when the test says so |
| `call_service` for an unknown service | `not_found` ("Service x.y not found.") with the `service_not_found` translation | Every service is accepted, unless the test calls `refuse_unknown_services` (`Scenario::only_services` in the kit): then the same. `add_service` only fills `get_services` |
| `call_service` validation | `invalid_format`, `service_validation_error`, `home_assistant_error` from the service | Only `domain` and `service` presence |
| Auth phase timeout | 10 s for the `auth` message | None |
| Slow readers | Disconnected above `MAX_PENDING_MSG` (4096) queued messages | No limit |
| Client JSON arrays (batched commands) | Each element handled as a command | `invalid_format` |
| `auth` with `api_password` | Accepted | Refused |
| `render_template` | Renders any template; follows what it reads | Renders plain text, `{{ name }}` of a variable, and what the test scripted (`render_template_as`, `fail_template`); any other template fails |
| `test_condition`, `subscribe_condition` | Every condition type | `state`, `numeric_state`, `template`, `and`, `or`, `not` (a sub-condition that decides wins over one that fails, and the failures are worded as Core words them); any other known type is an error that says so |
| `execute_script` | Every action | `event`, `action`/`service`, `condition`, `variables`, `stop`; any other action is refused with a message that says so |
| `validate_config` | The full schemas | The platform, condition type or action key only |
| `get_triggers_for_target`, `get_conditions_for_target` | What the integrations offer | Always empty |
| Devices, floors, labels | Registries | None: such ids are reported missing; areas only through `place_in_area` |
| `slugify` | `python-slugify` with `unidecode` | Latin letters only |
| `get_panels`, `manifest/*`, `integration/*`, `entity/source` | What is installed | A fixed set of panels; the domains of the fake's entities and services as integrations |

## 2. home-assistant-js-websocket

| Spec item | Status | Where | Note |
|---|---|---|---|
| `subscribe_entities` (`lib/states.ts`), no fields | tested | `crabode-runtime/src/live.rs` `LiveStates::start`; `live::the_snapshot_is_there_when_start_returns`; every *(real)* runtime test | Not on the docs page. The JS client uses it from HA 2022.4; the client always uses it. |
| First event is the full snapshot as `a` | tested | `live.rs`; `live::the_snapshot_is_there_when_start_returns`, `start_fails_on_a_malformed_snapshot` | |
| Compressed state `s`, `a`, `c`, `lc`, `lu` (`toState`) | tested | `crabode-runtime/src/cache.rs` `added_state`; `cache::the_snapshot_adds_every_entity`, `times_are_seconds_since_the_epoch_and_lu_defaults_to_lc`, `optional_parts_of_an_addition_may_be_absent` | `lu` absent means `lc`, as in JS. |
| Context as a bare id string or an object (`toState`, `applyDiff`) | tested | `cache.rs` `merge_context`; `cache::a_context_is_a_bare_id_or_an_object`, `a_context_object_in_a_change_can_clear_a_part` | A bare string in a diff replaces only `id`, as in JS. |
| `c` diffs: `+` with `s`, `a`, `c`, `lc`, `lu`; `-` with `a` (removed attribute keys) | tested | `cache.rs` `changed_state`; `cache::a_state_change_sets_both_times_and_keeps_the_attributes`, `an_attribute_change_merges_and_only_moves_last_updated`, `removed_attributes_are_removed`, `a_new_last_changed_without_a_new_state_moves_both_times` | `lc` sets both times; else `lu` sets last updated (JS `applyDiff`). |
| `r`: removed entities | tested | `cache::removed_entities_are_removed` | |
| Order within one event: `a`, then `r`, then `c` (`applyUpdates`) | tested | `cache::one_event_can_add_remove_and_change` | |
| A `c` entry for an unknown entity is skipped (`console.warn` in JS) | tested | `cache::a_change_for_an_entity_the_cache_does_not_have_is_skipped`; `live::a_change_for_an_entity_that_is_not_in_the_cache_does_not_end_the_feed` | Counted and listed (`skipped_entities`). |
| Malformed events | partial | `cache::malformed_events_are_refused_whole_and_quote_nothing`; `runtime::a_malformed_state_event_ends_the_generation_and_a_new_one_starts` | JS applies what it can; here the event is refused whole and the generation restarts. Stricter, by design of the cache. |
| `subscribe_entities` with `entity_ids` and the include/exclude filter | tested | `command::SubscribeEntities`, `EntityFilter`; `LiveStates::start_with`, `RuntimeBuilder::entities`; `commands::states_can_be_limited_to_some_entities_or_a_filter`; `real_commands::the_states_can_be_limited_to_some_entities` *(real)*; `live::tests`, `runtime::tests::the_sun_is_always_followed` | `EntityFilter::matches` follows Core's six filter cases (`helpers/entityfilter.py`), and `FakeHa` uses it; an empty `entity_ids` means every entity. The runtime always follows `sun.sun` (the sun waits read it), and warns once per entity that a read, a watch or a wait names outside the selection: it reads as missing and a wait for it never ends. |
| `supported_features` sent right after `auth_ok` with `id: 1` (`socket.ts`) | tested | see section 1 | JS sends it only from HA 2022.9; the client always does. |
| Reconnect (`connection.ts`): backoff `min(tries, 5)` s, stop on invalid auth, resubscribe | tested | `crabode-runtime/src/runtime.rs` (the client never reconnects); `runtime::a_dropped_connection_ends_the_generation_and_the_next_starts_fresh`, `refused_connections_are_retried_with_backoff_up_to_the_longest_wait`, `a_rejected_token_ends_the_run_after_one_attempt`, `trigger::a_reconnect_ends_the_old_stream_and_the_new_generation_subscribes_again` | Backoff 1 s doubling to 60 s. Instead of resubscribing, a reconnect starts a new generation with a fresh snapshot. |
| Invalid JSON from the server → reconnect | tested | `client::invalid_json_is_a_protocol_error`; runtime reconnects on any close | |
| `auth/current_user` (`messages.ts`) | tested | `command::CurrentUser`, `User`; `real_commands::every_reading_command_reads_into_its_type` *(real)* | |
| `config/entity_registry/list`, `config/device_registry/list`, `config/area_registry/list` | tested | `fetch.rs`; `fetch::a_fetch_gives_the_same_snapshot_as_the_fixture_on_disk` | Codegen only; not on the docs page. |
| `config/floor_registry/list`, `config/label_registry/list`, `frontend/get_translations` | tested | `fetch.rs`; `fetch::commands_an_older_home_assistant_does_not_know_are_empty_with_a_warning` | Optional: `unknown_command` gives an empty result and a warning (floors from HA 2024.3). |
| Registry updates (`*_registry_updated` events, used by the frontend's collections) | missing | | Registries are read once, by codegen. |
| `render_template`, `execute_script`, `test_condition`, `subscribe_condition`, `entity/source`, `manifest/*`, `integration/*`, `slugify` (Core commands the frontend uses) | tested | `command::RenderTemplate`, `ExecuteScript`, `TestCondition`, `SubscribeCondition`, `EntitySource`, `ManifestList`, `ManifestGet`, `IntegrationSetupInfo`, `IntegrationWait`, `IntegrationDescriptions`, `Slugify`; `Ha::render_template`, `Ha::execute_script`; `commands::*` (runtime); `real_commands::*` *(real)* | `manifest/list` with an empty list gives every loaded integration, as Core. `Caller::subscribe_to` takes only subscriptions marked `Observes` (they are sent in dry-run mode and outside the call limit); one that acts goes through `Client::subscribe`. `subscribe_condition` from 2026.6, `slugify` from 2026.8. A template that fails is not refused by Core: it sends nothing unless `report_errors`; `Ha::render_template` always asks for errors. `subscribe_bootstrap_integrations`, `subscribe_bootstrap_progress` (2026.12), `subscribe_system_state`/`dismiss_system_state` (2026.11) and the `*_platforms` subscriptions stay raw only. |

## 3. Entity docs per domain

The runtime reads states (`crabode-runtime/src/state.rs`, handles in `entity.rs`); it does not write them. Tests are in `crabode-runtime/tests/typed.rs`.

| Spec item | Status | Where | Note |
|---|---|---|---|
| `unavailable` / `unknown` for every domain | tested | `Reading::from_raw`; `typed::availability_is_the_same_for_every_handle` | `Reading::Unavailable`, `Reading::Unknown`. |
| Restored entity (`restored: true` with `unavailable`) | tested | `RawState::is_not_loaded`; `typed::availability_is_the_same_for_every_handle`, `the_raw_state_is_always_at_hand` | `Reading::NotLoaded`. |
| `supported_features` (every domain) | missing | | No accessor, no flag types; only `attr::<u64>("supported_features")`. Service calls are not checked against them; codegen notes feature-gated fields in the doc comment only. |
| [light](https://developers.home-assistant.io/docs/core/entity/light): state `on`/`off` | tested | `LightState`; `typed::a_light_that_is_on`, `a_light_that_is_off_has_nulls` | |
| light: [colour modes](https://developers.home-assistant.io/docs/core/entity/light#color-modes) `color_mode`, `supported_color_modes` (10 values) | tested | `ColorMode`; `typed::a_light_that_is_on` | Unknown values are `ColorMode::Other`. |
| light: `brightness` (0–255), `color_temp_kelvin`, `rgb_color`, `hs_color`, `xy_color`, `effect`, group `entity_id` | tested | `typed::a_light_that_is_on`, `brightness_in_percent`, `a_light_with_attributes_of_the_wrong_type`, `a_light_group_lists_its_members` | |
| light: `rgbw_color`, `rgbww_color`, `min_color_temp_kelvin`, `max_color_temp_kelvin`, `effect_list` | missing | | Raw `attr` only. |
| switch, binary_sensor, input_boolean, script, automation, remote, update: `on`/`off` | tested | `OnOffState`; `typed::on_off_domains` | `device_class` read as text. |
| [fan](https://developers.home-assistant.io/docs/core/entity/fan): `on`/`off`, `percentage` (0–100), `preset_mode` | tested | `FanState`; `typed::fan` | |
| fan: `direction`, `oscillating`, `preset_modes` | missing | | Raw `attr` only. |
| [climate](https://developers.home-assistant.io/docs/core/entity/climate): state is an [HVAC mode](https://developers.home-assistant.io/docs/core/entity/climate#hvac-modes) (7 values) | tested | `HvacMode`; `typed::climate` | |
| climate: [`hvac_action`](https://developers.home-assistant.io/docs/core/entity/climate#hvac-action) (8 values), `current_temperature`, `temperature`, `preset_mode` | tested | `HvacAction`; `typed::climate` | |
| climate: `target_temp_high`/`low`, `hvac_modes`, `fan_mode`, `swing_mode`, `humidity`, `min_temp`/`max_temp`, `temperature_unit` | missing | | Raw `attr` only. |
| [media_player](https://developers.home-assistant.io/docs/core/entity/media-player#states): `off`, `on`, `idle`, `playing`, `paused`, `buffering` | tested | `MediaStatus`; `typed::media_player` | Also `standby`, which the docs no longer list. |
| media_player: `volume_level`, `is_volume_muted`, `source`, `media_title` | tested | `typed::media_player` | |
| [cover](https://developers.home-assistant.io/docs/core/entity/cover#states): `open`, `closed`, `opening`, `closing`; `current_position` | tested | `CoverState`; `typed::cover` | |
| cover: `current_tilt_position` | missing | | Raw `attr` only. |
| [lock](https://developers.home-assistant.io/docs/core/entity/lock#states): 7 states | tested | `LockStatus`; `typed::lock` | |
| [vacuum](https://developers.home-assistant.io/docs/core/entity/vacuum#states): 6 states; `fan_speed` | tested | `VacuumStatus`; `typed::vacuum` | |
| [sensor](https://developers.home-assistant.io/docs/core/entity/sensor): state as `f64`, `i64`, `bool`, `Timestamp`, `String`; `unit_of_measurement`, `device_class`, `state_class` | tested | `SensorState<T>`; `typed::a_sensor_reads_its_state_as_its_type`, `a_sensor_that_does_not_parse_is_malformed_not_unknown` | A state that does not parse is `Reading::Malformed`. No unit conversion; `date` and `enum` device classes read as text. |
| number, input_number: numeric state, `min`, `max`, `step`, `unit_of_measurement` | tested | `NumberState`; `typed::number_and_input_number` | |
| select, input_select: option, `options` | tested | `SelectState`; `typed::select_and_input_select` | An option outside `options` is not refused. |
| button, input_button, scene, event: state is the last time (ISO 8601); event `event_type`, `event_types` | tested | `typed::button_and_input_button`, `scene`, `event` | |
| person, device_tracker: `home`, `not_home`, zone name | tested | `PresenceState`; `typed::person_and_device_tracker` | |
| sun, timer, weather, input_text | tested | `typed::sun`, `timer`, `domains_read_as_text` | Not entity platforms of the docs; integration/helper states. |
| Domains without a typed state: valve, water_heater, humidifier, lawn_mower, alarm_control_panel, siren, text, date, datetime, time, image, camera, calendar, todo, notify, air_quality, geo_location, assist_satellite and the others under `docs/core/entity/` | partial | `GenericEntity`, `define_handle!` | Readable as text (`TextState`) only. |

## 4. Home Assistant MQTT integration

`crabode-mqtt/src/entities/`. Tests are in `crabode-mqtt/tests/entities.rs` unless named otherwise.

| Spec item | Status | Where | Note |
|---|---|---|---|
| [Discovery topic](https://www.home-assistant.io/integrations/mqtt/#discovery-topic) `<prefix>/<component>/[<node_id>/]<object_id>/config`, ids `[a-zA-Z0-9_-]` | tested | `base.rs` `declare_spec`, `valid_name`; `the_config_of_a_sensor`, `every_topic_and_id_can_be_kept_from_an_existing_installation`, `nonsense_is_refused_before_anything_is_published` | Prefix `homeassistant` by default, settable. |
| [Single component discovery payload](https://www.home-assistant.io/integrations/mqtt/#single-component-discovery-payload), retained | tested | `the_config_of_a_sensor` (retained, QoS 1); *(real)* `real_home_assistant::sensor` and the other kinds | |
| [Device discovery payload](https://www.home-assistant.io/integrations/mqtt/#device-discovery-payload) `<prefix>/device/<object_id>/config`: `device` and `origin` once, `components` with `platform` and `unique_id` | tested | `device.rs` `DeviceEntities`, `Target`, `component_config`, `declare_component`; `devices.rs` `the_device_and_the_origin_are_in_the_config_once_and_every_component_has_its_platform`, `components_declared_at_the_same_time_all_end_up_in_the_config`, `a_reconnect_and_a_restart_of_home_assistant_publish_the_device_once_and_the_states`, `nonsense_is_refused_before_anything_is_published`; *(real)* `real_home_assistant::device_discovery` | `Entities::device(object_id, Device)`. Full key names. The config is published again on every change, after reconnects and on Home Assistant's birth message, under one lock (a test fails without it). A component may not have a `device`, `origin` or `platform` of its own and needs a `unique_id` unless it is a `device_automation` or `tag`, as Core 2026.12.2's `DEVICE_DISCOVERY_SCHEMA` and `check_unique_id` ask. Defaults have the device's object id in them, so two devices may both have a component `mode`. |
| Device discovery: removing a component (`{"platform": …}` alone, then left out) and the device (empty retained config) | tested | `device.rs` `remove_component`, `DeviceEntities::remove`; `removing_a_component_publishes_its_platform_alone_and_then_the_config_without_it`, `removing_the_last_component_removes_the_device`, `removing_the_device_removes_every_component_and_a_declaration_brings_it_back`, `a_device_left_by_an_earlier_run_can_be_removed`; *(real)* `real_home_assistant::device_discovery` | Leaving a component out does not remove it (Core 2026.12.2 `discovery.py`: only a config with the platform alone does), so the stub goes first, is awaited, and is what a reconnect meanwhile publishes. The retained states of removed components are cleared. |
| [Migration to device discovery](https://www.home-assistant.io/integrations/mqtt/#migration-from-single-component-to-device-discovery) (`migrate_discovery`) | tested | `device.rs` `announced_alone`, `declare_component`; `an_entity_announced_alone_before_gets_the_device_and_then_moves_into_it`, `an_entity_from_before_with_a_node_id_moves_too`, `an_entity_from_before_that_had_a_device_moves_at_once`, `another_entity_on_the_old_topic_is_left_alone`, `a_dry_run_device_only_logs_the_move`; *(real)* `real_home_assistant::entities_announced_alone_move_into_a_device_and_stay_the_same_entities`, `an_entity_without_a_device_moves_into_one_and_stays_the_same_entity` | Automatic: when the old single-component topic holds a config with the same unique id, the old config again with the device's mapping if it had none (Core refuses to migrate an entity without a device, `mqtt/entity.py` `_async_discovery_callback`, and the empty config then deletes it), `{"migrate_discovery":true}` there, the device's config, then the empty config there. Against a real Home Assistant the entity keeps its registry entry, entity id, device and a name set by the user; without the migration, Home Assistant keeps the old entity and ignores the component (checked by turning it off). The rollback (device to single) is not offered. |
| Device discovery: child devices (`child_devices`) and options shared at the top (`state_topic`, `qos`, availability, …) | missing | | A `Device` with a child is refused by `Entities::device`. Each component has its own options, which Home Assistant allows. |
| [Removing](https://www.home-assistant.io/integrations/mqtt/#single-component-discovery-payload): empty retained config | tested | `remove_publishes_an_empty_retained_config`; `real_home_assistant::removing_deletes_the_entity_and_it_can_be_declared_again` *(real)* | Also clears the retained state and attributes. |
| [Discovery payload](https://www.home-assistant.io/integrations/mqtt/#discovery-payload): JSON object, required keys present | tested | `kinds.rs`; `the_config_of_a_sensor`, `the_config_of_a_binary_sensor_and_a_switch`, `the_config_of_a_select_a_number_a_button_and_a_text`, `the_config_of_a_thermostat` | Full key names. |
| [Abbreviations](https://www.home-assistant.io/integrations/mqtt/#supported-abbreviations-in-mqtt-discovery-messages) and base topic `~` | not applicable | | Optional for the sender; a raw config may use them (the program then does not find an abbreviated `uniq_id`). |
| [Origin info](https://www.home-assistant.io/integrations/mqtt/#discovery-payload) `origin.name`, `sw_version`, `support_url` | tested | `mod.rs` `common_config`, `base.rs` `Origin`; `the_origin_says_who_and_which_version`, `a_bad_origin_is_refused_when_it_is_given_to_the_builder`, `the_config_of_a_sensor` | `EntitiesBuilder::origin(Origin::new(name).sw_version(..).support_url(..))`; the name defaults to the base topic. The support URL is checked like HA's `cv.configuration_url` (Core 2026.12.2): `http`, `https` or `homeassistant` in any case, a host, no control characters or white space in the host, a numeric port without a sign; an empty name or a bad URL is refused by `origin()`, once. Full key names, never the abbreviations. |
| [Device mapping](https://www.home-assistant.io/integrations/mqtt/#device-configuration-options): `identifiers`, `name`, `manufacturer`, `model`, `sw_version`, `suggested_area`, `via_device` | tested | `base.rs` `Device::to_json`; `the_config_of_a_sensor`, `a_device_shared_by_two_entities_is_the_same_json` | |
| Device mapping: `connections`, `hw_version`, `model_id`, `serial_number`, `configuration_url`, `child_device` | tested | `base.rs` `Device`, `ChildDevice`; `every_field_of_a_device`, `a_device_can_be_known_by_a_connection_alone_and_have_a_child`, `a_configuration_url_must_be_a_url_home_assistant_accepts` | `Device::from_connection` makes a device with no identifier, so a device always has one of the two. The configuration URL is checked by the same rule as the support URL (`cv.configuration_url`); a bad one is refused at `declare`. |
| [Naming](https://www.home-assistant.io/integrations/mqtt/#naming-of-mqtt-entities): `name` (or `null`), `unique_id`, `default_entity_id` | tested | `the_config_of_a_sensor`, `the_config_of_a_binary_sensor_and_a_switch` | `default_entity_id` needs HA 2025.10; older versions ignore it. |
| `icon`, `entity_category`, `enabled_by_default`, `json_attributes_topic` | tested | `the_config_of_a_sensor`, `attributes_are_json_on_their_own_topic` | |
| [Availability](https://www.home-assistant.io/integrations/mqtt/#using-availability-topics): `availability_topic`, `payload_available`, `payload_not_available` | tested | `mod.rs` `common_config`; `online_is_published_first_and_the_will_says_offline`, `another_base_topic_availability_topic_and_payloads`; `real_home_assistant::availability_clean_shutdown_restart_and_crash` *(real)* | One topic per program; `online` retained, the will says `offline`. |
| Availability: `availability` list, `availability_mode`, `availability_template` | partial | `base.rs` `AvailabilitySource`, `AvailabilityTopic`, `AvailabilityMode`, `mod.rs` `common_config`; `a_list_of_availability_topics_and_its_mode`, `the_default_mode_is_not_written_and_the_program_payloads_are_used`, `the_last_availability_setting_wins`, `an_empty_list_of_availability_topics_is_refused` | `availability_sources(mode, [..])` replaces `availability_topic`/`no_availability` (and the other way round), so `availability` and `availability_topic` are never both written. An entry has `topic`, `payload_available`/`payload_not_available` and `value_template`; `latest`, HA's default, is not written. An empty list is refused although HA allows it; `no_availability()` is the way to say it. The single-topic `availability_template` is `value_template` of a one-entry list; as a key beside `availability_topic` it is raw `.config` only. |
| [Birth message](https://www.home-assistant.io/integrations/mqtt/#birth-and-last-will-messages) `<discovery_prefix>/status` `online` → republish configs and states | tested | `session.rs` `Session::deliver`, `rerun`, `read_ready`, `release_filter`; `Client::rerun_hooks_on`; `EntitiesBuilder::attach`, `Shared::follow_birth`; `the_status_topic_is_followed_from_the_first_live_entity_on`, `an_owner_with_only_dry_run_entities_follows_nothing_also_after_a_reconnect`, `the_first_live_entity_after_dry_run_ones_starts_the_subscription_and_births_republish`, `when_home_assistant_restarts_configs_and_states_are_published_again`, `every_restart_of_home_assistant_is_answered`, `offline_and_other_payloads_are_not_a_birth`, `a_retained_online_left_on_the_status_topic_is_not_news`, `the_status_topic_follows_the_discovery_prefix`, `the_birth_message_can_be_set_when_home_assistant_was_changed`, `a_state_set_or_an_entity_removed_while_the_configs_go_out_is_not_overwritten`, `a_dry_run_entity_and_a_removed_one_are_not_published_again`, `the_birth_message_is_followed_after_a_reconnect`, `session::wire::births_that_arrive_together_are_one_republish`; `real_broker::the_birth_message_makes_the_entities_publish_their_configs_again`, `real_home_assistant::a_home_assistant_restart_is_answered_with_the_configs_and_states_again` *(real)* | From the first entity that is not dry-run, the session subscribes to `<discovery prefix>/status` (`birth_message(topic, payload)` when HA's birth message was changed) and, on exactly that payload, not retained, runs the connect hook again on the current connection: `online`, every config, then every state, read from the registry at that moment, pipelined, as on a reconnect (all retained QoS 1). Births that arrive together are one run; not while the session is closing; only the entities' hook runs, not a user's `Client::on_connect` hooks; a user's stream on the topic does not end the following; the following stops when the owner is dropped; a refused subscription is logged. Tests also: `a_birth_does_not_run_the_hooks_of_the_user`, `online_on_another_topic_is_not_a_birth`, `dropping_a_stream_of_the_user_on_the_birth_topic_does_not_end_the_following`, `when_the_owner_is_gone_the_birth_topic_is_not_followed_any_more`, `session::wire::a_birth_while_the_program_says_goodbye_does_not_leave_it_online`, `a_birth_that_comes_with_nonsense_does_not_run_the_hooks_twice_later`. No random delay. Tested against a real Home Assistant restarted in its container. |
| [Retained state messages](https://www.home-assistant.io/integrations/mqtt/#using-retained-state-messages) | tested | `state_is_retained_qos_1_and_not_repeated`; `real_home_assistant::a_new_owner_gets_the_retained_state_and_unchanged_state_is_not_sent` *(real)* | |
| Retained commands are ignored | tested | `base.rs` `forward`; `a_retained_command_is_a_leftover_and_is_ignored` | |
| [sensor](https://www.home-assistant.io/integrations/sensor.mqtt/): `state_topic`, `device_class`, `unit_of_measurement`, `state_class`, `expire_after` | tested | `kinds.rs` `Sensor`; `the_config_of_a_sensor`, `nan_and_infinity_are_refused`; `real_home_assistant::sensor` *(real)* | `suggested_display_precision`, `force_update`, `last_reset_value_template`, `options` (enum) by raw `.config` only. |
| [binary_sensor](https://www.home-assistant.io/integrations/binary_sensor.mqtt/): `payload_on`/`off` (default `ON`/`OFF`), `device_class` | tested | `the_config_of_a_binary_sensor_and_a_switch`; `real_home_assistant::binary_sensor` *(real)* | `off_delay`, `expire_after` by raw `.config` only. |
| [switch](https://www.home-assistant.io/integrations/switch.mqtt/): `command_topic`, `state_topic`, `payload_on`/`off` | tested | `the_config_of_a_binary_sensor_and_a_switch`, `commands_of_a_switch_with_a_malformed_one_between`; `real_home_assistant::switch` *(real)* | `state_on`/`state_off` default to the payloads; not set. |
| [select](https://www.home-assistant.io/integrations/select.mqtt/): `options`; commands checked against them | tested | `commands_of_a_select_are_checked_against_the_options`; `real_home_assistant::select` *(real)* | |
| [number](https://www.home-assistant.io/integrations/number.mqtt/): `min`, `max`, `step`, `mode`, `unit_of_measurement`, `device_class` | tested | `the_config_of_a_select_a_number_a_button_and_a_text`, `commands_of_a_number_a_text_and_a_button`; `real_home_assistant::number` *(real)* | |
| [button](https://www.home-assistant.io/integrations/button.mqtt/): `command_topic`, `payload_press` (`PRESS`) | tested | `commands_of_a_number_a_text_and_a_button`; `real_home_assistant::button` *(real)* | |
| [text](https://www.home-assistant.io/integrations/text.mqtt/): `min`, `max` (≤ 255), `mode`, `pattern` | tested | `the_config_of_a_select_a_number_a_button_and_a_text`; `real_home_assistant::text` *(real)* | |
| [climate](https://www.home-assistant.io/integrations/climate.mqtt/): temperature, mode, action, preset topics; `modes`, `preset_modes`, `min_temp`, `max_temp`, `temp_step`, `precision`, `temperature_unit` | tested | `the_config_of_a_thermostat`, `commands_of_a_thermostat`, `every_topic_of_a_thermostat_can_be_set`; `real_home_assistant::climate` *(real)* | Actions include `preheating` and `defrosting`, which the page does not list and Core accepts. No fan, swing, humidity, power or range topics. |
| Other platforms (light, cover, fan, lock, valve, event, device_trigger, …) | partial | `Entities::declare_raw`; `raw_config_keys_and_a_raw_declaration`; `real_home_assistant::declare_raw` *(real)* | Raw config and raw topics only. |

## 5. OASIS MQTT 3.1.1 (client)

`crabode-mqtt/src/`. Statements that bind only a server are listed together at the end. Tests named
`packet::…` and `topic::…` are unit tests in `packet.rs` and `topic.rs`; `session::…` is
`tests/session.rs`; `real_broker::…` is `tests/real_broker.rs` *(real)*.

| Statement | Status | Where | Note |
|---|---|---|---|
| MQTT-1.5.3-1 ill-formed UTF-8 → close | tested | `packet.rs` `Reader::str`; `packet::malformed_input_is_an_error`; `session::nonsense_from_the_broker_ends_the_connection_and_is_tried_again_later` | Outgoing strings are Rust `str`, always well formed. |
| MQTT-1.5.3-2 no U+0000 | tested | `Reader::str`, `topic::is_valid_topic`, `Options::validate`; `packet::malformed_input_is_an_error`, `topic::valid_topics` | |
| MQTT-1.5.3-3 U+FEFF not stripped | tested | `Reader::str`; `session::a_byte_order_mark_in_a_topic_is_kept` | Kept as is, in both directions. |
| MQTT-2.2.2-1 reserved flags set as specified | tested | `packet.rs` `encode_inner`; `packet::known_bytes`, `hand_computed_packets_from_the_specification` | |
| MQTT-2.2.2-2 invalid flags → close | tested | `decode_body` `fixed`; `packet::the_other_reserved_flags_are_checked` | |
| MQTT-2.3.1-1 non-zero packet id | tested | `session.rs` `Link::alloc_pkid`; `session::packet_ids_wrap_around_and_are_not_reused_while_in_flight` | Incoming id 0 is malformed: `packet::malformed_input_is_an_error`. |
| MQTT-2.3.1-2 unused packet id | tested | `alloc_pkid`; `session::packet_ids_wrap_around_and_are_not_reused_while_in_flight` | |
| MQTT-2.3.1-3 id free after its acknowledgement | tested | `session::packet_ids_wrap_around_and_are_not_reused_while_in_flight` | |
| MQTT-2.3.1-5 no packet id at QoS 0 | tested | `encode_inner`; `packet::every_packet_round_trips`, `known_bytes` | |
| MQTT-2.3.1-6 PUBACK carries the PUBLISH's id | tested | `Session::deliver`; `session::qos_1_messages_to_the_client_are_acknowledged_and_delivered` | |
| MQTT-3.1.0-1 CONNECT first | tested | `handshake_inner`; `session::connects_with_what_the_options_say` | |
| MQTT-3.1.2-1/2 protocol name `MQTT`, level 4 | tested | `connect_packet`; `packet::hand_computed_packets_from_the_specification`, `session::connects_with_what_the_options_say` | |
| MQTT-3.1.2-3 reserved CONNECT flag 0 | tested | `encode_inner`; `packet::hand_computed_packets_from_the_specification` | |
| MQTT-3.1.2-4/5 session with CleanSession 0 | not applicable | | CleanSession is always 1. |
| MQTT-3.1.2-6 CleanSession 1: no state reused | tested | `handshake_inner` (new `Link`); `session::a_publish_in_flight_when_the_connection_ends_has_an_unknown_outcome` | Unacknowledged QoS 1 publishes fail with `OutcomeUnknown`; none is resent. |
| MQTT-3.1.2-9 Will Topic and Message present when Will Flag is 1 | tested | `encode_inner`; `packet::every_packet_round_trips` | |
| MQTT-3.1.2-11/13/15 Will QoS and Retain 0 without a will | tested | `encode_inner`; `packet::will_flags_without_a_will_are_malformed` | |
| MQTT-3.1.2-14 Will QoS not 3 | tested | `QoS` has 0 and 1 only | Enforced by the type. |
| MQTT-3.1.2-18…21 user name and password flags match the payload | tested | `encode_inner`; `session::connects_with_what_the_options_say`, `right_credentials_are_accepted` | |
| MQTT-3.1.2-22 no password without a user name | tested | `Options::credentials` sets both | Enforced by the API. |
| MQTT-3.1.2-23 PINGREQ when nothing else was sent within Keep Alive | tested | `Session::serve` (`ping_at`, `Link::ping`); `session::a_ping_is_sent_when_nothing_was_sent_for_a_keep_alive`, `a_silent_broker_is_found_by_the_keep_alive`, `a_client_that_only_publishes_stays_connected`; `real_broker::an_idle_connection_with_a_short_keep_alive_stays_up`, `a_connection_that_only_publishes_stays_up` *(real)* | Keep Alive rounded up to whole seconds: `options::tests::keep_alive_rounds_up_to_seconds`. A ping also goes out when nothing was *received* for a Keep Alive, so that a client that only publishes still finds a dead broker. |
| §3.1.2.10 (no id) close when no PINGRESP within a reasonable time | tested | `Session::serve` (`silent_at`, `Link::answered_ping`); `session::a_silent_broker_is_found_by_the_keep_alive`, `a_client_that_only_publishes_notices_a_broker_that_stops_answering`, `a_client_that_only_publishes_stays_connected` | "Reasonable" is half a Keep Alive after the PINGREQ (the broker itself waits 1.5 Keep Alive), counted from the later of the PINGREQ and the last packet received. Keep Alive 0 turns it off. |
| MQTT-3.1.3-1/3 payload order, Client Identifier first | tested | `encode_inner`; `packet::hand_computed_packets_from_the_specification` | |
| MQTT-3.1.3-4/10/11 ClientId, Will Topic, User Name are UTF-8 strings | tested | `Options::validate`; `options::tests::nonsense_is_refused` | |
| MQTT-3.1.3-7 zero-length ClientId needs CleanSession 1 | tested | always CleanSession 1 | An empty ClientId is allowed. |
| CONNACK (§3.2.2.3) return codes 1–5; others | tested | `handshake_inner`, `Refusal::from_code`; `session::wrong_credentials_end_the_client_after_one_try`, `not_authorized_is_fatal_too`, `a_broker_that_is_starting_is_tried_again`; `real_broker::a_wrong_password_is_fatal_and_tried_once` *(real)* | Codes 4 and 5 end the client; 1–3 are retried; 6–255 are a protocol error. |
| First packet from the broker must be CONNACK (MQTT-3.2.0-1, server side) | tested | `handshake_inner`; `session::wire::the_first_packet_must_be_a_connack` | Anything else is a protocol error and the attempt is tried again later. |
| MQTT-3.3.1-1 DUP 1 on redelivery | not applicable | | The client never redelivers. |
| MQTT-3.3.1-2 DUP 0 at QoS 0 | tested | `Link::publish` (`dup: false`); `decode_publish` refuses an incoming QoS 0 DUP; `session::the_client_never_sets_dup`, `session::wire::a_qos_0_publish_with_the_dup_flag_ends_the_connection` | `FakeBroker::publishes_with_dup` counts the PUBLISH packets that had DUP set. |
| MQTT-3.3.1-4 both QoS bits set → close | tested | `decode_publish`; `packet::malformed_input_is_an_error` | |
| MQTT-3.3.2-1 Topic Name first, UTF-8 | tested | `encode_inner`; `packet::known_bytes` | |
| MQTT-3.3.2-2 no wildcards in a Topic Name | tested | `topic::is_valid_topic`; `topic::valid_topics`, `session::bad_messages_are_refused_before_sending` | |
| MQTT-3.3.4-1 respond per QoS | partial | `Session::deliver` | QoS 1 → PUBACK (tested, `session::qos_1_messages_to_the_client_are_acknowledged_and_delivered`). An incoming QoS 2 PUBLISH ends the connection; subscriptions ask for QoS 1, so a conformant broker never sends one. |
| MQTT-3.8.1-1 SUBSCRIBE flags `0010` | tested | `encode_inner`; `packet::known_bytes` | |
| MQTT-3.8.3-1 filters are UTF-8 | tested | `topic::is_valid_filter`; `topic::valid_filters` | |
| MQTT-3.8.3-3 at least one filter | tested | `send_subscribe` (one filter per SUBSCRIBE) | Enforced by construction. |
| SUBACK handling (§3.9): one code per filter, `0x80` failure | tested | `Session::handle_packet`, `subscribed`; `session::the_broker_can_refuse_a_subscription` | A SUBACK for an unknown id or with the wrong number of codes ends the connection. |
| MQTT-3.10.1-1 UNSUBSCRIBE flags `0010` | tested | `encode_inner`; `packet::known_bytes` | |
| MQTT-3.10.3-1/2 UNSUBSCRIBE filters UTF-8, at least one | tested | `Session::remove_stream`; `session::dropping_the_last_stream_of_a_filter_unsubscribes` | |
| MQTT-3.14.1-1 DISCONNECT reserved bits 0 | tested | `encode_inner`; `packet::known_bytes` | |
| MQTT-3.14.4-1 close after DISCONNECT | tested | `Session::finish_shutdown`; `session::shutdown_publishes_the_farewell_and_the_will_is_discarded`, `shutdown_without_a_farewell_still_disconnects_cleanly` | |
| MQTT-3.14.4-2 nothing sent after DISCONNECT | tested | `finish_shutdown`; `session::wire::nothing_is_sent_after_disconnect` | The broker side reads to the end of the stream: the last bytes are the DISCONNECT, and a publish after the shutdown fails with `Closed`. |
| MQTT-4.1.0-1/2 session state kept for the session | tested | `Link` (`acks`, `subacks`, `unsubacks`) | Session lasts as long as the connection. |
| MQTT-4.3.1-1 QoS 0: QoS 0, DUP 0 | tested | `Link::publish`; `session::publishes_reach_the_broker_with_their_flags`, `the_client_never_sets_dup` | |
| MQTT-4.3.2-1 QoS 1 sender: new id, DUP 0, unacknowledged until PUBACK | tested | `Link::publish`; `session::a_qos_1_publish_waits_for_the_acknowledgement`, `many_publishes_at_once_are_all_acknowledged`, `the_client_never_sets_dup` | |
| MQTT-4.3.2-2 QoS 1 receiver: PUBACK; same id later is a new message | tested | `Session::deliver`; `session::qos_1_messages_to_the_client_are_acknowledged_and_delivered` | No deduplication. |
| MQTT-4.3.3-1/2 QoS 2 | not applicable | | QoS 2 is never requested or published. |
| MQTT-4.4.0-1 resend on CleanSession 0 | not applicable | | CleanSession is always 1. |
| MQTT-4.5.0-2 acknowledge every PUBLISH, processed or not | tested | `Session::deliver`; `session::wire::every_qos_1_publish_is_acknowledged_in_order_whether_or_not_anyone_listens` | PUBACK is sent whether or not a stream matches. |
| MQTT-4.6.0-1 resend order | not applicable | | No resend. |
| MQTT-4.6.0-2 PUBACKs in the order the PUBLISHes arrived | tested | `Session::deliver`; `session::wire::every_qos_1_publish_is_acknowledged_in_order_whether_or_not_anyone_listens` | Ids 7, 3, 9 come back as 7, 3, 9. |
| MQTT-4.6.0-3/4 PUBREC/PUBREL order | not applicable | | QoS 2. |
| MQTT-4.7.1-1 no wildcards in Topic Names | tested | `topic::valid_topics` | |
| MQTT-4.7.1-2/3 `#` last and alone in its level; `+` a whole level | tested | `topic::is_valid_filter`; `topic::valid_filters` | |
| MQTT-4.7.2-1 (server) `$` topics and leading wildcards | tested | `topic::matches`; `topic::dollar_topics_need_an_explicit_filter` | Used for the client's own routing to streams. |
| MQTT-4.7.3-1 at least one character | tested | `topic::valid_topics`, `valid_filters` | |
| MQTT-4.7.3-2 no U+0000 | tested | `topic::valid_topics` | |
| MQTT-4.7.3-3 at most 65535 bytes | tested | `topic::valid_topics` | |
| MQTT-4.8.0-1 protocol violation → close | tested | `Session::process_input`; `session::nonsense_from_the_broker_ends_the_connection_and_is_tried_again_later` | Reconnects with backoff. |
| MQTT-4.8.0-2 transient error → close | tested | `packet::decode` `TooLarge`; `packet::a_too_large_packet_is_refused_before_its_body_arrives` | |
| MQTT-6.0.0-1…4 WebSocket transport | not applicable | | TCP only; other transports through `Connect`. |
| MQTT-7.0.0-2 no extensions required | tested | | Plain 3.1.1; `real_broker::connects_with_good_credentials` *(real)*. |
| MQTT-7.1.2-1 ordered lossless byte stream | tested | `transport.rs` `Tcp`, `tls.rs` `Tls`; `real_broker::*` *(real)*; `tls::a_session_runs_over_tls_with_an_authority_of_its_own` | |
| TLS (MQTT 3.1.1 chapter 5, Security), the certificate checked against the host | tested | `tls.rs` `Tls` (feature `rustls`); `tls::*`, `real_broker::over_tls_a_session_works_and_a_wrong_name_is_refused` *(real, Mosquitto 2.1.4, TLS 1.3)* | The operating system's authorities, your own (`with_ca_pem`) or a rustls `ClientConfig` of your own (client certificates, ALPN). A certificate for another name, of another authority, or a broker without TLS fails the attempt, and the client tries again later. |
| Server-only statements: 2.3.1-4, 2.3.1-7, 3.1.0-2, 3.1.2-8, 3.1.2-10, 3.1.2-12, 3.1.2-16, 3.1.2-17, 3.1.2-24, 3.1.3-2, 3.1.3-5, 3.1.3-6, 3.1.3-8, 3.1.3-9, 3.1.4-1…5, 3.2.0-1, 3.2.2-1…6, 3.3.1-3, 3.3.1-5…12, 3.3.2-3, 3.3.5-1, 3.3.5-2, 3.6.1-1, 3.8.3-2, 3.8.4-1…6, 3.9.3-1, 3.9.3-2, 3.10.4-1…6, 3.12.4-1, 3.14.4-3, 4.5.0-1, 4.6.0-5, 4.6.0-6, 4.7.3-4, 7.0.0-1, 7.1.1-1 | not applicable | | Server only. `FakeBroker` implements the ones its tests need (below). |

### `FakeBroker` against the specification and Mosquitto

`crabode-mqtt/src/testing.rs`.

| Behaviour | Specification / Mosquitto | `FakeBroker` |
|---|---|---|
| Sessions with CleanSession 0, Session Present | Kept and resumed | None; Session Present always 0 |
| QoS 2 | Supported | `Unsupported`; the connection is dropped |
| Retransmission of unacknowledged QoS 1 deliveries | On resumed sessions | None; PUBACKs from the client are not tracked |
| PINGRESP order relative to queued PUBLISHes | Not specified | Strictly in order; the client's end-of-retained mark (a PINGREQ after SUBACK) relies on it |
| Retained message QoS on delivery | min(subscription, stored) | Same |
| Overlapping subscriptions of one client | One copy per matching subscription allowed (Mosquitto sends one per subscription) | One per subscription |
| Unauthorised PUBLISH or SUBSCRIBE (ACLs) | PUBACK without delivery, or SUBACK `0x80` | Only `refuse_subscriptions_to` |
| Packet size limit | Broker setting (`message_size_limit`) | 16 MiB, fixed |
| Protocol violation (MQTT-4.8.0-1) | Close | Close |
| Will on keep-alive timeout, takeover by the same ClientId | Published | Published; older connection dropped |

## 6. Home Assistant add-ons and the Supervisor API

| Spec item | Status | Where | Note |
|---|---|---|---|
| [WebSocket proxy](https://developers.home-assistant.io/docs/add-ons/communication#home-assistant-core) `ws://supervisor/core/websocket` | tested | `crabode-client/src/url.rs`; `Client::connect_to_supervisor`; `url::tests::every_form_of_the_supervisor_proxy_reaches_a_path_it_serves` | The four paths the Supervisor routes (`/core/websocket`, `/core/api/websocket`, `/homeassistant/websocket`, `/homeassistant/api/websocket`) are kept; `http://supervisor/core` and `.../core/api` reach `/core/api/websocket`. Not tried against a real Supervisor. |
| `SUPERVISOR_TOKEN` as the access token | tested | `url.rs` `supervisor_token`; `Client::connect_to_supervisor`; `url::tests::the_supervisor_token_comes_from_its_variable` | Read from the environment and trimmed; missing or empty is `ConnectError::NoSupervisorToken`. Not tried against a real Supervisor. |
| Proxy refuses `supervisor/*` and `hassio/*` commands with `unauthorized` | not applicable | | No such command is sent. |
| Proxy WebSocket heartbeat (WebSocket ping frames every 30 s) | untested | tungstenite answers pings | |
| Proxy over a Unix socket (Supervisor `api/sockets.py`) | missing | | Not in the add-on docs; only TCP and `connect_over`. |
| REST proxy `http://supervisor/core/api/` | not applicable | | The crates use the WebSocket API only. |
| [Services API](https://developers.home-assistant.io/docs/add-ons/communication#services-api) `GET http://supervisor/services/mqtt` (`host`, `port`, `ssl`, `username`, `password`, `protocol`) | tested | `crabode-mqtt/src/supervisor.rs` `MqttService`; `supervisor::*` | The answer as Supervisor's `api/services.py` and `services/modules/mqtt.py` give it: `{"result": "ok", "data": {...}}`, `username`, `password` and `ssl` optional, `protocol` `3.1` or `3.1.1` (default), the providing app as `app` or the older `addon`. A refusal keeps its status and message (403 without `services: [mqtt:...]`, 400 when no app provides a broker). Read once; not tried against a real Supervisor. |
| MQTT with `ssl: true` from the Services API | tested | `MqttService::connector` | `Tls` with the operating system's authorities, checked against `host`; without the `rustls` feature `ServiceError::TlsNotEnabled`. |
| [config.yaml](https://developers.home-assistant.io/docs/add-ons/configuration) `homeassistant_api: true`, `services: [mqtt:need]` | not applicable | | Packaging of a program, not of the crates. |
| Stop: `SIGTERM`, then `timeout` (default 10 s) before kill | untested | `Runtime::run` (SIGTERM or SIGINT) | The signal itself is not tested; the shutdown it starts is (`runtime::shutdown_cancels_everything_and_closes_the_connection`, through `run_until`). The MQTT farewell waits up to 5 s (`session::a_farewell_the_broker_never_acknowledges_gives_up_after_five_seconds`), inside the default timeout. |

## Gaps

In priority order: compliance, then ease of use, then performance.

1. ~~**MQTT keep-alive**~~ (§3.1.2.10): fixed. The client pings after a Keep Alive of sending nothing or hearing nothing, and closes the connection when a ping is not answered within half a Keep Alive.
2. ~~**Supervisor URL**~~: fixed; `Client::connect_to_supervisor`. Not tried against a real Supervisor.
3. ~~**MQTT birth message**~~: done. `<discovery prefix>/status` `online` makes the program publish its configs and states again.
4. ~~**Error translation fields** and untyped error codes~~: fixed (`Refusal`, `ErrorCode`).
5. **Fake drift** (section 1 and 5 drift tables): `FakeHa` accepts every service until the test gives it services; never sends `state_changed`; answers templates, conditions and scripts only in part; `FakeBroker` has no sessions, ACLs or QoS 2. No conformance fixtures pin either to real HA or a real broker; the real-HA and real-broker tests do not run in CI.
6. ~~**MQTT device-based discovery**~~ and the migration to it: done (`Entities::device`, `DeviceEntities`). Left: child devices and shared options in a device's config.
7. ~~**TLS for MQTT**~~ and the Services API: done (`Tls`, `supervisor::MqttService`). Not tried against a real Supervisor.
8. ~~**Typed WebSocket commands**~~: done for every documented command and the Core commands the frontend uses (`crabode_client::command`); the bootstrap, system-state and platform subscriptions stay raw only.
9. **MQTT origin and device mapping**: done (origin `sw_version` and `support_url`, `connections`, `hw_version`, `model_id`, `serial_number`, `configuration_url`, child devices, the `availability` list and `availability_mode`). Left: a single `availability_template` beside `availability_topic`.
10. **`supported_features`**: no typed access, and service calls are not checked against features or colour modes.
11. **Typed states** for the domains read as text only (valve, water_heater, humidifier, alarm_control_panel, lawn_mower, siren, text, date/time, …) and the missing attributes (light rgbw/rgbww and kelvin range, climate ranges and fan/swing/humidity, cover tilt, fan direction/oscillation).
12. **MQTT platforms** beyond the eight typed ones (sensor, binary_sensor, switch, select, number, button, text, climate): light, cover, fan, lock, valve, event, device_trigger and the rest are raw only.
13. ~~**`subscribe_entities` with `entity_ids`**~~: done (`RuntimeBuilder::entities`). Registry updates after start remain.
14. Untested items: the SIGTERM path.
