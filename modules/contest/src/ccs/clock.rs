use chrono::{DateTime, Utc};
use serde_json::{json, Value};

type Instant = DateTime<Utc>;
const FIELDS: [&str; 6] = [
    "started",
    "ended",
    "frozen",
    "thawed",
    "finalized",
    "end_of_updates",
];

#[derive(Default, sqlx::FromRow)]
pub(super) struct Clock {
    pub(super) start_time_enabled: bool,
    pub(super) start_time: Option<Instant>,
    pub(super) freeze_time: Option<Instant>,
    pub(super) end_time: Option<Instant>,
    pub(super) unfreeze_time: Option<Instant>,
    pub(super) started_at: Option<Instant>,
    pub(super) frozen_at: Option<Instant>,
    pub(super) ended_at: Option<Instant>,
    pub(super) thawed_at: Option<Instant>,
    pub(super) finalized_at: Option<Instant>,
}

impl Clock {
    fn configured(&self, actual: Option<Instant>, scheduled: Option<Instant>) -> Option<Instant> {
        actual.or(if self.start_time_enabled {
            scheduled
        } else {
            None
        })
    }

    fn times(&self) -> [Option<Instant>; 5] {
        [
            self.configured(self.started_at, self.start_time),
            self.configured(self.ended_at, self.end_time),
            self.configured(self.frozen_at, self.freeze_time),
            self.configured(self.thawed_at, self.unfreeze_time),
            self.finalized_at,
        ]
    }

    // Each dependency must be due when its dependent field becomes visible.
    // If configured times are out of order, retain the original field value.
    fn eligibility(times: [Option<Instant>; 5]) -> [Option<Instant>; 5] {
        let [start, end, freeze, thaw, finalize] = times;
        let after = |time: Option<Instant>, prerequisite: Option<Instant>| {
            time.zip(prerequisite).map(|(a, b)| a.max(b))
        };
        let end = after(end, start);
        let freeze = after(freeze, start);
        [
            start,
            end,
            freeze,
            after(thaw, freeze),
            after(finalize, end),
        ]
    }

    pub(super) fn next_due(&self, now: Instant) -> Option<Instant> {
        Self::eligibility(self.times())
            .into_iter()
            .flatten()
            .filter(|time| *time > now)
            .min()
    }

    pub(super) fn state(&self, now: Instant) -> Value {
        let Some((field, mut data)) = self.milestones(now).pop() else {
            return empty_frame();
        };
        // DOMjudge's state resource uses the finalization time unless the
        // freeze itself happened afterwards; feed termination is a separate event.
        if field == "end_of_updates" && !data["thawed"].is_null() {
            let [_, _, freeze, thaw, finalized] = self.times();
            data["end_of_updates"] = json!(if freeze > finalized { thaw } else { finalized });
        }
        data
    }

    pub(super) fn milestones(&self, now: Instant) -> Vec<(&'static str, Value)> {
        let times = self.times();
        let eligible = Self::eligibility(times);
        let mut due: Vec<_> = eligible
            .into_iter()
            .enumerate()
            .filter_map(|(i, time)| time.filter(|t| *t <= now).map(|t| (t, i)))
            .collect();
        // Stable CCS field order for timestamps shared by multiple milestones.
        due.sort_unstable();
        let mut data = empty_frame();
        let mut result = Vec::with_capacity(due.len() + 1);
        for (_, i) in due {
            data[FIELDS[i]] = json!(times[i]);
            result.push((FIELDS[i], data.clone()));
        }
        if let Some(finalized) = times[4].filter(|_| !data["finalized"].is_null()) {
            let terminal = if !data["thawed"].is_null() {
                times[3].map(|thawed| finalized.max(thawed))
            } else {
                data["frozen"].is_null().then_some(finalized)
            };
            if let Some(terminal) = terminal {
                data["end_of_updates"] = json!(terminal);
                result.push(("end_of_updates", data));
            }
        }
        result
    }
}

fn empty_frame() -> Value {
    Value::Object(
        FIELDS
            .into_iter()
            .map(|f| (f.into(), Value::Null))
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(seconds: i64) -> Instant {
        DateTime::from_timestamp(seconds, 0).unwrap()
    }

    #[test]
    fn clock_advances_at_boundaries_with_cumulative_order() {
        let clock = Clock {
            start_time_enabled: true,
            start_time: Some(at(10)),
            freeze_time: Some(at(20)),
            end_time: Some(at(20)),
            unfreeze_time: Some(at(40)),
            finalized_at: Some(at(30)),
            ..Default::default()
        };
        assert_eq!(clock.state(at(9)), empty_frame());
        assert_eq!(clock.next_due(at(9)), Some(at(10)));
        assert_eq!(clock.next_due(at(10)), Some(at(20)));
        let frames = clock.milestones(at(20));
        assert_eq!(
            frames.iter().map(|(key, _)| *key).collect::<Vec<_>>(),
            ["started", "ended", "frozen"]
        );
        assert_eq!(frames[1].1["started"], json!(at(10)));
        assert_eq!(frames[1].1["ended"], json!(at(20)));
        assert!(frames[1].1["frozen"].is_null());
        assert!(clock.state(at(30))["end_of_updates"].is_null());
        assert_eq!(clock.state(at(40))["end_of_updates"], json!(at(30)));
        let (terminal, data) = clock.milestones(at(40)).pop().unwrap();
        assert_eq!(terminal, "end_of_updates");
        assert_eq!(data["end_of_updates"], json!(at(40)));
        assert_eq!(clock.next_due(at(40)), None);
    }

    #[test]
    fn dependencies_hide_events_and_actual_values_override_schedule() {
        let mut clock = Clock {
            start_time: Some(at(10)),
            freeze_time: Some(at(5)),
            unfreeze_time: Some(at(35)),
            ended_at: Some(at(20)),
            finalized_at: Some(at(25)),
            ..Default::default()
        };
        assert!(clock.milestones(at(50)).is_empty());
        assert_eq!(clock.next_due(at(0)), None);
        clock.started_at = Some(at(12));
        assert_eq!(clock.state(at(25))["end_of_updates"], json!(at(25)));
        clock.start_time_enabled = true;
        assert_eq!(clock.state(at(10)), empty_frame());
        let frames = clock.milestones(at(12));
        assert_eq!(frames[0].0, "started");
        assert_eq!(frames[0].1["started"], json!(at(12)));
        assert_eq!(frames[1].0, "frozen");
        assert_eq!(frames[1].1["frozen"], json!(at(5)));
    }
}
