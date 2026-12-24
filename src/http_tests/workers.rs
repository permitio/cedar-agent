//! Long work leaves the async workers free, so that the agent answers other requests meanwhile.
use std::pin::pin;
use std::sync::mpsc;
use std::time::Duration;

use rocket::futures::future::poll_immediate;
use rocket::http::{ContentType, Method, Status};
use rocket::local::asynchronous::Client;
use rocket::serde::json::{serde_json::json, Value};
use rocket::tokio::runtime::Builder;
use rocket::tokio::sync::oneshot;
use rocket::tokio::task::{spawn_blocking, yield_now};

use crate::http_tests::{client, query, TestResult};
use crate::{runtime, Config};

/// Send a request, and count how often it waits for work that it gave to a blocking thread.
///
/// The runtime has one such thread. This holds it, lets the request go on until it waits, and then
/// lets the thread do the work that is due. So the count does not depend on the time of anything.
async fn waits(client: &Client, method: Method, path: &str, body: &str) -> TestResult<usize> {
    let content_type = if body.starts_with("entity") {
        ContentType::Plain
    } else {
        ContentType::JSON
    };
    let request = client.req(method, path).header(content_type).body(body);
    let mut answer = pin!(request.dispatch());
    let mut waits = 0;
    loop {
        let (holds, held) = oneshot::channel();
        let (_release, released) = mpsc::channel::<()>();
        spawn_blocking(move || {
            let _ = holds.send(());
            let _ = released.recv();
        });
        held.await?;
        for _ in 0..10 {
            if let Some(answer) = poll_immediate(&mut answer).await {
                assert_eq!(answer.status(), Status::Ok, "{method} {path}");
                return Ok(waits);
            }
            yield_now().await;
        }
        waits += 1;
    }
}

#[test]
fn long_work_leaves_the_async_workers_free() -> TestResult {
    let mut with_entities = query();
    with_entities["entities"] = json!([]);
    let mut large = query();
    large["context"] = json!({"names": vec!["name"; 20_000]});
    let mut list = query();
    list["resource_type"] = json!("Document");
    let fields = list.as_object_mut().ok_or("Expected an object")?;
    fields.remove("resource");
    let mut large_list = list.clone();
    large_list["context"] = large["context"].clone();
    let entity = |id: usize| {
        let uid = json!({"type": "User", "id": id.to_string()});
        json!({"uid": uid, "attrs": {}, "parents": []})
    };
    let users: Vec<Value> = (0..2_000).map(entity).collect();
    let applies = json!({"principalTypes": ["User"], "resourceTypes": ["Document"]});
    let schema = json!({"": {
        "entityTypes": {"User": {}, "Document": {}},
        "actions": {"read": {"appliesTo": applies}},
    }});
    // The steps are to read a large body, to do the work and to write a large answer.
    let cases = [
        (Method::Post, "/v1/is_authorized", query(), 0),
        (Method::Post, "/v1/is_authorized", with_entities, 1),
        (Method::Post, "/v1/is_authorized", large, 2),
        (Method::Post, "/v1/allowed_resources", list.clone(), 1),
        (Method::Post, "/v1/allowed_resources", large_list, 2),
        (Method::Put, "/v1/data", json!(users), 3),
        (Method::Patch, "/v1/data", json!([entity(1)]), 2),
        (Method::Put, "/v1/schema", schema, 1),
        (Method::Post, "/v1/is_authorized_partial", list, 1),
        (Method::Put, "/v1/policies", json!([]), 1),
        (Method::Put, "/v1/links", json!([]), 1),
    ];
    let runtime = Builder::new_current_thread()
        .max_blocking_threads(1)
        .enable_all()
        .build()?;
    runtime.block_on(async {
        let client = client(Config::default()).await?;
        for (method, path, body, expected) in cases {
            let found = waits(&client, method, path, &body.to_string()).await?;
            assert_eq!(found, expected, "{method} {path}");
        }
        // The text is parsed in a step of its own.
        let text = "entity User;";
        assert_eq!(waits(&client, Method::Put, "/v1/schema", text).await?, 2);
        Ok(())
    })
}

#[test]
fn rocket_can_set_the_number_of_blocking_threads() -> TestResult {
    let runtime = runtime(&rocket::Config::figment().merge(("max_blocking", 1)))?;
    let (runs, running) = mpsc::channel();
    let (release, released) = mpsc::channel::<()>();
    let first = runs.clone();
    runtime.spawn_blocking(move || {
        let _ = first.send("first");
        let _ = released.recv();
    });
    assert_eq!(running.recv()?, "first");
    runtime.spawn_blocking(move || runs.send("second"));
    assert!(running.recv_timeout(Duration::from_millis(100)).is_err());
    drop(release);
    assert_eq!(running.recv()?, "second");
    Ok(())
}
