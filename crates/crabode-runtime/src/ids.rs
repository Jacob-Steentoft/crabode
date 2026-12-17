//! The ids of areas, floors and labels: what a service call can be aimed at besides entities.
//!
//! Each is a `&'static str` with a type, so it is `Copy` and can be a constant, usually a
//! generated one:
//!
//! ```
//! use crabode_runtime::{AreaId, FloorId, LabelId};
//!
//! pub const PORCH: AreaId = AreaId::new("porch");
//! pub const STREET_LEVEL: FloorId = FloorId::new("street_level");
//! pub const NIGHT_MODE: LabelId = LabelId::new("night_mode");
//! assert_eq!(PORCH.as_str(), "porch");
//! assert_eq!(STREET_LEVEL.to_string(), "street_level");
//! ```
//!
//! Nothing is checked: Home Assistant makes these ids up from the name, and whether an id
//! exists is something only Home Assistant knows.

use std::fmt;

use serde::{Serialize, Serializer};

macro_rules! id_types {
    ($( $(#[$doc:meta])* $name:ident; )+) => {
        $(
            $(#[$doc])*
            ///
            /// Two ids are equal when their text is equal, and they order like their text.
            #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
            pub struct $name(&'static str);

            impl $name {
                /// An id from a literal. The text is taken as it is.
                #[must_use]
                pub const fn new(id: &'static str) -> Self {
                    Self(id)
                }

                /// The id as Home Assistant writes it.
                #[must_use]
                pub const fn as_str(&self) -> &'static str {
                    self.0
                }
            }

            impl fmt::Display for $name {
                fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                    f.write_str(self.0)
                }
            }

            impl Serialize for $name {
                /// Serializes as the id, a string.
                fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                    serializer.serialize_str(self.0)
                }
            }
        )+
    };
}

id_types! {
    /// The id of an area (a room), such as `porch`.
    AreaId;
    /// The id of a floor, such as `street_level`.
    FloorId;
    /// The id of a label, such as `night_mode`.
    LabelId;
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeSet, HashSet};

    use serde_json::json;

    use super::{AreaId, FloorId, LabelId};

    const PORCH: AreaId = AreaId::new("porch");
    const ATTIC: AreaId = AreaId::new("attic");
    const UPSTAIRS: FloorId = FloorId::new("upstairs");
    const ENERGY: LabelId = LabelId::new("energy");

    #[test]
    fn an_id_is_its_text() {
        assert_eq!(PORCH.as_str(), "porch");
        assert_eq!(PORCH.to_string(), "porch");
        assert_eq!(UPSTAIRS.to_string(), "upstairs");
        assert_eq!(ENERGY.as_str(), "energy");
        // Taken as it is: Home Assistant decides what an id looks like.
        assert_eq!(AreaId::new("Sun room 2").as_str(), "Sun room 2");
    }

    #[test]
    fn ids_serialize_as_strings() {
        assert_eq!(
            serde_json::to_value((PORCH, UPSTAIRS, ENERGY)).unwrap(),
            json!(["porch", "upstairs", "energy"])
        );
    }

    #[test]
    fn ids_compare_order_and_hash_like_their_text() {
        let copy = PORCH;
        assert_eq!(copy, AreaId::new("porch"));
        assert_ne!(PORCH, ATTIC);
        assert!(ATTIC < PORCH);
        let sorted: BTreeSet<AreaId> = [PORCH, ATTIC, PORCH].into();
        assert_eq!(sorted.into_iter().collect::<Vec<_>>(), [ATTIC, PORCH]);
        let hashed: HashSet<AreaId> = [PORCH, ATTIC, AreaId::new("porch")].into();
        assert_eq!(hashed.len(), 2);
    }
}
