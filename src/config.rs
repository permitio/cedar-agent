use std::error::Error;
use std::path::PathBuf;

use clap::Parser;
use rocket::figment::Figment;
use serde::Deserialize;

#[derive(Default, Parser, Deserialize)]
#[command(author, version, about, long_about = None)]
pub struct Config {
    #[arg(short, long)]
    pub authentication: Option<String>,
    #[arg(long)]
    pub addr: Option<String>,
    #[arg(short, long)]
    pub port: Option<u16>,
    #[arg(short, long)]
    pub log_level: Option<String>,
    #[arg(short, long)]
    pub data: Option<PathBuf>,
    #[arg(long)]
    pub policies: Option<PathBuf>,
    #[arg(short, long)]
    pub schema: Option<PathBuf>,
}

impl From<&Config> for Figment {
    fn from(config: &Config) -> Self {
        let mut server = rocket::Config::figment().merge(("port", config.port.unwrap_or(8180)));
        if let Some(addr) = &config.addr {
            server = server.merge(("address", addr));
        }
        server
    }
}

impl Config {
    fn with_defaults(self, defaults: Self) -> Self {
        Self {
            authentication: self.authentication.or(defaults.authentication),
            addr: self.addr.or(defaults.addr),
            port: self.port.or(defaults.port),
            log_level: self.log_level.or(defaults.log_level),
            data: self.data.or(defaults.data),
            policies: self.policies.or(defaults.policies),
            schema: self.schema.or(defaults.schema),
        }
    }

    pub fn init() -> Result<Self, Box<dyn Error>> {
        let command = Self::parse();
        let prefixed = envy::prefixed("CEDAR_AGENT_").from_env()?;
        let legacy = envy::from_env()?;
        let config = command.with_defaults(prefixed).with_defaults(legacy);
        if config
            .authentication
            .as_ref()
            .is_some_and(|token| token.trim().is_empty())
        {
            return Err("Authentication must be nonempty when configured".into());
        }
        Ok(config)
    }
}
