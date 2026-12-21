use cedar_agent::data::{load_from_file::load_entities_from_file, memory::MemoryDataStore};
use cedar_agent::policies::{load_from_file::load_policies_from_file, memory::MemoryPolicyStore};
use cedar_agent::schema::{load_from_file::load_schema_from_file, memory::MemorySchemaStore};
use cedar_agent::{self as services, schemas, DataStore, PolicyStore, SchemaStore};
use revolt_rocket_okapi::openapi_get_routes;
use revolt_rocket_okapi::rapidoc::{make_rapidoc, GeneralConfig, HideShowConfig, RapiDocConfig};
use revolt_rocket_okapi::settings::UrlObject;
use revolt_rocket_okapi::swagger_ui::{make_swagger_ui, SwaggerUIConfig};
use rocket::{catchers, Build, Rocket};
use std::error::Error;

mod authn;
mod common;
mod config;
mod errors;
#[cfg(test)]
#[expect(
    clippy::panic_in_result_fn,
    reason = "Tests assert outcomes after fallible setup"
)]
mod http_tests;
mod logger;
mod routes;

use crate::config::Config;

#[rocket::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let config = Config::init()?;
    logger::init(config.log_level.as_deref())
        .map_err(|error| format!("Cannot initialize logging: {error}"))?;
    let application = server(config).await?;
    application.launch().await?;
    Ok(())
}

async fn server(config: Config) -> Result<Rocket<Build>, Box<dyn Error>> {
    let schemas = MemorySchemaStore::new();
    let entities = MemoryDataStore::new();
    let policies = MemoryPolicyStore::new();
    if let Some(path) = &config.schema {
        let schema = load_schema_from_file(path.clone()).await?;
        schemas.update_schema(schema).await?;
    }
    if let Some(path) = &config.data {
        let data = load_entities_from_file(path.clone()).await?;
        entities
            .update_entities(data, schemas.get_cedar_schema().await)
            .await?;
    }
    if let Some(path) = &config.policies {
        let rules = load_policies_from_file(path.clone()).await?;
        policies
            .update_policies(rules.into_inner(), schemas.get_cedar_schema().await)
            .await?;
    }
    let server_config: rocket::figment::Figment = (&config).into();
    Ok(rocket::custom(server_config)
        .attach(common::DefaultContentType)
        .manage(config)
        .manage(Box::new(policies) as Box<dyn PolicyStore>)
        .manage(Box::new(entities) as Box<dyn DataStore>)
        .manage(Box::new(schemas) as Box<dyn SchemaStore>)
        .manage(cedar_policy::Authorizer::new())
        .register(
            "/",
            catchers![
                errors::catchers::handle_500,
                errors::catchers::handle_404,
                errors::catchers::handle_400,
                errors::catchers::handle_401,
            ],
        )
        .mount("/", openapi_get_routes![routes::health,])
        .mount("/health", openapi_get_routes![routes::health,])
        .mount(
            "/v1",
            openapi_get_routes![
                routes::health,
                routes::policies::get_policies,
                routes::policies::get_policy,
                routes::policies::create_policy,
                routes::policies::update_policies,
                routes::policies::update_policy,
                routes::policies::delete_policy,
                routes::data::get_entities,
                routes::data::update_entities,
                routes::data::delete_entities,
                routes::authorization::is_authorized,
                routes::schema::get_schema,
                routes::schema::update_schema,
                routes::schema::delete_schema
            ],
        )
        .mount(
            "/swagger-ui/",
            make_swagger_ui(&SwaggerUIConfig {
                url: "../v1/openapi.json".to_owned(),
                ..Default::default()
            }),
        )
        .mount(
            "/rapidoc/",
            make_rapidoc(&RapiDocConfig {
                general: GeneralConfig {
                    spec_urls: vec![UrlObject::new("General", "../v1/openapi.json")],
                    ..Default::default()
                },
                hide_show: HideShowConfig {
                    allow_spec_url_load: false,
                    allow_spec_file_load: false,
                    ..Default::default()
                },
                ..Default::default()
            }),
        ))
}
