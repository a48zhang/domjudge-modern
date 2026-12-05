//! Native contest-clock presentation actions, owned by the local socket registry.
use std::{
    cmp::Reverse,
    collections::{BTreeSet, BinaryHeap},
    sync::{Arc, OnceLock},
    time::Duration,
};

use chrono::{DateTime, Utc};
use serde_json::{json, Map, Value};
use tokio::{sync::mpsc, time::Instant};

use super::{uid, NativeCatalog, Permission, Sessions};
use crate::{Cds, Error};

type Pending = (Instant, BTreeSet<u32>, String);

#[derive(Clone, Default)]
pub(super) struct Scheduler(Arc<OnceLock<mpsc::UnboundedSender<Pending>>>);

impl Scheduler {
    pub(super) async fn register(
        &self,
        sessions: &Sessions,
        cds: &Cds,
        catalog: &NativeCatalog,
        targets: &Value,
        props: &Map<String, Value>,
    ) -> Result<(), Error> {
        let changes = props
            .iter()
            .filter_map(|(key, value)| {
                let stamp = key.strip_prefix("time:")?.strip_suffix(":presentation")?;
                Some((
                    Offset::parse(stamp)?,
                    catalog.approved(value.as_str(), "1000|")?,
                ))
            })
            .collect::<Vec<_>>();
        if changes.is_empty() {
            return Ok(());
        }
        let Some((contest, ids)) = sessions.timing_roster(targets) else {
            return Ok(());
        };
        let metadata: Option<Value> = sqlx::query_scalar(
            "SELECT body FROM cds_entities
             WHERE contest_id=$1 AND surface='restricted' AND kind='contest' AND external_id=''",
        )
        .bind(&contest)
        .fetch_optional(&cds.db)
        .await?;
        let Some(metadata) = metadata else {
            return Ok(());
        };
        let wall_now = Utc::now().timestamp_millis();
        let now = Instant::now();
        for (offset, selector) in changes {
            if let Some(delay) = offset.delay(&metadata, wall_now) {
                let queue = self.0.get_or_init(|| {
                    let (send, receive) = mpsc::unbounded_channel();
                    let active = Arc::downgrade(&sessions.clients);
                    tokio::spawn(async move {
                        let mut receive = receive;
                        let mut timers = BinaryHeap::<Reverse<Pending>>::new();
                        loop {
                            let deadline = timers.peek().map(|entry| entry.0.0);
                            tokio::select! {
                                next = receive.recv() => {
                                    let Some(next) = next else { break };
                                    timers.push(Reverse(next));
                                }
                                _ = wait_until(deadline) => {
                                    let Some(Reverse((_, ids, selector))) = timers.pop() else { continue };
                                    let Some(clients) = active.upgrade() else { break };
                                    Sessions::deliver_to(
                                        &clients,
                                        &ids,
                                        Permission::Display,
                                        json!({"type":"properties","props":{"presentation":selector}}),
                                        false,
                                    );
                                }
                            }
                        }
                    });
                    send
                });
                let _ = queue.send((now + delay, ids.clone(), selector));
            }
        }
        Ok(())
    }
}

async fn wait_until(deadline: Option<Instant>) {
    match deadline {
        Some(deadline) => tokio::time::sleep_until(deadline).await,
        None => std::future::pending().await,
    }
}

enum Offset {
    Elapsed(u32),
    BeforeEnd(u32),
}

impl Offset {
    fn parse(text: &str) -> Option<Self> {
        // Upstream's relative-to-now expression (+N) does not implement the
        // Admin's stated wall-clock semantics. Only contest-clock options apply.
        let (digits, before_end) = text.strip_suffix('e').map_or((text, false), |n| (n, true));
        if !digits.bytes().all(|byte| byte.is_ascii_digit()) {
            return None;
        }
        let ms = digits.parse::<i32>().ok()? as u32;
        Some(if before_end {
            Self::BeforeEnd(ms)
        } else {
            Self::Elapsed(ms)
        })
    }

    fn delay(self, contest: &Value, now: i64) -> Option<Duration> {
        let start = DateTime::parse_from_rfc3339(contest["start_time"].as_str()?)
            .ok()?
            .timestamp_millis();
        let elapsed = match self {
            Self::Elapsed(ms) => i64::from(ms),
            Self::BeforeEnd(ms) => {
                duration_ms(contest["duration"].as_str()?)?.checked_sub(i64::from(ms))?
            }
        };
        let multiplier = contest["time_multiplier"].as_f64().unwrap_or(1.0);
        if multiplier <= 0.0 {
            return None;
        }
        // The pinned reference schedules at whole-second precision.
        let delta = ((elapsed as f64 / multiplier) as i64)
            .checked_add(start)?
            .checked_sub(now)?;
        Some(Duration::from_secs((delta / 1000).max(0) as u64))
    }
}

fn duration_ms(text: &str) -> Option<i64> {
    let (hours, rest) = text.split_once(':')?;
    let (minutes, seconds) = rest.split_once(':')?;
    let (seconds, millis) = seconds.split_once('.').unwrap_or((seconds, "000"));
    let hours = i64::from(hours.parse::<u32>().ok()?);
    let minutes = i64::from(minutes.parse::<u8>().ok()?);
    let seconds = i64::from(seconds.parse::<u8>().ok()?);
    if minutes > 59 || seconds > 59 || millis.len() != 3 {
        return None;
    }
    Some(((hours * 60 + minutes) * 60 + seconds) * 1000 + i64::from(millis.parse::<u16>().ok()?))
}

fn contest_id(details: &Map<String, Value>) -> Option<&str> {
    details.get("contest.ids")?.as_array()?.first()?.as_str()
}

impl Sessions {
    fn timing_roster(&self, targets: &Value) -> Option<(String, BTreeSet<u32>)> {
        let active = self.clients.lock().unwrap();
        let displays = targets.as_array()?.iter().filter_map(|target| {
            let id = uid(target.as_str()?)?;
            let client = active
                .get(&id)
                .filter(|client| client.permission == Permission::Display)?;
            Some((id, contest_id(&client.details)?))
        });
        let mut displays = displays.peekable();
        let contest = displays.peek().map(|(_, contest)| *contest)?;
        let ids = displays
            .filter_map(|(id, id_contest)| (id_contest == contest).then_some(id))
            .collect();
        Some((contest.to_owned(), ids))
    }
}
