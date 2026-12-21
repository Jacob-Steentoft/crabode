use crabode_book_listings::generated::entities::light;
use crabode_book_listings::generated::prelude::*;

// ANCHOR: brightness_percent
let call = light::PORCH.turn_on().brightness_percent(80);
// ANCHOR_END: brightness_percent
