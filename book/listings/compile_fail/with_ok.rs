use crabode::prelude::*;
use crabode_book_listings::generated::entities::light;
use crabode_book_listings::generated::prelude::*;

// ANCHOR: with_ok
async fn porch_light(ha: Ha) -> AutomationResult {
    ha.call(&light::PORCH.turn_on()).await?;
    Ok(())
}
// ANCHOR_END: with_ok
