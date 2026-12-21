use crabode::prelude::*;

async fn pause(ha: Ha) {
    ha.sleep(Duration::from_secs(90)).await;
}
