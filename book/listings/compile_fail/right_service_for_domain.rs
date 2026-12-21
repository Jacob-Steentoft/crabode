use crabode_book_listings::generated::entities::cover;
use crabode_book_listings::generated::prelude::*;

// ANCHOR: right_service_for_domain
let call = cover::LIVING_ROOM_BLINDS.set_cover_position(30);
// ANCHOR_END: right_service_for_domain
