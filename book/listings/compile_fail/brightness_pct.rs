use crabode_book_listings::generated::entities::light;
use crabode_book_listings::generated::prelude::*;

// ANCHOR: brightness_pct
let call = light::PORCH.turn_on().brightness_pct(80);
// ANCHOR_END: brightness_pct
