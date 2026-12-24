//! The HTTP server of Cedar Agent.
use cedar_agent::files::{read_json, read_schema};
use cedar_agent::parsing::THREAD_STACK_SIZE;
use cedar_agent::{schemas, store, Store};
use revolt_rocket_okapi::rapidoc::{
    make_rapidoc, GeneralConfig, HideShowConfig, RapiDocConfig, UiConfig,
};
use revolt_rocket_okapi::settings::{OpenApiSettings, UrlObject};
use revolt_rocket_okapi::swagger_ui::{make_swagger_ui, SwaggerUIConfig};
use revolt_rocket_okapi::{get_openapi_route, openapi_get_routes, openapi_get_routes_spec};
use rocket::error::ErrorKind;
use rocket::figment::Figment;
use rocket::shield::Shield;
use rocket::{Build, Rocket};
use std::error::Error;
use std::fmt::{self, Debug, Display, Formatter};
use std::path::Path;
use std::thread::available_parallelism;
use std::time::Duration;
use tokio::runtime::Runtime;
use tracing::warn;

mod api_doc;
mod authn;
mod body;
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

use crate::config::{blocking_threads, Config};

/// Why the agent ended. Rust prints the error of `main` with `Debug`, which is the plain message
/// here.
struct Failure(Box<dyn Error>);

impl Debug for Failure {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> fmt::Result {
        Display::fmt(&self.0, formatter)
    }
}

impl<E: Into<Box<dyn Error>>> From<E> for Failure {
    fn from(error: E) -> Self {
        Self(error.into())
    }
}

#[cfg(target_env = "musl")]
#[global_allocator]
static ALLOCATOR: mimalloc::MiMalloc = mimalloc::MiMalloc;

fn main() -> Result<(), Failure> {
    let settings = rocket::Config::figment();
    let force: bool = settings.focus("shutdown").extract_inner("force")?;
    let runtime = runtime(&settings)?;
    let result = runtime.block_on(run());
    if force {
        runtime.shutdown_timeout(Duration::from_millis(500));
    }
    Ok(result?)
}

/// The runtime that Rocket would build, on fewer threads that have a stack for deep policies.
fn runtime(settings: &Figment) -> Result<Runtime, Box<dyn Error>> {
    Ok(tokio::runtime::Builder::new_multi_thread()
        .thread_name("rocket-worker-thread")
        .thread_stack_size(THREAD_STACK_SIZE)
        .worker_threads(settings.extract_inner(rocket::Config::WORKERS)?)
        .max_blocking_threads(blocking_threads(settings, available_parallelism()?.get())?)
        .enable_all()
        .build()?)
}

async fn run() -> Result<(), Box<dyn Error>> {
    let (config, ignored) = Config::init()?;
    logger::init(config.log_level)
        .map_err(|error| format!("Cannot initialize logging: {error}"))?;
    for warning in ignored {
        warn!("Ignored an environment variable. {warning}");
    }
    let open = config.authentication.is_none();
    let application = server(config).await?;
    if open {
        warn!(
            "No token is set, so anyone who can reach the agent can read and change its policies \
             and data. Set --authentication or CEDAR_AGENT_AUTHENTICATION."
        );
    }
    application
        .launch()
        .await
        .map_err(|error| describe(&error))?;
    Ok(())
}

/// Rocket leaves the setting that is wrong out of its message.
fn describe(error: &rocket::Error) -> String {
    match error.kind() {
        ErrorKind::Config(cause) => cause.to_string(),
        kind => kind.to_string(),
    }
}

fn cannot_load(path: &Path, error: impl Display) -> String {
    format!("Cannot load {}: {error}", path.display())
}

async fn server(config: Config) -> Result<Rocket<Build>, Box<dyn Error>> {
    let store = Store::new();
    if let Some(path) = &config.schema {
        let schema = read_schema(path).await?;
        store
            .replace_schema(schema)
            .await
            .map_err(|error| cannot_load(path, error))?;
    }
    if let Some(path) = &config.data {
        let data = read_json(path).await?;
        store
            .replace_data(data)
            .await
            .map_err(|error| cannot_load(path, error))?;
    }
    if let Some(path) = &config.policies {
        let policies = read_json(path).await?;
        store
            .replace_policies(policies)
            .await
            .map_err(|error| cannot_load(path, error))?;
    }
    if let Some(path) = &config.links {
        let links = read_json(path).await?;
        store
            .replace_links(links)
            .await
            .map_err(|error| cannot_load(path, error))?;
    }
    let settings = config.server(rocket::Config::figment());
    let (mut routes, mut spec) = openapi_get_routes_spec![
        routes::health,
        routes::policies::get_policies,
        routes::policies::get_policy,
        routes::policies::create_policy,
        routes::policies::update_policies,
        routes::policies::update_policy,
        routes::policies::delete_policy,
        routes::links::get_links,
        routes::links::get_link,
        routes::links::create_link,
        routes::links::replace_links,
        routes::links::delete_link,
        routes::data::get_entities,
        routes::data::update_entities,
        routes::data::patch_entities,
        routes::data::delete_entities,
        routes::data::get_entity,
        routes::data::delete_entity,
        routes::authorization::is_authorized,
        routes::partial::allowed_resources,
        routes::partial::is_authorized_partial,
        routes::schema::get_schema,
        routes::schema::update_schema,
        routes::schema::update_schema_from_text,
        routes::schema::delete_schema
    ];
    api_doc::complete(&mut spec);
    routes.push(get_openapi_route(spec, &OpenApiSettings::new()));
    Ok(rocket::custom(settings)
        .attach(Shield::default().enable(common::ContentSecurityPolicy))
        .attach(common::RealMethod)
        .manage(config)
        .manage(store)
        .register("/", errors::catchers::all())
        .mount("/", openapi_get_routes![routes::health,])
        .mount("/health", openapi_get_routes![routes::health,])
        .mount("/v1", routes)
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
                // The default fonts come from a server of Google.
                ui: UiConfig {
                    load_fonts: false,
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
