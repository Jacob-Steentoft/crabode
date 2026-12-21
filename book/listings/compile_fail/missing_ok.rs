use crabode::prelude::*;
use crabode_book_listings::generated::entities::light;
use crabode_book_listings::generated::prelude::*;

// ANCHOR: missing_ok
async fn porch_light(ha: Ha) -> AutomationResult {
    ha.call(&light::PORCH.turn_on()).await?
}
// ANCHOR_END: missing_ok
