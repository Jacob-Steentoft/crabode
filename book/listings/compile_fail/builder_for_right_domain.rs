use crabode_book_listings::generated::entities::light;
use crabode_book_listings::generated::services::light::TurnOn;

// ANCHOR: builder_for_right_domain
let call = TurnOn::new(light::PORCH);
// ANCHOR_END: builder_for_right_domain
