//! Tests of the agent over HTTP, one module for each part of its interface.
use std::error::Error;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use rocket::http::{Method, Status};
use rocket::local::asynchronous::{Client, LocalRequest};
use rocket::serde::json::{serde_json, serde_json::json, Value};

use crate::{server, Config};

mod access;
mod api_doc;
mod decisions;
mod entities;
mod errors;
mod log;
mod nesting;
mod partial;
mod schema;
mod state;
mod templates;
mod workers;

type TestResult<T = ()> = Result<T, Box<dyn Error>>;

const DECIDE: &str = "/v1/is_authorized";

async fn client(config: Config) -> TestResult<Client> {
    Ok(Client::tracked(server(config).await?).await?)
}

/// The status and the JSON of an answer. An answer without JSON gives null.
async fn answer(request: LocalRequest<'_>) -> TestResult<(Status, Value)> {
    let response = request.dispatch().await;
    let status = response.status();
    let text = response.into_string().await.unwrap_or_default();
    if text.is_empty() {
        return Ok((status, Value::Null));
    }
    let json = serde_json::from_str(&text)
        .map_err(|error| format!("{status} without JSON ({error}): {text:.500}"))?;
    Ok((status, json))
}

async fn send(
    client: &Client,
    method: Method,
    path: &str,
    body: Option<&Value>,
) -> TestResult<(Status, Value)> {
    let mut request = client.req(method, path.to_owned());
    if let Some(body) = body {
        request = request.json(body);
    }
    answer(request).await
}

/// The answer to a request that must succeed.
async fn accepted(
    client: &Client,
    method: Method,
    path: &str,
    body: Option<&Value>,
) -> TestResult<Value> {
    let (status, answer) = send(client, method, path, body).await?;
    if status == Status::Ok {
        return Ok(answer);
    }
    let body = body.map_or_default(Value::to_string);
    Err(format!("{method} {path} answered {status}: {answer}\n{body:.5000}").into())
}

async fn get(client: &Client, path: &str) -> TestResult<Value> {
    accepted(client, Method::Get, path, None).await
}

async fn put(client: &Client, path: &str, body: &Value) -> TestResult {
    accepted(client, Method::Put, path, Some(body)).await?;
    Ok(())
}

async fn post(client: &Client, path: &str, body: &Value) -> TestResult<Value> {
    accepted(client, Method::Post, path, Some(body)).await
}

async fn delete(client: &Client, path: &str) -> TestResult {
    let (status, answer) = send(client, Method::Delete, path, None).await?;
    if status == Status::NoContent {
        return Ok(());
    }
    Err(format!("DELETE {path} answered {status}: {answer}").into())
}

/// The description of the error 400 that a request must get.
async fn refusal(client: &Client, method: Method, path: &str, body: &Value) -> TestResult<String> {
    let (status, answer) = send(client, method, path, Some(body)).await?;
    let body = body.to_string();
    assert_eq!(
        status,
        Status::BadRequest,
        "{method} {path} {body:.500}: {answer}"
    );
    assert_eq!(answer["code"], 400);
    Ok(answer["description"]
        .as_str()
        .ok_or("Missing description")?
        .to_owned())
}

fn policy(id: &str, content: &str) -> Value {
    json!({"id": id, "content": content})
}

/// Why the agent does not start.
async fn start_error(config: Config) -> TestResult<String> {
    match server(config).await {
        Ok(_) => Err("The agent started".into()),
        Err(error) => Ok(error.to_string()),
    }
}

/// A file in a folder of its own, which is removed with the value.
struct TempFile(PathBuf);

impl TempFile {
    fn new(name: &str, content: &str) -> TestResult<Self> {
        static FOLDERS: AtomicUsize = AtomicUsize::new(0);
        let number = FOLDERS.fetch_add(1, Ordering::Relaxed);
        let folder = format!("cedar-agent-{}-{number}", std::process::id());
        let folder = std::env::temp_dir().join(folder);
        std::fs::create_dir_all(&folder)?;
        let file = Self(folder.join(name));
        std::fs::write(&file.0, content)?;
        Ok(file)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempFile {
    fn drop(&mut self) {
        // A leftover file in the temporary directory does no harm.
        let _ = std::fs::remove_file(&self.0);
        if let Some(folder) = self.0.parent() {
            let _ = std::fs::remove_dir(folder);
        }
    }
}

fn query() -> Value {
    json!({
        "principal": r#"User::"alice""#,
        "action": r#"Action::"read""#,
        "resource": r#"Document::"notes""#
    })
}
