//! The code of the crabode book: every listing of the book is code of this crate, compiled and
//! tested here, and included into the pages by anchor.
//!
//! [`generated`] is `crabode-codegen`'s output for the book's fictional house,
//! `book/home/snapshot.json`. Each part of the book has a module of its own.

pub mod generated;

/// The mistakes of Appendix B: each one does not compile, and its twin does.
///
/// ```compile_fail,E0599
#[doc = include_str!("../compile_fail/wrong_service_for_domain.rs")]
/// ```
///
/// ```
#[doc = include_str!("../compile_fail/right_service_for_domain.rs")]
/// ```
///
/// ```compile_fail,E0277
#[doc = include_str!("../compile_fail/builder_for_wrong_domain.rs")]
/// ```
///
/// ```
#[doc = include_str!("../compile_fail/builder_for_right_domain.rs")]
/// ```
///
/// ```compile_fail,E0277
#[doc = include_str!("../compile_fail/field_of_wrong_type.rs")]
/// ```
///
/// ```compile_fail,E0599
#[doc = include_str!("../compile_fail/condition_of_wrong_domain.rs")]
/// ```
///
/// ```
#[doc = include_str!("../compile_fail/condition_of_right_domain.rs")]
/// ```
///
/// ```compile_fail,E0599
#[doc = include_str!("../compile_fail/missing_prelude.rs")]
/// ```
///
/// ```
#[doc = include_str!("../compile_fail/with_prelude.rs")]
/// ```
///
/// ```compile_fail
#[doc = include_str!("../compile_fail/future_not_send.rs")]
/// ```
///
/// ```
#[doc = include_str!("../compile_fail/future_send.rs")]
/// ```
///
/// ```compile_fail,E0277
#[doc = include_str!("../compile_fail/question_mark_in_unit_fn.rs")]
/// ```
///
/// ```
#[doc = include_str!("../compile_fail/question_mark_in_result_fn.rs")]
/// ```
///
/// ```compile_fail,E0308
#[doc = include_str!("../compile_fail/missing_ok.rs")]
/// ```
///
/// ```
#[doc = include_str!("../compile_fail/with_ok.rs")]
/// ```
pub mod compiler_errors {}

mod appendices;
mod concepts;
mod cookbook;
mod from_yaml;
mod getting_started;
mod mqtt;
mod running;
mod testing;
mod tutorial;

/// The mistakes the compiler catches, as the book shows them.
///
/// A field that the service of the house does not have does not compile:
///
/// ```compile_fail,E0599
#[doc = include_str!("../compile_fail/brightness_percent.rs")]
/// ```
///
/// The same call with the field that `light.turn_on` has:
///
/// ```
#[doc = include_str!("../compile_fail/brightness_pct.rs")]
/// ```
///
/// An entity that the house does not have does not compile:
///
/// ```compile_fail,E0425
#[doc = include_str!("../compile_fail/porch_lamp.rs")]
/// ```
///
/// The same line with the porch light that it has:
///
/// ```
#[doc = include_str!("../compile_fail/porch.rs")]
/// ```
///
/// An area has a module for the domains it has entities of, and no other:
///
/// ```compile_fail,E0433
#[doc = include_str!("../compile_fail/hall_has_no_covers.rs")]
/// ```
///
/// The garage has a cover:
///
/// ```
#[doc = include_str!("../compile_fail/garage_has_covers.rs")]
/// ```
///
/// A value of the store has to be serializable:
///
/// ```compile_fail,E0277
#[doc = include_str!("../compile_fail/store_needs_serde.rs")]
/// ```
///
/// A type that is one is kept:
///
/// ```
#[doc = include_str!("../compile_fail/store_takes_serde.rs")]
/// ```
pub mod compile_fail {}

/// The mistakes of chapter 3 that the compiler catches, each next to its compiling twin.
///
/// A sensor reports no features:
///
/// ```compile_fail,E0277
#[doc = include_str!("../compile_fail/sensor_features.rs")]
/// ```
///
/// ```
#[doc = include_str!("../compile_fail/light_features.rs")]
/// ```
///
/// A switch is not compared with a number:
///
/// ```compile_fail,E0599
#[doc = include_str!("../compile_fail/switch_above.rs")]
/// ```
///
/// ```
#[doc = include_str!("../compile_fail/sensor_above.rs")]
/// ```
///
/// A wait is for a condition, not for a handle:
///
/// ```compile_fail,E0308
#[doc = include_str!("../compile_fail/wait_for_a_handle.rs")]
/// ```
///
/// ```
#[doc = include_str!("../compile_fail/wait_for_a_condition.rs")]
/// ```
///
/// A light service is not aimed at a switch:
///
/// ```compile_fail,E0277
#[doc = include_str!("../compile_fail/switch_turn_on_light.rs")]
/// ```
///
/// ```
#[doc = include_str!("../compile_fail/light_turn_on_light.rs")]
/// ```
///
/// A sleep takes a duration, not a number:
///
/// ```compile_fail,E0308
#[doc = include_str!("../compile_fail/sleep_seconds.rs")]
/// ```
///
/// ```
#[doc = include_str!("../compile_fail/sleep_duration.rs")]
/// ```
pub mod concepts_compile_fail {}
