use crabode::prelude::*;
use crabode_book_listings::generated::entities::light;

async fn wait(ha: Ha) {
    ha.wait_until(light::PORCH.on()).await;
}
