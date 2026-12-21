use crabode::prelude::*;
use crabode_book_listings::generated::entities::light;
use crabode_book_listings::generated::prelude::*;

// ANCHOR: question_mark_in_result_fn
async fn porch_light(ha: Ha) -> AutomationResult {
    ha.call(&light::PORCH.turn_on()).await?;
    Ok(())
}
// ANCHOR_END: question_mark_in_result_fn
