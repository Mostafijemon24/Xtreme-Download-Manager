//! Download queues and the scheduler: priorities, per-queue limits, sequential mode,
//! daily/weekly/one-off start and stop times, and the global "maximum active" limit.

use crate::core::Core;
use crate::model::{Queue, Schedule};
use chrono::{Datelike, Local, NaiveTime, Timelike};
use std::sync::Arc;

fn parse_hm(s: &Option<String>) -> Option<NaiveTime> {
    s.as_deref().and_then(|t| NaiveTime::parse_from_str(t.trim(), "%H:%M").ok())
}

/// Is `now` inside the schedule's window?
pub fn in_window(s: &Schedule, now: chrono::DateTime<Local>) -> bool {
    if !s.enabled {
        return false;
    }
    let day_ok = match s.repeat.as_str() {
        "once" => s.once_date.as_deref() == Some(&now.format("%Y-%m-%d").to_string()),
        "weekly" => s.days.is_empty() || s.days.contains(&(now.weekday().num_days_from_sunday() as u8)),
        _ => true,
    };
    if !day_ok {
        return false;
    }
    let Some(start) = parse_hm(&s.start) else { return false };
    let t = NaiveTime::from_hms_opt(now.hour(), now.minute(), 0).unwrap();
    match parse_hm(&s.stop) {
        Some(stop) if stop > start => t >= start && t < stop,
        Some(stop) if stop < start => t >= start || t < stop, // overnight
        _ => t >= start && t < start + chrono::Duration::minutes(1),
    }
}

impl Core {
    /// Start waiting downloads while respecting limits. Safe to call often.
    pub fn dispatch(self: &Arc<Self>) {
        if self.license.require_entitled().is_err() {
            return;
        }
        let max_active = self.settings().max_active as usize;
        let queues = self.db.load_queues().unwrap_or_default();
        let all = self.all();
        let mut running = self.running_count();
        let mut waiting: Vec<_> = all.iter().filter(|d| d.status == "queued" && !self.is_running(d.id)).collect();
        let prio = |qid: Option<i64>| qid.and_then(|q| queues.iter().find(|x| x.id == q)).map(|q| q.priority).unwrap_or(i64::MAX);
        waiting.sort_by_key(|d| (std::cmp::Reverse(prio(d.queue_id)), d.queue_pos, d.id));
        for d in waiting {
            if running >= max_active {
                break;
            }
            if let Some(qid) = d.queue_id {
                let Some(q) = queues.iter().find(|q| q.id == qid) else { continue };
                if !q.running {
                    continue;
                }
                let limit = if q.sequential { 1 } else { q.max_concurrent.max(1) as usize };
                let active_in_q = all.iter().filter(|x| x.queue_id == Some(qid) && self.is_running(x.id)).count();
                if active_in_q >= limit {
                    continue;
                }
                if let Some(m) = &q.net_mode {
                    if d.net_mode.is_none() {
                        let m = m.clone();
                        self.update(d.id, |x| x.net_mode = Some(m));
                    }
                }
            }
            if self.start(d.id).is_ok() {
                running += 1;
            }
        }
    }

    pub fn start_queue(self: &Arc<Self>, id: i64) -> Result<(), String> {
        self.license.require_entitled()?;
        let mut q = self.db.load_queues().map_err(|e| e.to_string())?.into_iter().find(|q| q.id == id).ok_or("Queue not found")?;
        q.running = true;
        q.last_started = Some(crate::util::now());
        self.db.save_queue(&q).map_err(|e| e.to_string())?;
        for d in self.all().into_iter().filter(|d| d.queue_id == Some(id) && matches!(d.status.as_str(), "paused" | "failed")) {
            self.update(d.id, |x| x.status = "queued".into());
        }
        self.db.log_event("queue", None, &format!("Queue '{}' started", q.name));
        self.dispatch();
        Ok(())
    }

    pub fn stop_queue(self: &Arc<Self>, id: i64) -> Result<(), String> {
        let mut q = self.db.load_queues().map_err(|e| e.to_string())?.into_iter().find(|q| q.id == id).ok_or("Queue not found")?;
        q.running = false;
        self.db.save_queue(&q).map_err(|e| e.to_string())?;
        for d in self.all().into_iter().filter(|d| d.queue_id == Some(id) && (d.is_active() || d.status == "queued")) {
            self.pause(d.id);
            self.update(d.id, |x| {
                if x.status == "queued" {
                    x.status = "paused".into()
                }
            });
        }
        self.db.log_event("queue", None, &format!("Queue '{}' stopped", q.name));
        Ok(())
    }

    pub fn save_queue(&self, q: Queue) -> Result<i64, String> {
        if q.name.trim().is_empty() {
            return Err("Give the queue a name.".into());
        }
        if q.schedule.enabled && parse_hm(&q.schedule.start).is_none() {
            return Err("Choose a start time for the schedule.".into());
        }
        self.db.save_queue(&q).map_err(|e| e.to_string())
    }

    /// Runs every few seconds: schedule start/stop, then dispatch.
    pub fn scheduler_tick(self: &Arc<Self>) {
        let now = Local::now();
        let minute_key = now.format("%Y-%m-%d %H:%M").to_string();
        for q in self.db.load_queues().unwrap_or_default() {
            if !q.schedule.enabled {
                continue;
            }
            let inside = in_window(&q.schedule, now);
            let started_this_minute = q.last_started.map(|t| chrono::DateTime::from_timestamp(t, 0).map(|d| d.with_timezone(&Local).format("%Y-%m-%d %H:%M").to_string() == minute_key).unwrap_or(false)).unwrap_or(false);
            let at_start = parse_hm(&q.schedule.start).map(|s| s.hour() == now.hour() && s.minute() == now.minute()).unwrap_or(false);
            if inside && !q.running && at_start && !started_this_minute {
                let _ = self.start_queue(q.id);
                self.notify("Scheduled queue started", &q.name);
            }
            if q.running && q.schedule.stop.is_some() && !inside {
                let _ = self.stop_queue(q.id);
                self.notify("Scheduled queue stopped", &q.name);
            }
        }
        // Finished queues switch themselves off.
        let all = self.all();
        for mut q in self.db.load_queues().unwrap_or_default().into_iter().filter(|q| q.running) {
            let pending = all.iter().any(|d| d.queue_id == Some(q.id) && (d.status == "queued" || d.is_active()));
            if !pending && q.last_started.map(|t| crate::util::now() - t > 3).unwrap_or(true) {
                q.running = false;
                let _ = self.db.save_queue(&q);
                self.notify("Queue finished", &q.name);
                self.db.log_event("queue", None, &format!("Queue '{}' finished", q.name));
            }
        }
        self.dispatch();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;
    #[test]
    fn windows() {
        let s = Schedule { enabled: true, start: Some("22:00".into()), stop: Some("06:00".into()), days: vec![], repeat: "daily".into(), once_date: None };
        let at = |h, m| Local.with_ymd_and_hms(2026, 12, 4, h, m, 0).unwrap();
        assert!(in_window(&s, at(23, 0)));
        assert!(in_window(&s, at(3, 0)));
        assert!(!in_window(&s, at(12, 0)));
        let w = Schedule { enabled: true, start: Some("09:00".into()), stop: Some("17:00".into()), days: vec![1, 2, 3, 4, 5], repeat: "weekly".into(), once_date: None };
        // 2026-12-05 is a Saturday.
        assert!(!in_window(&w, Local.with_ymd_and_hms(2026, 12, 5, 10, 0, 0).unwrap()));
        assert!(in_window(&w, at(10, 0)));
    }
}
