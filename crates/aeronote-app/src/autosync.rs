use std::{collections::BTreeMap, net::SocketAddr, time::Duration};

use aeronote_domain::{DomainError, DomainResult, PeerId};
use chrono::{DateTime, Utc};
use tokio::{sync::broadcast::error::RecvError, task::JoinSet, time::Instant};

use crate::AeroNoteEngine;

const DEBOUNCE: Duration = Duration::from_millis(450);
const MAX_WAIT: Duration = Duration::from_secs(3);
const RECONCILE: Duration = Duration::from_secs(60);

#[derive(Debug)]
struct Schedule {
    due: Instant,
    dirty_since: Option<Instant>,
    running: bool,
    failures: u32,
}

impl Schedule {
    fn new(now: Instant) -> Self {
        Self {
            due: now,
            dirty_since: None,
            running: false,
            failures: 0,
        }
    }
    fn after_reconcile(now: Instant) -> Self {
        Self {
            due: now + RECONCILE,
            dirty_since: None,
            running: false,
            failures: 0,
        }
    }
    fn edited(&mut self, now: Instant) {
        let start = *self.dirty_since.get_or_insert(now);
        self.due = (now + DEBOUNCE).min(start + MAX_WAIT);
    }
    fn begin(&mut self, now: Instant) -> bool {
        if self.running || self.due > now {
            return false;
        }
        self.running = true;
        self.dirty_since = None;
        true
    }
    fn complete(&mut self, now: Instant, success: bool) {
        self.running = false;
        self.failures = if success {
            0
        } else {
            (self.failures + 1).min(5)
        };
        if self.dirty_since.is_none() {
            self.due = now
                + if success {
                    RECONCILE
                } else {
                    Duration::from_secs(1 << self.failures)
                };
        }
    }
}

impl AeroNoteEngine {
    /// An empty address restores LAN-only discovery. Explicit routes never change peer trust.
    pub fn set_remote_address(&self, id: &PeerId, address: &str) -> DomainResult<()> {
        if !self.paired_peers()?.iter().any(|p| &p.id == id) {
            return Err(DomainError::InvalidInput("Select a paired device".into()));
        }
        let address = address.trim();
        if !address.is_empty() {
            parse_address(address)?;
        }
        self.update_settings(|s| {
            if address.is_empty() {
                s.remote_addresses.remove(id.as_str());
            } else {
                s.remote_addresses
                    .insert(id.as_str().into(), address.into());
            }
        })?;
        Ok(())
    }

    pub(crate) async fn remote_addrs(
        &self,
        id: &PeerId,
        direct: Option<Vec<SocketAddr>>,
    ) -> DomainResult<Option<Vec<SocketAddr>>> {
        if direct.is_some() {
            return Ok(direct);
        }
        let settings = self.settings()?;
        let Some(address) = settings.remote_addresses.get(id.as_str()) else {
            return Ok(None);
        };
        let mut local = self
            .active_sync_node()
            .map_or_else(Vec::new, |node| node.discovered_addrs(id));
        let (host, port) = parse_address(address)?;
        let result = tokio::time::timeout(
            Duration::from_secs(4),
            tokio::net::lookup_host((host, port)),
        )
        .await;
        let addresses: Vec<_> = match result {
            Ok(Ok(iter)) => iter.collect(),
            _ => Vec::new(),
        };
        if addresses.is_empty() && local.is_empty() {
            return Err(DomainError::PeerUnreachable(format!("Cannot reach {host}")));
        }
        local.extend(addresses);
        Ok(Some(local))
    }

    /// The persisted manifest is the queue. Every fresh start or rediscovery reconciles it,
    /// even if the previous process exited between committing a note and sending it.
    pub fn start_auto_sync(&self) {
        if let Ok(mut task) = self.inner.sync_task.lock() {
            if task.as_ref().is_some_and(|t| !t.is_finished()) {
                return;
            }
            let engine = self.clone();
            *task = Some(tokio::spawn(async move {
                engine.run_scheduler().await;
            }));
        }
    }

    pub fn stop_auto_sync(&self) {
        if let Ok(mut task) = self.inner.sync_task.lock()
            && let Some(handle) = task.take()
        {
            handle.abort();
        }
    }

    async fn run_scheduler(&self) {
        let mut dirty_rx = self.inner.sync_dirty_tx.subscribe();
        let mut plans = BTreeMap::<PeerId, Schedule>::new();
        let mut jobs = JoinSet::new();
        let started_at = Utc::now();
        let mut last_local_dirty: Option<DateTime<Utc>> = None;
        let mut clock = tokio::time::interval(Duration::from_millis(200));
        clock.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            tokio::select! {
                dirty = dirty_rx.recv() => match dirty {
                    Ok(None) | Err(RecvError::Lagged(_)) => {
                        let now = Instant::now();
                        last_local_dirty = Some(Utc::now());
                        for plan in plans.values_mut() {
                            plan.edited(now);
                        }
                    }
                    Ok(Some(source_peer)) => {
                        let now = Instant::now();
                        for (peer_id, plan) in &mut plans {
                            if peer_id != &source_peer {
                                plan.edited(now);
                            }
                        }
                    }
                    Err(RecvError::Closed) => break,
                },
                Some(done) = jobs.join_next(), if !jobs.is_empty() => {
                    match done {
                        Ok((id, success)) => {
                            if let Some(plan) = plans.get_mut(&id) {
                                plan.complete(Instant::now(), success);
                            }
                        }
                        Err(err) => {
                            tracing::warn!("Auto-sync task failed: {err}");
                            plans.clear();
                        }
                    }
                },
                _ = clock.tick() => self.schedule_ready(&mut plans, &mut jobs, started_at, last_local_dirty),
            }
        }
    }

    fn schedule_ready(
        &self,
        plans: &mut BTreeMap<PeerId, Schedule>,
        jobs: &mut JoinSet<(PeerId, bool)>,
        started_at: DateTime<Utc>,
        last_local_dirty: Option<DateTime<Utc>>,
    ) {
        let Ok(settings) = self.settings() else {
            return;
        };
        if !settings.auto_sync_wifi {
            plans.clear();
            return;
        }
        let Ok(mut peers) = self.all_lan_peers() else {
            return;
        };
        peers.retain(|p| {
            p.paired && (p.online || settings.remote_addresses.contains_key(p.id.as_str()))
        });
        plans.retain(|id, plan| plan.running || peers.iter().any(|p| &p.id == id));
        let now = Instant::now();
        for peer in peers {
            let id = peer.id;
            let recently_synced_in_session = peer.last_synced_at.is_some_and(|synced_at| {
                synced_at > started_at && last_local_dirty.is_none_or(|dirty| synced_at >= dirty)
            });
            let plan = plans.entry(id.clone()).or_insert_with(|| {
                if recently_synced_in_session {
                    Schedule::after_reconcile(now)
                } else {
                    Schedule::new(now)
                }
            });
            if plan.begin(now) {
                let engine = self.clone();
                jobs.spawn(async move {
                    let result = engine.sync_with_peer(&id, None).await;
                    if let Err(e) = &result {
                        tracing::debug!("Automatic sync with {id} failed: {e}");
                    }
                    (id, result.is_ok())
                });
            }
        }
    }
}

fn parse_address(address: &str) -> DomainResult<(&str, u16)> {
    let invalid =
        || DomainError::InvalidInput("Enter a hostname or IPv4 address with optional port".into());
    let (host, port) = if let Some((name, n)) = address.split_once(':') {
        (name, n.parse::<u16>().map_err(|_| invalid())?)
    } else {
        (address, aeronote_sync::engine::DEFAULT_LAN_PORT)
    };
    if port == 0
        || host.len() > 253
        || host.split('.').any(|label| {
            label.is_empty()
                || label.len() > 63
                || !label
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || c == b'-')
        })
    {
        return Err(invalid());
    }
    Ok((host, port))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn virtual_clock_edit_during_round_retry_and_starvation() {
        let now = Instant::now();
        let mut plan = Schedule::new(now);
        assert!(plan.begin(now));
        plan.edited(now);
        assert!(!plan.begin(now + DEBOUNCE));
        plan.complete(now, true);
        assert!(plan.begin(now + DEBOUNCE));
        plan.complete(now + DEBOUNCE, false);
        assert!(!plan.begin(now + Duration::from_secs(1)));
        assert!(plan.begin(now + MAX_WAIT));
        plan.complete(now + MAX_WAIT, true);
        for i in 0..30 {
            plan.edited(now + MAX_WAIT + Duration::from_millis(i * 100));
        }
        assert!(plan.begin(now + MAX_WAIT * 2));
    }
}
