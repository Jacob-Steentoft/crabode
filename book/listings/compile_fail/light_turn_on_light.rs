use crabode_book_listings::generated::entities::light;
use crabode_book_listings::generated::services;

let call = services::light::TurnOn::new(light::PORCH);
