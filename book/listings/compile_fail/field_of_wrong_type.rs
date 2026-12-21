use crabode_book_listings::generated::entities::light;
use crabode_book_listings::generated::prelude::*;

// ANCHOR: field_of_wrong_type
let call = light::PORCH.turn_on().brightness_pct("bright");
// ANCHOR_END: field_of_wrong_type
