//! The generation step: the committed output for the fixture home, names, hostile text and determinism.
//! Every home here is made up.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::needless_pass_by_value
)]

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

use crabode_codegen::generate::{
    GENERATED_MARKER, GenerateError, Generated, NoteKind, Options, TYPED_DOMAINS, generate,
};
use crabode_codegen::schema::{
    Area, Entity, EntityId, Field, Floor, Label, ResponseKind, SCHEMA_VERSION, Selector, Service,
    StateKind,
};
use crabode_codegen::{RawDump, Snapshot};
use serde_json::{Value, json};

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

/// An optional field with a selector.
fn field(kind: &str, config: Value) -> Field {
    Field {
        section: None,
        name: None,
        description: None,
        required: false,
        advanced: false,
        default: None,
        selector: Some(Selector {
            kind: kind.to_owned(),
            config,
        }),
        filter: None,
    }
}

fn required(field: Field) -> Field {
    Field {
        required: true,
        ..field
    }
}

fn text() -> Field {
    field("text", json!({"multiline": false, "multiple": false}))
}

fn select(options: Value) -> Field {
    field(
        "select",
        json!({"options": options, "multiple": false, "custom_value": false, "sort": false}),
    )
}

fn service(target: Option<Value>, fields: Vec<(&str, Field)>) -> Service {
    Service {
        name: None,
        description: None,
        target,
        response: ResponseKind::None,
        fields: fields
            .into_iter()
            .map(|(key, field)| (key.to_owned(), field))
            .collect(),
    }
}

fn add_service(snapshot: &mut Snapshot, domain: &str, id: &str, service: Service) {
    snapshot
        .services
        .entry(domain.to_owned())
        .or_default()
        .insert(id.to_owned(), service);
}

/// The target of a service that is restricted to some domains.
#[allow(clippy::unnecessary_wraps)]
fn aimed_at(domains: &[&str]) -> Option<Value> {
    Some(json!({"entity": [{"domain": domains}]}))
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
/// the tests that mount them compile exactly these. `UPDATE_GENERATED=1 cargo test -p crabode-codegen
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
            (
                NoteKind::UntypedField,
                "the field \"schedule\" of `acme_heater.boost` takes any JSON value: the generator \
                 does not know the selector \"acme_schedule\""
            ),
            (
                NoteKind::Renamed,
                "the field \"type\" of `weather.get_forecasts` is `r#type` in \
                 `services::weather::GetForecasts`: the id is a Rust keyword, so it is written as a \
                 raw identifier"
            ),
        ]
    );
}

#[test]
fn the_services_of_the_fixture_home_are_counted() {
    let snapshot = fixture_snapshot();
    let generated = run(&snapshot);
    assert_eq!(generated.services.services, 13);
    assert_eq!(generated.services.enums, 5);
    // The services that are aimed at exactly their own domain, where that domain has a handle type.
    assert_eq!(generated.services.extension_methods, 9);
    let prelude = &generated.files["prelude.rs"];
    assert_eq!(prelude.matches("\n    fn ").count(), 9);
    for line in [
        "pub trait LightExt: service::AsTarget<Kind = entity::Light> {",
        "impl<__T: service::AsTarget<Kind = entity::Light> + ?Sized> LightExt for __T {}",
        "fn turn_on(&self) -> super::services::light::TurnOn {",
        // A domain with a handle type of its own has its methods like the others.
        "pub trait NotifyExt: service::AsTarget<Kind = super::entities::notify::Notify> {",
    ] {
        assert!(lines(prelude).contains(&line), "{line}");
    }
    // `acme_heater.boost` is aimed at water heaters, which is another domain: no method. It
    // takes the handle type of that domain, and no handle of any domain.
    assert!(!prelude.contains("boost"));
    let services = &generated.files["services.rs"];
    assert!(lines(services).contains(&"impl service::Accepts<entity::WaterHeater> for Boost {}"));
    assert!(!services.contains("GenericEntity"));
}

// ---------------------------------------------------------------------------------------------
// Services
// ---------------------------------------------------------------------------------------------

/// What every generated service type sends: by `domain.service`, the keys its `data` puts into
/// the call, read from the source the way the compiler reads it.
fn keys_sent(source: &str) -> BTreeMap<(String, String), BTreeSet<String>> {
    fn text(expression: &syn::Expr) -> Option<String> {
        match expression {
            syn::Expr::Lit(syn::ExprLit {
                lit: syn::Lit::Str(text),
                ..
            }) => Some(text.value()),
            _ => None,
        }
    }
    fn puts(statements: &[syn::Stmt], keys: &mut BTreeSet<String>) {
        for statement in statements {
            match statement {
                syn::Stmt::Expr(syn::Expr::Call(call), _) => {
                    let syn::Expr::Path(function) = &*call.func else {
                        panic!("a call of something that is not a path");
                    };
                    let name = function.path.segments.last().unwrap().ident.to_string();
                    if name == "put" || name == "put_some" {
                        let key = text(&call.args[1]).expect("the key is a string literal");
                        assert!(keys.insert(key.clone()), "{key:?} is put twice");
                    }
                }
                syn::Stmt::Expr(syn::Expr::If(condition), _) => {
                    puts(&condition.then_branch.stmts, keys);
                }
                _ => {}
            }
        }
    }
    fn walk(items: &[syn::Item], found: &mut BTreeMap<(String, String), BTreeSet<String>>) {
        for item in items {
            match item {
                syn::Item::Mod(module) => walk(&module.content.as_ref().unwrap().1, found),
                syn::Item::Impl(implementation) => {
                    let is_service = implementation
                        .trait_
                        .as_ref()
                        .is_some_and(|(path, _)| path.segments.last().unwrap().ident == "Service");
                    if !is_service {
                        continue;
                    }
                    let (mut domain, mut service) = (None, None);
                    let mut keys = BTreeSet::new();
                    for item in &implementation.items {
                        match item {
                            syn::ImplItem::Const(constant) if constant.ident == "DOMAIN" => {
                                domain = text(&constant.expr);
                            }
                            syn::ImplItem::Const(constant) if constant.ident == "SERVICE" => {
                                service = text(&constant.expr);
                            }
                            syn::ImplItem::Fn(function) if function.sig.ident == "data" => {
                                puts(&function.block.stmts, &mut keys);
                            }
                            _ => {}
                        }
                    }
                    let id = (domain.unwrap(), service.unwrap());
                    assert!(
                        found.insert(id.clone(), keys).is_none(),
                        "{id:?} is there twice"
                    );
                }
                _ => {}
            }
        }
    }
    let file = syn::parse_file(source).expect("generated code is Rust");
    let mut found = BTreeMap::new();
    walk(&file.items, &mut found);
    found
}

/// The guard against a key that was changed on its way: a name can be anything Rust needs it to
/// be, but what is sent to Home Assistant is the key of the field, letter for letter, and every
/// field of every service can be sent.
#[test]
fn every_service_sends_exactly_the_keys_of_its_fields() {
    for snapshot in [fixture_snapshot(), hostile_home()] {
        let generated = run(&snapshot);
        let sent = keys_sent(&generated.files["services.rs"]);
        let mut expected = BTreeMap::new();
        for (domain, services) in &snapshot.services {
            for (id, service) in services {
                let keys: BTreeSet<String> = service.fields.keys().cloned().collect();
                expected.insert((domain.clone(), id.clone()), keys);
            }
        }
        assert!(!expected.is_empty());
        assert_eq!(sent, expected);
    }
}

#[test]
fn the_names_of_hostile_services_are_changed_and_reported() {
    let generated = run(&hostile_home());
    let all: Vec<&str> = generated
        .notes
        .iter()
        .map(|note| note.text.as_str())
        .collect();
    for note in [
        "the service domain \"type\" is the module `services::r#type`: the id is a Rust keyword, so it \
         is written as a raw identifier",
        "the service domain \"Sun Room\" is the module `services::sun_room`: the id is not a Rust name \
         as it is",
        "the service `type.option` is `services::r#type::Option_`: the generated code uses that name \
         itself",
        "the service `type.self` is `services::r#type::Self2`: another id in the same module gives \
         the same name",
        "the service `\"type\".\"turn on\"` is `services::r#type::TurnOn3`: another id in the same \
         module gives the same name",
        "the field \"data\" of `type.new` is `data_` in `services::r#type::New`: a service type has \
         something of that name already",
        "the field \"target\" of `type.new` is `target_` in `services::r#type::New`: a service type \
         has something of that name already",
        "the field \"fn\" of `type.new` is `r#fn` in `services::r#type::New`: the id is a Rust \
         keyword, so it is written as a raw identifier",
        "the field \"rgb-color\" of `type.new` is `rgb_color_2` in `services::r#type::New`: another \
         id in the same module gives the same name",
        "the choices of the field \"level\" of `light.set_level` are \
         `services::light::SetLevelLevel2`: another type in the same module has the plain name",
        "the choice \"ON\" of the field \"odd\" of `zoo.choices` is `ChoicesOdd::On2`: another choice \
         gives the same name",
        "the service `light.clear` as a method is `clear__2` in `prelude::LightExt`: another id in \
         the same module gives the same name",
        "the service `light.len` as a method is `len_` in `prelude::LightExt`: handles and lists of \
         handles have a method of that name already",
        "the service `light.is` as a method is `is_` in `prelude::LightExt`: handles and lists of \
         handles have a method of that name already",
        "the service `light.on` as a method is `on_` in `prelude::LightExt`: handles and lists of \
         handles have a method of that name already",
        "the field \"unknown\" of `zoo.every_kind` takes any JSON value: the generator does not know \
         the selector \"acme_dial\"",
        "the field \"unknown_list\" of `zoo.every_kind` takes any JSON value: the generator has no \
         type for several values of the selector \"color_rgb\"",
        "the field \"constant_of_nothing\" of `zoo.every_kind` takes any JSON value: its constant is \
         not a value a field can have",
    ] {
        assert!(
            all.contains(&note),
            "{note}\nis not in:\n{}",
            all.join("\n")
        );
    }
    // The handle types the generated code makes, and the traits with their methods.
    for note in [
        "the handle type of the domain `e` is `entities::e::E2`: another id in the same module \
         gives the same name",
        "the handle type of the domain `self` is `entities::self_::Self_`: the id is a Rust keyword \
         that cannot be a raw identifier",
        "the handle type of the domain `3d` is `entities::_3d_2::_3d`: a Rust name cannot start \
         with a digit",
        "the trait with the methods of the domain `media__player` is `prelude::MediaPlayerExt2`: \
         another id in the same module gives the same name",
    ] {
        assert!(
            all.contains(&note),
            "{note}\nis not in:\n{}",
            all.join("\n")
        );
    }
    // The selectors that are JSON on purpose are not reported.
    assert_eq!(notes(&generated, NoteKind::UntypedField).len(), 6);
}

#[test]
fn a_domain_that_a_service_is_aimed_at_has_a_handle_type_with_or_without_entities() {
    let mut snapshot = empty();
    add_entity(&mut snapshot, "camera.porch", Entity::default());
    add_service(
        &mut snapshot,
        "acme",
        "ring",
        service(
            Some(json!({"entity": [{"domain": ["siren", "camera", "light", "Not A Domain"]}]})),
            Vec::new(),
        ),
    );
    add_service(
        &mut snapshot,
        "siren",
        "sound",
        service(aimed_at(&["siren"]), Vec::new()),
    );
    let generated = run(&snapshot);

    let entities = lines(&generated.files["entities.rs"]);
    for line in [
        "::crabode::define_handle!(pub Camera, \"camera\", features = CameraFeatures);",
        "pub const ALL: &[Camera] = &[PORCH];",
        // No entity is a siren: the type is there for the service, and the list is empty.
        "pub mod siren {",
        "::crabode::define_handle!(pub Siren, \"siren\", toggles, features = SirenFeatures);",
        "pub const ALL: &[Siren] = &[];",
    ] {
        assert!(entities.contains(&line), "{line}");
    }
    // The runtime has the type for lights, and what is no domain has none.
    assert!(!generated.files["entities.rs"].contains("light"));
    assert!(!generated.files["entities.rs"].contains("Not"));

    let services = lines(&generated.files["services.rs"]);
    for line in [
        "impl service::Accepts<super::super::entities::camera::Camera> for Ring {}",
        "impl service::Accepts<entity::Light> for Ring {}",
        "impl service::Accepts<super::super::entities::siren::Siren> for Ring {}",
        "impl service::Accepts<entity::EntityId> for Ring {}",
        "impl service::Accepts<super::super::entities::siren::Siren> for Sound {}",
    ] {
        assert!(services.contains(&line), "{line}");
    }
    assert_eq!(
        generated.files["services.rs"]
            .matches("impl service::Accepts<")
            .count(),
        6
    );
    // Only handles of made types get methods here: the prelude names nothing of the runtime's
    // entities, and an import it did not use would be a warning.
    let prelude = lines(&generated.files["prelude.rs"]);
    assert!(prelude.contains(&"use ::crabode::service;"));
    assert!(prelude.contains(
        &"pub trait SirenExt: service::AsTarget<Kind = super::entities::siren::Siren> {"
    ));
    assert_eq!(generated.services.extension_methods, 1);
}

/// A handle makes conditions (`light::PORCH.on()`, `cover::GARAGE_DOOR.open()`): methods of the
/// handle type, which would be called instead of a service of the same name.
#[test]
fn a_service_named_like_a_condition_of_its_handles_is_a_method_with_another_name() {
    let mut snapshot = empty();
    for (domain, id) in [
        ("light", "on"),
        ("light", "is"),
        ("light", "open"),
        ("cover", "open"),
        ("cover", "open_cover"),
        ("lock", "open"),
        ("lock", "locked"),
        ("camera", "unavailable"),
        ("camera", "on"),
        ("sensor", "above"),
    ] {
        add_service(
            &mut snapshot,
            domain,
            id,
            service(aimed_at(&[domain]), Vec::new()),
        );
    }
    let generated = run(&snapshot);
    let prelude = lines(&generated.files["prelude.rs"]);
    for line in [
        // What every handle has, in a domain of the runtime and in one with a made type.
        "fn is_(&self) -> super::services::light::Is {",
        "fn unavailable_(&self) -> super::services::camera::Unavailable {",
        // What the handles of the domain have, there and nowhere else.
        "fn on_(&self) -> super::services::light::On {",
        "fn on(&self) -> super::services::camera::On {",
        "fn open_(&self) -> super::services::cover::Open {",
        "fn open_cover(&self) -> super::services::cover::OpenCover {",
        "fn open(&self) -> super::services::light::Open {",
        "fn open(&self) -> super::services::lock::Open {",
        "fn locked_(&self) -> super::services::lock::Locked {",
        "fn above_(&self) -> super::services::sensor::Above {",
    ] {
        assert!(prelude.contains(&line), "{line}");
    }
    assert_eq!(generated.services.extension_methods, 10);
    let renamed: Vec<&str> = notes(&generated, NoteKind::Renamed)
        .into_iter()
        .filter(|note| note.contains("as a method"))
        .collect();
    let because = "handles and lists of handles have a method of that name already";
    assert_eq!(
        renamed,
        [
            format!(
                "the service `camera.unavailable` as a method is `unavailable_` in `prelude::CameraExt`: {because}"
            ),
            format!(
                "the service `cover.open` as a method is `open_` in `prelude::CoverExt`: {because}"
            ),
            format!(
                "the service `light.is` as a method is `is_` in `prelude::LightExt`: {because}"
            ),
            format!(
                "the service `light.on` as a method is `on_` in `prelude::LightExt`: {because}"
            ),
            format!(
                "the service `lock.locked` as a method is `locked_` in `prelude::LockExt`: {because}"
            ),
            format!(
                "the service `sensor.above` as a method is `above_` in `prelude::SensorExt`: {because}"
            ),
        ]
    );
    // The service types keep their names: only the method had something in its way.
    let services = lines(&generated.files["services.rs"]);
    assert!(services.contains(&"pub struct On {"));
    assert!(services.contains(&"pub struct Is {"));
}

#[test]
fn a_number_is_a_float_whatever_its_step() {
    let mut snapshot = empty();
    let number = |config: Value| field("number", config);
    add_service(
        &mut snapshot,
        "timer",
        "change",
        service(
            None,
            vec![
                ("whole", number(json!({"min": 0, "max": 255, "step": 1}))),
                ("fraction", required(number(json!({"step": 0.5})))),
                ("any", number(json!({"step": "any"}))),
                ("bare", number(json!({}))),
                ("forward", field("duration", json!({"enable_second": true}))),
                (
                    "either_way",
                    field("duration", json!({"allow_negative": true})),
                ),
                (
                    "not_negative",
                    field("duration", json!({"allow_negative": false})),
                ),
            ],
        ),
    );
    let generated = run(&snapshot);
    let services = lines(&generated.files["services.rs"]);
    for line in [
        "whole: Option<f64>,",
        "fraction: f64,",
        "pub fn new(fraction: impl Into<f64>) -> Self {",
        "pub fn whole(mut self, value: impl Into<f64>) -> Self {",
        "pub fn any(mut self, value: impl Into<f64>) -> Self {",
        "pub fn bare(mut self, value: impl Into<f64>) -> Self {",
        "self.whole = Some(value.into());",
        // Only a duration that Home Assistant lets be negative has a sign.
        "pub fn forward(mut self, value: ::core::time::Duration) -> Self {",
        "pub fn either_way(mut self, value: service::SignedDuration) -> Self {",
        "pub fn not_negative(mut self, value: ::core::time::Duration) -> Self {",
    ] {
        assert!(services.contains(&line), "{line}");
    }
}

#[test]
fn a_home_without_services_has_no_service_modules() {
    let mut snapshot = empty();
    // A domain without a service is no module.
    snapshot
        .services
        .insert("light".to_owned(), BTreeMap::new());
    let generated = run(&snapshot);
    assert!(!generated.files.contains_key("services.rs"));
    assert!(!generated.files.contains_key("prelude.rs"));
    assert_eq!(generated.services.services, 0);

    // With one service that is no method of a handle, the prelude is there and empty: a
    // `use generated::prelude::*;` does not stop compiling when the last such service goes.
    add_service(
        &mut snapshot,
        "homeassistant",
        "restart",
        service(None, Vec::new()),
    );
    let generated = run(&snapshot);
    let prelude = syn::parse_file(&generated.files["prelude.rs"]).unwrap();
    assert!(prelude.items.is_empty());
    let mod_file = &generated.files["mod.rs"];
    assert!(mod_file.contains("pub mod services;") && mod_file.contains("pub mod prelude;"));
    assert!(lines(&generated.files["services.rs"]).contains(&"use ::crabode::service;"));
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
    assert_eq!(notes(&generated, NoteKind::Disambiguated), [] as [&str; 0]);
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
    assert_eq!(TYPED_DOMAINS, crabode_runtime::entity::TYPED_DOMAINS);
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
    let unwrapped = generated.files["entities.rs"]
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .replace("( ", "(")
        .replace(" )", ")")
        .replace(",)", ")");
    for (domain, type_name) in TYPED_DOMAINS {
        let expected = match *domain {
            "sensor" => {
                "pub const THING: Sensor<String> = Sensor::new(\"sensor.thing\");".to_owned()
            }
            _ => format!("pub const THING: {type_name} = {type_name}::new(\"{domain}.thing\");"),
        };
        assert!(unwrapped.contains(&expected), "{expected}");
    }
    for line in [
        "pub use ::crabode::entity::Light;",
        "pub const ALL: &[Light] = &[THING];",
        // A domain the runtime has no handle type for makes its own, with one line.
        "pub mod acme_heater {",
        "::crabode::define_handle!(pub AcmeHeater, \"acme_heater\");",
        "pub const ATTIC: AcmeHeater = AcmeHeater::new(\"acme_heater.attic\");",
        "pub const ALL: &[AcmeHeater] = &[ATTIC];",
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
        "use ::crabode::Timestamp;",
        "use ::crabode::entity::{EntityId, Sensor};",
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
        "// @generated by crabode-codegen from a Home Assistant 2026.1.0nostdfnmain snapshot. Do not \
         edit by hand; regenerate with `crabode-codegen generate`.\n\n//! "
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
    assert_eq!(generated.notes, [] as [crabode_codegen::generate::Note; 0]);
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
fn the_default_names_the_umbrella_crate_and_the_runtime_can_be_named_directly() {
    let snapshot = fixture_snapshot();
    let by_default = generate(&snapshot, &Options::default()).unwrap();
    assert_eq!(Options::default().runtime_crate, "::crabode");
    let directly = generate(
        &snapshot,
        &Options::default().with_runtime_crate("::crabode_runtime"),
    )
    .unwrap();
    assert!(by_default.files["mod.rs"].contains("This code names the crate `::crabode`."));
    assert!(
        by_default.files["mod.rs"].contains("with the runtime crate set to `::crabode_runtime`")
    );
    let directly_mod = &directly.files["mod.rs"];
    assert!(directly_mod.contains("//! Generated with the runtime crate `::crabode_runtime`.\n"));
    assert!(!directly_mod.contains("This code names the crate"));
    assert!(!directly_mod.contains("with the runtime crate set to"));
    for file in ["entities.rs", "areas.rs", "services.rs", "prelude.rs"] {
        let text = &by_default.files[file];
        assert!(text.contains("use ::crabode::"), "{file}");
        assert!(!text.contains("crabode_runtime"), "{file}");
        let text = &directly.files[file];
        assert!(text.contains("use ::crabode_runtime::"), "{file}");
        assert!(!text.contains("::crabode::"), "{file}");
    }
}

#[test]
fn the_runtime_crate_can_be_named_by_another_path() {
    let snapshot = fixture_snapshot();
    let options = Options::default().with_runtime_crate("crate::ha");
    let generated = generate(&snapshot, &options).unwrap();
    assert!(
        generated.files["mod.rs"].contains("//! Generated with the runtime crate `crate::ha`.\n")
    );
    for file in [
        "entities.rs",
        "areas.rs",
        "floors.rs",
        "labels.rs",
        "services.rs",
        "prelude.rs",
    ] {
        let text = &generated.files[file];
        assert!(text.contains("use crate::ha::"), "{file}");
        assert!(!text.contains("::crabode"), "{file}");
    }
    assert!(
        lines(&generated.files["entities.rs"])
            .contains(&"use crate::ha::entity::{EntityId, Sensor};")
    );

    for path in [
        "",
        "crabode",
        "self::ha",
        "super::ha",
        "::crabode::<T>",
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
        let options = Options::default().with_runtime_crate(path);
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
    "2026.1.0b3 */ \n#![no_std]".clone_into(&mut snapshot.ha_version);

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
        ("crabode_runtime", "Runtime"),
        ("crabode", "Crabode"),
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
        "crabode_runtime",
        "crabode",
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
    hostile_services(&mut snapshot);
    snapshot
}

/// A field of every selector kind the generator has a type for, and of the ones it has none for.
/// With `required`, every one of them is a parameter of `new`.
fn every_kind() -> Vec<(&'static str, Field)> {
    let number = |config: Value| field("number", config);
    vec![
        ("boolean", field("boolean", Value::Null)),
        (
            "whole",
            number(json!({"min": 0.0, "max": 255.0, "step": 1.0, "mode": "slider"})),
        ),
        ("whole_unbounded", number(json!({"step": 5, "mode": "box"}))),
        ("whole_without_step", number(json!({"min": -10, "max": 10}))),
        (
            "fraction",
            number(json!({"min": 0.0, "max": 1.0, "step": 0.05})),
        ),
        (
            "fraction_any_step",
            number(json!({"min": 0, "max": 100, "step": "any"})),
        ),
        (
            "fraction_bound",
            number(json!({"min": 0.5, "max": 10, "step": 1})),
        ),
        (
            "fraction_unbounded",
            number(json!({"unit_of_measurement": "m³/h */"})),
        ),
        ("text", text()),
        ("text_list", field("text", json!({"multiple": true}))),
        ("template", field("template", json!({}))),
        ("icon", field("icon", json!({}))),
        ("theme", field("theme", json!({"include_default": true}))),
        (
            "state",
            field("state", json!({"attribute": "effect", "multiple": false})),
        ),
        ("state_list", field("state", json!({"multiple": true}))),
        ("attribute", field("attribute", json!({}))),
        (
            "config_entry",
            field("config_entry", json!({"integration": "acme_heater"})),
        ),
        ("device", field("device", json!({"multiple": false}))),
        ("device_list", field("device", json!({"multiple": true}))),
        ("conversation_agent", field("conversation_agent", json!({}))),
        ("statistic", field("statistic", json!({"multiple": false}))),
        ("choice", select(json!(["low", "high"]))),
        (
            "choice_list",
            field(
                "select",
                json!({"options": ["low", "high"], "multiple": true}),
            ),
        ),
        (
            "choice_labelled",
            select(json!([
                {"label": "Slow *and* steady", "value": "slow"},
                {"label": "Fast", "value": "fast"},
            ])),
        ),
        (
            "choice_or_custom",
            field(
                "select",
                json!({"options": ["low", "high"], "custom_value": true}),
            ),
        ),
        ("choice_of_none", select(json!([]))),
        ("choice_of_numbers", select(json!([1, 2, 3]))),
        (
            "entity",
            field("entity", json!({"domain": ["sensor"], "multiple": false})),
        ),
        (
            "entity_list",
            field("entity", json!({"domain": "light", "multiple": true})),
        ),
        ("area", field("area", json!({"multiple": false}))),
        ("area_list", field("area", json!({"multiple": true}))),
        ("floor", field("floor", json!({}))),
        ("label", field("label", json!({}))),
        ("label_list", field("label", json!({"multiple": true}))),
        ("target_field", field("target", json!({}))),
        ("color_rgb", field("color_rgb", json!({}))),
        (
            "color_temp",
            field(
                "color_temp",
                json!({"unit": "kelvin", "min": 2000, "max": 6500}),
            ),
        ),
        (
            "color_temp_mired",
            field("color_temp", json!({"min": 153, "max": 500})),
        ),
        (
            "duration",
            field("duration", json!({"enable_second": true})),
        ),
        (
            "duration_signed",
            field(
                "duration",
                json!({"enable_second": true, "allow_negative": true}),
            ),
        ),
        ("time", field("time", json!({}))),
        ("date", field("date", json!({}))),
        ("datetime", field("datetime", json!({}))),
        (
            "constant",
            field("constant", json!({"value": true, "label": "Enabled"})),
        ),
        (
            "constant_text",
            field("constant", json!({"value": "say \"hi\" */"})),
        ),
        ("constant_whole", field("constant", json!({"value": 3}))),
        (
            "constant_fraction",
            field("constant", json!({"value": 1.5})),
        ),
        (
            "constant_of_nothing",
            field("constant", json!({"value": null})),
        ),
        ("object", field("object", json!({"multiple": false}))),
        ("action", field("action", json!({}))),
        ("condition", field("condition", json!({}))),
        ("trigger", field("trigger", json!({}))),
        ("location", field("location", json!({"radius": true}))),
        ("media", field("media", json!({"multiple": true}))),
        (
            "no_selector",
            Field {
                selector: None,
                ..text()
            },
        ),
        ("unknown", field("acme_dial", json!({"notches": 11}))),
        (
            "unknown_list",
            field("color_rgb", json!({"multiple": true})),
        ),
    ]
}

/// Services to go with the hostile home: every selector kind, names that are keywords or that
/// the generated code uses itself, choices that are no names at all, and targets of every shape.
fn hostile_services(snapshot: &mut Snapshot) {
    // Every selector kind, optional and required.
    add_service(snapshot, "zoo", "every_kind", service(None, every_kind()));
    let all_required = every_kind()
        .into_iter()
        .map(|(key, field)| (key, required(field)))
        .collect();
    add_service(
        snapshot,
        "zoo",
        "every_kind_required",
        service(None, all_required),
    );
    add_service(snapshot, "zoo", "nothing", service(None, Vec::new()));
    let mut answering = service(
        None,
        vec![(
            "constant",
            required(field("constant", json!({"value": "always"}))),
        )],
    );
    answering.response = ResponseKind::Required;
    add_service(snapshot, "zoo", "only_a_constant", answering);

    // Choices that are not names, that are the same name, and a great many of them.
    let many: Vec<String> = (0..300).map(|number| format!("option_{number}")).collect();
    add_service(
        snapshot,
        "zoo",
        "choices",
        service(
            None,
            vec![
                (
                    "odd",
                    select(json!([
                        "",
                        "1",
                        "2.5",
                        "on",
                        "On",
                        "ON",
                        "on ",
                        "say \"hi\"",
                        "a`b",
                        "*/",
                        "Self",
                        "self",
                        "None",
                        "none",
                        "fan only",
                        "HEAT_COOL",
                        "darkBlue",
                        "on",
                        "🔥",
                        "\u{202e}desrever",
                    ])),
                ),
                ("many", select(json!(many))),
                (
                    "same_postfix",
                    select(json!(["low_fan", "high_fan", "auto_fan"])),
                ),
                (
                    "same_prefix",
                    select(json!(["mode_eco", "mode_boost", "mode_off"])),
                ),
                ("shouting", select(json!(["HTTP", "MQTT"]))),
                // `ChoicesOdd` is taken by the first field: these get a number.
                ("Odd", select(json!(["a"]))),
                ("o-d-d", select(json!(["b"]))),
            ],
        ),
    );

    // A domain that is a keyword, with services and fields named like everything a service type
    // has already, like the names its code uses, and like keywords.
    let trouble = || {
        vec![
            ("target", required(text())),
            ("self", required(text())),
            ("type", required(text())),
            ("service", required(text())),
            ("entity", required(field("entity", json!({})))),
            ("data", required(field("object", json!({})))),
            ("value", required(text())),
            ("new", field("boolean", json!({}))),
            ("Self", text()),
            ("self_", text()),
            ("fn", text()),
            ("match", text()),
            ("async", text()),
            ("gen", text()),
            ("default", text()),
            ("clone", text()),
            ("into", text()),
            ("eq", text()),
            ("from", text()),
            ("to_owned", text()),
            ("to_x", text()),
            ("from_x", text()),
            ("is_x", field("boolean", json!({}))),
            ("as_x", text()),
            ("into_x", text()),
            ("add", text()),
            ("not", field("constant", json!({"value": true}))),
            ("neg", field("constant", json!({"value": true}))),
            ("3d", text()),
            ("rgb-color", text()),
            ("rgb_color", text()),
            ("", text()),
            ("\"; panic!(); \"", text()),
            ("option", select(json!(["a"]))),
            ("iterator", select(json!(["a"]))),
        ]
    };
    for id in [
        "new",
        "Self",
        "self",
        "type",
        "loop",
        "default",
        "option",
        "string",
        "vec",
        "some",
        "none",
        "into",
        "into_iterator",
        "iterator",
        "service",
        "entity",
        "target",
        "data",
        "3d",
        "",
        "turn on",
        "turn_on",
        "turn__on",
        "mode2",
        "mode_2",
    ] {
        // The first few get every troublesome field, the others one.
        let fields = match id {
            "new" | "Self" | "self" => trouble(),
            _ => vec![("type", text())],
        };
        add_service(snapshot, "type", id, service(Some(json!({})), fields));
    }
    let long = "a".repeat(300);
    add_service(
        snapshot,
        "type",
        &long,
        service(None, vec![(long.as_str(), select(json!([long])))]),
    );
    for domain in [
        "self", "crate", "super", "services", "prelude", "entity", "service", "core", "std", "3d",
        "", "Sun Room",
    ] {
        add_service(snapshot, domain, "reload", service(None, Vec::new()));
    }

    // Hostile text wherever a service has text.
    let mut hostile = Field {
        section: Some(HOSTILE.to_owned()),
        name: Some(HOSTILE.to_owned()),
        description: Some(HOSTILE.to_owned()),
        advanced: true,
        filter: Some(json!({"supported_features": [1]})),
        ..select(json!([{"label": HOSTILE, "value": HOSTILE}, "plain"]))
    };
    let mut described = service(
        Some(json!({"entity": [{"domain": ["light", HOSTILE], "integration": HOSTILE}]})),
        vec![
            ("choice", hostile.clone()),
            (
                "level",
                Field {
                    name: Some("# Heading".to_owned()),
                    description: Some("1. first\n- second <b>".to_owned()),
                    ..field(
                        "number",
                        json!({"min": 0, "max": 5, "step": 1, "unit_of_measurement": HOSTILE}),
                    )
                },
            ),
        ],
    );
    described.name = Some(HOSTILE.to_owned());
    described.description = Some(HOSTILE.to_owned());
    described.response = ResponseKind::Optional;
    hostile.required = true;
    add_service(snapshot, "zoo", "described", described.clone());
    described.fields.insert("choice".to_owned(), hostile);
    add_service(snapshot, "light", "described", described);

    // Targets of every shape.
    for (id, target) in [
        ("anything", json!({})),
        ("lights", json!({"entity": [{"domain": ["light"]}]})),
        (
            "lights_and_switches",
            json!({"entity": [{"domain": ["light", "switch"]}]}),
        ),
        (
            "two_filters",
            json!({"entity": [{"domain": ["light"]}, {"domain": ["climate"], "supported_features": [1]}]}),
        ),
        ("cameras", json!({"entity": [{"domain": ["camera"]}]})),
        (
            "cameras_and_lights",
            json!({"entity": [{"domain": ["camera", "light", "siren"]}]}),
        ),
        ("sensors", json!({"entity": [{"domain": ["sensor"]}]})),
        ("older_shape", json!({"entity": {"domain": "light"}})),
        (
            "of_an_integration",
            json!({"entity": [{"domain": ["light"], "integration": "acme_heater", "supported_features": [4]}]}),
        ),
        (
            "by_integration_only",
            json!({"entity": [{"integration": "acme_heater"}]}),
        ),
        (
            "one_filter_without_domain",
            json!({"entity": [{"domain": ["light"]}, {}]}),
        ),
        (
            "devices_only",
            json!({"device": [{"integration": "acme_heater"}]}),
        ),
        ("not_an_object", json!("everything")),
        ("empty_domain_list", json!({"entity": [{"domain": []}]})),
    ] {
        add_service(snapshot, "aim", id, service(Some(target), Vec::new()));
    }

    // Services with the names that type parameters usually have, where the generated code has
    // type parameters: without a restriction, for sensors of any type, and as methods.
    add_service(snapshot, "aim", "e", service(Some(json!({})), Vec::new()));
    add_service(
        snapshot,
        "aim",
        "t",
        service(aimed_at(&["sensor"]), Vec::new()),
    );
    add_service(
        snapshot,
        "aim",
        "v",
        service(aimed_at(&["sensor"]), Vec::new()),
    );
    for id in ["e", "t", "v"] {
        add_service(
            snapshot,
            "sensor",
            id,
            service(aimed_at(&["sensor"]), Vec::new()),
        );
        // A domain, an entity and a service of one letter: the handle type would be `E`, which
        // is the constant of the entity already.
        add_entity(snapshot, &format!("{id}.{id}"), Entity::default());
        add_service(snapshot, id, id, service(aimed_at(&[id]), Vec::new()));
        add_service(snapshot, id, "any", service(Some(json!({})), Vec::new()));
    }
    // Two domains whose handle types have one name: the runtime's and a made one.
    add_service(
        snapshot,
        "media_player",
        "play",
        service(aimed_at(&["media_player"]), Vec::new()),
    );
    add_service(
        snapshot,
        "media__player",
        "play",
        service(aimed_at(&["media__player"]), Vec::new()),
    );
    // A domain that only a service names (no entity is in it) still has its handle type.
    add_service(
        snapshot,
        "siren",
        "sound",
        service(aimed_at(&["siren"]), Vec::new()),
    );

    // Services that become methods of handles: some with names a handle or a list has already.
    for id in [
        "turn_on",
        "toggle",
        "clear",
        "id",
        "new",
        "len",
        "first",
        "type",
        "self",
        "clear_",
        "into_target",
        "Turn On",
        // The names of conditions: `is` of every handle, `on` of a light. `open` is the
        // condition of a cover, and free on a light.
        "is",
        "on",
        "open",
    ] {
        add_service(
            snapshot,
            "light",
            id,
            service(aimed_at(&["light"]), Vec::new()),
        );
    }
    add_service(
        snapshot,
        "light",
        "set_level",
        service(
            aimed_at(&["light"]),
            vec![
                ("level", required(select(json!(["low", "high"])))),
                ("self", required(text())),
                (
                    "others",
                    required(field("entity", json!({"multiple": true}))),
                ),
                ("set_level", text()),
                (
                    "transition",
                    field("number", json!({"min": 0, "max": 300, "step": "any"})),
                ),
            ],
        ),
    );
    // A struct with the name an enum would have had.
    add_service(
        snapshot,
        "light",
        "set_level_level",
        service(None, Vec::new()),
    );
    // Not methods: aimed at another domain, at two, or at none.
    add_service(
        snapshot,
        "light",
        "of_switches",
        service(aimed_at(&["switch"]), Vec::new()),
    );
    add_service(
        snapshot,
        "light",
        "of_both",
        service(aimed_at(&["light", "switch"]), Vec::new()),
    );
    add_service(snapshot, "light", "reload", service(None, Vec::new()));
    add_service(
        snapshot,
        "sensor",
        "calibrate",
        service(
            aimed_at(&["sensor"]),
            vec![("offset", required(field("number", json!({"step": "any"}))))],
        ),
    );
    add_service(
        snapshot,
        "switch",
        "turn_on",
        service(aimed_at(&["switch"]), Vec::new()),
    );
    // A domain without a handle type in the runtime gets one, and its methods.
    add_service(
        snapshot,
        "camera",
        "snapshot",
        service(aimed_at(&["camera"]), vec![("filename", required(text()))]),
    );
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

#[test]
fn what_an_entity_must_support_becomes_requirements_and_says_so() {
    let mut snapshot = empty();
    let filtered = |filter: Value| Field {
        filter: Some(filter),
        ..text()
    };
    add_service(
        &mut snapshot,
        "valve",
        "nudge",
        service(
            Some(json!({"entity": [{"domain": ["valve"], "supported_features": [4, 3]}]})),
            vec![
                ("speed", filtered(json!({"supported_features": [8]}))),
                (
                    "tone",
                    required(filtered(json!({"attribute": {"tones": ["low", "high"]}}))),
                ),
            ],
        ),
    );
    // A second filter for the same domain without features takes every valve; features that are
    // not numbers cannot be checked.
    add_service(
        &mut snapshot,
        "valve",
        "wiggle",
        service(
            Some(json!({"entity": [
                {"domain": ["valve"], "supported_features": [1]},
                {"domain": ["valve"]},
                {"domain": ["siren"], "supported_features": ["siren.SirenEntityFeature.TONES"]},
            ]})),
            Vec::new(),
        ),
    );
    let generated = run(&snapshot);
    let services = &generated.files["services.rs"];
    let flat: String = services.split_whitespace().collect::<Vec<_>>().join(" ");
    for expected in [
        "fn requirements(&self) -> Vec<service::Requirement> { let mut needs = Vec::from([ \
         service::Requirement::service(\"valve\", &[4, 3]), \
         service::Requirement::field(\"tone\", \"valve\") .attribute(\"tones\", &[\"low\", \"high\"]), ]); \
         if self.speed.is_some() { needs.push(service::Requirement::field(\"speed\", \"valve\").features(8)); } needs }",
        "/// Each entity it names must report `SET_POSITION`, or `OPEN` and `CLOSE`: a call that \
         names one that does not is refused before it is sent.",
        "only for entities that report `STOP`; checked before the call is sent",
        "only for entities that have `tones` `low` or `high`; checked before the call is sent",
        "/// Home Assistant takes only entities that support this: the compiler does not check that.",
    ] {
        assert!(flat.contains(expected), "{expected}\n\nin\n\n{services}");
    }
    assert_eq!(flat.matches("fn requirements").count(), 1, "{services}");
}

#[test]
fn a_filter_that_cannot_be_read_whole_leaves_the_field_unchecked() {
    // The frontend shows a field when an entity has one of the feature bits or an attribute with one
    // of the values; Core checks no field. Reading half of such a filter would refuse entities that
    // the frontend accepts.
    let mut snapshot = empty();
    let filtered = |filter: Value| Field {
        filter: Some(filter),
        ..text()
    };
    add_service(
        &mut snapshot,
        "valve",
        "nudge",
        service(
            aimed_at(&["valve"]),
            vec![
                // Features, and an attribute whose values are numbers.
                (
                    "numbers",
                    filtered(json!({"supported_features": [8], "attribute": {"steps": [1, 2]}})),
                ),
                // An attribute filter that is not an object.
                (
                    "listed",
                    filtered(json!({"supported_features": [8], "attribute": ["tones"]})),
                ),
                // Features that are not numbers, next to an attribute.
                (
                    "named",
                    filtered(
                        json!({"supported_features": ["STOP"], "attribute": {"tones": ["low"]}}),
                    ),
                ),
                // Understood whole: still checked.
                (
                    "whole",
                    filtered(json!({"supported_features": [8], "attribute": {"tones": ["low"]}})),
                ),
            ],
        ),
    );
    let generated = run(&snapshot);
    let services = &generated.files["services.rs"];
    let compact: String = services.split_whitespace().collect();

    assert_eq!(
        compact.matches("Requirement::field(").count(),
        1,
        "{services}"
    );
    assert!(
        compact.contains(
            "service::Requirement::field(\"whole\",\"valve\").features(8).attribute(\"tones\",&[\"low\"])"
        ),
        "{services}"
    );
}

#[test]
fn every_file_starts_with_the_same_header_and_the_command_can_be_named() {
    let snapshot = fixture_snapshot();
    let plain = run(&snapshot);
    let own = generate(
        &snapshot,
        &Options::default().with_regenerate_command("cargo xtask codegen"),
    )
    .unwrap();

    for (generated, command) in [
        (&plain, "crabode-codegen generate"),
        (&own, "cargo xtask codegen"),
    ] {
        let ending = format!(". Do not edit by hand; regenerate with `{command}`.");
        for (name, text) in &generated.files {
            let mut lines = text.lines();
            let first = lines.next().unwrap();
            assert!(first.starts_with(GENERATED_MARKER), "{name}");
            assert!(first.ends_with(&ending), "{name}: {first}");
            assert_eq!(lines.next(), Some(""), "{name}");
            assert_eq!(text.matches("Do not edit").count(), 1, "{name}");
        }
    }
    // Only the command differs.
    for (name, text) in &plain.files {
        assert_eq!(
            own.files[name],
            text.replacen("`crabode-codegen generate`", "`cargo xtask codegen`", 1),
            "{name}"
        );
    }
}

#[test]
fn the_command_of_the_header_is_one_line_of_plain_text() {
    let snapshot = empty();
    for bad in [
        "",
        " ",
        " cargo xtask codegen",
        "cargo xtask codegen\n",
        "cargo xtask codegen\nfn evil() {}",
        "cargo `xtask` gen",
        "cargo\u{202e} xtask",
        "cargo\u{0}xtask",
    ] {
        let options = Options::default().with_regenerate_command(bad);
        assert!(
            matches!(
                generate(&snapshot, &options),
                Err(GenerateError::RegenerateCommand { .. })
            ),
            "{bad:?}"
        );
    }
}

// ---------------------------------------------------------------------------------------------
// The home that the compile tests use

/// A small home for the tests that compile the output (`src/compile_checks.rs`): a porch with a
/// light and a heater, a hall light, a temperature, and a few services with every kind of mistake
/// to make.
fn compile_home() -> Snapshot {
    let mut snapshot = empty();
    add_area(&mut snapshot, "porch", "Porch");
    add_entity(&mut snapshot, "light.porch", in_area("porch"));
    add_entity(&mut snapshot, "light.hall", Entity::default());
    add_entity(&mut snapshot, "switch.heater", in_area("porch"));
    add_entity(
        &mut snapshot,
        "sensor.hall_temperature",
        Entity {
            state_kind: Some(StateKind::Numeric),
            ..Entity::default()
        },
    );
    add_service(
        &mut snapshot,
        "light",
        "turn_on",
        service(
            aimed_at(&["light"]),
            vec![
                (
                    "brightness_pct",
                    field("number", json!({"min": 0, "max": 100})),
                ),
                ("effect", text()),
                ("flash", select(json!(["short", "long"]))),
            ],
        ),
    );
    add_service(
        &mut snapshot,
        "light",
        "set_name",
        service(aimed_at(&["light"]), vec![("name", required(text()))]),
    );
    add_service(
        &mut snapshot,
        "switch",
        "turn_on",
        service(aimed_at(&["switch"]), Vec::new()),
    );
    snapshot
}

#[test]
fn the_compile_home_generates_the_committed_files_for_both_runtime_paths() {
    let snapshot = compile_home();
    assert_committed(&run(&snapshot), "compile/crabode");
    let directly = generate(
        &snapshot,
        &Options::default().with_runtime_crate("::crabode_runtime"),
    )
    .unwrap();
    assert_committed(&directly, "compile/runtime");
}

#[test]
fn every_selector_of_core_has_a_type_or_says_that_it_has_none() {
    // The selectors `homeassistant/helpers/selector.py` of Home Assistant 2026.12 registers. The ones
    // whose value is text are text; the ones with a shape of their own are JSON, without a note.
    let text_kinds = [
        "app",
        "automation_behavior",
        "device_class",
        "file",
        "serial_port",
        "state_class",
        "unit_of_measurement",
    ];
    let json_kinds = ["choose", "numeric_threshold", "qr_code"];
    let mut snapshot = empty();
    let fields = text_kinds
        .iter()
        .chain(&json_kinds)
        .map(|kind| (*kind, field(kind, json!({}))))
        .chain([("from_the_future", field("acme_gizmo", json!({})))])
        .collect();
    add_service(&mut snapshot, "acme", "configure", service(None, fields));
    let generated = run(&snapshot);

    let untyped = notes(&generated, NoteKind::UntypedField);
    assert_eq!(untyped.len(), 1, "{untyped:?}");
    assert!(untyped[0].contains("acme_gizmo"), "{untyped:?}");

    let services = &generated.files["services.rs"];
    let flat: String = services.split_whitespace().collect::<Vec<_>>().join(" ");
    for kind in text_kinds {
        assert!(
            flat.contains(&format!(
                "pub fn {kind}(mut self, value: impl Into<String>)"
            )),
            "{kind}\n{services}"
        );
    }
    for kind in json_kinds {
        assert!(
            flat.contains(&format!(
                "pub fn {kind}(mut self, value: impl Into<service::Value>)"
            )),
            "{kind}\n{services}"
        );
    }
}
