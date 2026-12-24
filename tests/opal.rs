//! The calls that OPAL's client makes, sent to a running agent as OPAL sends them.
//!
//! OPAL quotes a policy ID like a query string: a slash is `%2F` and a space is `+`. Its JSON
//! escapes every letter outside ASCII. A bundle arrives as one PUT per policy, in order. OPAL
//! accepts only the statuses checked here and repeats a call that gets another one.
#![expect(
    clippy::panic_in_result_fn,
    reason = "Tests assert outcomes after fallible setup"
)]

use std::error::Error;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::thread::{self, JoinHandle};
use std::time::Duration;

use rocket::serde::json::{serde_json, serde_json::json, Value};

type TestResult<T = ()> = Result<T, Box<dyn Error>>;

const TOKEN: &str = "test-only";
const PERMIT_ALICE: &str = r#"permit(principal == User::"alice", action, resource);"#;
const PERMIT_BOB: &str = r#"permit(principal == User::"bob", action, resource);"#;
const FORBID_BOB: &str = r#"forbid(principal == User::"bob", action, resource);"#;

/// An agent started the way OPAL starts one. It ends with the test.
struct Agent {
    process: Child,
    address: SocketAddr,
    log: Option<JoinHandle<String>>,
}

struct Answer {
    status: u16,
    body: String,
}

impl Answer {
    fn json(&self) -> TestResult<Value> {
        serde_json::from_str(&self.body)
            .map_err(|error| format!("{error} in the answer {:?}", self.body).into())
    }
}

impl Drop for Agent {
    fn drop(&mut self) {
        // Both calls fail only for a process that has already ended.
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

impl Agent {
    fn start() -> TestResult<Self> {
        Self::start_at("warn")
    }

    fn start_at(level: &str) -> TestResult<Self> {
        let mut process = agent_process(level)?;
        let stderr = process.stderr.take().ok_or("Missing stderr")?;
        let (sender, receiver) = mpsc::channel();
        let log = thread::spawn(move || {
            let mut log = String::new();
            for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                if let Some(address) = launch_address(&line) {
                    // The receiver is gone if the test did not wait so long.
                    let _ = sender.send(address);
                }
                log.push_str(&line);
                log.push('\n');
            }
            log
        });
        let mut agent = Self {
            process,
            address: SocketAddr::from((Ipv4Addr::LOCALHOST, 0)),
            log: Some(log),
        };
        let Ok(address) = receiver.recv_timeout(Duration::from_secs(30)) else {
            return Err(format!("The agent did not start: {}", agent.end()?).into());
        };
        agent.address = address;
        Ok(agent)
    }

    /// Ends the agent and returns its log.
    fn end(&mut self) -> TestResult<String> {
        self.process.kill()?;
        let log = self.log.take().ok_or("The log was read before")?;
        log.join().map_err(|_| "Cannot read the log".into())
    }

    fn send(
        &self,
        method: &str,
        path: &str,
        token: Option<&str>,
        body: &str,
    ) -> TestResult<Answer> {
        let mut headers = vec![
            format!("{method} {path} HTTP/1.1"),
            format!("Host: {}", self.address),
            "Accept: */*".to_owned(),
            "Accept-Encoding: gzip, deflate".to_owned(),
            "Connection: close".to_owned(),
        ];
        if let Some(token) = token {
            headers.push(format!("Authorization: {token}"));
        }
        if !body.is_empty() {
            headers.push("Content-Type: application/json".to_owned());
            headers.push(format!("Content-Length: {}", body.len()));
        }
        let mut stream = TcpStream::connect(self.address)?;
        stream.set_read_timeout(Some(Duration::from_secs(30)))?;
        write!(stream, "{}\r\n\r\n{body}", headers.join("\r\n"))?;
        let mut response = String::new();
        stream.read_to_string(&mut response)?;
        let Some((head, body)) = response.split_once("\r\n\r\n") else {
            return Err(format!("Not an HTTP answer: {response:?}").into());
        };
        let status = head.split(' ').nth(1).ok_or("Missing status")?.parse()?;
        Ok(Answer {
            status,
            body: body.to_owned(),
        })
    }

    fn call(&self, method: &str, path: &str, body: &str) -> TestResult<Answer> {
        self.send(method, path, Some(TOKEN), body)
    }

    fn put_policy(&self, quoted_id: &str, content: &str) -> TestResult<Answer> {
        let body = json!({ "content": content }).to_string();
        self.call("PUT", &format!("/v1/policies/{quoted_id}"), &body)
    }

    fn delete_policy(&self, quoted_id: &str) -> TestResult<u16> {
        let answer = self.call("DELETE", &format!("/v1/policies/{quoted_id}"), "")?;
        Ok(answer.status)
    }

    /// The stored policies as (ID, content), sorted by ID as OPAL reads them into a map.
    fn policies(&self) -> TestResult<Vec<(String, String)>> {
        let answer = self.call("GET", "/v1/policies", "")?;
        assert_eq!(answer.status, 200);
        let list = answer.json()?;
        let mut policies = Vec::new();
        for policy in list.as_array().ok_or("Expected a list of policies")? {
            let id = policy["id"].as_str().ok_or("Missing policy ID")?;
            let content = policy["content"].as_str().ok_or("Missing policy content")?;
            policies.push((id.to_owned(), content.to_owned()));
        }
        policies.sort();
        Ok(policies)
    }

    fn decide(&self, user: &str) -> TestResult<Value> {
        let query = json!({
            "principal": format!("User::\"{user}\""),
            "action": r#"Action::"read""#,
            "resource": r#"Document::"notes""#,
        });
        let answer = self.call("POST", "/v1/is_authorized", &query.to_string())?;
        assert_eq!(answer.status, 200);
        Ok(answer.json()?["decision"].take())
    }
}

/// The agent's command without the settings of the shell that runs the tests.
fn agent_command() -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_cedar-agent"));
    for (name, _) in std::env::vars_os() {
        let text = name.to_string_lossy();
        if text.starts_with("CEDAR_AGENT_") || text.starts_with("ROCKET_") {
            command.env_remove(&name);
        }
    }
    for name in [
        "AUTHENTICATION",
        "ADDR",
        "PORT",
        "LOG_LEVEL",
        "DATA",
        "POLICIES",
        "SCHEMA",
    ] {
        command.env_remove(name);
    }
    command
}

/// Starts an agent on a free port, which it names in its log.
fn agent_process(level: &str) -> TestResult<Child> {
    Ok(agent_command()
        .args(["--addr", "127.0.0.1", "--port", "0", "--log-level", level])
        .env("CEDAR_AGENT_AUTHENTICATION", TOKEN)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?)
}

fn launch_address(line: &str) -> Option<SocketAddr> {
    line.split_once("launched from http://")?.1.parse().ok()
}

fn stored(policies: &[(&str, &str)]) -> Vec<(String, String)> {
    let mut expected = Vec::new();
    for (id, content) in policies {
        expected.push(((*id).to_owned(), (*content).to_owned()));
    }
    expected.sort();
    expected
}

#[test]
fn health_needs_no_token_and_the_rest_refuses_a_call_without_it() -> TestResult {
    let agent = Agent::start()?;
    let health = agent.send("GET", "/v1/", None, "")?;
    assert_eq!(health.status, 200);
    // OPAL does not use an agent that answers this call without the token.
    let refused = agent.send("GET", "/v1/policies", None, "")?;
    assert_eq!(refused.status, 401);
    // The token is the whole header, with no "Bearer" before it.
    let accepted = agent.send("GET", "/v1/policies", Some(TOKEN), "")?;
    assert_eq!(accepted.status, 200);
    assert_eq!(accepted.json()?, json!([]));
    Ok(())
}

#[test]
fn full_bundle_replaces_the_policies_and_data() -> TestResult {
    let agent = Agent::start()?;
    assert_eq!(agent.put_policy("old.cedar", PERMIT_BOB)?.status, 200);
    assert_eq!(agent.decide("bob")?, "Allow");

    let first = agent.put_policy("app%2Fread.cedar", PERMIT_ALICE)?;
    assert_eq!(first.status, 200);
    assert_eq!(
        first.json()?,
        json!({ "id": "app/read.cedar", "content": PERMIT_ALICE })
    );
    // OPAL reports a policy that is refused with 400 and goes on with the next one.
    let wrong = agent.put_policy("app%2Fwrong.cedar", "permit(")?;
    assert_eq!(wrong.status, 400);
    assert_eq!(wrong.json()?["code"], 400);
    assert_eq!(agent.put_policy("deny.cedar", FORBID_BOB)?.status, 200);

    // OPAL deletes the policies of this list that are not in the bundle.
    assert_eq!(
        agent.policies()?,
        stored(&[
            ("app/read.cedar", PERMIT_ALICE),
            ("deny.cedar", FORBID_BOB),
            ("old.cedar", PERMIT_BOB),
        ])
    );
    assert_eq!(agent.delete_policy("old.cedar")?, 204);
    assert_eq!(
        agent.policies()?,
        stored(&[("app/read.cedar", PERMIT_ALICE), ("deny.cedar", FORBID_BOB)])
    );

    let data = json!([
        {
            "uid": { "type": "User", "id": "alice" },
            "attrs": { "team": "docs" },
            "parents": [{ "type": "Role", "id": "editor" }],
        },
        { "uid": { "type": "Role", "id": "editor" }, "attrs": {}, "parents": [] },
    ]);
    let updated = agent.call("PUT", "/v1/data", &data.to_string())?;
    assert_eq!(updated.status, 200);
    let read = agent.call("GET", "/v1/data", "")?;
    assert_eq!(read.status, 200);
    assert_eq!(read.json()?, data);

    assert_eq!(agent.decide("alice")?, "Allow");
    assert_eq!(agent.decide("bob")?, "Deny");
    Ok(())
}

#[test]
fn later_bundle_updates_and_deletes_single_policies() -> TestResult {
    let agent = Agent::start()?;
    assert_eq!(agent.put_policy("a.cedar", PERMIT_BOB)?.status, 200);
    assert_eq!(agent.put_policy("b.cedar", PERMIT_ALICE)?.status, 200);
    assert_eq!(agent.decide("bob")?, "Allow");

    assert_eq!(agent.put_policy("a.cedar", FORBID_BOB)?.status, 200);
    assert_eq!(agent.decide("bob")?, "Deny");
    // A policy that is refused leaves the one it would replace in force.
    assert_eq!(agent.put_policy("a.cedar", "permit(")?.status, 400);
    assert_eq!(agent.put_policy("c.cedar", "")?.status, 400);
    assert_eq!(
        agent.policies()?,
        stored(&[("a.cedar", FORBID_BOB), ("b.cedar", PERMIT_ALICE)])
    );

    assert_eq!(agent.delete_policy("b.cedar")?, 204);
    assert_eq!(agent.delete_policy("b.cedar")?, 404);
    assert_eq!(agent.delete_policy("never%2Fstored.cedar")?, 404);
    assert_eq!(agent.decide("alice")?, "Deny");
    Ok(())
}

#[test]
fn quoted_policy_ids_are_stored_as_sent() -> TestResult {
    let agent = Agent::start()?;
    let ids = [
        ("a%2Fb%2Fc.cedar", "a/b/c.cedar"),
        // A plus in a path is a plus, not a space, so this ID keeps it.
        ("my+policies%2Fread+me.cedar", "my+policies/read+me.cedar"),
        ("one%2Btwo.cedar", "one+two.cedar"),
        (
            "%D7%9E%D7%93%2F%C3%A9t%C3%A9.cedar",
            "\u{5de}\u{5d3}/été.cedar",
        ),
        ("100%25.cedar", "100%.cedar"),
        ("what%3Fnow%23.cedar", "what?now#.cedar"),
    ];
    let mut expected = Vec::new();
    for (quoted, id) in ids {
        let answer = agent.put_policy(quoted, PERMIT_ALICE)?;
        assert_eq!(answer.status, 200, "{quoted}");
        assert_eq!(answer.json()?["id"], id);
        expected.push((id, PERMIT_ALICE));
    }
    assert_eq!(agent.policies()?, stored(&expected));
    for (quoted, id) in ids {
        let answer = agent.call("GET", &format!("/v1/policies/{quoted}"), "")?;
        assert_eq!(answer.status, 200, "{quoted}");
        assert_eq!(answer.json()?["id"], id);
        assert_eq!(agent.delete_policy(quoted)?, 204, "{quoted}");
    }
    assert_eq!(agent.policies()?, []);
    Ok(())
}

#[test]
fn policy_text_with_escaped_letters_comments_and_annotations_is_returned_whole() -> TestResult {
    let agent = Agent::start()?;
    let content = concat!(
        "// Who may read\n@owner(\"docs\")\n",
        "permit(\n  principal == User::\"\u{5d0}\u{5d1}\",\n  action,\n  resource\n);\n"
    );
    // Python's json.dumps sends \u05d0 for the letter.
    let body = json!({ "content": content })
        .to_string()
        .replace('\u{5d0}', "\\u05d0")
        .replace('\u{5d1}', "\\u05d1");
    assert!(body.is_ascii());
    let answer = agent.call("PUT", "/v1/policies/read.cedar", &body)?;
    assert_eq!(answer.status, 200);
    let policies = agent.policies()?;
    let [(id, returned)] = policies.as_slice() else {
        return Err(format!("Expected one policy: {policies:?}").into());
    };
    assert_eq!(id, "read.cedar");
    // OPAL's export sends the returned text back to an agent at import.
    let again = agent.put_policy("read.cedar", returned)?;
    assert_eq!(again.status, 200);
    assert_eq!(agent.policies()?, policies);
    assert_eq!(returned, content);
    assert_eq!(agent.decide("\u{5d0}\u{5d1}")?, "Allow");
    Ok(())
}

#[test]
fn data_is_replaced_whole_and_deleted() -> TestResult {
    let agent = Agent::start()?;
    let policy = r"permit(principal, action, resource) when { principal.active };";
    assert_eq!(agent.put_policy("active.cedar", policy)?.status, 200);
    let entity = |id: &str| {
        json!([{
            "uid": { "type": "User", "id": id },
            "attrs": { "active": true },
            "parents": [],
        }])
        .to_string()
    };
    for id in ["alice", "bob"] {
        assert_eq!(agent.call("PUT", "/v1/data", &entity(id))?.status, 200);
        assert_eq!(agent.decide(id)?, "Allow");
    }
    assert_eq!(agent.decide("alice")?, "Deny");
    // Deleting twice gets the same answer.
    for _ in 0..2 {
        assert_eq!(agent.call("DELETE", "/v1/data", "")?.status, 204);
        assert_eq!(agent.call("GET", "/v1/data", "")?.json()?, json!([]));
        assert_eq!(agent.decide("bob")?, "Deny");
    }
    Ok(())
}

#[test]
fn a_start_that_fails_says_why_on_stderr() -> TestResult {
    let output = agent_command()
        .args(["--addr", "127.0.0.1", "--port", "0"])
        .env("CEDAR_AGENT_AUTHENTICATION", TOKEN)
        .env("CEDAR_AGENT_LOG_LEVEL", "loud")
        .output()?;
    assert!(!output.status.success());
    let errors = String::from_utf8(output.stderr)?;
    // OPAL shows the lines from the first one that starts like this.
    assert!(errors.starts_with("Error: "), "{errors}");
    assert!(!errors.contains(TOKEN), "{errors}");
    Ok(())
}

#[test]
fn log_lines_on_stderr_start_with_the_time_and_the_level() -> TestResult {
    let schema = std::env::temp_dir().join(format!("opal-{}.cedarschema", std::process::id()));
    std::fs::write(&schema, "entity ipaddr;")?;
    // The address is not one of this host, so the agent ends after it has read the schema.
    let output = agent_command()
        .args(["--addr", "192.0.2.1", "--port", "0", "--schema"])
        .arg(&schema)
        // The container of OPAL can set this variable for a program of its own.
        .env("LOG_LEVEL", "WARNING")
        .output();
    std::fs::remove_file(&schema)?;
    let errors = String::from_utf8(output?.stderr)?;
    let mut lines = errors.lines();
    for expected in ["LOG_LEVEL", "ipaddr"] {
        let line = lines.next().ok_or("Missing log line")?;
        let mut words = line.split_whitespace();
        let time = words.next().ok_or("Missing time")?;
        assert!(time.starts_with("20") && time.contains('T'), "{line}");
        assert_eq!(words.next(), Some("WARN"), "{line}");
        assert!(line.contains(expected), "{line}");
    }
    Ok(())
}

/// Starts an agent at this log level, sends requests and returns its stdout and its log.
fn output_at(level: &str) -> TestResult<(String, String)> {
    let mut agent = Agent::start_at(level)?;
    assert_eq!(agent.put_policy("a.cedar", PERMIT_ALICE)?.status, 200);
    assert_eq!(agent.send("GET", "/v1/policies", None, "")?.status, 401);
    let log = agent.end()?;
    let mut output = String::new();
    let stdout = agent.process.stdout.as_mut().ok_or("Missing stdout")?;
    stdout.read_to_string(&mut output)?;
    Ok((output, log))
}

#[test]
fn the_log_level_applies_to_the_lines_about_requests() -> TestResult {
    let (output, errors) = output_at("info")?;
    assert_eq!(output, "");
    for expected in ["has launched from", "PUT /v1/policies/a.cedar"] {
        assert!(errors.contains(expected), "{expected}: {errors}");
    }
    // OPAL takes any other line for a part of an error.
    for line in errors.lines() {
        let mut words = line.split_whitespace();
        assert!(words.next().is_some_and(|time| time.starts_with("20")));
        let level = words.next().ok_or("Missing level")?;
        assert!(["INFO", "WARN"].contains(&level), "{line}");
    }
    let (output, errors) = output_at("warn")?;
    assert_eq!(output, "");
    assert!(!errors.contains("INFO"), "{errors}");
    assert!(!errors.contains("PUT /v1/policies/a.cedar"), "{errors}");
    Ok(())
}

#[test]
fn no_log_level_shows_the_token_or_a_body() -> TestResult {
    let (_, errors) = output_at("trace")?;
    assert!(errors.contains("PUT /v1/policies/a.cedar"), "{errors}");
    assert!(!errors.contains(TOKEN), "The log has the token");
    assert!(!errors.contains("alice"), "The log has a body");
    Ok(())
}

#[test]
fn the_agent_answers_when_nobody_reads_its_log() -> TestResult {
    let mut process = agent_process("info")?;
    drop(process.stdout.take());
    let mut address = None;
    for line in BufReader::new(process.stderr.take().ok_or("Missing stderr")?).lines() {
        address = launch_address(&line?);
        if address.is_some() {
            break;
        }
    }
    let agent = Agent {
        process,
        address: address.ok_or("The agent did not start")?,
        log: None,
    };
    assert_eq!(agent.put_policy("a.cedar", PERMIT_ALICE)?.status, 200);
    assert_eq!(agent.decide("alice")?, "Allow");
    Ok(())
}

/// Arguments, a variable and the texts that the error must contain.
type FailedStart<'a> = (&'a [&'a str], (&'a str, &'a str), &'a [&'a str]);

#[test]
fn a_failed_start_explains_itself_in_plain_text() -> TestResult {
    let used = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    let port = used.local_addr()?.port().to_string();
    let folder = std::env::temp_dir().join(format!("start-{}", std::process::id()));
    std::fs::create_dir_all(&folder)?;
    let file = |name: &str, text: &str| -> TestResult<String> {
        let path = folder.join(name);
        std::fs::write(&path, text)?;
        Ok(path.display().to_string())
    };
    let schema = file("schema.json", r#"{"": {"entityTypes": {}, "actions": {}}}"#)?;
    let wrong_schema = file(
        "wrong.json",
        r#"{"": {"entityTypes": {"User": {"memberOfTypes": ["Team"]}}, "actions": {}}}"#,
    )?;
    let data = file(
        "data.json",
        r#"[{"uid": {"type": "User", "id": "a"}, "attrs": {}, "parents": []}]"#,
    )?;
    let policies = file("policies.json", r#"[{"id": "p", "content": "permit("}]"#)?;
    let cases: [FailedStart; 6] = [
        (&[], ("UNUSED", ""), &["Address already in use"]),
        (&[], ("ROCKET_WORKERS", "many"), &["ROCKET_", "WORKERS"]),
        (
            &[],
            ("ROCKET_KEEP_ALIVE", "long"),
            &["ROCKET_", "KEEP_ALIVE"],
        ),
        (
            &["--schema", &wrong_schema],
            ("UNUSED", ""),
            &[&wrong_schema, "Team"],
        ),
        (
            &["--schema", &schema, "--data", &data],
            ("UNUSED", ""),
            &[&data, r#"User::"a""#],
        ),
        (&["--policies", &policies], ("UNUSED", ""), &[&policies]),
    ];
    for (arguments, (name, value), expected) in cases {
        let output = agent_command()
            .args(["--addr", "127.0.0.1", "--log-level", "off", "--port", &port])
            .args(arguments)
            .env(name, value)
            .output()?;
        assert_eq!(output.status.code(), Some(1));
        let errors = String::from_utf8(output.stderr)?;
        assert!(errors.starts_with("Error: "), "{errors}");
        for text in expected {
            assert!(errors.contains(text), "{text}: {errors}");
        }
        for debug in ["{ ", "\\\"", "Error: \"", "Invalid("] {
            assert!(!errors.contains(debug), "{errors}");
        }
    }
    std::fs::remove_dir_all(&folder)?;
    Ok(())
}

#[test]
fn a_start_without_a_token_is_logged() -> TestResult {
    for (token, warned) in [(None, true), (Some(TOKEN), false)] {
        // The address is not one of this host, so the agent ends when it starts to listen.
        let output = agent_command()
            .args(["--addr", "192.0.2.1", "--port", "0"])
            .envs(token.map(|token| ("CEDAR_AGENT_AUTHENTICATION", token)))
            .output()?;
        let errors = String::from_utf8(output.stderr)?;
        let found = errors.contains(" WARN ") && errors.contains("CEDAR_AGENT_AUTHENTICATION");
        assert_eq!(found, warned, "{errors}");
    }
    Ok(())
}
