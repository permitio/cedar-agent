//! One store for the schema, the policies and the entities.
//!
//! Readers take a [`Snapshot`], which never changes. Writers run one at a time through
//! [`Store::write`]: each builds the next snapshot from the current one and swaps it in.
use std::num::NonZeroUsize;
use std::sync::{Arc, PoisonError, RwLock};
use std::thread::available_parallelism;

use tokio::sync::{Mutex, Semaphore};
use tracing::warn;

use crate::schemas::data::Entities;
use crate::schemas::links::Link;
use crate::schemas::policies::Policy;
use crate::schemas::schema::Schema;

mod ancestors;
mod branches;
mod entities;
mod errors;
pub mod policy_set;
mod snapshot;

use policy_set::RemovedLink;

pub use ancestors::MAX_REQUEST_ANCESTORS;
pub use errors::{InvalidInput, StoreError};
pub use snapshot::Snapshot;

const MIN_DECISIONS: usize = 8;

/// Run work that parses, validates or evaluates a lot on a thread that may block.
///
/// # Errors
/// Returns [`StoreError::Interrupted`] if the work panics or the runtime stops.
pub async fn run_blocking<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
) -> Result<T, StoreError> {
    Ok(tokio::task::spawn_blocking(work).await?)
}

/// The state of the agent. Clones share it.
#[derive(Clone, Default)]
pub struct Store {
    current: Arc<RwLock<Arc<Snapshot>>>,
    writer: Arc<Mutex<()>>,
    decisions: DecisionTurns,
}

/// Lets about as many long decisions run at once as there are CPUs. More would not be faster, but
/// each needs memory, and changes would wait for a thread.
#[derive(Clone)]
struct DecisionTurns(Arc<Semaphore>);

impl Default for DecisionTurns {
    fn default() -> Self {
        let cpus = available_parallelism().map_or(1, NonZeroUsize::get);
        Self(Arc::new(Semaphore::new(decision_turns(cpus))))
    }
}

/// On few CPUs, some more run at once, so that a short decision does not wait for each long one.
fn decision_turns(cpus: usize) -> usize {
    cpus.max(MIN_DECISIONS)
}

impl Store {
    /// A store without a schema, policies and entities.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// The current state. Later writes do not change it.
    #[must_use]
    pub fn snapshot(&self) -> Arc<Snapshot> {
        Arc::clone(&self.current.read().unwrap_or_else(PoisonError::into_inner))
    }

    /// Run a decision that takes long on a thread that may block, with the state at its turn.
    ///
    /// It waits while as many others run as there are CPUs, or 8 if that is more.
    ///
    /// # Errors
    /// Returns [`StoreError::Interrupted`] if the work panics or the runtime stops.
    pub async fn decide<T: Send + 'static>(
        &self,
        work: impl FnOnce(&Snapshot) -> T + Send + 'static,
    ) -> Result<T, StoreError> {
        // Nothing closes the semaphore, so there is always a turn.
        let turn = Arc::clone(&self.decisions.0).acquire_owned().await.ok();
        let snapshot = self.snapshot();
        // The turn moves into the work, which goes on if the caller goes away.
        run_blocking(move || {
            let answer = work(&snapshot);
            drop(turn);
            answer
        })
        .await
    }

    /// Replace the state with the one that `change` builds from it, and return its answer.
    ///
    /// Changes run one at a time, in the order they arrive, on a thread that may block. Readers
    /// see the previous state until the change succeeds.
    ///
    /// # Errors
    /// Returns the error of `change`, or [`StoreError::Interrupted`] if it panics. The state
    /// stays as it was.
    pub async fn write<T: Send + 'static>(
        &self,
        change: impl FnOnce(&Snapshot) -> Result<(Snapshot, T), StoreError> + Send + 'static,
    ) -> Result<T, StoreError> {
        let turn = Arc::clone(&self.writer).lock_owned().await;
        let store = self.clone();
        // The turn moves into the work, so a caller that goes away does not let the next writer in.
        run_blocking(move || {
            let (next, answer) = change(&store.snapshot())?;
            let next = Arc::new(next);
            let replaced = store.swap(next);
            // Freeing a large state takes long, so it happens after the lock that readers need.
            drop(replaced);
            drop(turn);
            Ok(answer)
        })
        .await?
    }

    /// Make `next` the current state and return the one before it.
    fn swap(&self, next: Arc<Snapshot>) -> Arc<Snapshot> {
        let mut current = self.current.write().unwrap_or_else(PoisonError::into_inner);
        std::mem::replace(&mut current, next)
    }

    /// Replace the schema. An empty schema is the same as none.
    ///
    /// # Errors
    /// Returns an error if the schema is invalid or the stored policies or entities do not fit it.
    pub async fn replace_schema(&self, schema: Schema) -> Result<Schema, StoreError> {
        self.write(move |current| Ok((current.with_schema(schema.clone())?, schema)))
            .await
    }

    /// Remove the schema and read the submitted entities again without it.
    ///
    /// # Errors
    /// Returns an error if the submitted entities cannot be read without the schema.
    pub async fn delete_schema(&self) -> Result<(), StoreError> {
        self.write(|current| Ok((current.with_schema(Schema::empty())?, ())))
            .await
    }

    /// Replace all entities.
    ///
    /// # Errors
    /// Returns an error if the entities are invalid or do not fit the schema.
    pub async fn replace_data(&self, data: Entities) -> Result<Entities, StoreError> {
        self.write(move |current| Ok((current.with_data(data.clone())?, data)))
            .await
    }

    /// Replace all policies and templates. A link stays if its template does.
    ///
    /// # Errors
    /// Returns an error if a policy is invalid, does not fit the schema or its links, or repeats
    /// an ID.
    pub async fn replace_policies(&self, policies: Vec<Policy>) -> Result<Vec<Policy>, StoreError> {
        let (policies, removed) = self
            .write(move |current| {
                let (next, removed) = policy_set::replace_policies(current.policies(), &policies)?;
                Ok((current.with_policies(next)?, (policies, removed)))
            })
            .await?;
        log_removed(&removed);
        Ok(policies)
    }

    /// Add a policy or template under a new ID.
    ///
    /// # Errors
    /// Returns [`StoreError::PolicyExists`] or [`StoreError::LinkExists`] if the ID is taken, or
    /// an error if the policy is invalid or does not fit the schema.
    pub async fn create_policy(&self, policy: Policy) -> Result<Policy, StoreError> {
        self.write(move |current| {
            let next = policy_set::create_policy(current.policies(), &policy)?;
            Ok((current.with_policies(next)?, policy))
        })
        .await
    }

    /// Add a policy or template, or replace the one that has its ID. The links of a template
    /// stay and get its new text.
    ///
    /// # Errors
    /// Returns an error if the policy is invalid, does not fit the schema or its links, or has
    /// the ID of a link.
    pub async fn put_policy(&self, policy: Policy) -> Result<Policy, StoreError> {
        self.write(move |current| {
            let next = policy_set::put_policy(current.policies(), &policy)?;
            Ok((current.with_policies(next)?, policy))
        })
        .await
    }

    /// Remove a policy, or a template with its links.
    ///
    /// # Errors
    /// Returns [`StoreError::PolicyNotFound`] if no policy or template has the ID.
    pub async fn delete_policy(&self, id: String) -> Result<(), StoreError> {
        let removed = self
            .write(move |current| {
                let (next, removed) = policy_set::delete_policy(current.policies(), &id)?;
                Ok((current.with_policies(next)?, removed))
            })
            .await?;
        log_removed(&removed);
        Ok(())
    }

    /// Replace all links, and return them in the order of their IDs.
    ///
    /// # Errors
    /// Returns an error if a link does not fit its template or the schema, or its ID is taken.
    pub async fn replace_links(&self, links: Vec<Link>) -> Result<Vec<Link>, StoreError> {
        self.write(move |current| {
            let next = policy_set::replace_links(current.policies(), &links)?;
            let links = policy_set::list_links(&next);
            Ok((current.with_policies(next)?, links))
        })
        .await
    }

    /// Add a link under a new ID.
    ///
    /// # Errors
    /// Returns [`StoreError::PolicyExists`] or [`StoreError::LinkExists`] if the ID is taken, or
    /// an error if the link does not fit its template or the schema.
    pub async fn create_link(&self, link: Link) -> Result<Link, StoreError> {
        self.write(move |current| {
            let (next, link) = policy_set::create_link(current.policies(), &link)?;
            Ok((current.with_policies(next)?, link))
        })
        .await
    }

    /// Remove a link.
    ///
    /// # Errors
    /// Returns [`StoreError::LinkNotFound`] if no link has the ID.
    pub async fn delete_link(&self, id: String) -> Result<(), StoreError> {
        self.write(move |current| {
            let next = policy_set::delete_link(current.policies(), &id)?;
            Ok((current.with_policies(next)?, ()))
        })
        .await
    }
}

fn log_removed(links: &[RemovedLink]) {
    for RemovedLink { id, template_id } in links {
        warn!("Removed the link {id:?} together with its template {template_id:?}");
    }
}

#[cfg(test)]
#[expect(
    clippy::panic_in_result_fn,
    reason = "Tests assert outcomes after fallible setup"
)]
mod tests {
    use std::error::Error;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::Arc;
    use std::thread::{available_parallelism, sleep};
    use std::time::{Duration, Instant};

    use tokio::runtime::Builder;

    use super::{decision_turns, Store};
    use crate::schemas::data::Entities;

    #[test]
    fn long_decisions_take_turns_and_leave_a_thread_for_changes() -> Result<(), Box<dyn Error>> {
        const PATIENCE: Duration = Duration::from_secs(10);
        let cpus = available_parallelism()?.get();
        let turns = decision_turns(cpus);
        let runtime = Builder::new_multi_thread()
            .max_blocking_threads(turns + 1)
            .build()?;
        let store = Store::new();
        let running = Arc::new(AtomicUsize::new(0));
        let most = Arc::new(AtomicUsize::new(0));
        let changed = Arc::new(AtomicBool::new(false));
        let mut decisions = Vec::new();
        for _ in 0..turns * 3 {
            let store = store.clone();
            let (running, most, changed) = (running.clone(), most.clone(), changed.clone());
            decisions.push(runtime.spawn(async move {
                let work = store.decide(move |_| {
                    most.fetch_max(running.fetch_add(1, Ordering::SeqCst) + 1, Ordering::SeqCst);
                    let start = Instant::now();
                    while !changed.load(Ordering::SeqCst) && start.elapsed() < PATIENCE {
                        sleep(Duration::from_millis(1));
                    }
                    running.fetch_sub(1, Ordering::SeqCst);
                });
                work.await
            }));
        }
        let start = Instant::now();
        while running.load(Ordering::SeqCst) < turns && start.elapsed() < PATIENCE {
            sleep(Duration::from_millis(1));
        }
        let start = Instant::now();
        runtime.block_on(store.replace_data(Entities::default()))?;
        assert!(start.elapsed() < PATIENCE / 2, "The change waited");
        changed.store(true, Ordering::SeqCst);
        for decision in decisions {
            runtime.block_on(decision)??;
        }
        assert_eq!(most.load(Ordering::SeqCst), turns);
        Ok(())
    }

    #[test]
    fn a_few_long_decisions_run_at_once_on_one_cpu() {
        assert_eq!(decision_turns(1), 8);
        assert_eq!(decision_turns(64), 64);
    }
}
