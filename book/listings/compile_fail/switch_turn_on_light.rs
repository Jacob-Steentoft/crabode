use crabode_book_listings::generated::entities::switch;
use crabode_book_listings::generated::services;

// ANCHOR: switch_turn_on_light
let call = services::light::TurnOn::new(switch::COFFEE_MACHINE);
// ANCHOR_END: switch_turn_on_light
