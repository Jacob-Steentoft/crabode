use std::rc::Rc;

use crabode::prelude::*;

// ANCHOR: future_not_send
async fn porch_light(ha: Ha) -> AutomationResult {
    let count = Rc::new(0);
    ha.sleep(Duration::from_secs(1)).await;
    tracing::info!(count = *count, "slept");
    Ok(())
}

let runtime = Runtime::builder().automation("porch_light", porch_light);
// ANCHOR_END: future_not_send
