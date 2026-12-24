use std::collections::BTreeMap;
use std::error::Error;
use std::ffi::OsString;
use std::fmt::Display;
use std::net::IpAddr;
use std::path::PathBuf;

use clap::Parser;
use rocket::data::ByteUnit;
use rocket::figment::{Figment, Provider};
use tracing::level_filters::LevelFilter;

use crate::authn::Token;

const DEFAULT_MAX_BODY_SIZE: ByteUnit = ByteUnit::Mebibyte(32);
const MIN_BLOCKING_THREADS: usize = 32;

#[derive(Default, Parser)]
#[command(author, version, about, long_about = None)]
pub struct Config {
    /// Value of the Authorization header that opens every endpoint. Without it the agent is open.
    #[arg(short, long)]
    pub authentication: Option<Token>,
    /// Second value of the Authorization header, which opens only the endpoints for decisions.
    #[arg(long)]
    pub decision_authentication: Option<Token>,
    /// IP address to listen on. The default is 127.0.0.1.
    #[arg(long)]
    pub addr: Option<IpAddr>,
    /// HTTP port. The default is 8180.
    #[arg(short, long)]
    pub port: Option<u16>,
    /// Log level: off, error, warn, info, debug or trace. The default is info.
    #[arg(short, long, value_parser = parse_log_level)]
    pub log_level: Option<LevelFilter>,
    /// Largest request body, for example 64MiB. The default is 32MiB.
    #[arg(long, value_parser = parse_size)]
    pub max_body_size: Option<ByteUnit>,
    /// Entities to load at the start, a .json file.
    #[arg(short, long)]
    pub data: Option<PathBuf>,
    /// Policies and templates to load at the start, a .json file.
    #[arg(long)]
    pub policies: Option<PathBuf>,
    /// Template links to load at the start, a .json file.
    #[arg(long)]
    pub links: Option<PathBuf>,
    /// Schema to load at the start, a .json or .cedarschema file.
    #[arg(short, long)]
    pub schema: Option<PathBuf>,
}

impl Config {
    /// Merges the settings of the agent over `base`, the settings of Rocket.
    pub fn server(&self, base: Figment) -> Figment {
        let mut server = base
            .merge(("port", self.port.unwrap_or(8180)))
            // Rocket's messages go to our log, which would show the color codes as text.
            .merge(("cli_colors", false));
        if let Some(addr) = &self.addr {
            server = server.merge(("address", addr));
        }
        for limit in ["limits.json", "limits.string"] {
            if let Some(size) = self.max_body_size {
                server = server.merge((limit, size));
            } else if is_rocket_default(&server, limit) {
                server = server.merge((limit, DEFAULT_MAX_BODY_SIZE));
            }
        }
        server
    }

    fn with_defaults(self, defaults: Self) -> Self {
        Self {
            authentication: self.authentication.or(defaults.authentication),
            decision_authentication: self
                .decision_authentication
                .or(defaults.decision_authentication),
            addr: self.addr.or(defaults.addr),
            port: self.port.or(defaults.port),
            log_level: self.log_level.or(defaults.log_level),
            max_body_size: self.max_body_size.or(defaults.max_body_size),
            data: self.data.or(defaults.data),
            policies: self.policies.or(defaults.policies),
            links: self.links.or(defaults.links),
            schema: self.schema.or(defaults.schema),
        }
    }

    /// Reads the command line and the environment.
    ///
    /// Also returns a warning for each variable it ignored. The caller logs them once logging
    /// works. No warning or error holds the value of a variable.
    ///
    /// # Errors
    /// Returns an error if a flag, a prefixed variable or a token is invalid.
    pub fn init() -> Result<(Self, Vec<String>), Box<dyn Error>> {
        Self::resolve(Self::parse(), std::env::vars_os())
    }

    fn resolve(
        command: Self,
        variables: impl IntoIterator<Item = (OsString, OsString)>,
    ) -> Result<(Self, Vec<String>), Box<dyn Error>> {
        let mut environment = BTreeMap::new();
        for (name, value) in variables {
            if let Ok(name) = name.into_string() {
                environment.insert(name, value);
            }
        }
        let mut ignored = Vec::new();
        let prefixed = Variables {
            environment: &environment,
            prefix: "CEDAR_AGENT_",
            on_invalid: OnInvalid::Stop,
        };
        let unprefixed = Variables {
            environment: &environment,
            prefix: "",
            on_invalid: OnInvalid::Ignore,
        };
        let own = Self {
            authentication: prefixed.read("AUTHENTICATION", str::parse)?,
            decision_authentication: prefixed.read("DECISION_AUTHENTICATION", str::parse)?,
            max_body_size: prefixed.read("MAX_BODY_SIZE", parse_size)?,
            links: prefixed.read("LINKS", |value| parse_path(value, &["json"]))?,
            ..Self::from_variables(&prefixed, &mut ignored)?
        };
        let mut config = command
            .with_defaults(own)
            .with_defaults(Self::from_variables(&unprefixed, &mut ignored)?);
        match unprefixed.read("AUTHENTICATION", str::parse) {
            Ok(token) => config.authentication = config.authentication.or(token),
            // Without any token the agent would be open.
            Err(error) if config.authentication.is_none() => return Err(error.into()),
            Err(error) => ignored.push(error),
        }
        config.check_decision_token()?;
        Ok((config, ignored))
    }

    /// Reads the settings that have both a prefixed and an unprefixed variable, but not the token.
    fn from_variables(
        variables: &Variables<'_>,
        ignored: &mut Vec<String>,
    ) -> Result<Self, String> {
        let json = |value: &str| parse_path(value, &["json"]);
        let schema = |value: &str| parse_path(value, &["json", "cedarschema"]);
        Ok(Self {
            addr: variables.read_or_ignore("ADDR", str::parse, ignored)?,
            port: variables.port(ignored)?,
            log_level: variables.read_or_ignore("LOG_LEVEL", parse_log_level, ignored)?,
            data: variables.read_or_ignore("DATA", json, ignored)?,
            policies: variables.read_or_ignore("POLICIES", json, ignored)?,
            schema: variables.read_or_ignore("SCHEMA", schema, ignored)?,
            ..Self::default()
        })
    }

    fn check_decision_token(&self) -> Result<(), &'static str> {
        let Some(decision) = &self.decision_authentication else {
            return Ok(());
        };
        let Some(main) = &self.authentication else {
            return Err(
                "--decision-authentication (CEDAR_AGENT_DECISION_AUTHENTICATION) needs \
                 --authentication (CEDAR_AGENT_AUTHENTICATION), or anyone can use the \
                 endpoints that change policies and data",
            );
        };
        if main == decision {
            return Err(
                "--decision-authentication (CEDAR_AGENT_DECISION_AUTHENTICATION) must differ \
                 from --authentication (CEDAR_AGENT_AUTHENTICATION), or it opens every endpoint",
            );
        }
        Ok(())
    }
}

/// The number of threads for work that takes long, such as reading a large body.
///
/// Each keeps the stack that its deepest policy used, so a few save memory. A request that finds
/// them all at work waits. Decisions use about one for each CPU, so twice as many leave some for
/// changes.
///
/// # Errors
/// Returns an error if Rocket's setting for it is invalid.
pub fn blocking_threads(settings: &Figment, cpus: usize) -> Result<usize, Box<dyn Error>> {
    if is_rocket_default(settings, rocket::Config::MAX_BLOCKING) {
        return Ok(MIN_BLOCKING_THREADS.max(2 * cpus));
    }
    Ok(settings.extract_inner(rocket::Config::MAX_BLOCKING)?)
}

/// Tells whether nobody set `key`, in `ROCKET_LIMITS` or in `Rocket.toml` for example.
fn is_rocket_default(server: &Figment, key: &str) -> bool {
    let default = rocket::Config::default().metadata().name;
    server
        .find_metadata(key)
        .is_none_or(|source| source.name == default)
}

fn parse_path(value: &str, extensions: &[&str]) -> Result<PathBuf, String> {
    let path = PathBuf::from(value);
    for extension in extensions {
        if path.extension().is_some_and(|given| given == *extension) {
            return Ok(path);
        }
    }
    let extensions = extensions.join(" or .");
    Err(format!("expected the path of a .{extensions} file"))
}

/// Takes names only. `LevelFilter` also reads an empty text as `error` and the numbers 0 to 5,
/// which mean something else to other programs.
fn parse_log_level(value: &str) -> Result<LevelFilter, &'static str> {
    const EXPECTED: &str = "expected off, error, warn, info, debug or trace";
    if value.is_empty() || value.parse::<usize>().is_ok() {
        return Err(EXPECTED);
    }
    value.parse().map_err(|_| EXPECTED)
}

fn parse_size(value: &str) -> Result<ByteUnit, String> {
    value
        .parse()
        .map_err(|error| format!("{error}; use a size such as 32MiB"))
}

/// What an invalid value does. Names without our prefix are generic, so their values may be
/// meant for another program in the same environment.
#[derive(Clone, Copy)]
enum OnInvalid {
    Stop,
    Ignore,
}

struct Variables<'a> {
    environment: &'a BTreeMap<String, OsString>,
    prefix: &'static str,
    on_invalid: OnInvalid,
}

impl<'a> Variables<'a> {
    /// Finds a setting in any letter case. Uppercase wins because it sorts first.
    fn find(&self, setting: &str) -> Result<Option<(&'a str, &'a str)>, String> {
        for (name, value) in self.environment {
            let Some(rest) = name.strip_prefix(self.prefix) else {
                continue;
            };
            if rest.eq_ignore_ascii_case(setting) {
                let value = value
                    .to_str()
                    .ok_or_else(|| invalid(name, "the value is not valid UTF-8"))?;
                return Ok(Some((name, value)));
            }
        }
        Ok(None)
    }

    fn read<T, E: Display>(
        &self,
        setting: &str,
        parse: impl Fn(&str) -> Result<T, E>,
    ) -> Result<Option<T>, String> {
        let Some((name, value)) = self.find(setting)? else {
            return Ok(None);
        };
        parse(value).map(Some).map_err(|error| invalid(name, error))
    }

    fn read_or_ignore<T, E: Display>(
        &self,
        setting: &str,
        parse: impl Fn(&str) -> Result<T, E>,
        ignored: &mut Vec<String>,
    ) -> Result<Option<T>, String> {
        match (self.read(setting, parse), self.on_invalid) {
            (Err(error), OnInvalid::Ignore) => {
                ignored.push(error);
                Ok(None)
            }
            (result, OnInvalid::Ignore | OnInvalid::Stop) => result,
        }
    }

    /// Kubernetes sets `<SERVICE>_PORT=tcp://<ip>:<port>` for each Service in the namespace,
    /// so a Service called `cedar-agent` writes to the variable of our own port.
    fn port(&self, ignored: &mut Vec<String>) -> Result<Option<u16>, String> {
        if let Ok(Some((name, value))) = self.find("PORT") {
            if value.starts_with("tcp://") {
                ignored.push(format!(
                    "{name} holds a Kubernetes service address and not a port number"
                ));
                return Ok(None);
            }
        }
        self.read_or_ignore("PORT", str::parse, ignored)
    }
}

fn invalid(name: &str, error: impl Display) -> String {
    format!("Invalid value for {name}: {error}")
}

#[cfg(test)]
#[expect(
    clippy::panic_in_result_fn,
    reason = "Tests assert outcomes after fallible setup"
)]
mod tests {
    use rocket::figment::providers::Serialized;
    use rocket::serde::json::{serde_json::json, Value};

    use super::*;

    fn resolve(
        flags: &[&str],
        variables: &[(&str, &str)],
    ) -> Result<(Config, Vec<String>), Box<dyn Error>> {
        let command = Config::try_parse_from(["cedar-agent"].iter().chain(flags))?;
        let variables = variables
            .iter()
            .map(|(name, value)| (name.into(), value.into()));
        Config::resolve(command, variables)
    }

    fn refusal(flags: &[&str], variables: &[(&str, &str)]) -> Result<String, Box<dyn Error>> {
        match resolve(flags, variables) {
            Ok(_) => Err(format!("{variables:?} was accepted").into()),
            Err(error) => Ok(error.to_string()),
        }
    }

    const SERVICE_LINKS: [(&str, &str); 7] = [
        ("CEDAR_AGENT_PORT", "tcp://10.0.0.1:8180"),
        ("CEDAR_AGENT_PORT_8180_TCP", "tcp://10.0.0.1:8180"),
        ("CEDAR_AGENT_PORT_8180_TCP_ADDR", "10.0.0.1"),
        ("CEDAR_AGENT_PORT_8180_TCP_PORT", "8180"),
        ("CEDAR_AGENT_PORT_8180_TCP_PROTO", "tcp"),
        ("CEDAR_AGENT_SERVICE_HOST", "10.0.0.1"),
        ("CEDAR_AGENT_SERVICE_PORT", "8180"),
    ];

    #[test]
    fn service_links_leave_the_other_settings_in_force() -> Result<(), Box<dyn Error>> {
        let mut variables = SERVICE_LINKS.to_vec();
        variables.push(("CEDAR_AGENT_AUTHENTICATION", "test-only"));
        let (config, ignored) = resolve(&[], &variables)?;
        assert_eq!(config.port, None);
        assert!(config.addr.is_none());
        assert!(config.authentication.is_some());
        assert_eq!(ignored.len(), 1);
        assert!(ignored[0].contains("CEDAR_AGENT_PORT"), "{ignored:?}");
        let (config, _) = resolve(&["--port", "9000"], &variables)?;
        assert_eq!(config.port, Some(9000));
        variables.push(("PORT", "9001"));
        let (config, _) = resolve(&[], &variables)?;
        assert_eq!(config.port, Some(9001));
        Ok(())
    }

    #[test]
    fn an_unprefixed_service_link_is_ignored() -> Result<(), Box<dyn Error>> {
        let (config, ignored) = resolve(&[], &[("PORT", "tcp://10.0.0.1:80")])?;
        assert_eq!(config.port, None);
        assert_eq!(ignored.len(), 1);
        assert!(ignored[0].starts_with("PORT "), "{ignored:?}");
        Ok(())
    }

    #[test]
    fn bad_values_name_their_variable_and_not_the_value() -> Result<(), Box<dyn Error>> {
        let cases = [
            ("CEDAR_AGENT_PORT", "eighty"),
            ("CEDAR_AGENT_PORT", ""),
            ("CEDAR_AGENT_PORT", "65536"),
            ("CEDAR_AGENT_PORT", "udp://10.0.0.1:53"),
            ("CEDAR_AGENT_ADDR", "tcp://10.0.0.1:8180"),
            ("CEDAR_AGENT_ADDR", "localhost"),
            ("CEDAR_AGENT_LOG_LEVEL", "chatty"),
            ("CEDAR_AGENT_LOG_LEVEL", ""),
            ("CEDAR_AGENT_LOG_LEVEL", "4"),
            ("CEDAR_AGENT_DATA", ""),
            ("CEDAR_AGENT_DATA", "/var/lib/data"),
            ("CEDAR_AGENT_POLICIES", "strict"),
            ("CEDAR_AGENT_LINKS", ""),
            ("CEDAR_AGENT_LINKS", "symbolic"),
            ("CEDAR_AGENT_SCHEMA", "public"),
            ("CEDAR_AGENT_AUTHENTICATION", ""),
            ("CEDAR_AGENT_AUTHENTICATION", "  "),
            ("CEDAR_AGENT_AUTHENTICATION", "test-only\n"),
            ("CEDAR_AGENT_MAX_BODY_SIZE", ""),
            ("CEDAR_AGENT_MAX_BODY_SIZE", "plenty"),
            ("CEDAR_AGENT_MAX_BODY_SIZE", "-1"),
            ("AUTHENTICATION", ""),
            ("AUTHENTICATION", "  "),
        ];
        for (name, value) in cases {
            let error = refusal(&["--port", "9000"], &[(name, value)])?;
            assert!(
                error.contains(&format!("for {name}:")),
                "{name}={value}: {error}"
            );
            if !value.trim().is_empty() {
                assert!(!error.contains(value), "{error}");
            }
        }
        Ok(())
    }

    #[test]
    fn a_bad_unprefixed_value_is_ignored_alone() -> Result<(), Box<dyn Error>> {
        let good = [
            ("PORT", "9001"),
            ("ADDR", "127.0.0.2"),
            ("LOG_LEVEL", "debug"),
            ("DATA", "data.json"),
            ("POLICIES", "policies.json"),
            ("SCHEMA", "schema.json"),
            ("AUTHENTICATION", "test-only"),
        ];
        let bad = [
            ("PORT", "eighty"),
            ("PORT", ""),
            ("ADDR", "localhost"),
            ("LOG_LEVEL", "WARNING"),
            ("LOG_LEVEL", ""),
            ("LOG_LEVEL", "0"),
            ("DATA", ""),
            ("DATA", "/var/lib/data"),
            ("POLICIES", "strict"),
            ("SCHEMA", "public"),
        ];
        for (name, value) in bad {
            let mut variables = good.to_vec();
            variables.retain(|(good, _)| *good != name);
            variables.push((name, value));
            let (config, ignored) = resolve(&[], &variables)?;
            assert_eq!(ignored.len(), 1, "{ignored:?}");
            assert!(ignored[0].contains(&format!("for {name}:")), "{ignored:?}");
            assert!(value.is_empty() || !ignored[0].contains(value));
            let in_force = [
                ("PORT", config.port.is_some()),
                ("ADDR", config.addr.is_some()),
                ("LOG_LEVEL", config.log_level.is_some()),
                ("DATA", config.data.is_some()),
                ("POLICIES", config.policies.is_some()),
                ("SCHEMA", config.schema.is_some()),
                ("AUTHENTICATION", config.authentication.is_some()),
            ];
            for (setting, is_set) in in_force {
                assert_eq!(is_set, setting != name, "{setting} with a bad {name}");
            }
        }
        let all = [("PORT", "eighty"), ("SCHEMA", "public")];
        let (config, ignored) = resolve(&["--port", "9000"], &all)?;
        assert_eq!(config.port, Some(9000));
        assert_eq!(ignored.len(), 2);
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn a_bad_unprefixed_token_stops_only_without_another_token() -> Result<(), Box<dyn Error>> {
        use std::os::unix::ffi::OsStringExt;

        let main = "test-only".parse::<Token>()?;
        for bad in [
            OsString::new(),
            "  ".into(),
            OsString::from_vec(b"secret\xff".to_vec()),
        ] {
            let unprefixed = ("AUTHENTICATION".into(), bad.clone());
            let prefixed = ("CEDAR_AGENT_AUTHENTICATION".into(), "test-only".into());
            let flag = Config::try_parse_from(["cedar-agent", "--authentication", "test-only"])?;
            for (command, variables) in [
                (flag, vec![unprefixed.clone()]),
                (Config::default(), vec![unprefixed.clone(), prefixed]),
            ] {
                let (config, ignored) = Config::resolve(command, variables)?;
                assert!(config.authentication.as_ref() == Some(&main));
                assert_eq!(ignored.len(), 1, "{ignored:?}");
                assert!(ignored[0].contains("for AUTHENTICATION:"), "{ignored:?}");
                assert!(!ignored[0].contains("secret"), "{ignored:?}");
            }
            assert!(Config::resolve(Config::default(), [unprefixed.clone()]).is_err());
            let unusable = ("CEDAR_AGENT_AUTHENTICATION".into(), OsString::new());
            assert!(Config::resolve(Config::default(), [unprefixed, unusable]).is_err());
        }
        Ok(())
    }

    #[test]
    fn a_schema_file_may_hold_either_syntax() -> Result<(), Box<dyn Error>> {
        for name in ["SCHEMA", "CEDAR_AGENT_SCHEMA"] {
            for path in ["schema.json", "/etc/agent/schema.cedarschema"] {
                let (config, ignored) = resolve(&[], &[(name, path)])?;
                assert_eq!(config.schema, Some(path.into()));
                assert_eq!(ignored, [""; 0]);
            }
        }
        Ok(())
    }

    #[test]
    fn links_have_a_flag_and_only_a_prefixed_variable() -> Result<(), Box<dyn Error>> {
        let variables = [("CEDAR_AGENT_LINKS", "variable.json"), ("LINKS", "absent")];
        let (config, ignored) = resolve(&[], &variables)?;
        assert_eq!(config.links, Some("variable.json".into()));
        assert_eq!(ignored, [""; 0]);
        let (config, _) = resolve(&["--links", "flag.json"], &variables)?;
        assert_eq!(config.links, Some("flag.json".into()));
        let (config, _) = resolve(&[], &[("LINKS", "links.json")])?;
        assert_eq!(config.links, None);
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn values_that_are_not_text_stop_only_when_they_are_ours() -> Result<(), Box<dyn Error>> {
        use std::os::unix::ffi::OsStringExt;

        let value = OsString::from_vec(b"secret\xff".to_vec());
        for (name, warnings) in [("UNRELATED", 0), ("DATA", 1), ("LOG_LEVEL", 1)] {
            let variable = [(name.into(), value.clone())];
            let (_, ignored) = Config::resolve(Config::default(), variable)?;
            assert_eq!(ignored.len(), warnings, "{ignored:?}");
            assert!(!ignored.concat().contains("secret"), "{ignored:?}");
        }
        for name in [
            "CEDAR_AGENT_DATA",
            "CEDAR_AGENT_AUTHENTICATION",
            "AUTHENTICATION",
        ] {
            let variable = [(name.into(), value.clone())];
            let Err(error) = Config::resolve(Config::default(), variable) else {
                return Err(format!("An unreadable {name} was accepted").into());
            };
            let error = error.to_string();
            assert!(error.contains(name), "{error}");
            assert!(!error.contains("secret"), "{error}");
        }
        Ok(())
    }

    #[test]
    fn a_decision_token_needs_another_main_token() -> Result<(), Box<dyn Error>> {
        let decision = ("CEDAR_AGENT_DECISION_AUTHENTICATION", "decide-only");
        for main in [None, Some(("CEDAR_AGENT_AUTHENTICATION", "decide-only"))] {
            let mut variables = vec![decision];
            variables.extend(main);
            let error = refusal(&[], &variables)?;
            assert!(error.contains("--decision-authentication"), "{error}");
            assert!(!error.contains("decide-only"), "{error}");
        }
        let flag = ["--decision-authentication", "decide-only"];
        assert!(refusal(&flag, &[])?.contains("--decision-authentication"));
        for name in ["CEDAR_AGENT_AUTHENTICATION", "AUTHENTICATION"] {
            let (config, _) = resolve(&[], &[decision, (name, "test-only")])?;
            assert!(config.decision_authentication.is_some());
        }
        let unprefixed = [("DECISION_AUTHENTICATION", "decide-only")];
        assert!(resolve(&[], &unprefixed)?
            .0
            .decision_authentication
            .is_none());
        let (config, _) = resolve(&flag, &[("AUTHENTICATION", "test-only")])?;
        assert!(config.decision_authentication.is_some());
        let empty = [("CEDAR_AGENT_DECISION_AUTHENTICATION", "")];
        let error = refusal(&["--authentication", "test-only"], &empty)?;
        assert!(error.contains("for CEDAR_AGENT_DECISION_AUTHENTICATION:"));
        Ok(())
    }

    fn limits(config: &Config, rocket: Value) -> Result<Vec<String>, Box<dyn Error>> {
        let base = Figment::from(rocket::Config::default()).merge(Serialized::globals(rocket));
        let limits = rocket::Config::try_from(config.server(base))?.limits;
        let mut sizes = Vec::new();
        for name in ["json", "string", "form"] {
            sizes.push(limits.get(name).ok_or(name)?.to_string());
        }
        Ok(sizes)
    }

    #[test]
    fn our_body_limit_wins_over_rocket_and_rocket_over_the_default() -> Result<(), Box<dyn Error>> {
        let default = Config::default();
        let form = "32KiB";
        assert_eq!(limits(&default, json!({}))?, ["32MiB", "32MiB", form]);
        let one = json!({"limits": {"json": "1MiB"}});
        assert_eq!(limits(&default, one.clone())?, ["1MiB", "32MiB", form]);
        let two = json!({"limits": {"json": "2MiB", "string": "3MiB"}});
        assert_eq!(limits(&default, two)?, ["2MiB", "3MiB", form]);
        let other = json!({"limits": {"form": "4KiB"}});
        assert_eq!(limits(&default, other)?, ["32MiB", "32MiB", "4KiB"]);

        let variable = [("CEDAR_AGENT_MAX_BODY_SIZE", "5MiB")];
        let (config, _) = resolve(&[], &variable)?;
        assert_eq!(limits(&config, one.clone())?, ["5MiB", "5MiB", form]);
        let (config, _) = resolve(&["--max-body-size", "6MiB"], &variable)?;
        assert_eq!(limits(&config, one)?, ["6MiB", "6MiB", form]);
        assert!(resolve(&["--max-body-size", "plenty"], &[]).is_err());
        Ok(())
    }

    #[test]
    fn blocking_threads_follow_the_cpus_unless_rocket_sets_them() -> Result<(), Box<dyn Error>> {
        let default = Figment::from(rocket::Config::default());
        assert_eq!(blocking_threads(&default, 1)?, 32);
        assert_eq!(blocking_threads(&default, 64)?, 128);
        for set in [8, 512] {
            let rocket = json!({"max_blocking": set});
            let settings = default.clone().merge(Serialized::globals(rocket));
            assert_eq!(blocking_threads(&settings, 64)?, set);
        }
        let wrong = Serialized::globals(json!({"max_blocking": "many"}));
        assert!(blocking_threads(&default.merge(wrong), 1).is_err());
        Ok(())
    }

    #[test]
    fn a_log_level_is_a_name_in_any_case() -> Result<(), Box<dyn Error>> {
        for (name, level) in [
            ("off", LevelFilter::OFF),
            ("ERROR", LevelFilter::ERROR),
            ("Warn", LevelFilter::WARN),
            ("info", LevelFilter::INFO),
            ("debug", LevelFilter::DEBUG),
            ("trace", LevelFilter::TRACE),
        ] {
            let (config, _) = resolve(&["--log-level", name], &[])?;
            assert_eq!(config.log_level, Some(level));
            let (config, _) = resolve(&[], &[("LOG_LEVEL", name)])?;
            assert_eq!(config.log_level, Some(level));
        }
        for name in ["", "4", "WARNING"] {
            assert!(resolve(&["--log-level", name], &[]).is_err(), "{name:?}");
        }
        Ok(())
    }

    #[test]
    fn the_log_has_no_colors() -> Result<(), Box<dyn Error>> {
        let server = Config::default().server(rocket::Config::figment());
        assert!(!rocket::Config::try_from(server)?.cli_colors);
        Ok(())
    }

    #[test]
    fn flags_win_over_prefixed_and_then_unprefixed_variables() -> Result<(), Box<dyn Error>> {
        let variables = [
            ("PORT", "9001"),
            ("DATA", "unprefixed.json"),
            ("CEDAR_AGENT_PORT", "9002"),
            ("CEDAR_AGENT_policies", "any-case.json"),
        ];
        let (config, ignored) = resolve(&[], &variables)?;
        assert_eq!(config.port, Some(9002));
        assert_eq!(config.data, Some("unprefixed.json".into()));
        assert_eq!(config.policies, Some("any-case.json".into()));
        assert_eq!(ignored, [""; 0]);
        let (config, _) = resolve(&["--port", "9003"], &variables)?;
        assert_eq!(config.port, Some(9003));
        Ok(())
    }
}
