use crabode_book_listings::generated::entities::light;
use crabode_book_listings::generated::prelude::*;

// ANCHOR: wrong_service_for_domain
let call = light::PORCH.set_cover_position(30);
// ANCHOR_END: wrong_service_for_domain
