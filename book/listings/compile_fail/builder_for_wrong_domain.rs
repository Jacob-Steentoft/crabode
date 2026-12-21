use crabode_book_listings::generated::entities::switch;
use crabode_book_listings::generated::services::light;

// ANCHOR: builder_for_wrong_domain
let call = light::TurnOn::new(switch::COFFEE_MACHINE);
// ANCHOR_END: builder_for_wrong_domain
