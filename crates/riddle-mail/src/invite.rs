//! The calendar invitation in a message's `text/calendar` part, read into
//! an `Invite` for the message page's card (`docs/DAILY_DRIVER_PLAN.md`
//! §10). A hand parser over the handful of RFC 5545 properties the card
//! shows, not a calendar library: the part is one VEVENT from Google
//! Calendar, Outlook or Apple Calendar, and what the card needs is the
//! title, when, where, who called it and what the user answered. Anything
//! else in the part is ignored rather than refused, so an odd property
//! never costs the user the card.
//!
//! Times: a `Z` time is UTC; a time with `TZID` is converted through
//! `chrono-tz` when the zone is an IANA name, and the first UTC offset on
//! an ambiguous local time is taken (a DST fold is one hour of the year);
//! a floating time, or one whose `TZID` is a Windows name chrono-tz does
//! not know ("Pacific Standard Time"), is read as UTC and said to be so
//! here because the alternative, guessing the user's zone in a parser
//! that has no settings, would be wrong silently. `VALUE=DATE` is an
//! all-day event: midnight UTC on that day with `all_day` set, so the
//! card shows the date and no hour.

use chrono::{DateTime, NaiveDate, NaiveDateTime, TimeZone, Utc};
use riddle_core::{Address, Invite};
use riddle_errors::{Result, RiddleError};

/// One content line after unfolding: `NAME;PARAM=VALUE;...:VALUE`.
struct Line<'a> {
    name: String,
    params: Vec<(String, String)>,
    value: &'a str,
}

impl Line<'_> {
    fn param(&self, key: &str) -> Option<&str> {
        self.params
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(key))
            .map(|(_, v)| v.as_str())
    }
}

/// RFC 5545 §3.1: a line that starts with a space or a tab continues the
/// previous one. CRLF, LF and (for a part rewritten by a mailer) CR alone
/// all end a line.
fn unfold(ics: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for raw in ics.split(['\r', '\n']) {
        if raw.is_empty() {
            continue;
        }
        if let Some(rest) = raw.strip_prefix([' ', '\t']) {
            if let Some(last) = out.last_mut() {
                last.push_str(rest);
                continue;
            }
        }
        out.push(raw.to_string());
    }
    out
}

/// Split `NAME;P=V;Q="a:b":value` at the first colon outside quotes, then
/// the parameters at semicolons outside quotes. Quoted parameter values
/// (a `CN` with a comma) lose their quotes.
fn parse_line(line: &str) -> Option<Line<'_>> {
    let mut in_quotes = false;
    let mut colon = None;
    for (i, c) in line.char_indices() {
        match c {
            '"' => in_quotes = !in_quotes,
            ':' if !in_quotes => {
                colon = Some(i);
                break;
            }
            _ => {}
        }
    }
    let colon = colon?;
    let (head, value) = (&line[..colon], &line[colon + 1..]);
    let mut parts: Vec<String> = Vec::new();
    let mut current = String::new();
    in_quotes = false;
    for c in head.chars() {
        match c {
            '"' => in_quotes = !in_quotes,
            ';' if !in_quotes => parts.push(std::mem::take(&mut current)),
            _ => current.push(c),
        }
    }
    parts.push(current);
    let mut parts = parts.into_iter();
    let name = parts.next()?.trim().to_ascii_uppercase();
    if name.is_empty() {
        return None;
    }
    let params = parts
        .filter_map(|p| {
            let (k, v) = p.split_once('=')?;
            Some((k.trim().to_ascii_uppercase(), v.trim().to_string()))
        })
        .collect();
    Some(Line {
        name,
        params,
        value,
    })
}

/// RFC 5545 §3.3.11 text: `\n` is a newline, `\,` `\;` `\\` are the
/// characters themselves.
fn unescape(v: &str) -> String {
    let mut out = String::with_capacity(v.len());
    let mut chars = v.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n') | Some('N') => out.push('\n'),
            Some(other) => out.push(other),
            None => out.push('\\'),
        }
    }
    out
}

fn non_empty(s: String) -> Option<String> {
    let t = s.trim();
    (!t.is_empty()).then(|| t.to_string())
}

/// `ORGANIZER;CN=Jane Doe:mailto:jane@example.com` → an Address. A value
/// that is not a `mailto:` (an Exchange `/O=…` path) is kept as given so
/// the card still names someone.
fn address_of(line: &Line<'_>) -> Address {
    let raw = line.value.trim();
    let email = raw
        .strip_prefix("mailto:")
        .or_else(|| raw.strip_prefix("MAILTO:"))
        .or_else(|| raw.strip_prefix("Mailto:"))
        .unwrap_or(raw);
    let name = line
        .param("CN")
        .map(unescape)
        .and_then(non_empty)
        .filter(|n| !n.eq_ignore_ascii_case(email));
    Address::new(email, name.as_deref())
}

/// A `DTSTART`/`DTEND` value with its parameters: `(instant, all_day)`.
fn time_of(line: &Line<'_>) -> Option<(DateTime<Utc>, bool)> {
    let v = line.value.trim();
    if line
        .param("VALUE")
        .is_some_and(|p| p.eq_ignore_ascii_case("DATE"))
        || v.len() == 8
    {
        let d = NaiveDate::parse_from_str(v, "%Y%m%d").ok()?;
        return Some((Utc.from_utc_datetime(&d.and_hms_opt(0, 0, 0)?), true));
    }
    if let Some(utc) = v.strip_suffix(['Z', 'z']) {
        let n = NaiveDateTime::parse_from_str(utc, "%Y%m%dT%H%M%S").ok()?;
        return Some((Utc.from_utc_datetime(&n), false));
    }
    let n = NaiveDateTime::parse_from_str(v, "%Y%m%dT%H%M%S").ok()?;
    let zone = line
        .param("TZID")
        .and_then(|z| z.trim_matches('"').parse::<chrono_tz::Tz>().ok());
    let instant = match zone {
        Some(tz) => tz
            .from_local_datetime(&n)
            .earliest()
            .map(|t| t.with_timezone(&Utc))
            .unwrap_or_else(|| Utc.from_utc_datetime(&n)),
        // Floating, or a zone name chrono-tz does not know: read as UTC.
        None => Utc.from_utc_datetime(&n),
    };
    Some((instant, false))
}

/// The invite in a calendar part, with `my_status` left unset. The read
/// that knows the account's addresses uses `parse_invite_for`.
pub fn parse_invite(ics: &str) -> Result<Invite> {
    parse_invite_for(ics, &[])
}

/// The invite in a calendar part; `me` is the account's own addresses
/// (primary and aliases), used to pick the user's `PARTSTAT` from the
/// attendee list. Fails `invalid` when the part has no VEVENT.
pub fn parse_invite_for(ics: &str, me: &[&str]) -> Result<Invite> {
    let mut invite = Invite::default();
    let mut in_event = false;
    let mut seen_event = false;
    let mut statuses: Vec<(String, Option<String>)> = Vec::new();
    for raw in unfold(ics) {
        let Some(line) = parse_line(&raw) else {
            continue;
        };
        match line.name.as_str() {
            "BEGIN" if line.value.trim().eq_ignore_ascii_case("VEVENT") => {
                // The first event only: a recurring series with an
                // exception carries a second VEVENT for the one instance.
                if seen_event {
                    break;
                }
                in_event = true;
                seen_event = true;
            }
            "END" if line.value.trim().eq_ignore_ascii_case("VEVENT") => in_event = false,
            "METHOD" if !in_event => {
                invite.method = non_empty(line.value.trim().to_ascii_uppercase())
            }
            _ if !in_event => {}
            "SUMMARY" => invite.summary = non_empty(unescape(line.value)),
            "LOCATION" => invite.location = non_empty(unescape(line.value)),
            "DTSTART" => {
                if let Some((t, all_day)) = time_of(&line) {
                    invite.starts_at = Some(t);
                    invite.all_day = all_day;
                }
            }
            "DTEND" => invite.ends_at = time_of(&line).map(|(t, _)| t),
            "ORGANIZER" => invite.organizer = Some(address_of(&line)),
            "ATTENDEE" => {
                let a = address_of(&line);
                let status = line
                    .param("PARTSTAT")
                    .map(|s| s.trim_matches('"').to_ascii_uppercase());
                statuses.push((a.email.clone(), status));
                invite.attendees.push(a);
            }
            _ => {}
        }
    }
    if !seen_event {
        return Err(RiddleError::invalid("the calendar part has no event"));
    }
    invite.my_status = statuses
        .iter()
        .find(|(email, _)| me.iter().any(|m| m.eq_ignore_ascii_case(email)))
        .and_then(|(_, s)| s.clone());
    Ok(invite)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A Google Calendar invitation as Gmail attaches it: CRLF, folded
    /// lines, a TZID on the times, CN on the organiser and attendees.
    const GOOGLE: &str = "BEGIN:VCALENDAR\r\nPRODID:-//Google Inc//Google Calendar 70.9054//EN\r\nVERSION:2.0\r\nCALSCALE:GREGORIAN\r\nMETHOD:REQUEST\r\nBEGIN:VTIMEZONE\r\nTZID:America/Toronto\r\nBEGIN:STANDARD\r\nTZOFFSETFROM:-0400\r\nTZOFFSETTO:-0500\r\nDTSTART:19701101T020000\r\nEND:STANDARD\r\nEND:VTIMEZONE\r\nBEGIN:VEVENT\r\nDTSTART;TZID=America/Toronto:20261112T140000\r\nDTEND;TZID=America/Toronto:20261112T143000\r\nDTSTAMP:20261102T151200Z\r\nORGANIZER;CN=Janice Lee:mailto:janice@example.com\r\nUID:3k2j4h5g6f7d8s9a@google.com\r\nATTENDEE;CUTYPE=INDIVIDUAL;ROLE=REQ-PARTICIPANT;PARTSTAT=ACCEPTED;CN=Janice\r\n  Lee;X-NUM-GUESTS=0:mailto:janice@example.com\r\nATTENDEE;CUTYPE=INDIVIDUAL;ROLE=REQ-PARTICIPANT;PARTSTAT=NEEDS-ACTION;RSVP=\r\n TRUE;CN=me@example.com;X-NUM-GUESTS=0:mailto:me@example.com\r\nCREATED:20261102T151100Z\r\nDESCRIPTION:Join with Google Meet: https://meet.google.com/abc-defg-hij\\n\\nQ\r\n uarterly numbers\\, then roadmap.\r\nLAST-MODIFIED:20261102T151200Z\r\nLOCATION:Room 4B\\, 2nd floor\r\nSEQUENCE:0\r\nSTATUS:CONFIRMED\r\nSUMMARY:Architecture sync\r\nTRANSP:OPAQUE\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";

    /// An all-day event, floating dates, organiser without a CN.
    const ALL_DAY: &str = "BEGIN:VCALENDAR\nVERSION:2.0\nMETHOD:REQUEST\nBEGIN:VEVENT\nUID:allday-1\nDTSTART;VALUE=DATE:20261224\nDTEND;VALUE=DATE:20261226\nSUMMARY:Office closed\nORGANIZER:mailto:ops@example.com\nATTENDEE;PARTSTAT=TENTATIVE:MAILTO:Me@Example.com\nEND:VEVENT\nEND:VCALENDAR\n";

    /// A cancellation in UTC with a Windows zone name on the end time,
    /// which chrono-tz does not know, and a quoted CN with a comma.
    const CANCEL: &str = "BEGIN:VCALENDAR\r\nMETHOD:CANCEL\r\nVERSION:2.0\r\nBEGIN:VEVENT\r\nDTSTART:20261201T090000Z\r\nDTEND;TZID=\"Pacific Standard Time\":20261201T020000\r\nSUMMARY:Vendor demo: observability\r\nORGANIZER;CN=\"Doe, John\":mailto:john@vendor.example\r\nATTENDEE;CN=\"Purdon, Matthew\";PARTSTAT=DECLINED:mailto:me@example.com\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";

    #[test]
    fn a_google_invitation_gives_the_title_the_zone_converted_times_and_my_status() {
        let i = parse_invite_for(GOOGLE, &["me@example.com"]).unwrap();
        assert_eq!(i.method.as_deref(), Some("REQUEST"));
        assert_eq!(i.summary.as_deref(), Some("Architecture sync"));
        // 14:00 Toronto in November is EST (UTC-5): 19:00Z.
        assert_eq!(
            i.starts_at.unwrap().to_rfc3339(),
            "2026-11-12T19:00:00+00:00"
        );
        assert_eq!(i.ends_at.unwrap().to_rfc3339(), "2026-11-12T19:30:00+00:00");
        assert!(!i.all_day);
        assert_eq!(i.location.as_deref(), Some("Room 4B, 2nd floor"));
        let o = i.organizer.unwrap();
        assert_eq!(
            (o.email.as_str(), o.name.as_deref()),
            ("janice@example.com", Some("Janice Lee"))
        );
        // The folded attendee line is one attendee with its whole CN.
        assert_eq!(i.attendees.len(), 2);
        assert_eq!(i.attendees[0].name.as_deref(), Some("Janice Lee"));
        // A CN equal to the address is no name.
        assert_eq!(i.attendees[1].name, None);
        assert_eq!(i.my_status.as_deref(), Some("NEEDS-ACTION"));
    }

    #[test]
    fn an_all_day_event_is_midnight_utc_with_all_day_set_and_matches_me_case_insensitively() {
        let i = parse_invite_for(ALL_DAY, &["ME@example.com"]).unwrap();
        assert!(i.all_day);
        assert_eq!(
            i.starts_at.unwrap().to_rfc3339(),
            "2026-12-24T00:00:00+00:00"
        );
        assert_eq!(i.ends_at.unwrap().to_rfc3339(), "2026-12-26T00:00:00+00:00");
        assert_eq!(i.organizer.unwrap().name, None);
        assert_eq!(i.attendees[0].email, "me@example.com");
        assert_eq!(i.my_status.as_deref(), Some("TENTATIVE"));
    }

    #[test]
    fn a_cancellation_keeps_utc_reads_an_unknown_zone_as_utc_and_unquotes_names() {
        let i = parse_invite_for(CANCEL, &["other@example.com", "me@example.com"]).unwrap();
        assert_eq!(i.method.as_deref(), Some("CANCEL"));
        assert_eq!(
            i.starts_at.unwrap().to_rfc3339(),
            "2026-12-01T09:00:00+00:00"
        );
        assert_eq!(i.ends_at.unwrap().to_rfc3339(), "2026-12-01T02:00:00+00:00");
        assert_eq!(i.organizer.unwrap().name.as_deref(), Some("Doe, John"));
        assert_eq!(i.attendees[0].name.as_deref(), Some("Purdon, Matthew"));
        assert_eq!(i.my_status.as_deref(), Some("DECLINED"));
        // Without the account's address there is no status to report.
        assert_eq!(parse_invite(CANCEL).unwrap().my_status, None);
    }

    #[test]
    fn a_part_with_no_event_is_invalid() {
        let e = parse_invite("BEGIN:VCALENDAR\nVERSION:2.0\nEND:VCALENDAR\n").unwrap_err();
        assert_eq!(e.kind, riddle_errors::ErrorKind::Invalid);
    }
}
