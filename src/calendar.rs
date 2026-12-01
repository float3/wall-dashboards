//! The calendar panel: what is coming up in one published iCalendar feed.
//!
//! Only the parts a wall needs are read. Times in UTC and whole days are
//! shown. A recurring event, or a time in a named zone, would take a calendar
//! library to get right; those are counted and the page says how many are
//! missing, because a wrong time on a wall is worse than none.

use std::sync::Arc;

use serde_json::{json, Value};

use crate::config::Calendar;
use crate::feed::{self, Feed};
use wall_dashboards::{get_text, now};

const DAY: i64 = 24 * 60 * 60;

/// More than any screen fits; a feed with years of events stays small.
const EVENTS_MAX: usize = 100;

pub fn spawn(cfg: Calendar) -> Arc<Feed> {
    let handle = Arc::new(Feed::new(cfg.poll_seconds));
    let feed = handle.clone();
    std::thread::spawn(move || {
        feed::poll_with(feed, move || {
            let text = get_text(&cfg.url)?;
            shape(&text, &cfg.name, now() as i64)
        });
    });
    handle
}

/// One `NAME;PARAM=x:value` line. A quoted parameter may hold a colon.
struct Line {
    name: String,
    params: String,
    value: String,
}

fn line(text: &str) -> Option<Line> {
    let mut quoted = false;
    let colon = text.find(|c| {
        if c == '"' {
            quoted = !quoted;
        }
        c == ':' && !quoted
    })?;
    let (head, value) = (&text[..colon], &text[colon + 1..]);
    let (name, params) = head.split_once(';').unwrap_or((head, ""));
    Some(Line {
        name: name.to_ascii_uppercase(),
        params: params.to_ascii_uppercase(),
        value: value.to_string(),
    })
}

/// Long lines are folded: a line that starts with a blank continues the last.
fn unfold(text: &str) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    for raw in text.lines() {
        let rest = raw.strip_prefix(' ').or_else(|| raw.strip_prefix('\t'));
        match (rest, lines.last_mut()) {
            (Some(rest), Some(last)) => last.push_str(rest),
            _ => lines.push(raw.to_string()),
        }
    }
    lines
}

fn unescape(value: &str) -> String {
    let mut out = String::new();
    let mut chars = value.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => match chars.next() {
                Some('n' | 'N') => out.push(' '),
                Some(other) => out.push(other),
                None => {}
            },
            _ => out.push(c),
        }
    }
    out.trim().to_string()
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum When {
    /// Seconds since the epoch.
    At(i64),
    /// Days since the epoch, in no zone.
    On(i64),
}

impl When {
    /// Seconds since the epoch, with whole days counted from midnight UTC.
    fn sort_key(self) -> i64 {
        match self {
            When::At(seconds) => seconds,
            When::On(day) => day * DAY,
        }
    }
}

/// Days since 1970-01-01 of a date that exists.
fn days(year: i64, month: i64, day: i64) -> Option<i64> {
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let length = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => return None,
    };
    if !(1..=length).contains(&day) {
        return None;
    }

    // Counting from March puts the leap day last, so months need no table.
    let y = if month <= 2 { year - 1 } else { year };
    let m = (month + 9) % 12;
    let of_year = (153 * m + 2) / 5 + day - 1;
    Some(365 * y + y / 4 - y / 100 + y / 400 + of_year - 719_468)
}

fn when(line: &Line) -> Option<When> {
    let digits = |text: &str| -> Option<i64> {
        text.bytes()
            .all(|b| b.is_ascii_digit())
            .then(|| text.parse().ok())?
    };
    let value = line.value.as_str();
    let date = value.get(..8)?;
    let day = days(
        digits(&date[..4])?,
        digits(&date[4..6])?,
        digits(&date[6..])?,
    )?;

    let time = &value[8..];
    if time.is_empty() {
        return Some(When::On(day));
    }
    let time = time.strip_prefix('T')?.strip_suffix('Z')?;
    if time.len() != 6 || line.params.contains("TZID=") {
        return None;
    }
    let (hour, minute) = (digits(time.get(..2)?)?, digits(time.get(2..4)?)?);
    let second = digits(time.get(4..)?)?;
    if hour > 23 || minute > 59 || second > 60 {
        return None;
    }
    Some(When::At(
        day * DAY + hour * 3600 + minute * 60 + second.min(59),
    ))
}

fn find<'a>(event: &'a [Line], name: &str) -> Option<&'a Line> {
    event.iter().find(|l| l.name == name)
}

/// The event's times, or None if they can't be shown correctly.
fn span(event: &[Line]) -> Option<(When, When)> {
    if ["RRULE", "RDATE", "DURATION", "RECURRENCE-ID"]
        .iter()
        .any(|name| find(event, name).is_some())
    {
        return None;
    }
    let start = when(find(event, "DTSTART")?)?;
    let end = match find(event, "DTEND") {
        Some(end) => when(end)?,
        // Without an end a date lasts that day and a time lasts no time.
        None => match start {
            When::On(day) => When::On(day + 1),
            at => at,
        },
    };
    // The end of whole days is the day after the last.
    match (start, end) {
        (When::At(a), When::At(b)) if b >= a => Some((start, end)),
        (When::On(a), When::On(b)) if b > a => Some((start, end)),
        _ => None,
    }
}

/// The events of a calendar, without alarms and whatever else is nested.
fn events(text: &str) -> Result<Vec<Vec<Line>>, String> {
    let mut open: Vec<String> = Vec::new();
    let mut events = Vec::new();
    let mut event = Vec::new();
    let mut complete = false;
    for line in unfold(text).iter().filter_map(|l| line(l)) {
        let component = line.value.trim().to_ascii_uppercase();
        match line.name.as_str() {
            "BEGIN" => open.push(component),
            "END" => {
                if open.pop().as_ref() != Some(&component) {
                    return Err("the calendar is malformed".to_string());
                }
                if component == "VEVENT" && open == ["VCALENDAR"] {
                    events.push(std::mem::take(&mut event));
                }
                complete |= component == "VCALENDAR" && open.is_empty();
            }
            _ if open == ["VCALENDAR", "VEVENT"] => event.push(line),
            _ => {}
        }
    }
    // An error page or half a download must not blank the board.
    if complete && open.is_empty() {
        Ok(events)
    } else {
        Err("the answer is not a complete calendar".to_string())
    }
}

fn shape(text: &str, name: &str, now: i64) -> Result<Value, String> {
    let mut shown = Vec::new();
    let mut skipped = 0;
    for event in events(text)? {
        let Some((start, end)) = span(&event) else {
            skipped += 1;
            continue;
        };
        // The page decides to the minute; a day's margin covers every zone.
        if end.sort_key() + DAY < now {
            continue;
        }
        let text = |name| find(&event, name).map(|l| unescape(&l.value));
        let cancelled = find(&event, "STATUS")
            .is_some_and(|l| l.value.trim().eq_ignore_ascii_case("CANCELLED"));
        let (kind, from, to) = match (start, end) {
            (When::On(from), When::On(to)) => ("days", from * DAY, to * DAY),
            _ => ("time", start.sort_key(), end.sort_key()),
        };
        shown.push((
            start.sort_key(),
            json!({
                "kind": kind,
                "start": from,
                "end": to,
                "title": text("SUMMARY").filter(|t| !t.is_empty()),
                "location": text("LOCATION").filter(|t| !t.is_empty()),
                "cancelled": cancelled,
            }),
        ));
    }

    shown.sort_by_key(|(start, _)| *start);
    let shown: Vec<Value> = shown.into_iter().map(|(_, e)| e).take(EVENTS_MAX).collect();
    Ok(json!({"name": name, "events": shown, "skipped": skipped}))
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_796_126_400; // 2026-12-01T12:00:00Z

    fn calendar(events: &[&str]) -> String {
        let body: String = events
            .iter()
            .map(|e| format!("BEGIN:VEVENT\r\n{e}\r\nEND:VEVENT\r\n"))
            .collect();
        format!("BEGIN:VCALENDAR\r\n{body}END:VCALENDAR\r\n")
    }

    fn shaped(events: &[&str]) -> Value {
        shape(&calendar(events), "C", NOW).unwrap()
    }

    #[test]
    fn counts_days() {
        assert_eq!(days(1970, 1, 1), Some(0));
        assert_eq!(days(2000, 2, 29), Some(11_016));
        assert_eq!(days(2026, 12, 1), Some(NOW / DAY));
        for (year, month, day) in [(2026, 2, 29), (2100, 2, 29), (2026, 4, 31), (2026, 13, 1)] {
            assert_eq!(days(year, month, day), None);
        }
    }

    #[test]
    fn reads_an_event() {
        let body = shaped(&[
            "SUMMARY:Books\\, and \r\n more\r\nLOCATION;X=\"a:b\":Somewhere\\; upstairs\r\n\
             DTSTART:20261203T170000Z\r\nDTEND:20261203T190000Z\r\n\
             BEGIN:VALARM\r\nSUMMARY:alarm\r\nEND:VALARM",
        ]);
        let event = &body["events"][0];
        assert_eq!(event["title"], "Books, and more");
        assert_eq!(event["location"], "Somewhere; upstairs");
        assert_eq!(event["kind"], "time");
        assert_eq!(event["start"], NOW + 2 * DAY + 5 * 3600);
        assert_eq!(event["end"], NOW + 2 * DAY + 7 * 3600);
        assert_eq!(event["cancelled"], false);
    }

    #[test]
    fn reads_whole_days() {
        let body = shaped(&["DTSTART;VALUE=DATE:20261205"]);
        let event = &body["events"][0];
        assert_eq!(event["kind"], "days");
        assert_eq!(
            event["end"].as_i64(),
            event["start"].as_i64().map(|s| s + DAY)
        );
    }

    #[test]
    fn sorts_and_drops_the_past() {
        let body = shaped(&[
            "SUMMARY:later\r\nDTSTART:20261210T100000Z",
            "SUMMARY:old\r\nDTSTART:20261101T100000Z",
            "SUMMARY:soon\r\nDTSTART:20261202T100000Z\r\nSTATUS:CANCELLED",
        ]);
        let events = body["events"].as_array().unwrap();
        assert_eq!(events.len(), 2);
        assert_eq!(events[0]["title"], "soon");
        assert_eq!(events[0]["cancelled"], true);
        assert_eq!(events[1]["title"], "later");
    }

    #[test]
    fn counts_what_it_cannot_show() {
        let body = shaped(&[
            "DTSTART;TZID=Europe/Berlin:20261203T180000",
            "DTSTART:20261203T180000",
            "DTSTART:20261203T170000Z\r\nRRULE:FREQ=WEEKLY",
            "DTSTART:20261203T170000Z\r\nDURATION:PT1H",
            "DTSTART:20261203T170000Z\r\nDTEND:20261203T160000Z",
            "DTSTART:20261203T250000Z",
            "DTSTART:2026é203",
            "DTSTART:",
            "SUMMARY:no start",
        ]);
        assert_eq!(body["skipped"], 9);
        assert_eq!(body["events"], json!([]));
    }

    #[test]
    fn refuses_what_is_not_a_calendar() {
        for text in [
            "",
            "<html>sorry</html>",
            "BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nSUMMARY:cut",
            "BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nEND:VCALENDAR\r\nEND:VEVENT\r\n",
        ] {
            assert!(shape(text, "C", NOW).is_err(), "{text}");
        }
    }

    #[test]
    fn accepts_an_empty_calendar() {
        assert_eq!(shaped(&[])["events"], json!([]));
    }

    /// The feed is strangers' text: the page may not build markup from it.
    #[test]
    fn page_writes_text_nodes() {
        let page = include_str!(concat!(env!("OUT_DIR"), "/calendar.html"));
        for sink in ["innerHTML", "outerHTML", "insertAdjacentHTML"] {
            assert!(!page.contains(sink), "{sink}");
        }
    }
}
