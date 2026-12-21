use std::error::Error;

use tracing::level_filters::LevelFilter;

pub(crate) fn init(level: Option<&str>) -> Result<(), Box<dyn Error + Send + Sync>> {
    let level = level.unwrap_or("info").parse::<LevelFilter>()?;
    tracing_subscriber::fmt()
        .with_max_level(level)
        .with_writer(std::io::stderr)
        .try_init()
}
