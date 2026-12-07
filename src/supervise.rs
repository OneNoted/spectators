//! The tasks that must keep running. One that panics has usually left a lock poisoned, and from
//! then on the cam looks alive while nothing moves: the feed is gone, or every task that touches
//! its world dies in turn. So a failure here stops the server, loudly, for whatever runs it to
//! start it again.

use anyhow::{anyhow, Error};
use std::collections::HashMap;
use std::future::Future;
use tokio::task::{Id, JoinSet};

#[derive(Default)]
pub struct Tasks {
    set: JoinSet<()>,
    /// What each task is, and whether it is one that never ends.
    names: HashMap<Id, (String, bool)>,
}

impl Tasks {
    /// A task that never ends: it is a failure if it does.
    pub fn vital(&mut self, name: impl Into<String>, task: impl Future<Output = ()> + Send + 'static) {
        let id = self.set.spawn(task).id();
        self.names.insert(id, (name.into(), true));
    }
    /// A task that may end, having said why: only a panic is a failure.
    pub fn optional(&mut self, name: impl Into<String>, task: impl Future<Output = ()> + Send + 'static) {
        let id = self.set.spawn(task).id();
        self.names.insert(id, (name.into(), false));
    }

    /// Resolves when a task has failed: never, if none does.
    pub async fn failed(&mut self) -> Error {
        loop {
            let name = |id: Id| self.names.get(&id).map_or("a task", |(name, _)| name.as_str());
            match self.set.join_next_with_id().await {
                None => std::future::pending::<()>().await,
                Some(Ok((id, ()))) if self.names.get(&id).is_some_and(|(_, vital)| *vital) => {
                    return anyhow!("{} stopped", name(id));
                }
                Some(Err(e)) if e.is_panic() => {
                    let what = name(e.id()).to_string();
                    let panic = e.into_panic();
                    let said = panic.downcast_ref::<&str>().copied().or_else(|| panic.downcast_ref::<String>().map(String::as_str));
                    return anyhow!("{what} panicked: {}", said.unwrap_or("no message"));
                }
                Some(_) => {}
            }
        }
    }

    /// Stop them all, and wait until they have.
    pub async fn stop(&mut self) {
        self.set.shutdown().await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[tokio::test]
    async fn a_panic_anywhere_is_a_failure_and_says_where() {
        let mut tasks = Tasks::default();
        tasks.vital("the bot-a feed", std::future::pending());
        tasks.optional("the control socket", async {}); // couldn't bind, said so, and ended: fine
        tasks.optional("the world map", async {
            tokio::time::sleep(Duration::from_millis(20)).await;
            panic!("poisoned lock");
        });
        let failure = tasks.failed().await;
        assert_eq!(failure.to_string(), "the world map panicked: poisoned lock");
        tasks.stop().await;
    }

    #[tokio::test]
    async fn a_task_that_never_ends_ending_is_a_failure() {
        let mut tasks = Tasks::default();
        tasks.vital("the bot-b feed", async {});
        assert_eq!(tasks.failed().await.to_string(), "the bot-b feed stopped");

        // with nothing left to fail, there is nothing to report
        let mut tasks = Tasks::default();
        tasks.optional("the control socket", async {});
        assert!(tokio::time::timeout(Duration::from_millis(50), tasks.failed()).await.is_err());
    }
}
