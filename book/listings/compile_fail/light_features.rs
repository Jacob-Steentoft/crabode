use crabode::prelude::*;
use crabode_book_listings::generated::entities::light;

async fn abilities(ha: Ha) {
    let features = ha.supported_features(light::PORCH);
}
