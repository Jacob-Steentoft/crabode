//! The committed output for the hostile home of `tests/generate.rs`, mounted and compiled: keywords,
//! the names of the generator's own modules, of the standard library and of primitive types, digits,
//! collisions, overlong ids and hostile text. Parsing shows that such output is Rust; only compiling
//! shows that every path in it still leads where it should and every constant can be evaluated.
//!
//! Its services have a field of every selector kind, so this is also where each kind is held to the
//! JSON it sends.

// The one call with a required field of every kind is a long list for `json!`.
#![recursion_limit = "256"]
#![allow(clippy::float_cmp, clippy::used_underscore_items)]

#[path = "fixtures/generated_hostile/mod.rs"]
#[deny(clippy::pedantic)]
mod generated;

use std::time::Duration;

use crabode_runtime::entity::{Climate, EntityId, GenericEntity, Light, Sensor, Switch};
use crabode_runtime::service::{
    Date, ResponseKind, Rgb, Service, ServiceCall, SignedDuration, Target, Time,
};
use crabode_runtime::{AreaId, FloorId, LabelId, StateCache, Timestamp};
use generated::prelude::*;
use generated::services::{aim, zoo};
use generated::{areas, entities, floors, labels, services};
use serde_json::{Value, json};

const _: Sensor<f64> = entities::sensor::HOSTILE;
const _: Sensor<Timestamp> = entities::sensor::MOMENT;
const _: Sensor<String> = entities::sensor::LINK;
const _: &[EntityId] = areas::porch::sensor::ALL;
const _: &[Light] = areas::self__2::light::ALL;
const _: &[Switch] = areas::_3d_lab::switch::ALL;
const _: &[entities::r#type::Type] = areas::r#type::r#type::ALL;
const _: AreaId = areas::r#type::AREA;
const _: FloorId = floors::_1ST;
const _: LabelId = labels::NIGHT_MODE_2;

#[test]
fn modules_named_like_keywords_and_like_rust_itself_lead_to_their_entities() {
    for (constant, id) in [
        (entities::r#type::TYPE.id(), "type.type"),
        (entities::r#loop::LOOP.id(), "loop.loop"),
        (entities::r#match::MATCH.id(), "match.match"),
        (entities::r#mod::MOD.id(), "mod.mod"),
        (entities::r#gen::GEN.id(), "gen.gen"),
        (entities::self_::SELF.id(), "self.self"),
        (entities::super_::SUPER.id(), "super.super"),
        (entities::crate_::CRATE.id(), "crate.crate"),
        (entities::entities::ENTITIES.id(), "entities.entities"),
        (entities::areas::AREAS.id(), "areas.areas"),
        (entities::core::CORE.id(), "core.core"),
        (entities::std::STD.id(), "std.std"),
        (entities::str::STR.id(), "str.str"),
        (entities::f64::F64.id(), "f64.f64"),
        (entities::string::STRING.id(), "string.string"),
        (
            entities::crabode_runtime::CRABODE_RUNTIME.id(),
            "crabode_runtime.crabode_runtime",
        ),
        // `ALL` is the list, so the entity called `all` is `ALL_`; `AREA` and `NAME` are free here.
        (entities::all::ALL_.id(), "all.all"),
        (entities::area::AREA.id(), "area.area"),
        (entities::name::NAME.id(), "name.name"),
        // A leading digit, the id that already had that name, and an id that is only an underscore.
        (entities::_3d_2::_3D.id(), "3d.3d"),
        (entities::_3d::_3D.id(), "_3d._3d"),
        (entities::unnamed::UNNAMED.id(), "_._"),
        // The same constants again, through the area whose id is a keyword.
        (areas::r#type::r#type::TYPE.id(), "type.type"),
        (areas::r#type::self_::SELF.id(), "self.self"),
        (areas::r#type::entities::ENTITIES.id(), "entities.entities"),
        (areas::r#type::core::CORE.id(), "core.core"),
        (areas::r#type::str::STR.id(), "str.str"),
        (areas::r#type::f64::F64.id(), "f64.f64"),
        (areas::r#type::_3d_2::_3D.id(), "3d.3d"),
        // And through areas named like the generator's own modules and like Rust's crates.
        (areas::entities::entities::PORCH.id(), "entities.porch"),
        (areas::areas::areas::PORCH.id(), "areas.porch"),
        (areas::core::core::PORCH.id(), "core.porch"),
        (areas::std::std::PORCH.id(), "std.porch"),
        (areas::str::str::OTHER.id(), "str.other"),
        (areas::porch::str::PORCH.id(), "str.porch"),
    ] {
        assert_eq!(constant.as_str(), id);
    }
}

#[test]
fn names_that_collide_stay_apart() {
    let lights: Vec<&str> = entities::light::ALL
        .iter()
        .map(|light| light.id().as_str())
        .collect();
    assert_eq!(
        lights,
        [
            "light.all",
            "light.all_",
            "light.all__2",
            "light.area",
            "light.name",
            "light.self"
        ]
    );
    // The ids that are names as they are keep them; `all` takes the next free number.
    assert_eq!(entities::light::ALL_.id().as_str(), "light.all_");
    assert_eq!(entities::light::ALL__2.id().as_str(), "light.all__2");
    assert_eq!(entities::light::ALL__3.id().as_str(), "light.all");
    assert_eq!(entities::switch::_3D.id().as_str(), "switch._3d");
    assert_eq!(entities::switch::_3D_2.id().as_str(), "switch.3d");
    assert_eq!(entities::switch::UNNAMED.id().as_str(), "switch._");
    assert_eq!(entities::switch::UNNAMED_2.id().as_str(), "switch.__");

    assert_eq!(areas::r#type::AREA.as_str(), "type");
    assert_eq!(areas::type_2::AREA.as_str(), "Type");
    assert_eq!(areas::self__2::AREA.as_str(), "self");
    assert_eq!(areas::self_::AREA.as_str(), "Self");
    assert_eq!(areas::super_::AREA.as_str(), "super");
    assert_eq!(areas::crate_::AREA.as_str(), "crate");
    assert_eq!(areas::sun_room::AREA.as_str(), "sun_room");
    assert_eq!(areas::sun_room_2::AREA.as_str(), "sun room");
    assert_eq!(areas::unnamed::AREA.as_str(), "");
    assert_eq!(areas::unnamed_2::AREA.as_str(), "_");

    assert_eq!(floors::GROUND_FLOOR.as_str(), "ground_floor");
    assert_eq!(floors::GROUND_FLOOR_2.as_str(), "Ground Floor");
    assert_eq!(floors::ALL.as_str(), "ALL");
    assert_eq!(labels::NIGHT_MODE.as_str(), "night_mode");
    assert_eq!(labels::NIGHT_MODE_2.as_str(), "night-mode");
    assert_eq!(labels::TYPE.as_str(), "type");
}

#[test]
fn overlong_ids_are_cut_off_in_the_name_and_kept_whole_in_the_value() {
    let long = "a".repeat(300);
    let ids: Vec<&str> = areas::aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa::switch::ALL
        .iter()
        .map(|switch| switch.id().object_id())
        .collect();
    assert_eq!(ids, [long.clone(), format!("{long}b")]);
    assert_eq!(
        areas::aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa::AREA.as_str(),
        long
    );
    assert_eq!(
        areas::aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa_2::AREA.as_str(),
        format!("{long}b")
    );
}

#[test]
fn hostile_names_are_the_exact_text_and_the_constants_still_read_states() {
    let name = "Porch \"lamp\" */ `x` \\ <b>[1]</b>\r\n/// # 🔥 \u{202e}desrever\u{202c} */";
    assert_eq!(areas::porch::NAME, name);
    assert_eq!(areas::r#type::NAME, "Type room");
    assert_eq!(areas::str::NAME, "Str");
    assert_eq!(areas::empty_name::NAME, "");
    assert_eq!(areas::a_b__c____::AREA.as_str(), "a`b\n\"c\" */");
    assert_eq!(areas::a_b__c____::NAME, "*/");
    assert_eq!(labels::___PANIC______.as_str(), "\"; panic!(); \"");

    let mut cache = StateCache::new();
    cache
        .apply(&json!({"a": {
            "sensor.hostile": {"s": "3.5", "a": {}, "c": "01JF0000000000000000000000", "lc": 1_797_500_000.25},
            "type.type": {"s": "odd", "a": {}, "c": "01JF0000000000000000000001", "lc": 1_797_500_000.5},
        }}))
        .expect("a well-formed first event");
    assert!(
        cache
            .get(areas::porch::sensor::HOSTILE)
            .is_and(|hostile| *hostile.value() == 3.5)
    );
    assert!(
        cache
            .get(entities::r#type::TYPE)
            .is_and(|odd| odd.state() == "odd")
    );
    assert_eq!(areas::porch::sensor::ALL.len(), entities::sensor::ALL.len());
}

// ---------------------------------------------------------------------------------------------
// Selectors: the type a field of each kind takes, and the JSON it sends
// ---------------------------------------------------------------------------------------------

const PORCH: Light = Light::new("light.porch");
const HEATER: Switch = Switch::new("switch.heater");
const ATTIC: AreaId = AreaId::new("attic");
const CELLAR: AreaId = AreaId::new("cellar");
const ENERGY: LabelId = LabelId::new("energy");

fn data(call: &impl Service) -> Value {
    Value::Object(call.data())
}

/// One test per selector kind: a call with that one field set sends exactly this.
macro_rules! selectors {
    ($( $test:ident: $field:ident($($argument:expr),*) => ($($json:tt)+); )+) => {
        $(
            #[test]
            fn $test() {
                let call = zoo::EveryKind::new().$field($($argument),*);
                assert_eq!(data(&call), json!({stringify!($field): $($json)+}));
            }
        )+
    };
}

selectors! {
    a_boolean_is_a_bool: boolean(true) => (true);
    // A number is an `f64` whatever its step and its bounds are, and is given as a whole number
    // or with a fraction. A whole number is sent as an integer.
    a_number_with_a_whole_step_takes_a_whole_number: whole(128) => (128);
    a_number_with_a_whole_step_takes_a_fraction_too: whole(0.5) => (0.5);
    a_number_with_a_whole_step_and_no_bounds_is_a_number: whole_unbounded(-5) => (-5);
    a_number_without_a_step_is_a_number: whole_without_step(7_u8) => (7);
    a_number_with_a_fractional_step_is_a_number: fraction(0.25) => (0.25);
    a_number_with_any_step_is_a_number: fraction_any_step(2.0) => (2);
    a_number_with_a_fractional_bound_is_a_number: fraction_bound(1.5_f32) => (1.5);
    a_number_with_nothing_said_is_a_number: fraction_unbounded(1e3) => (1000);
    a_number_that_is_none_is_null: fraction(f64::NAN) => (null);
    a_text_is_a_string: text("hello") => ("hello");
    a_text_with_several_values_is_a_list: text_list(["a", "b"]) => (["a", "b"]);
    a_template_is_a_string: template(String::from("{{ now() }}")) => ("{{ now() }}");
    an_icon_is_a_string: icon("mdi:lamp") => ("mdi:lamp");
    a_theme_is_a_string: theme("default") => ("default");
    a_state_is_a_string: state("heat") => ("heat");
    several_states_are_a_list: state_list(vec!["on".to_owned(), "off".to_owned()]) => (["on", "off"]);
    an_attribute_is_a_string: attribute("brightness") => ("brightness");
    a_config_entry_is_a_string: config_entry("0123abcd") => ("0123abcd");
    a_device_is_a_string: device("0123abcd") => ("0123abcd");
    several_devices_are_a_list: device_list(["a"]) => (["a"]);
    a_conversation_agent_is_a_string: conversation_agent("conversation.home") => ("conversation.home");
    a_statistic_is_a_string: statistic("sensor.attic:mean") => ("sensor.attic:mean");
    a_select_is_an_enum: choice(zoo::EveryKindChoice::High) => ("high");
    a_select_of_several_is_a_list_of_the_enum:
        choice_list([zoo::EveryKindChoiceList::Low, zoo::EveryKindChoiceList::High]) => (["low", "high"]);
    a_select_with_labels_sends_the_value: choice_labelled(zoo::EveryKindChoiceLabelled::Slow) => ("slow");
    a_select_that_takes_other_values_is_a_string: choice_or_custom("medium") => ("medium");
    a_select_without_options_is_a_string: choice_of_none("x") => ("x");
    a_select_of_options_that_are_not_text_is_a_string: choice_of_numbers("2") => ("2");
    an_entity_is_any_handle: entity(Sensor::<f64>::new("sensor.attic")) => ("sensor.attic");
    several_entities_are_a_list: entity_list([PORCH.id(), HEATER.id()]) => (["light.porch", "switch.heater"]);
    an_area_is_its_id: area(ATTIC) => ("attic");
    several_areas_are_a_list: area_list([ATTIC, CELLAR]) => (["attic", "cellar"]);
    a_floor_is_its_id: floor(FloorId::new("upstairs")) => ("upstairs");
    a_label_is_its_id: label(ENERGY) => ("energy");
    several_labels_are_a_list: label_list(vec![ENERGY]) => (["energy"]);
    a_target_as_a_field_is_a_target:
        target_field(Target::new().entity(PORCH).area(ATTIC)) => ({"entity_id": ["light.porch"], "area_id": ["attic"]});
    a_colour_is_red_green_and_blue: color_rgb([255, 100, 0]) => ([255, 100, 0]);
    a_colour_temperature_is_a_whole_number: color_temp(2700) => (2700);
    a_colour_temperature_in_mireds_is_a_whole_number: color_temp_mired(370) => (370);
    a_duration_is_hours_minutes_seconds_and_milliseconds:
        duration(Duration::from_millis(3_723_500)) => ({"hours": 1, "minutes": 2, "seconds": 3, "milliseconds": 500});
    a_duration_that_can_be_negative_has_a_sign:
        duration_signed(SignedDuration::from_millis(-3_723_500)) => ({"hours": -1, "minutes": -2, "seconds": -3, "milliseconds": -500});
    a_duration_that_can_be_negative_can_be_positive:
        duration_signed(SignedDuration::from_mins(5)) => ({"hours": 0, "minutes": 5, "seconds": 0, "milliseconds": 0});
    a_time_is_hours_minutes_and_seconds: time(Time::constant(6, 30, 0, 0)) => ("06:30:00");
    a_date_is_year_month_and_day: date(Date::constant(2026, 1, 5)) => ("2026-01-05");
    a_datetime_is_the_date_a_space_and_the_time:
        datetime(Date::constant(2026, 1, 5).at(6, 30, 15, 0)) => ("2026-01-05 06:30:15");
    a_constant_sends_its_value: constant() => (true);
    a_constant_can_be_text: constant_text() => ("say \"hi\" */");
    a_constant_can_be_a_whole_number: constant_whole() => (3);
    a_constant_can_be_a_fraction: constant_fraction() => (1.5);
    a_constant_that_is_no_value_is_json: constant_of_nothing(Value::Null) => (null);
    an_object_is_json: object(json!({"a": [1, 2]})) => ({"a": [1, 2]});
    an_action_is_json: action(json!([{"delay": 1}])) => ([{"delay": 1}]);
    a_condition_is_json: condition(json!({"condition": "sun"})) => ({"condition": "sun"});
    a_trigger_is_json: trigger(json!([])) => ([]);
    a_location_is_json: location(json!({"latitude": 0.0, "longitude": 0.0})) => ({"latitude": 0.0, "longitude": 0.0});
    a_media_is_json: media(json!({"media_content_id": "x"})) => ({"media_content_id": "x"});
    a_field_without_a_selector_is_json: no_selector("anything") => ("anything");
    a_selector_the_generator_does_not_know_is_json: unknown(11) => (11);
    several_values_of_a_kind_without_a_list_type_are_json: unknown_list(json!([[1, 2, 3]])) => ([[1, 2, 3]]);
}

#[test]
fn nothing_set_sends_nothing() {
    let call = zoo::EveryKind::new();
    assert_eq!(call, zoo::EveryKind::default());
    assert_eq!(data(&call), json!({}));
    assert_eq!(
        ServiceCall::of(&call).to_command(),
        json!({"domain": "zoo", "service": "every_kind"})
    );
    assert_eq!(data(&zoo::Nothing::new()), json!({}));
}

#[test]
fn every_kind_as_a_required_field_is_an_argument_of_new() {
    use zoo::{
        EveryKindRequiredChoice as Choice, EveryKindRequiredChoiceLabelled as Labelled,
        EveryKindRequiredChoiceList as ChoiceList,
    };
    let call = zoo::EveryKindRequired::new(
        json!([]),                                      // action
        ATTIC,                                          // area
        [ATTIC, CELLAR],                                // area_list
        "brightness",                                   // attribute
        false,                                          // boolean
        Choice::Low,                                    // choice
        Labelled::Fast,                                 // choice_labelled
        [ChoiceList::High],                             // choice_list
        "x",                                            // choice_of_none
        "1",                                            // choice_of_numbers
        "medium",                                       // choice_or_custom
        Rgb::new(1, 2, 3),                              // color_rgb
        2700,                                           // color_temp
        370,                                            // color_temp_mired
        json!({}),                                      // condition
        "entry",                                        // config_entry
        Value::Null,                                    // constant_of_nothing
        "agent",                                        // conversation_agent
        Date::constant(2026, 12, 31),                   // date
        Date::constant(2026, 12, 31).at(23, 59, 59, 0), // datetime
        "device",                                       // device
        ["one", "two"],                                 // device_list
        Duration::from_secs(60),                        // duration
        SignedDuration::from_secs(-90),                 // duration_signed
        PORCH,                                          // entity
        [PORCH],                                        // entity_list
        FloorId::new("upstairs"),                       // floor
        0.5,                                            // fraction
        1.0,                                            // fraction_any_step
        2.5,                                            // fraction_bound
        -1.5,                                           // fraction_unbounded
        "mdi:lamp",                                     // icon
        ENERGY,                                         // label
        [ENERGY],                                       // label_list
        json!({"radius": 5}),                           // location
        json!([]),                                      // media
        1,                                              // no_selector
        json!({"k": "v"}),                              // object
        "on",                                           // state
        ["on", "off"],                                  // state_list
        "statistic",                                    // statistic
        ATTIC,                                          // target_field
        "{{ 1 }}",                                      // template
        "text",                                         // text
        Vec::<String>::new(),                           // text_list
        "theme",                                        // theme
        Time::constant(0, 0, 0, 0),                     // time
        json!([]),                                      // trigger
        true,                                           // unknown
        json!([[0, 0, 0]]),                             // unknown_list
        1,                                              // whole
        2,                                              // whole_unbounded
        3,                                              // whole_without_step
    );
    assert_eq!(call.target(), None);
    assert_eq!(
        data(&call),
        json!({
            "action": [],
            "area": "attic",
            "area_list": ["attic", "cellar"],
            "attribute": "brightness",
            "boolean": false,
            "choice": "low",
            "choice_labelled": "fast",
            "choice_list": ["high"],
            "choice_of_none": "x",
            "choice_of_numbers": "1",
            "choice_or_custom": "medium",
            "color_rgb": [1, 2, 3],
            "color_temp": 2700,
            "color_temp_mired": 370,
            "condition": {},
            "config_entry": "entry",
            // The required constants are sent without being asked for.
            "constant": true,
            "constant_fraction": 1.5,
            "constant_of_nothing": null,
            "constant_text": "say \"hi\" */",
            "constant_whole": 3,
            "conversation_agent": "agent",
            "date": "2026-12-31",
            "datetime": "2026-12-31 23:59:59",
            "device": "device",
            "device_list": ["one", "two"],
            "duration": {"hours": 0, "minutes": 1, "seconds": 0, "milliseconds": 0},
            "duration_signed": {"hours": 0, "minutes": -1, "seconds": -30, "milliseconds": 0},
            "entity": "light.porch",
            "entity_list": ["light.porch"],
            "floor": "upstairs",
            "fraction": 0.5,
            "fraction_any_step": 1,
            "fraction_bound": 2.5,
            "fraction_unbounded": -1.5,
            "icon": "mdi:lamp",
            "label": "energy",
            "label_list": ["energy"],
            "location": {"radius": 5},
            "media": [],
            "no_selector": 1,
            "object": {"k": "v"},
            "state": "on",
            "state_list": ["on", "off"],
            "statistic": "statistic",
            "target_field": {"area_id": ["attic"]},
            "template": "{{ 1 }}",
            "text": "text",
            "text_list": [],
            "theme": "theme",
            "time": "00:00:00",
            "trigger": [],
            "unknown": true,
            "unknown_list": [[0, 0, 0]],
            "whole": 1,
            "whole_unbounded": 2,
            "whole_without_step": 3,
        })
    );

    // A service whose only field is a required constant has nothing to ask for.
    let call = zoo::OnlyAConstant::new();
    assert_eq!(call, zoo::OnlyAConstant::default());
    assert_eq!(
        ServiceCall::of(&call).to_command(),
        json!({
            "domain": "zoo",
            "service": "only_a_constant",
            "service_data": {"constant": "always"},
            "return_response": true,
        })
    );
}

#[test]
fn choices_that_are_no_names_keep_their_value() {
    use zoo::ChoicesOdd as Odd;
    for (choice, value) in [
        (Odd::Unnamed, ""),
        (Odd::_1, "1"),
        (Odd::_25, "2.5"),
        (Odd::On, "on"),
        (Odd::On2, "ON"),
        (Odd::On3, "On"),
        (Odd::On4, "on "),
        (Odd::SayHi, "say \"hi\""),
        (Odd::AB, "a`b"),
        (Odd::Unnamed2, "*/"),
        (Odd::Self_, "Self"),
        (Odd::Self2, "self"),
        (Odd::None, "none"),
        (Odd::None2, "None"),
        (Odd::FanOnly, "fan only"),
        (Odd::HeatCool, "HEAT_COOL"),
        (Odd::DarkBlue, "darkBlue"),
        (Odd::Unnamed3, "🔥"),
        (Odd::Desrever, "\u{202e}desrever"),
    ] {
        assert_eq!(choice.as_str(), value);
        assert_eq!(
            data(&zoo::Choices::new().odd(choice)),
            json!({"odd": value})
        );
    }
    assert_eq!(zoo::ChoicesMany::Option0.as_str(), "option_0");
    assert_eq!(zoo::ChoicesMany::Option299.as_str(), "option_299");
    assert_eq!(zoo::ChoicesSamePostfix::AutoFan.as_str(), "auto_fan");
    assert_eq!(zoo::ChoicesSamePrefix::ModeEco.as_str(), "mode_eco");
    assert_eq!(zoo::ChoicesShouting::Http.as_str(), "HTTP");
    // Three fields whose enums would have had one name; each still sends its own key.
    let call = zoo::Choices::new()
        .odd(Odd::On)
        .odd_2(zoo::ChoicesOdd2::A)
        .o_d_d(zoo::ChoicesODD::B);
    assert_eq!(data(&call), json!({"odd": "on", "Odd": "a", "o-d-d": "b"}));
    // Hostile text as a value is sent as it is.
    let name = "Porch \"lamp\" */ `x` \\ <b>[1]</b>\r\n/// # 🔥 \u{202e}desrever\u{202c} */";
    assert_eq!(zoo::DescribedChoice::PorchLampXB1BDesrever.as_str(), name);
    assert_eq!(zoo::Described::RESPONSE, ResponseKind::Optional);
}

// ---------------------------------------------------------------------------------------------
// Names of services and fields
// ---------------------------------------------------------------------------------------------

#[test]
fn fields_named_like_keywords_and_like_what_a_service_has_send_their_own_key() {
    // The seven required fields, in the order of their keys in Home Assistant.
    let call = services::r#type::New::new(
        Target::new(),
        json!({"k": 1}), // data
        PORCH,           // entity
        "self",          // self
        "service",       // service
        "target",        // target
        "type",          // type
        "value",         // value
    )
    .new_(true)
    .self__2("Self")
    .self_("self_")
    .r#fn("fn")
    .r#match("match")
    .r#async("async")
    .r#gen("gen")
    .default_("default")
    .clone_("clone")
    .into_("into")
    .eq_("eq")
    .from_("from")
    .to_owned_("to_owned")
    .to_x("to_x")
    .from_x("from_x")
    .is_x(true)
    .as_x("as_x")
    .into_x("into_x")
    .add("add")
    .not()
    .neg()
    ._3d("3d")
    .rgb_color_2("rgb-color")
    .rgb_color("rgb_color")
    .unnamed("")
    .___panic______("panic")
    .option(services::r#type::NewOption::A)
    .iterator(services::r#type::NewIterator::A);
    // The traits of the standard library are still what they were.
    let copy = call.clone();
    assert_eq!(copy, call);
    assert_eq!(
        data(&call),
        json!({
            "data": {"k": 1},
            "entity": "light.porch",
            "self": "self",
            "service": "service",
            "target": "target",
            "type": "type",
            "value": "value",
            "new": true,
            "Self": "Self",
            "self_": "self_",
            "fn": "fn",
            "match": "match",
            "async": "async",
            "gen": "gen",
            "default": "default",
            "clone": "clone",
            "into": "into",
            "eq": "eq",
            "from": "from",
            "to_owned": "to_owned",
            "to_x": "to_x",
            "from_x": "from_x",
            "is_x": true,
            "as_x": "as_x",
            "into_x": "into_x",
            "add": "add",
            "not": true,
            "neg": true,
            "3d": "3d",
            "rgb-color": "rgb-color",
            "rgb_color": "rgb_color",
            "": "",
            "\"; panic!(); \"": "panic",
            "option": "a",
            "iterator": "a",
        })
    );
    // The target that was given is not the field called `target`.
    assert_eq!(call.target(), Some(&Target::new()));
}

#[test]
fn services_named_like_keywords_and_like_rust_itself_are_their_own_service() {
    fn id<S: Service>(_: &S) -> String {
        format!("{}.{}", S::DOMAIN, S::SERVICE)
    }
    let any = Target::new;
    assert_eq!(
        id(&services::r#type::New::new(
            any(),
            1,
            PORCH,
            "",
            "",
            "",
            "",
            ""
        )),
        "type.new"
    );
    assert_eq!(
        id(&services::r#type::Self_::new(
            any(),
            1,
            PORCH,
            "",
            "",
            "",
            "",
            ""
        )),
        "type.Self"
    );
    assert_eq!(
        id(&services::r#type::Self2::new(
            any(),
            1,
            PORCH,
            "",
            "",
            "",
            "",
            ""
        )),
        "type.self"
    );
    assert_eq!(id(&services::r#type::Type::new(any())), "type.type");
    assert_eq!(id(&services::r#type::Loop::new(any())), "type.loop");
    assert_eq!(id(&services::r#type::Default_::new(any())), "type.default");
    assert_eq!(id(&services::r#type::Option_::new(any())), "type.option");
    assert_eq!(id(&services::r#type::String_::new(any())), "type.string");
    assert_eq!(id(&services::r#type::Vec_::new(any())), "type.vec");
    assert_eq!(id(&services::r#type::Some_::new(any())), "type.some");
    assert_eq!(id(&services::r#type::None_::new(any())), "type.none");
    assert_eq!(id(&services::r#type::Into_::new(any())), "type.into");
    assert_eq!(
        id(&services::r#type::IntoIterator_::new(any())),
        "type.into_iterator"
    );
    assert_eq!(
        id(&services::r#type::Iterator_::new(any())),
        "type.iterator"
    );
    assert_eq!(id(&services::r#type::Service::new(any())), "type.service");
    assert_eq!(id(&services::r#type::Entity::new(any())), "type.entity");
    assert_eq!(id(&services::r#type::Target::new(any())), "type.target");
    assert_eq!(id(&services::r#type::Data::new(any())), "type.data");
    assert_eq!(id(&services::r#type::_3d::new(any())), "type.3d");
    assert_eq!(id(&services::r#type::Unnamed::new(any())), "type.");
    assert_eq!(id(&services::r#type::TurnOn::new(any())), "type.turn_on");
    assert_eq!(id(&services::r#type::TurnOn2::new(any())), "type.turn__on");
    assert_eq!(id(&services::r#type::TurnOn3::new(any())), "type.turn on");
    assert_eq!(id(&services::r#type::Mode2::new(any())), "type.mode2");
    assert_eq!(id(&services::r#type::Mode2_2::new(any())), "type.mode_2");
    // Domains that are keywords, the generator's own modules, and no names at all.
    assert_eq!(id(&services::self_::Reload::new()), "self.reload");
    assert_eq!(id(&services::crate_::Reload::new()), "crate.reload");
    assert_eq!(id(&services::super_::Reload::new()), "super.reload");
    assert_eq!(id(&services::services::Reload::new()), "services.reload");
    assert_eq!(id(&services::prelude::Reload::new()), "prelude.reload");
    assert_eq!(id(&services::entity::Reload::new()), "entity.reload");
    assert_eq!(id(&services::service::Reload::new()), "service.reload");
    assert_eq!(id(&services::core::Reload::new()), "core.reload");
    assert_eq!(id(&services::std::Reload::new()), "std.reload");
    assert_eq!(id(&services::_3d::Reload::new()), "3d.reload");
    assert_eq!(id(&services::unnamed::Reload::new()), ".reload");
    assert_eq!(id(&services::sun_room::Reload::new()), "Sun Room.reload");
    // A struct with the name an enum would have had keeps it.
    assert_eq!(
        id(&services::light::SetLevelLevel::new()),
        "light.set_level_level"
    );
    assert_eq!(services::light::SetLevelLevel2::High.as_str(), "high");
}

// ---------------------------------------------------------------------------------------------
// Targets and the methods of handles
// ---------------------------------------------------------------------------------------------

#[test]
fn a_service_takes_the_handles_its_target_names() {
    let camera = entities::camera::Camera::new("camera.porch");
    let climate = Climate::new("climate.attic");
    let sensor = Sensor::<f64>::new("sensor.attic");
    let text_sensor = Sensor::<String>::new("sensor.mode");

    // No restriction, in every way Home Assistant writes that.
    let _ = aim::Anything::new(PORCH);
    let _ = aim::Anything::new([camera]);
    let _ = aim::Anything::new(sensor);
    let _ = aim::Anything::new(ATTIC);
    let _ = aim::ByIntegrationOnly::new(HEATER);
    let _ = aim::OneFilterWithoutDomain::new(HEATER);
    let _ = aim::DevicesOnly::new(HEATER);
    let _ = aim::NotAnObject::new(HEATER);
    let _ = aim::EmptyDomainList::new(HEATER);

    // One domain, several domains, several filters, the older shape.
    let _ = aim::Lights::new(PORCH);
    let _ = aim::Lights::new(vec![PORCH]);
    let _ = aim::Lights::new(HEATER.id());
    let _ = aim::Lights::new(ENERGY);
    let _ = aim::LightsAndSwitches::new(PORCH);
    let _ = aim::LightsAndSwitches::new([HEATER]);
    let _ = aim::TwoFilters::new(PORCH);
    let _ = aim::TwoFilters::new(climate);
    let _ = aim::OlderShape::new(PORCH);
    let _ = aim::OfAnIntegration::new(PORCH);

    // A domain without a handle type in the runtime has its own; a sensor of any type is a sensor.
    let _ = aim::Cameras::new(camera);
    let _ = aim::CamerasAndLights::new(camera);
    let _ = aim::CamerasAndLights::new(PORCH);
    let _ = aim::Sensors::new(sensor);
    let _ = aim::Sensors::new([text_sensor]);
    let call = services::camera::Snapshot::new(camera, "porch.jpg");
    assert_eq!(
        ServiceCall::of(&call).to_command(),
        json!({
            "domain": "camera",
            "service": "snapshot",
            "service_data": {"filename": "porch.jpg"},
            "target": {"entity_id": ["camera.porch"]},
        })
    );
}

#[test]
fn services_are_methods_of_handles_under_names_that_were_free() {
    fn id<S: Service>(_: &S) -> &'static str {
        S::SERVICE
    }
    assert_eq!(id(&PORCH.turn_on()), "turn_on");
    assert_eq!(id(&PORCH.turn_on_2()), "Turn On");
    assert_eq!(id(&PORCH.toggle()), "toggle");
    assert_eq!(id(&PORCH.r#type()), "type");
    assert_eq!(id(&PORCH.self_()), "self");
    // A handle and a list have these already: the service is next to them.
    assert_eq!(id(&PORCH.id_()), "id");
    assert_eq!(id(&PORCH.new_()), "new");
    assert_eq!(id(&PORCH.len_()), "len");
    assert_eq!(id(&PORCH.first_()), "first");
    assert_eq!(id(&PORCH.into_target_()), "into_target");
    assert_eq!(id(&PORCH.clear_()), "clear_");
    assert_eq!(id(&PORCH.clear__2()), "clear");
    // A handle makes conditions, and those keep their names: the service of that name is
    // next to them. `open` is a condition of covers only, so a light has the service.
    assert_eq!(id(&PORCH.is_()), "is");
    assert_eq!(id(&PORCH.on_()), "on");
    assert_eq!(id(&PORCH.open()), "open");
    assert_eq!(
        PORCH
            .is(crabode_runtime::state::LightState::is_on)
            .to_string(),
        "is(light.porch, ..)"
    );
    assert_eq!(PORCH.on().to_string(), "on(light.porch)");
    // A list makes no conditions, and has the services under the same names as a handle.
    assert_eq!(id(&[PORCH, PORCH].on_()), "on");
    assert_eq!(id(&[PORCH].is_()), "is");
    assert_eq!(PORCH.id(), EntityId::new("light.porch"));
    let mut lights = vec![PORCH];
    assert_eq!(lights.len(), 1);
    assert_eq!(id(&lights.clone().len_()), "len");
    lights.clear();
    assert_eq!(lights, [] as [Light; 0]);

    // Required fields are arguments, in a list of handles too.
    let call = [PORCH, PORCH]
        .set_level(services::light::SetLevelLevel2::Low, [HEATER], "self")
        .set_level("field")
        .transition(0.5);
    assert_eq!(
        ServiceCall::of(&call).to_command(),
        json!({
            "domain": "light",
            "service": "set_level",
            "service_data": {
                "level": "low",
                "others": ["switch.heater"],
                "self": "self",
                "set_level": "field",
                "transition": 0.5,
            },
            // Named twice, aimed at once.
            "target": {"entity_id": ["light.porch"]},
        })
    );

    // A sensor of any type, and another domain with a service of the same name.
    assert_eq!(
        data(&Sensor::<f64>::new("sensor.attic").calibrate(-0.5)),
        json!({"offset": -0.5})
    );
    assert_eq!(
        id(&[Sensor::<String>::new("sensor.mode")].calibrate(1.0)),
        "calibrate"
    );
    assert_eq!(<services::switch::TurnOn as Service>::DOMAIN, "switch");
    assert_eq!(id(&HEATER.turn_on()), "turn_on");
    // Aimed at another domain, at two, or at nothing: a type, and no method.
    let _ = services::light::OfSwitches::new(HEATER);
    let _ = services::light::OfBoth::new(PORCH);
    let _ = services::light::Reload::new();
}

#[test]
fn every_domain_has_a_handle_type_of_its_own() {
    use entities::camera::Camera;
    use entities::siren::Siren;

    // Read as text, and of one domain: an id of another does not make one.
    let camera: Camera = entities::camera::PORCH;
    assert_eq!(camera.id().as_str(), "camera.porch");
    assert!(Camera::from_id(PORCH.id()).is_err());
    // A domain that only a service names has the type, and no entity yet.
    assert_eq!(entities::siren::ALL, []);
    let siren = Siren::new("siren.attic");
    assert_eq!(Siren::DOMAIN, "siren");

    // The services of the domain are methods of its handles and of lists of them.
    assert_eq!(
        ServiceCall::of(&camera.snapshot("porch.jpg")).to_command(),
        json!({
            "domain": "camera",
            "service": "snapshot",
            "service_data": {"filename": "porch.jpg"},
            "target": {"entity_id": ["camera.porch"]},
        })
    );
    assert_eq!(
        ServiceCall::of(&[siren, siren].sound()).to_command(),
        json!({
            "domain": "siren",
            "service": "sound",
            "target": {"entity_id": ["siren.attic"]},
        })
    );
    assert_eq!(
        ServiceCall::of(&entities::camera::ALL.snapshot("all.jpg")).to_command()["target"],
        json!({"entity_id": ["camera.lost", "camera.porch"]})
    );

    // A service for cameras takes cameras, and one for cameras, lights and sirens takes those:
    // `aim::Cameras::new(siren)` does not compile, and neither does a generic handle.
    let _ = aim::Cameras::new(camera);
    let _ = aim::Cameras::new(siren.id());
    let _ = aim::CamerasAndLights::new(siren);
    let _ = aim::CamerasAndLights::new([camera]);
    let generic = GenericEntity::new("camera.porch");
    let _ = aim::Cameras::new(generic.id());
    let _ = aim::Anything::new(generic);

    // Two domains whose handle types have one name: each has its trait, and its own service.
    let made = entities::media__player::MediaPlayer::new("media__player.attic");
    let runtime = crabode_runtime::entity::MediaPlayer::new("media_player.attic");
    assert_eq!(
        <services::media__player::Play as Service>::DOMAIN,
        "media__player"
    );
    let _: services::media__player::Play = made.play();
    let _: services::media_player::Play = runtime.play();
}

#[test]
fn services_and_domains_of_one_letter_are_no_type_parameters() {
    // The handle type of the domain `e` would be `E`, which is the entity `e.e` already.
    let e: entities::e::E2 = entities::e::E;
    let t: entities::t::T2 = entities::t::T;
    let v: entities::v::V2 = entities::v::V;
    let _: services::e::E = e.e();
    let _: services::t::T = t.t();
    let _: services::v::V = v.v();
    let _ = services::e::Any::new(t);
    let _ = services::t::Any::new([v]);
    let _ = services::v::Any::new(PORCH);
    // Services called `e`, `t` and `v` where the generated code has type parameters.
    let sensor = Sensor::<f64>::new("sensor.attic");
    let _ = aim::E::new(e);
    let _ = aim::E::new(HEATER);
    let _ = aim::T::new(sensor);
    let _ = aim::V::new([Sensor::<String>::new("sensor.mode")]);
    let _: services::sensor::E = sensor.e();
    let _: services::sensor::T = sensor.t();
    let _: services::sensor::V = [sensor].v();
}

/// An automation that keeps what it acts on in lists.
struct Rooms {
    lights: Vec<Light>,
    cameras: [entities::camera::Camera; 2],
}

impl Rooms {
    fn calls(&self) -> (services::light::Toggle, services::camera::Snapshot) {
        (self.lights.toggle(), self.cameras.snapshot("rooms.jpg"))
    }
}

#[test]
fn methods_of_handles_work_on_lists_behind_a_reference() {
    let rooms = Rooms {
        lights: vec![PORCH, Light::new("light.studio")],
        cameras: [entities::camera::PORCH, entities::camera::LOST],
    };
    let (toggle, snapshot) = rooms.calls();
    assert_eq!(
        toggle.target().map(Target::to_json).map(Value::Object),
        Some(json!({"entity_id": ["light.porch", "light.studio"]}))
    );
    assert_eq!(
        snapshot.target().map(Target::to_json).map(Value::Object),
        Some(json!({"entity_id": ["camera.porch", "camera.lost"]}))
    );
    // Aimed at nothing: the call says so, for whatever sends it to skip.
    let nothing = Rooms {
        lights: Vec::new(),
        cameras: rooms.cameras,
    };
    assert!(ServiceCall::of(&nothing.calls().0).has_empty_target());
    assert!(!ServiceCall::of(&nothing.calls().1).has_empty_target());
}
