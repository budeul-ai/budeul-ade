//! One read-only monitor per listener observes commits made by all supervisors.
//! Subscribers share a coalescing wake-up, never a backlog of private output.
use super::Ade;
use crate::{
    Result,
    authorization::{APPROVALS, EVENTS, TURN_STATUS},
    config::{Config, Grant},
    store::events::{Head, Monitor},
};
use rmcp::{ErrorData, model::SubscriptionFilter, service::SubscriptionContext};
use std::{
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::sync::{Semaphore, watch};

#[derive(Clone, PartialEq, Eq)]
pub(super) enum Signal {
    Idle,
    Update(Head),
    Invalid,
    Stop,
}

pub(super) struct Hub {
    signal: watch::Sender<Signal>,
    streams: Semaphore,
}

impl Hub {
    pub fn start(cfg: Arc<Config>, writer: Arc<Mutex<crate::store::Store>>) -> Result<Arc<Self>> {
        let mut db = Monitor::open(&cfg)?;
        let hub = Arc::new(Self {
            signal: watch::Sender::new(Signal::Idle),
            streams: Semaphore::new(8),
        });
        let worker = Arc::downgrade(&hub);
        tokio::spawn(async move {
            let mut recovery = Instant::now();
            loop {
                tokio::time::sleep(Duration::from_millis(100)).await;
                let Some(hub) = worker.upgrade() else { break };
                if hub.stopping() {
                    break;
                }
                if hub.signal.receiver_count() == 0 {
                    continue;
                }
                let config = cfg.clone();
                // A push-only client might never issue another read. Reuse
                // reconciliation to surface a lost supervisor on the stream.
                // Never wait for the writer when a mutation is in progress.
                let inspect = (Instant::now() >= recovery).then(|| {
                    recovery = Instant::now() + Duration::from_secs(1);
                    writer.clone()
                });
                let sampled = tokio::task::spawn_blocking(move || {
                    let result = db.sample(&config).and_then(|head| {
                        if let Some(writer) = inspect
                            && let Ok(mut store) = writer.try_lock()
                        {
                            store.recover_if_needed(&config)?;
                        }
                        Ok(head)
                    });
                    (db, result)
                })
                .await;
                let Ok((monitor, result)) = sampled else {
                    hub.stop();
                    break;
                };
                db = monitor;
                let next = result.map_or(Signal::Invalid, Signal::Update);
                hub.signal.send_if_modified(|last| {
                    if *last == Signal::Stop || *last == next {
                        false
                    } else {
                        *last = next;
                        true
                    }
                });
            }
        });
        Ok(hub)
    }
    pub fn subscribe(&self) -> watch::Receiver<Signal> {
        self.signal.subscribe()
    }
    pub fn stop(&self) {
        self.signal.send_replace(Signal::Stop);
    }
    pub fn stopping(&self) -> bool {
        *self.signal.borrow() == Signal::Stop
    }
}

pub fn accepted(requested: &SubscriptionFilter, allowed: Vec<&str>) -> SubscriptionFilter {
    let mut filter = SubscriptionFilter::builder();
    if let Some(uris) = &requested.resource_subscriptions {
        for uri in allowed {
            if uris.iter().any(|value| value == uri) {
                filter = filter.resource_subscription(uri);
            }
        }
    }
    filter.build()
}

impl Ade {
    async fn authorized(&self, grant: &Grant) -> bool {
        let cfg = self.cfg.clone();
        let grant = grant.clone();
        let authority = self.authority.clone();
        tokio::task::spawn_blocking(move || authority.permits(&cfg, &grant).unwrap_or(false))
            .await
            .unwrap_or(false)
    }

    pub(super) async fn observe(
        &self,
        ctx: SubscriptionContext,
        grant: Grant,
    ) -> std::result::Result<(), ErrorData> {
        let Some(uris) = &ctx.accepted().resource_subscriptions else {
            return Ok(());
        };
        if uris.is_empty() {
            return Ok(());
        }
        let allowed = grant.resources(&self.cfg);
        if uris.iter().any(|uri| !allowed.contains(&uri.as_str())) {
            return Err(ErrorData::invalid_request("tool_disabled", None));
        }
        let _permit = self
            .hub
            .streams
            .try_acquire()
            .map_err(|_| ErrorData::internal_error("subscription_limit", None))?;
        let mut changes = self.hub.subscribe();
        // A commit can land between acknowledging the subscription and
        // registering this receiver. Include the current sampled head.
        if uris.iter().any(|uri| uri == TURN_STATUS)
            && matches!(&*changes.borrow(), Signal::Update(head) if head.epoch == grant.epoch)
        {
            changes.mark_changed();
        }
        let mut last = Head::default();
        let sink = ctx.sink();
        // A busy event journal must not reset the timer for a client that
        // only watches approvals. No notification may skip its own recheck.
        let period = Duration::from_secs(1);
        let mut recheck = tokio::time::interval_at(tokio::time::Instant::now() + period, period);
        recheck.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            if self.hub.stopping() {
                break;
            }
            tokio::select! {
                _=ctx.cancelled()=>break,
                wake=changes.changed()=>if wake.is_err(){break;},
                _=recheck.tick()=> {
                    if !self.authorized(&grant).await{break;}
                    continue
                }
            }
            let next = match changes.borrow_and_update().clone() {
                Signal::Update(head) if head.epoch == grant.epoch => head,
                // The shared monitor sleeps with no subscribers. A cached
                // sample (or one already in flight during handoff) can predate
                // this grant. A newer epoch still terminates an old stream.
                Signal::Update(head) if head.epoch < grant.epoch => continue,
                Signal::Idle => continue,
                _ => break,
            };
            for uri in uris {
                let changed = match uri.as_str() {
                    EVENTS => last.last != next.last,
                    TURN_STATUS => last.turn != next.turn || last.pending != next.pending,
                    APPROVALS => last.pending != next.pending,
                    _ => false,
                };
                if changed {
                    if self.hub.stopping() || !self.authorized(&grant).await {
                        return Ok(());
                    }
                    let sent = tokio::time::timeout(
                        Duration::from_secs(2),
                        sink.notify_resource_updated(uri.clone()),
                    )
                    .await;
                    if !matches!(sent, Ok(Ok(()))) {
                        return Ok(());
                    }
                }
            }
            last = next;
        }
        Ok(())
    }
}
