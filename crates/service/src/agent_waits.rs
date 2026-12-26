// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Requests that are answered once something has changed. One look per
//! second serves all of them, so many waiting agents cost about as much as
//! one, and what writes has nothing to do for them.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use slath_core::authz::{Action, Subject};
use slath_db::agent_waits as db;
use sqlx::PgPool;
use tokio::sync::watch;
use tokio::time::{Instant, sleep, timeout_at};
use uuid::Uuid;

use crate::Services;
use crate::error::{Result, ServiceError};

const LOOK: Duration = Duration::from_secs(1);

/// What a request waits for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Watched {
    MergeRequest(Uuid),
    WorkOrder(Uuid),
}

/// The waiting requests of this process.
#[derive(Debug, Default)]
pub struct Waits(Mutex<State>);

#[derive(Debug, Default)]
struct State {
    watched: HashMap<Watched, Entry>,
    by_account: HashMap<Uuid, u32>,
    is_looking: bool,
    is_closing: bool,
}

#[derive(Debug)]
struct Entry {
    waiting: usize,
    signal: watch::Sender<String>,
}

impl Entry {
    fn tell(&self, signal: String) {
        self.signal.send_if_modified(|old| {
            let is_new = *old != signal;
            *old = signal;
            is_new
        });
    }
}

impl Waits {
    fn state(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Ends all waits, so that the server can stop.
    pub fn close(&self) {
        let mut state = self.state();
        state.is_closing = true;
        state.watched.clear();
    }

    /// `None` if the account has `most` already.
    fn begin(
        self: &Arc<Self>,
        account: Uuid,
        most: u32,
        watched: Watched,
        signal: String,
    ) -> Option<Wait> {
        let mut state = self.state();
        let count = state.by_account.entry(account).or_default();
        if *count >= most {
            return None;
        }
        *count += 1;
        let receiver = if state.is_closing {
            watch::channel(signal.clone()).1
        } else {
            let entry = state.watched.entry(watched).or_insert_with(|| Entry {
                waiting: 0,
                signal: watch::channel(signal.clone()).0,
            });
            entry.waiting += 1;
            entry.tell(signal.clone());
            entry.signal.subscribe()
        };
        Some(Wait {
            waits: Arc::clone(self),
            account,
            watched,
            receiver,
            seen: signal,
        })
    }

    /// Whether someone has to look from now on.
    fn starts_looking(&self) -> bool {
        !std::mem::replace(&mut self.state().is_looking, true)
    }

    /// What to look at, or `None` if nobody waits anymore.
    fn to_look_at(&self) -> Option<Vec<Watched>> {
        let mut state = self.state();
        if state.watched.is_empty() {
            state.is_looking = false;
            return None;
        }
        Some(state.watched.keys().copied().collect())
    }
}

/// A request that waits. It counts until it's dropped, which also happens
/// when the client hangs up.
#[derive(Debug)]
pub struct Wait {
    waits: Arc<Waits>,
    account: Uuid,
    watched: Watched,
    receiver: watch::Receiver<String>,
    seen: String,
}

impl Wait {
    /// Whether it's worth reading again before `end`. If not, the time is
    /// over or the server stops.
    pub async fn has_news(&mut self, end: Instant) -> bool {
        let news = self.receiver.wait_for(|signal| *signal != self.seen);
        let news = timeout_at(end, news).await;
        match news {
            Ok(Ok(signal)) => {
                self.seen.clone_from(&signal);
                true
            }
            _ => false,
        }
    }
}

impl Drop for Wait {
    fn drop(&mut self) {
        let mut state = self.waits.state();
        if let Some(count) = state.by_account.get_mut(&self.account) {
            *count = count.saturating_sub(1);
            if *count == 0 {
                state.by_account.remove(&self.account);
            }
        }
        if let Some(entry) = state.watched.get_mut(&self.watched) {
            entry.waiting = entry.waiting.saturating_sub(1);
            if entry.waiting == 0 {
                state.watched.remove(&self.watched);
            }
        }
    }
}

impl Services {
    /// For whoever can read the merge request.
    pub async fn watched_mr(
        &self,
        subject: &Subject,
        (ns, repo): (&str, &str),
        number: i32,
    ) -> Result<Watched> {
        let (_, mr) = self.mr(subject, ns, repo, number).await?;
        Ok(Watched::MergeRequest(*mr.id.as_uuid()))
    }

    /// For whoever can read the work order.
    pub async fn watched_work_order(
        &self,
        subject: &Subject,
        (ns, repo): (&str, &str),
        number: i32,
    ) -> Result<Watched> {
        let (a, view) = self.work_order(subject, (ns, repo), number).await?;
        if !a.can(subject, Action::RepoRead) {
            return Err(ServiceError::Forbidden);
        }
        Ok(Watched::WorkOrder(view.order.id))
    }

    /// Begins to wait. What changes from here on isn't missed. `None` if
    /// the account has too many waiting requests already.
    pub async fn begin_wait(&self, subject: &Subject, watched: Watched) -> Result<Option<Wait>> {
        let account = match subject {
            Subject::User { id, .. } => *id.as_uuid(),
            Subject::Job { id, .. } => *id,
            _ => return Err(ServiceError::Unauthenticated),
        };
        let signal = signals(&self.pool, &[watched]).await?.pop();
        let signal = signal.map(|(_, signal)| signal).unwrap_or_default();
        let most = self.config.limits.agent_waits_per_user;
        let wait = self.agent_waits.begin(account, most, watched, signal);
        if wait.is_some() && self.agent_waits.starts_looking() {
            tokio::spawn(look(Arc::clone(&self.agent_waits), self.pool.clone()));
        }
        Ok(wait)
    }
}

/// Looks for all that wait, until nobody does.
async fn look(waits: Arc<Waits>, pool: PgPool) {
    loop {
        sleep(LOOK).await;
        let Some(watched) = waits.to_look_at() else {
            return;
        };
        match signals(&pool, &watched).await {
            Ok(signals) => {
                let state = waits.state();
                for (watched, signal) in signals {
                    if let Some(entry) = state.watched.get(&watched) {
                        entry.tell(signal);
                    }
                }
            }
            Err(e) => tracing::warn!(error = %e, "looking for changes that agents wait for failed"),
        }
    }
}

async fn signals(pool: &PgPool, all: &[Watched]) -> Result<Vec<(Watched, String)>> {
    let (mut mrs, mut orders) = (Vec::new(), Vec::new());
    for watched in all {
        match watched {
            Watched::MergeRequest(id) => mrs.push(*id),
            Watched::WorkOrder(id) => orders.push(*id),
        }
    }
    let mut found = Vec::with_capacity(all.len());
    if !mrs.is_empty() {
        let signals = db::merge_requests(pool, &mrs).await?.into_iter();
        found.extend(signals.map(|(id, signal)| (Watched::MergeRequest(id), signal)));
    }
    if !orders.is_empty() {
        let signals = db::work_orders(pool, &orders).await?.into_iter();
        found.extend(signals.map(|(id, signal)| (Watched::WorkOrder(id), signal)));
    }
    Ok(found)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn begin(waits: &Arc<Waits>, account: u128, signal: &str) -> Option<Wait> {
        let watched = Watched::MergeRequest(Uuid::from_u128(7));
        waits.begin(Uuid::from_u128(account), 2, watched, signal.to_owned())
    }

    fn tell(waits: &Waits, signal: &str) {
        for entry in waits.state().watched.values() {
            entry.tell(signal.to_owned());
        }
    }

    #[tokio::test]
    async fn all_that_wait_learn_of_a_change_once() {
        let waits = Arc::new(Waits::default());
        let mut both = [1, 2].map(|account| begin(&waits, account, "a").unwrap());
        tell(&waits, "b");
        let end = Instant::now() + Duration::from_millis(200);
        for wait in &mut both {
            assert!(wait.has_news(end).await);
            assert!(!wait.has_news(end).await, "nothing new since");
        }
        assert!(Instant::now() >= end);
    }

    #[tokio::test]
    async fn an_account_has_only_so_many_at_a_time() {
        let waits = Arc::new(Waits::default());
        let (first, second) = (begin(&waits, 1, "a"), begin(&waits, 1, "a"));
        assert!(first.is_some() && second.is_some());
        assert!(begin(&waits, 1, "a").is_none());
        assert!(begin(&waits, 2, "a").is_some(), "others aren't concerned");
        drop(first);
        assert!(begin(&waits, 1, "a").is_some());
        drop(second);
        assert!(waits.to_look_at().is_none(), "nobody waits");
        assert!(waits.state().by_account.is_empty());
    }

    #[tokio::test]
    async fn nobody_holds_up_a_server_that_stops() {
        let waits = Arc::new(Waits::default());
        let mut wait = begin(&waits, 1, "a").unwrap();
        waits.close();
        let (start, end) = (Instant::now(), Instant::now() + Duration::from_secs(50));
        assert!(!wait.has_news(end).await);
        assert!(!begin(&waits, 1, "a").unwrap().has_news(end).await);
        assert!(start.elapsed() < Duration::from_secs(5));
    }
}
