use revolt_rocket_okapi::openapi;
use rocket::get;

pub mod authorization;
pub mod data;
pub mod policies;
pub mod schema;

#[openapi]
#[get("/")]
pub fn health() -> &'static str {
    "ok"
}
