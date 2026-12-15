//! The committed output for the hostile home of `tests/generate.rs`, mounted and compiled: keywords,
//! the names of the generator's own modules, of the standard library and of primitive types, digits,
//! collisions, overlong ids and hostile text. Parsing shows that such output is Rust; only compiling
//! shows that every path in it still leads where it should and every constant can be evaluated.

#[path = "fixtures/generated_hostile/mod.rs"]
mod generated;

use generated::{areas, entities, floors, labels};
use ha_runtime::entity::{EntityId, GenericEntity, Light, Sensor, Switch};
use ha_runtime::{AreaId, FloorId, LabelId, StateCache, Timestamp};
use serde_json::json;

const _: Sensor<f64> = entities::sensor::HOSTILE;
const _: Sensor<Timestamp> = entities::sensor::MOMENT;
const _: Sensor<String> = entities::sensor::LINK;
const _: &[EntityId] = areas::porch::sensor::ALL;
const _: &[Light] = areas::self__2::light::ALL;
const _: &[Switch] = areas::_3d_lab::switch::ALL;
const _: &[GenericEntity] = areas::r#type::r#type::ALL;
const _: AreaId = areas::r#type::AREA;
const _: FloorId = floors::_1ST;
const _: LabelId = labels::NIGHT_MODE_2;

#[test]
fn modules_named_like_keywords_and_like_rust_itself_lead_to_their_entities() {
    for (constant, id) in [
        (entities::r#type::TYPE, "type.type"),
        (entities::r#loop::LOOP, "loop.loop"),
        (entities::r#match::MATCH, "match.match"),
        (entities::r#mod::MOD, "mod.mod"),
        (entities::r#gen::GEN, "gen.gen"),
        (entities::self_::SELF, "self.self"),
        (entities::super_::SUPER, "super.super"),
        (entities::crate_::CRATE, "crate.crate"),
        (entities::entities::ENTITIES, "entities.entities"),
        (entities::areas::AREAS, "areas.areas"),
        (entities::core::CORE, "core.core"),
        (entities::std::STD, "std.std"),
        (entities::str::STR, "str.str"),
        (entities::f64::F64, "f64.f64"),
        (entities::string::STRING, "string.string"),
        (entities::ha_runtime::HA_RUNTIME, "ha_runtime.ha_runtime"),
        // `ALL` is the list, so the entity called `all` is `ALL_`; `AREA` and `NAME` are free here.
        (entities::all::ALL_, "all.all"),
        (entities::area::AREA, "area.area"),
        (entities::name::NAME, "name.name"),
        // A leading digit, the id that already had that name, and an id that is only an underscore.
        (entities::_3d_2::_3D, "3d.3d"),
        (entities::_3d::_3D, "_3d._3d"),
        (entities::unnamed::UNNAMED, "_._"),
        // The same constants again, through the area whose id is a keyword.
        (areas::r#type::r#type::TYPE, "type.type"),
        (areas::r#type::self_::SELF, "self.self"),
        (areas::r#type::entities::ENTITIES, "entities.entities"),
        (areas::r#type::core::CORE, "core.core"),
        (areas::r#type::str::STR, "str.str"),
        (areas::r#type::f64::F64, "f64.f64"),
        (areas::r#type::_3d_2::_3D, "3d.3d"),
        // And through areas named like the generator's own modules and like Rust's crates.
        (areas::entities::entities::PORCH, "entities.porch"),
        (areas::areas::areas::PORCH, "areas.porch"),
        (areas::core::core::PORCH, "core.porch"),
        (areas::std::std::PORCH, "std.porch"),
        (areas::str::str::OTHER, "str.other"),
        (areas::porch::str::PORCH, "str.porch"),
    ] {
        assert_eq!(constant.id().as_str(), id);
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
            "sensor.hostile": {"s": "3.5", "a": {}, "c": "01JF0000000000000000000000", "lc": 1797500000.25},
            "type.type": {"s": "odd", "a": {}, "c": "01JF0000000000000000000001", "lc": 1797500000.5},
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
