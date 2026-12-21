use crabode::prelude::*;
use crabode_book_listings::generated::entities::light;
use crabode_book_listings::generated::prelude::*;

// ANCHOR: question_mark_in_unit_fn
async fn porch_light(ha: Ha) {
    ha.call(&light::PORCH.turn_on()).await?;
}
// ANCHOR_END: question_mark_in_unit_fn
