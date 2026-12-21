use crabode::prelude::*;

// ANCHOR: future_send
async fn porch_light(ha: Ha) -> AutomationResult {
    let count = 0;
    ha.sleep(Duration::from_secs(1)).await;
    tracing::info!(count, "slept");
    Ok(())
}

let runtime = Runtime::builder().automation("porch_light", porch_light);
// ANCHOR_END: future_send
