use std::panic::resume_unwind;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::channel;
use std::sync::Arc;
use std::time::{Duration, Instant};

use cedar_agent::schemas::data::Entities;
use cedar_agent::schemas::policies::Policy;
use cedar_agent::store::{run_blocking, StoreError};
use cedar_agent::{Snapshot, Store};
use cedar_policy::PolicyId;
use rocket::serde::json::serde_json::{from_value, json};
use rocket::tokio::runtime::Runtime;

use crate::store::{utils, TestResult};

fn has_policy(store: &Store, id: &str) -> bool {
    let snapshot = store.snapshot();
    let found = snapshot.policies().policy(&PolicyId::new(id)).is_some();
    found
}

fn text<T>(result: Result<T, StoreError>) -> Result<String, &'static str> {
    Ok(result.err().ok_or("Expected an error")?.to_string())
}

#[tokio::test]
async fn policies_are_created_replaced_and_deleted() -> TestResult {
    let store = Store::new();
    let all = utils::approve_all_policy(None);
    let admin = utils::approve_admin_policy(Some("admin".to_owned()));
    assert_eq!(store.replace_policies(vec![all.clone()]).await?.len(), 1);
    assert_eq!(store.create_policy(admin.clone()).await?.id, "admin");
    let taken = store.create_policy(admin.clone()).await;
    assert_eq!(text(taken)?, "A policy with id admin already exists");

    let replaced = store
        .put_policy(Policy {
            id: all.id.clone(),
            content: admin.content.clone(),
        })
        .await?;
    assert_eq!(replaced.content, admin.content);
    let snapshot = store.snapshot();
    let stored = snapshot.policies().policy(&PolicyId::new(&all.id));
    let stored = Policy::from(stored.ok_or("The policy is missing")?);
    assert_eq!(stored.content, admin.content);

    store.delete_policy(all.id.clone()).await?;
    assert!(!has_policy(&store, &all.id));
    assert!(has_policy(&store, "admin"));
    let missing = store.delete_policy(all.id).await;
    assert_eq!(text(missing)?, "Unable to find policy with id test");
    Ok(())
}

#[tokio::test]
async fn invalid_policies_are_rejected() -> TestResult {
    let store = Store::new();
    let all = utils::approve_all_policy(None);
    let error = utils::parse_error_policy();
    store.replace_policies(vec![all.clone()]).await?;
    let malformed = "Invalid policy `error`: ";
    let result = store.replace_policies(vec![error.clone()]).await;
    assert!(text(result)?.starts_with(malformed));
    let result = store.replace_policies(vec![all.clone(), all]).await;
    assert_eq!(text(result)?, "The policy ID `test` occurs twice");
    let result = store.create_policy(error.clone()).await;
    assert!(text(result)?.starts_with(malformed));
    let result = store.put_policy(error).await;
    assert!(text(result)?.starts_with(malformed));
    assert!(has_policy(&store, "test"));
    assert!(!has_policy(&store, "error"));
    Ok(())
}

#[tokio::test]
async fn policies_and_entities_must_fit_the_schema() -> TestResult {
    let store = Store::new();
    assert!(store
        .replace_schema(utils::parse_error_schema()?)
        .await
        .is_err());
    store.replace_schema(utils::schema()?).await?;
    store
        .replace_policies(vec![utils::schema_valid_policy(Some("valid".to_owned()))])
        .await?;
    let invalid = utils::schema_invalid_policy(Some("invalid".to_owned()));
    assert!(store.replace_policies(vec![invalid.clone()]).await.is_err());
    assert!(store.create_policy(invalid.clone()).await.is_err());
    assert!(store.put_policy(invalid).await.is_err());
    assert!(has_policy(&store, "valid"));

    assert_eq!(store.replace_data(utils::entities()?).await?.len(), 8);
    let broken = store.replace_data(utils::parse_error_entities()?).await;
    assert!(broken.is_err());
    assert_eq!(store.snapshot().submitted_data().len(), 8);
    store.replace_data(Entities::default()).await?;
    assert!(store.snapshot().submitted_data().is_empty());
    assert_eq!(store.snapshot().entities().len(), 5);
    store.delete_schema().await?;
    assert!(store.snapshot().submitted_schema().is_empty());
    assert!(store.snapshot().entities().is_empty());
    Ok(())
}

// One worker thread: a write that ran on it, or a reader that waited for the write, would hang.
#[tokio::test]
async fn a_write_waits_for_its_turn_and_builds_on_the_one_before() -> TestResult {
    let store = Store::new();
    let (started, starts) = tokio::sync::oneshot::channel();
    let (release, released) = channel::<()>();
    let slow = store.clone();
    let schema = utils::schema()?;
    let slow = tokio::spawn(async move {
        slow.write(move |current| {
            started.send(()).ok();
            released.recv().ok();
            Ok((current.with_schema(schema)?, ()))
        })
        .await
    });
    starts.await?;
    let policy = utils::schema_valid_policy(Some("meanwhile".to_owned()));
    let invalid = utils::schema_invalid_policy(None);
    let valid = tokio::spawn({
        let store = store.clone();
        async move { store.put_policy(policy).await }
    });
    let invalid = tokio::spawn({
        let store = store.clone();
        async move { store.put_policy(invalid).await }
    });
    tokio::task::yield_now().await;
    assert!(!valid.is_finished());
    assert!(store.snapshot().schema().is_none());
    release.send(())?;
    slow.await??;
    valid.await??;
    assert!(invalid.await?.is_err());
    assert!(store.snapshot().schema().is_some());
    assert!(has_policy(&store, "meanwhile"));
    Ok(())
}

#[tokio::test]
async fn a_write_goes_on_when_its_caller_goes_away() -> TestResult {
    let store = Store::new();
    let (started, starts) = tokio::sync::oneshot::channel();
    let (release, released) = channel::<()>();
    let slow = store.clone();
    let data = utils::entities()?;
    let slow = tokio::spawn(async move {
        slow.write(move |current| {
            started.send(()).ok();
            released.recv().ok();
            Ok((current.with_data(data)?, ()))
        })
        .await
    });
    starts.await?;
    slow.abort();
    assert!(slow.await.is_err_and(|error| error.is_cancelled()));
    let next = tokio::spawn({
        let store = store.clone();
        async move { store.put_policy(utils::approve_all_policy(None)).await }
    });
    tokio::task::yield_now().await;
    assert!(!next.is_finished());
    release.send(())?;
    next.await??;
    assert_eq!(store.snapshot().submitted_data().len(), 8);
    assert!(has_policy(&store, "test"));
    Ok(())
}

#[tokio::test]
async fn an_interrupted_write_changes_nothing_and_frees_the_turn() -> TestResult {
    let store = Store::new();
    store.replace_data(utils::entities()?).await?;
    let before = store.snapshot();
    let interrupted = store
        .write::<()>(|_| resume_unwind(Box::new("interrupted")))
        .await;
    assert!(text(interrupted)?.starts_with("The work did not finish"));
    assert!(Arc::ptr_eq(&before, &store.snapshot()));
    store.put_policy(utils::approve_all_policy(None)).await?;
    assert!(has_policy(&store, "test"));
    let work = run_blocking(|| resume_unwind(Box::new("interrupted"))).await;
    assert!(text::<()>(work)?.starts_with("The work did not finish"));
    Ok(())
}

/// How long it takes at least to free a state with `data`.
fn time_to_free(data: &Entities) -> TestResult<Duration> {
    let mut shortest = Duration::MAX;
    for _ in 0..5 {
        let state = Snapshot::default().with_data(data.clone())?;
        let start = Instant::now();
        drop(state);
        shortest = shortest.min(start.elapsed());
    }
    Ok(shortest)
}

/// How long a reader waits at most while a state with `data` is replaced.
fn longest_wait(runtime: &Runtime, data: &Entities) -> TestResult<Duration> {
    let store = Store::new();
    runtime.block_on(store.replace_data(data.clone()))?;
    let replaced = AtomicBool::new(false);
    let (written, longest) = std::thread::scope(|scope| {
        let reader = scope.spawn(|| {
            let mut longest = Duration::ZERO;
            while !replaced.load(Ordering::Relaxed) {
                let start = Instant::now();
                drop(store.snapshot());
                longest = longest.max(start.elapsed());
            }
            longest
        });
        let written = runtime.block_on(store.replace_data(Entities::default()));
        replaced.store(true, Ordering::Relaxed);
        (written, reader.join())
    });
    written?;
    Ok(longest.map_err(|_| "The reader panicked")?)
}

#[test]
fn readers_do_not_wait_until_the_replaced_state_is_freed() -> TestResult {
    let mut data = Vec::new();
    for index in 0..5000 {
        let uid = json!({"type": "User", "id": index.to_string()});
        data.push(json!({"uid": uid, "attrs": {"name": "n", "level": index}, "parents": []}));
    }
    let data = from_value(json!(data))?;
    let free = time_to_free(&data)?;
    let runtime = Runtime::new()?;
    let mut waits = Vec::new();
    // A busy machine can stop the reader for a while, so one undisturbed round is enough.
    for _ in 0..20 {
        let wait = longest_wait(&runtime, &data)?;
        if wait < free / 2 {
            return Ok(());
        }
        waits.push(wait);
    }
    Err(format!("Freeing the state takes {free:?}, and readers waited {waits:?}").into())
}
