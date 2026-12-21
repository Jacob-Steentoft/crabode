use crabode::prelude::*;
use crabode_book_listings::generated::entities::sensor;

async fn abilities(ha: Ha) {
    // ANCHOR: sensor_features
    let features = ha.supported_features(sensor::OUTDOOR_TEMPERATURE);
    // ANCHOR_END: sensor_features
}
