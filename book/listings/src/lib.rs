//! The code of the crabode book: every listing of the book is code of this crate, compiled and
//! tested here, and included into the pages by anchor.
//!
//! [`generated`] is `crabode-codegen`'s output for the book's fictional house,
//! `book/home/snapshot.json`. Each part of the book has a module of its own.

pub mod generated;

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
pub mod compile_fail {}
