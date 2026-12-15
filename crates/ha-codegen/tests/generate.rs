//! The generation step: the committed output for the fixture home, names, hostile text and determinism.
//! Every home here is made up.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

use ha_codegen::generate::{
    GENERATED_MARKER, GenerateError, Generated, NoteKind, Options, TYPED_DOMAINS, generate,
};
use ha_codegen::schema::{Area, Entity, EntityId, Floor, Label, SCHEMA_VERSION, StateKind};
use ha_codegen::{RawDump, Snapshot};

fn manifest_dir() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

fn fixture_snapshot() -> Snapshot {
    let raw = RawDump::from_dir(manifest_dir().join("tests/fixtures/raw")).unwrap();
    Snapshot::from_raw(&raw).unwrap().0
}

fn run(snapshot: &Snapshot) -> Generated {
    generate(snapshot, &Options::default()).unwrap()
}

/// A home with nothing in it.
fn empty() -> Snapshot {
    Snapshot {
        schema_version: SCHEMA_VERSION,
        ha_version: "2026.1.0".to_owned(),
        unit_system: BTreeMap::new(),
        floors: BTreeMap::new(),
        areas: BTreeMap::new(),
        labels: BTreeMap::new(),
        entities: BTreeMap::new(),
        services: BTreeMap::new(),
    }
}

fn add_entity(snapshot: &mut Snapshot, id: &str, entity: Entity) {
    snapshot.entities.insert(EntityId::new(id).unwrap(), entity);
}

fn named(name: &str) -> Entity {
    Entity {
        name: Some(name.to_owned()),
        ..Entity::default()
    }
}

fn add_area(snapshot: &mut Snapshot, id: &str, name: &str) {
    let area = Area {
        name: name.to_owned(),
        floor_id: None,
    };
    snapshot.areas.insert(id.to_owned(), area);
}

fn in_area(area_id: &str) -> Entity {
    Entity {
        area_id: Some(area_id.to_owned()),
        ..Entity::default()
    }
}

fn notes(generated: &Generated, kind: NoteKind) -> Vec<&str> {
    generated
        .notes
        .iter()
        .filter(|note| note.kind == kind)
        .map(|note| note.text.as_str())
        .collect()
}

/// Every constant that is made from a string literal, by its path in the file (`porch::NAME`,
/// `light::PORCH`), with the value of the literal: what the compiler would see.
fn literals(source: &str) -> BTreeMap<String, String> {
    fn text(expression: &syn::Expr) -> Option<String> {
        match expression {
            syn::Expr::Lit(syn::ExprLit {
                lit: syn::Lit::Str(text),
                ..
            }) => Some(text.value()),
            syn::Expr::Call(call) => call.args.first().and_then(text),
            _ => None,
        }
    }
    fn walk(items: &[syn::Item], path: &str, found: &mut BTreeMap<String, String>) {
        for item in items {
            match item {
                syn::Item::Mod(module) => {
                    let (_, items) = module.content.as_ref().unwrap();
                    walk(items, &format!("{path}{}::", module.ident), found);
                }
                syn::Item::Const(constant) => {
                    if let Some(text) = text(&constant.expr) {
                        found.insert(format!("{path}{}", constant.ident), text);
                    }
                }
                _ => {}
            }
        }
    }
    let file = syn::parse_file(source).expect("generated code is Rust");
    let mut found = BTreeMap::new();
    walk(&file.items, "", &mut found);
    found
}

/// The lines of a file without their indentation.
fn lines(source: &str) -> Vec<&str> {
    source.lines().map(str::trim).collect()
}

// ---------------------------------------------------------------------------------------------
// The fixture home
// ---------------------------------------------------------------------------------------------

/// Holds the generator to the committed files in `tests/fixtures/<folder>`: they are the product, and
/// the tests that mount them compile exactly these. `UPDATE_GENERATED=1 cargo test -p ha-codegen
/// --test generate` rewrites them for review; any other value, or none, only compares.
fn assert_committed(generated: &Generated, folder: &str) {
    let dir = manifest_dir().join("tests/fixtures").join(folder);
    if std::env::var_os("UPDATE_GENERATED").is_some_and(|value| value == "1") {
        fs::create_dir_all(&dir).unwrap();
        for entry in fs::read_dir(&dir).unwrap() {
            fs::remove_file(entry.unwrap().path()).unwrap();
        }
        for (name, text) in &generated.files {
            fs::write(dir.join(name), text).unwrap();
        }
    }

    let committed: BTreeSet<String> = fs::read_dir(&dir)
        .unwrap_or_else(|_| panic!("{folder} is missing: run with UPDATE_GENERATED=1 to create it"))
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    assert_eq!(
        committed,
        generated.files.keys().cloned().collect::<BTreeSet<_>>()
    );
    for (name, text) in &generated.files {
        let on_disk = fs::read_to_string(dir.join(name)).unwrap();
        assert!(
            on_disk == *text,
            "{folder}/{name} is not what the generator writes now. Run the test with \
             UPDATE_GENERATED=1 and review the difference"
        );
    }
}

#[test]
fn the_fixture_home_generates_the_committed_files() {
    assert_committed(&run(&fixture_snapshot()), "generated");
}

#[test]
fn the_notes_of_the_fixture_home() {
    let generated = run(&fixture_snapshot());
    assert_eq!(
        generated
            .notes
            .iter()
            .map(|note| (note.kind, note.text.as_str()))
            .collect::<Vec<_>>(),
        [
            (
                NoteKind::Renamed,
                "`light.all` is `entities::light::ALL_`: the generator uses `ALL` itself in that \
                 module"
            ),
            (
                NoteKind::Renamed,
                "`sensor.3d_printer_power` is `entities::sensor::_3D_PRINTER_POWER`: a Rust name \
                 cannot start with a digit"
            ),
            (
                NoteKind::Renamed,
                "the area \"box\" is the module `areas::r#box`: the id is a Rust keyword, so it is \
                 written as a raw identifier"
            ),
        ]
    );
}

#[test]
fn the_ids_of_the_fixture_that_look_alike_stay_apart() {
    let generated = run(&fixture_snapshot());
    let entities = literals(&generated.files["entities.rs"]);
    // Upper case is all that happens to an id, so two ids are never one name.
    for (name, id) in [
        ("sensor::CELLAR_HUMIDITY", "sensor.cellar_humidity"),
        ("sensor::CELLAR__HUMIDITY", "sensor.cellar__humidity"),
        ("sensor::STUDIO_CO2", "sensor.studio_co2"),
        ("sensor::STUDIO_CO_2", "sensor.studio_co_2"),
        ("sensor::_3D_PRINTER_POWER", "sensor.3d_printer_power"),
        ("light::ALL_", "light.all"),
        // The same object id in two domains is two modules.
        ("light::PORCH", "light.porch"),
        ("camera::PORCH", "camera.porch"),
    ] {
        assert_eq!(entities.get(name).map(String::as_str), Some(id), "{name}");
    }
    assert!(notes(&generated, NoteKind::Disambiguated).is_empty());
}

#[test]
fn every_entity_of_the_fixture_is_a_constant_with_its_id() {
    let snapshot = fixture_snapshot();
    let generated = run(&snapshot);
    let entities = literals(&generated.files["entities.rs"]);
    let ids: BTreeSet<&str> = entities.values().map(String::as_str).collect();
    assert_eq!(
        ids,
        snapshot.entities.keys().map(EntityId::as_str).collect()
    );
    assert_eq!(entities.len(), snapshot.entities.len());
}

// ---------------------------------------------------------------------------------------------
// Types
// ---------------------------------------------------------------------------------------------

/// The generator has its own copy of the table, so that the library does not need the runtime.
#[test]
fn the_typed_domains_are_the_ones_of_the_runtime() {
    assert_eq!(TYPED_DOMAINS, ha_runtime::entity::TYPED_DOMAINS);
}

#[test]
fn the_domain_decides_the_handle_type() {
    let mut snapshot = empty();
    for (domain, _) in TYPED_DOMAINS {
        add_entity(&mut snapshot, &format!("{domain}.thing"), Entity::default());
    }
    add_entity(&mut snapshot, "acme_heater.attic", Entity::default());
    let generated = run(&snapshot);
    let entities = lines(&generated.files["entities.rs"]);
    for (domain, type_name) in TYPED_DOMAINS {
        let expected = match *domain {
            "sensor" => {
                "pub const THING: Sensor<String> = Sensor::new(\"sensor.thing\");".to_owned()
            }
            _ => format!("pub const THING: {type_name} = {type_name}::new(\"{domain}.thing\");"),
        };
        assert!(entities.contains(&expected.as_str()), "{expected}");
    }
    for line in [
        "use ::ha_runtime::entity::Light;",
        "pub const ALL: &[Light] = &[THING];",
        "pub mod acme_heater {",
        "use ::ha_runtime::entity::GenericEntity;",
        "pub const ATTIC: GenericEntity = GenericEntity::new(\"acme_heater.attic\");",
        "pub const ALL: &[GenericEntity] = &[ATTIC];",
    ] {
        assert!(entities.contains(&line), "{line}");
    }
}

#[test]
fn a_sensor_is_read_as_what_the_snapshot_says_its_state_is() {
    let mut snapshot = empty();
    let sensor = |state_kind, device_class: Option<&str>| Entity {
        state_kind,
        device_class: device_class.map(str::to_owned),
        ..Entity::default()
    };
    for (object_id, entity) in [
        (
            "number",
            sensor(Some(StateKind::Numeric), Some("temperature")),
        ),
        (
            "moment",
            sensor(Some(StateKind::Timestamp), Some("timestamp")),
        ),
        // The runtime reads no dates.
        ("day", sensor(Some(StateKind::Timestamp), Some("date"))),
        ("text", sensor(Some(StateKind::Text), None)),
        ("choice", sensor(Some(StateKind::Text), Some("enum"))),
        // Never seen with a state.
        ("nothing", sensor(None, None)),
    ] {
        add_entity(&mut snapshot, &format!("sensor.{object_id}"), entity);
    }
    let generated = run(&snapshot);
    let entities = lines(&generated.files["entities.rs"]);
    for line in [
        "use ::ha_runtime::Timestamp;",
        "use ::ha_runtime::entity::{EntityId, Sensor};",
        "pub const NUMBER: Sensor<f64> = Sensor::new(\"sensor.number\");",
        "pub const MOMENT: Sensor<Timestamp> = Sensor::new(\"sensor.moment\");",
        "pub const DAY: Sensor<String> = Sensor::new(\"sensor.day\");",
        "pub const TEXT: Sensor<String> = Sensor::new(\"sensor.text\");",
        "pub const CHOICE: Sensor<String> = Sensor::new(\"sensor.choice\");",
        "pub const NOTHING: Sensor<String> = Sensor::new(\"sensor.nothing\");",
    ] {
        assert!(entities.contains(&line), "{line}");
    }
    // Mixed types: the list is of entity ids.
    let all = generated.files["entities.rs"]
        .split_once("pub const ALL: &[EntityId] = &[")
        .expect("the list of sensors is a list of entity ids")
        .1;
    let all: String = all[..all.find("];").unwrap()].split_whitespace().collect();
    assert_eq!(
        all.trim_end_matches(','),
        "CHOICE.id(),DAY.id(),MOMENT.id(),NOTHING.id(),NUMBER.id(),TEXT.id()"
    );

    // Without a timestamp sensor the type is not imported: an unused import would be a warning.
    snapshot
        .entities
        .remove(&EntityId::new("sensor.moment").unwrap());
    let generated = run(&snapshot);
    assert!(!generated.files["entities.rs"].contains("Timestamp;"));
    // And the list stays a list of entity ids, whatever the sensors are.
    snapshot
        .entities
        .retain(|id, _| id.as_str() == "sensor.number");
    let generated = run(&snapshot);
    assert!(
        lines(&generated.files["entities.rs"])
            .contains(&"pub const ALL: &[EntityId] = &[NUMBER.id()];")
    );
}

// ---------------------------------------------------------------------------------------------
// Names
// ---------------------------------------------------------------------------------------------

#[test]
fn names_that_are_not_rust_names_are_changed_and_reported() {
    let mut snapshot = empty();
    add_area(&mut snapshot, "type", "Type room");
    add_area(&mut snapshot, "self", "Self storage");
    add_area(&mut snapshot, "3d_lab", "3D lab");
    add_area(&mut snapshot, "sun room", "Sun room");
    add_area(&mut snapshot, "sun_room", "Sun room (old)");
    add_area(&mut snapshot, "", "Nameless");
    for id in [
        "sensor.3d_printer_power",
        "sensor._3d_printer_power",
        "light.all",
        "light.all_",
        "light.area",
        "light.name",
        "switch.all",
        "type.match",
        "loop.loop",
    ] {
        add_entity(&mut snapshot, id, in_area("type"));
    }
    snapshot.floors.insert(
        "1st".to_owned(),
        Floor {
            name: "First".to_owned(),
            level: Some(1),
        },
    );
    snapshot.floors.insert(
        "Ground Floor".to_owned(),
        Floor {
            name: "Ground".to_owned(),
            level: None,
        },
    );
    snapshot.labels.insert(
        "night-mode".to_owned(),
        Label {
            name: "Night".to_owned(),
        },
    );
    snapshot.labels.insert(
        "night_mode".to_owned(),
        Label {
            name: "Night (old)".to_owned(),
        },
    );

    let generated = run(&snapshot);
    let entities = literals(&generated.files["entities.rs"]);
    assert_eq!(
        entities
            .iter()
            .map(|(name, id)| (name.as_str(), id.as_str()))
            .collect::<Vec<_>>(),
        [
            ("light::ALL_", "light.all_"),
            // `ALL_` belongs to the entity that is really called that.
            ("light::ALL__2", "light.all"),
            // Free: the generator puts `AREA` and `NAME` in the area's module, not next to entities.
            ("light::AREA", "light.area"),
            ("light::NAME", "light.name"),
            ("r#loop::LOOP", "loop.loop"),
            ("r#type::MATCH", "type.match"),
            ("sensor::_3D_PRINTER_POWER", "sensor._3d_printer_power"),
            ("sensor::_3D_PRINTER_POWER_2", "sensor.3d_printer_power"),
            ("switch::ALL_", "switch.all"),
        ]
    );
    let areas = literals(&generated.files["areas.rs"]);
    for (name, value) in [
        ("_3d_lab::AREA", "3d_lab"),
        ("r#type::AREA", "type"),
        ("r#type::NAME", "Type room"),
        ("self_::AREA", "self"),
        ("sun_room::AREA", "sun_room"),
        ("sun_room_2::AREA", "sun room"),
        ("unnamed::AREA", ""),
    ] {
        assert_eq!(areas.get(name).map(String::as_str), Some(value), "{name}");
    }
    // The area's modules lead back to the same constants, through raw identifiers too.
    let area_lines = lines(&generated.files["areas.rs"]);
    for line in [
        "pub use super::super::super::entities::light::ALL__2;",
        "pub use super::super::super::entities::r#type::MATCH;",
        "pub use super::super::super::entities::sensor::_3D_PRINTER_POWER_2;",
        "pub const ALL: &[Light] = &[ALL__2, ALL_, AREA, NAME];",
    ] {
        assert!(area_lines.contains(&line), "{line}");
    }
    assert_eq!(
        literals(&generated.files["floors.rs"])
            .into_iter()
            .collect::<Vec<_>>(),
        [
            ("GROUND_FLOOR".to_owned(), "Ground Floor".to_owned()),
            ("_1ST".to_owned(), "1st".to_owned()),
        ]
    );
    assert_eq!(
        literals(&generated.files["labels.rs"])
            .into_iter()
            .collect::<Vec<_>>(),
        [
            ("NIGHT_MODE".to_owned(), "night_mode".to_owned()),
            ("NIGHT_MODE_2".to_owned(), "night-mode".to_owned()),
        ]
    );

    assert_eq!(
        notes(&generated, NoteKind::Disambiguated),
        [
            "`light.all` is `entities::light::ALL__2`: another id in the same module gives the same \
             name",
            "`sensor.3d_printer_power` is `entities::sensor::_3D_PRINTER_POWER_2`: another id in the \
             same module gives the same name",
            "the area \"sun room\" is the module `areas::sun_room_2`: another id in the same module \
             gives the same name",
            "the label \"night-mode\" is `labels::NIGHT_MODE_2`: another id in the same module gives \
             the same name",
        ]
    );
    assert_eq!(
        notes(&generated, NoteKind::Renamed),
        [
            "the domain `loop` is the module `entities::r#loop`: the id is a Rust keyword, so it is \
             written as a raw identifier",
            "`switch.all` is `entities::switch::ALL_`: the generator uses `ALL` itself in that module",
            "the domain `type` is the module `entities::r#type`: the id is a Rust keyword, so it is \
             written as a raw identifier",
            "the area \"\" is the module `areas::unnamed`: the id is not a Rust name as it is",
            "the area \"3d_lab\" is the module `areas::_3d_lab`: a Rust name cannot start with a digit",
            "the area \"self\" is the module `areas::self_`: the id is a Rust keyword that cannot be \
             a raw identifier",
            "the area \"type\" is the module `areas::r#type`: the id is a Rust keyword, so it is \
             written as a raw identifier",
            "the floor \"1st\" is `floors::_1ST`: a Rust name cannot start with a digit",
            "the floor \"Ground Floor\" is `floors::GROUND_FLOOR`: the id is not a Rust name as it is",
        ]
    );
}

// ---------------------------------------------------------------------------------------------
// Text from Home Assistant
// ---------------------------------------------------------------------------------------------

const HOSTILE: &str = "Porch \"lamp\" */ `x` \\ <b>[1]</b>\r\n/// # 🔥 \u{202e}desrever\u{202c} */";

#[test]
fn a_name_can_hold_anything_without_breaking_the_code() {
    let mut snapshot = empty();
    snapshot.ha_version = "2026.1.0\n#![no_std] */ fn main() {}".to_owned();
    add_area(&mut snapshot, "porch", HOSTILE);
    snapshot.areas.get_mut("porch").unwrap().floor_id = Some("ground".to_owned());
    add_area(&mut snapshot, "a`b\n\"c\"", "*/");
    let floor = Floor {
        name: HOSTILE.to_owned(),
        level: Some(0),
    };
    snapshot.floors.insert("ground".to_owned(), floor);
    let label = Label {
        name: HOSTILE.to_owned(),
    };
    snapshot.labels.insert("\"; panic!(); \"".to_owned(), label);
    add_entity(
        &mut snapshot,
        "light.porch",
        Entity {
            name: Some(HOSTILE.to_owned()),
            area_id: Some("porch".to_owned()),
            device_class: Some("*/ `class`".to_owned()),
            unit_of_measurement: Some("m³/h\n*/".to_owned()),
            hidden: true,
            ..Entity::default()
        },
    );
    add_entity(&mut snapshot, "light.nameless", Entity::default());
    add_entity(&mut snapshot, "light.blank", named(" \n\t"));

    let generated = run(&snapshot);

    // Every file is still Rust, and the literals hold exactly what Home Assistant had.
    let areas = literals(&generated.files["areas.rs"]);
    assert_eq!(areas["porch::AREA"], "porch");
    assert_eq!(areas["porch::NAME"], HOSTILE);
    assert_eq!(areas["a_b__c_::AREA"], "a`b\n\"c\"");
    assert_eq!(areas["a_b__c_::NAME"], "*/");
    assert_eq!(
        literals(&generated.files["labels.rs"])["___PANIC______"],
        "\"; panic!(); \""
    );
    assert_eq!(literals(&generated.files["floors.rs"])["GROUND"], "ground");
    assert_eq!(literals(&generated.files["entities.rs"]).len(), 3);

    // The doc comments: one line each, formatting escaped, the reversing characters gone.
    let name = "Porch \"lamp\" \\*/ \\`x\\` \\\\ \\<b\\>\\[1\\]\\</b\\> /// # 🔥 desrever \\*/";
    let entities = lines(&generated.files["entities.rs"]);
    for line in [
        format!("/// {name} · `light.porch` · area: {name} · \\*/ \\`class\\`, m³/h \\*/ · hidden"),
        "/// `light.nameless`".to_owned(),
        "/// `light.blank`".to_owned(),
    ] {
        assert!(entities.contains(&line.as_str()), "{line}");
    }
    let area_lines = lines(&generated.files["areas.rs"]);
    for line in [
        format!("/// {name} · area `porch` · floor: {name}"),
        "/// \\*/ · area `a'b \"c\"`".to_owned(),
    ] {
        assert!(area_lines.contains(&line.as_str()), "{line}");
    }
    assert!(
        lines(&generated.files["floors.rs"])
            .contains(&format!("/// {name} · floor `ground` · level 0").as_str())
    );

    for (file, text) in &generated.files {
        // Nothing that turns the text around, and no line end but `\n`, anywhere.
        assert!(
            !text.contains(
                |c| matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\r')
            ),
            "{file}"
        );
        // The only block-comment end is the escaped one in doc lines, and no doc comment became a
        // block comment.
        assert!(!text.contains("/**") && !text.contains("/*!"), "{file}");
        for line in text.lines().filter(|line| line.contains("*/")) {
            let line = line.trim();
            assert!(
                line.starts_with("///") || line.starts_with("pub const NAME: &str = "),
                "{file}: {line}"
            );
        }
        syn::parse_file(text).unwrap_or_else(|error| panic!("{file}: {error}"));
    }
    // The version in the header is cut down to what a version is made of.
    assert!(generated.files["mod.rs"].starts_with(
        "// @generated by ha-codegen from a Home Assistant 2026.1.0nostdfnmain snapshot. Do not \
         edit: run ha-codegen generate.\n\n//! "
    ));
}

// ---------------------------------------------------------------------------------------------
// Odd snapshots
// ---------------------------------------------------------------------------------------------

#[test]
fn an_empty_home_is_two_empty_modules() {
    let generated = run(&empty());
    assert_eq!(
        generated.files.keys().collect::<Vec<_>>(),
        ["areas.rs", "entities.rs", "mod.rs"]
    );
    assert!(generated.notes.is_empty());
    for (file, text) in &generated.files {
        let parsed = syn::parse_file(text).unwrap_or_else(|error| panic!("{file}: {error}"));
        assert_eq!(
            parsed.items.len(),
            if file == "mod.rs" { 2 } else { 0 },
            "{file}"
        );
    }
    let mod_file = &generated.files["mod.rs"];
    assert!(mod_file.contains("pub mod areas;") && mod_file.contains("pub mod entities;"));
    assert!(!mod_file.contains("floors") && !mod_file.contains("labels"));
}

#[test]
fn an_entity_in_an_area_the_snapshot_does_not_have_is_only_under_entities() {
    let mut snapshot = empty();
    add_area(&mut snapshot, "porch", "Porch");
    add_entity(&mut snapshot, "light.porch", in_area("porch"));
    add_entity(&mut snapshot, "light.lost", in_area("demolished_wing"));
    let generated = run(&snapshot);

    assert_eq!(
        notes(&generated, NoteKind::UnknownArea),
        [
            "`light.lost` is in the area \"demolished_wing\", which the snapshot does not have: it is \
             generated under `entities` only"
        ]
    );
    let entities = lines(&generated.files["entities.rs"]);
    assert!(entities.contains(&"/// `light.lost`"));
    assert!(entities.contains(&"/// `light.porch` · area: Porch"));
    assert!(entities.contains(&"pub const ALL: &[Light] = &[LOST, PORCH];"));
    let areas = &generated.files["areas.rs"];
    assert!(!areas.contains("LOST") && !areas.contains("demolished"));
    assert!(lines(areas).contains(&"pub const ALL: &[Light] = &[PORCH];"));
}

#[test]
fn an_area_without_entities_still_has_its_id_and_name() {
    let mut snapshot = empty();
    add_area(&mut snapshot, "garden", "Garden");
    let areas = &run(&snapshot).files["areas.rs"];
    assert_eq!(
        literals(areas).into_iter().collect::<Vec<_>>(),
        [
            ("garden::AREA".to_owned(), "garden".to_owned()),
            ("garden::NAME".to_owned(), "Garden".to_owned())
        ]
    );
}

// ---------------------------------------------------------------------------------------------
// Options
// ---------------------------------------------------------------------------------------------

#[test]
fn the_runtime_crate_can_be_named_by_another_path() {
    let snapshot = fixture_snapshot();
    let options = Options {
        runtime_crate: "crate::ha".to_owned(),
    };
    let generated = generate(&snapshot, &options).unwrap();
    for file in ["entities.rs", "areas.rs", "floors.rs", "labels.rs"] {
        let text = &generated.files[file];
        assert!(text.contains("use crate::ha::"), "{file}");
        assert!(!text.contains("ha_runtime"), "{file}");
    }
    assert!(
        lines(&generated.files["entities.rs"])
            .contains(&"use crate::ha::entity::{EntityId, Sensor};")
    );

    for path in [
        "",
        "ha_runtime",
        "self::ha",
        "super::ha",
        "::ha_runtime::<T>",
        "::a b",
        "\"x\"",
        "::ha; fn f() {}",
        // Words the parser lets through and a `use` does not.
        "crate::Self",
        "crate::self",
        "crate::super::ha",
        "crate::crate",
        "::crate::ha",
        "::self",
        "::Self::ha",
        "crate::type",
    ] {
        let options = Options {
            runtime_crate: path.to_owned(),
        };
        let error = generate(&snapshot, &options).unwrap_err();
        assert!(
            matches!(&error, GenerateError::RuntimeCrate { path: refused } if refused == path),
            "{path:?}: {error}"
        );
    }
}

// ---------------------------------------------------------------------------------------------
// Determinism
// ---------------------------------------------------------------------------------------------

#[test]
fn the_same_snapshot_always_gives_the_same_bytes() {
    let snapshot = fixture_snapshot();
    let first = run(&snapshot);
    assert_eq!(run(&snapshot), first);

    // Written to a file and read back, as the command line does it.
    let reread = Snapshot::from_json_str(&snapshot.to_json_string()).unwrap();
    assert_eq!(run(&reread), first);
}

#[test]
fn every_file_is_plain_text_that_says_it_is_generated() {
    let generated = run(&fixture_snapshot());
    for (file, text) in &generated.files {
        assert!(text.starts_with(GENERATED_MARKER), "{file}");
        assert!(text.ends_with('\n') && !text.ends_with("\n\n"), "{file}");
        assert!(!text.contains('\r') && !text.contains('\t'), "{file}");
        assert!(text.lines().all(|line| line == line.trim_end()), "{file}");
        // Nothing that differs from one run to the next: no time, no path of this machine.
        assert!(!text.contains(env!("CARGO_MANIFEST_DIR")), "{file}");
    }
    // Only `mod.rs` names the version, so an update of Home Assistant alone rewrites one small file.
    for (file, text) in &generated.files {
        assert_eq!(text.contains("2026.1.0"), file == "mod.rs", "{file}");
    }
}

// ---------------------------------------------------------------------------------------------
// The hostile home
// ---------------------------------------------------------------------------------------------

/// A home in which every id and every name is trouble: Rust keywords, the names of the generator's
/// own modules, of the standard library and of primitive types, digits, ids that collide, ids that
/// are far too long, and free text of every kind. Its output is committed in
/// `tests/fixtures/generated_hostile` and compiled by `tests/generated_hostile.rs`.
fn hostile_home() -> Snapshot {
    let mut snapshot = empty();
    snapshot.ha_version = "2026.1.0b3 */ \n#![no_std]".to_owned();

    let long = "a".repeat(300);
    for (id, name) in [
        ("type", "Type room"),
        ("Type", "Type room, in capitals"),
        ("self", "Self storage"),
        ("Self", "Self storage, in capitals"),
        ("super", "Supermarket"),
        ("crate", "Crate store"),
        ("mod", "Mod"),
        ("gen", "Generator shed"),
        ("entities", "Entities"),
        ("areas", "Areas"),
        ("floors", "Floors"),
        ("labels", "Labels"),
        ("generated", "Generated"),
        ("core", "Core"),
        ("std", "Std"),
        ("str", "Str"),
        ("ha_runtime", "Runtime"),
        ("3d_lab", "3D lab"),
        ("sun room", "Sun room"),
        ("sun_room", "Sun room (old)"),
        ("", "Nameless"),
        ("_", "Underscore"),
        ("a`b\n\"c\" */", "*/"),
        ("porch", HOSTILE),
        ("empty_name", ""),
        (long.as_str(), "Long"),
        (&format!("{long}b"), "Longer"),
    ] {
        add_area(&mut snapshot, id, name);
    }
    snapshot.areas.get_mut("porch").unwrap().floor_id = Some("Ground Floor".to_owned());
    snapshot.areas.get_mut("type").unwrap().floor_id = Some("1st".to_owned());

    for (id, name, level) in [
        ("1st", "First", Some(1)),
        ("Ground Floor", HOSTILE, Some(0)),
        ("ground_floor", "Ground (old)", None),
        ("self", "Self", Some(i64::MIN)),
        ("ALL", "All", None),
    ] {
        let floor = Floor {
            name: name.to_owned(),
            level,
        };
        snapshot.floors.insert(id.to_owned(), floor);
    }
    for (id, name) in [
        ("night-mode", "Night"),
        ("night_mode", "Night (old)"),
        ("\"; panic!(); \"", HOSTILE),
        ("type", "Type"),
    ] {
        let label = Label {
            name: name.to_owned(),
        };
        snapshot.labels.insert(id.to_owned(), label);
    }

    // Every domain that could be mistaken for something else, each with an entity called the same,
    // and all of them in the area called `type`, next to its `AREA` and `NAME`.
    for word in [
        "type",
        "loop",
        "self",
        "super",
        "crate",
        "mod",
        "gen",
        "match",
        "entities",
        "areas",
        "floors",
        "labels",
        "core",
        "std",
        "alloc",
        "str",
        "f64",
        "bool",
        "string",
        "option",
        "ha_runtime",
        "all",
        "area",
        "name",
        "3d",
        "_3d",
        "_",
    ] {
        add_entity(&mut snapshot, &format!("{word}.{word}"), in_area("type"));
    }
    for (id, area) in [
        ("light.all", "self"),
        ("light.all_", "self"),
        ("light.all__2", "self"),
        ("light.area", "self"),
        ("light.name", "self"),
        ("light.self", "self"),
        ("switch.all", "Self"),
        ("switch.3d", "3d_lab"),
        ("switch._3d", "3d_lab"),
        ("switch._", ""),
        ("switch.__", "_"),
        ("str.other", "str"),
        ("str.porch", "porch"),
        ("core.porch", "core"),
        ("std.porch", "std"),
        ("entities.porch", "entities"),
        ("areas.porch", "areas"),
        ("camera.porch", "a`b\n\"c\" */"),
        ("camera.lost", "demolished wing */"),
    ] {
        add_entity(&mut snapshot, id, in_area(area));
    }
    add_entity(&mut snapshot, &format!("switch.{long}"), in_area(&long));
    add_entity(&mut snapshot, &format!("switch.{long}b"), in_area(&long));

    let sensor = |name: &str, state_kind, device_class: Option<&str>, unit: Option<&str>| Entity {
        name: Some(name.to_owned()),
        area_id: Some("porch".to_owned()),
        device_class: device_class.map(str::to_owned),
        unit_of_measurement: unit.map(str::to_owned),
        state_kind,
        hidden: true,
        ..Entity::default()
    };
    let numeric = Some(StateKind::Numeric);
    for (object_id, entity) in [
        (
            "hostile",
            sensor(HOSTILE, numeric, Some("*/ `class`"), Some("m³/h\n*/")),
        ),
        (
            "moment",
            sensor(
                "\u{202e}",
                Some(StateKind::Timestamp),
                Some("timestamp"),
                None,
            ),
        ),
        (
            "link",
            sensor(
                "[Porch](https://example.invalid) https://example.invalid/a_b",
                None,
                None,
                None,
            ),
        ),
        (
            "html",
            sensor(
                "<script>alert(1)</script> &amp; <!-- -->",
                None,
                None,
                Some("<u>"),
            ),
        ),
        ("heading", sensor("# Heading", None, None, Some("# unit"))),
        (
            "list",
            sensor("1. first\n2. second\n- third", None, None, None),
        ),
        (
            "invisible",
            sensor(
                "zero\u{200b}width\u{feff} soft\u{ad}hyphen\u{0}nul",
                None,
                None,
                None,
            ),
        ),
        (
            "emphasis",
            sensor("*a* _b_ __c__ ~~d~~ `e` ``f`` \\", None, None, None),
        ),
        (
            "quotes",
            sensor("\"'\\\"'\\n{}{{}} #\"raw\"# r#\"x\"#", None, None, None),
        ),
        (
            "comment",
            sensor("// /* /** */ /*! */ //! ///", None, None, None),
        ),
        (
            "doc_end",
            sensor("*/ pub const X: u8 = 1; /*", numeric, None, None),
        ),
        (
            "camel",
            sensor("FooBar foo_bar HomeAssistant::Core", None, None, None),
        ),
        ("endless", sensor(&"word ".repeat(400), None, None, None)),
        ("blank", sensor(" \n\t", None, None, Some(" "))),
        (
            "emoji",
            sensor(
                "🔥👨\u{200d}👩\u{200d}👧 Køkken 日本語 العربية",
                None,
                None,
                None,
            ),
        ),
    ] {
        add_entity(&mut snapshot, &format!("sensor.{object_id}"), entity);
    }
    snapshot
}

#[test]
fn the_hostile_home_generates_the_committed_files() {
    assert_committed(&run(&hostile_home()), "generated_hostile");
}

#[test]
fn the_hostile_home_keeps_every_id_and_every_name_exactly() {
    let snapshot = hostile_home();
    let generated = run(&snapshot);

    let entities = literals(&generated.files["entities.rs"]);
    assert_eq!(entities.len(), snapshot.entities.len());
    assert_eq!(
        entities
            .values()
            .map(String::as_str)
            .collect::<BTreeSet<_>>(),
        snapshot.entities.keys().map(EntityId::as_str).collect()
    );
    let areas = literals(&generated.files["areas.rs"]);
    let ids: BTreeSet<&str> = areas
        .iter()
        .filter(|(name, _)| name.ends_with("::AREA"))
        .map(|(_, id)| id.as_str())
        .collect();
    assert_eq!(ids, snapshot.areas.keys().map(String::as_str).collect());
    let names: BTreeSet<&str> = areas
        .iter()
        .filter(|(name, _)| name.ends_with("::NAME"))
        .map(|(_, name)| name.as_str())
        .collect();
    assert_eq!(
        names,
        snapshot
            .areas
            .values()
            .map(|area| area.name.as_str())
            .collect()
    );
    for (file, ids) in [
        ("floors.rs", snapshot.floors.keys().collect::<BTreeSet<_>>()),
        ("labels.rs", snapshot.labels.keys().collect()),
    ] {
        assert_eq!(
            literals(&generated.files[file])
                .values()
                .collect::<BTreeSet<_>>(),
            ids
        );
    }

    // No name is longer than the generator allows, and every file is one line per doc comment.
    for (file, text) in &generated.files {
        let parsed = syn::parse_file(text).unwrap_or_else(|error| panic!("{file}: {error}"));
        fn longest(items: &[syn::Item]) -> usize {
            items
                .iter()
                .map(|item| match item {
                    syn::Item::Mod(module) => module.ident.to_string().len().max(
                        module
                            .content
                            .as_ref()
                            .map_or(0, |(_, items)| longest(items)),
                    ),
                    syn::Item::Const(constant) => constant.ident.to_string().len(),
                    _ => 0,
                })
                .max()
                .unwrap_or(0)
        }
        assert!(longest(&parsed.items) <= 80, "{file}");
        assert!(
            !text.contains(
                |c| matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\r')
            ),
            "{file}"
        );
        assert!(!text.contains("/**") && !text.contains("/*!"), "{file}");
    }
    assert_eq!(notes(&generated, NoteKind::UnknownArea).len(), 1);
    assert!(notes(&generated, NoteKind::Renamed).iter().any(|note| {
        note.ends_with("the id is longer than 80 characters, so the name is cut off there")
    }));
}
