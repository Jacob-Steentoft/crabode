use crabode::prelude::*;
use crabode_book_listings::generated::entities::light;

async fn wait(ha: Ha) {
    // ANCHOR: wait_for_a_handle
    ha.wait_until(light::PORCH).await;
    // ANCHOR_END: wait_for_a_handle
}
