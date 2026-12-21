use crabode::prelude::*;

async fn pause(ha: Ha) {
    // ANCHOR: sleep_seconds
    ha.sleep(90).await;
    // ANCHOR_END: sleep_seconds
}
