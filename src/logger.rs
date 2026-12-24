use std::error::Error;

use tracing::level_filters::LevelFilter;
use tracing_subscriber::filter::Targets;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;

/// Sends our log lines and those of Rocket to stderr.
///
/// Rocket logs through the `log` crate and sets up its own output on stdout only if nobody was
/// first, so call this before anything of Rocket runs.
pub(crate) fn init(level: Option<LevelFilter>) -> Result<(), Box<dyn Error + Send + Sync>> {
    let level = level.unwrap_or(LevelFilter::INFO);
    // Rocket's own lines stop at `info`. Below it they describe Rocket, not the agent.
    let levels = Targets::new()
        .with_default(level)
        .with_target("rocket", level.min(LevelFilter::INFO));
    let lines = tracing_subscriber::fmt::layer()
        .with_writer(std::io::stderr)
        // The message about a failed write goes to stderr too, and panics if that is closed.
        .log_internal_errors(false);
    tracing_subscriber::registry()
        .with(levels)
        .with(lines)
        .try_init()?;
    Ok(())
}
