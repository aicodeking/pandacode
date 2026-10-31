//! Cadence and trigger-trace wording for schedules.

use super::{TaskSchedule, TRACE_HEADER};

const DAY_NAMES: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];

/// Matches `cadence()` in `src/schedules-api.ts`.
pub(crate) fn cadence(schedule: &TaskSchedule) -> String {
    let time = schedule.time_of_day.as_deref().unwrap_or_default();
    let zone = schedule
        .timezone
        .as_deref()
        .filter(|zone| !zone.is_empty())
        .map(|zone| format!(" · {zone}"))
        .unwrap_or_default();
    match schedule.kind.as_str() {
        "once" => "Once".into(),
        "interval" => {
            let minutes = schedule.interval_minutes.unwrap_or_default();
            let plural = |n: i64, one: &str, many: &str| if n == 1 { one.to_owned() } else { format!("{n} {many}") };
            if minutes % 1440 == 0 {
                format!("Every {}", plural(minutes / 1440, "day", "days"))
            } else if minutes % 60 == 0 {
                format!("Every {}", plural(minutes / 60, "hour", "hours"))
            } else {
                format!("Every {minutes} min")
            }
        }
        "daily" => format!("Daily at {time}{zone}"),
        "weekdays" => format!("Weekdays at {time}{zone}"),
        "weekly" => {
            let days = schedule.days.iter().filter_map(|day| DAY_NAMES.get(*day as usize).copied()).collect::<Vec<_>>().join(", ");
            format!("{days} at {time}{zone}")
        }
        "cron" => {
            let expr = schedule.cron.as_deref().unwrap_or_default();
            format!("{expr}{zone}")
        }
        _ => format!("After “{}” {}", schedule.watch_session_title.as_deref().unwrap_or("a task"), if schedule.only_on_success { "succeeds" } else { "finishes" }),
    }
}

/// `cadence` in message wording: "every 30 min", "weekdays at 09:00", "once".
fn spoken_cadence(schedule: &TaskSchedule) -> String {
    let text = cadence(schedule);
    if schedule.kind == "weekly" {
        return text;
    }
    let mut chars = text.chars();
    chars.next().map(|first| first.to_lowercase().chain(chars).collect()).unwrap_or_default()
}

fn task_ref(title: Option<&str>, id: Option<&str>) -> String {
    format!("“{}” ({})", title.unwrap_or("a task"), id.unwrap_or("unknown"))
}

/// The exact text a fired schedule sends (format in docs/schedules.md); `schedule` is
/// already advanced, so `run_count` is this run.
pub(crate) fn message(schedule: &TaskSchedule, manual: bool, at: i64) -> String {
    let of = schedule.max_runs.map(|max| format!(" of {max}")).unwrap_or_default();
    let creator = schedule.created_by_session.as_deref();
    let own = creator == Some(schedule.session_id.as_str());
    let agent = schedule.created_by == "agent";
    let by = match (agent, own, creator) {
        (false, _, _) => "the user".to_owned(),
        (true, true, _) => "this thread's agent".to_owned(),
        (true, false, Some(id)) => format!("an agent in {}", task_ref(schedule.created_by_title.as_deref(), Some(id))),
        (true, false, None) => "an agent".to_owned(),
    };
    let manual_note = if manual { " · started with Run now" } else { "" };
    let watched = || task_ref(schedule.watch_session_title.as_deref(), schedule.watch_session_id.as_deref());
    let trigger = match schedule.trigger_ok {
        _ if manual => "Run now".to_owned(),
        Some(true) => format!("{} finished successfully", watched()),
        Some(false) => format!("{} finished with an error", watched()),
        None => "clock time reached".to_owned(),
    };
    let local = {
        use chrono::TimeZone;
        chrono::Local.timestamp_millis_opt(at).single().map(|time| time.format("%Y-%m-%d %H:%M").to_string()).unwrap_or_default()
    };
    let mut text = format!(
        "{}\n\n{TRACE_HEADER}: {}\nSchedule ID: {} · {} · run {}{of} · set by {by}{manual_note}\nTrigger: {trigger} · local time {local}",
        schedule.prompt,
        schedule.title,
        schedule.id,
        spoken_cadence(schedule),
        schedule.run_count
    );
    if agent && !own {
        if let Some(id) = creator {
            text.push_str(&format!("\nFrom: {}. Reply there with pandacode_schedule_message if useful.", task_ref(schedule.created_by_title.as_deref(), Some(id))));
        }
    }
    if agent && own {
        text.push_str("\nYou set this earlier in this thread. Pick up where you left off; cancel it with pandacode_cancel_schedule if it is no longer needed.");
    }
    text
}
