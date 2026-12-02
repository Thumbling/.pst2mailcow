//! iCalendar (RFC 5545) rendering of Outlook appointments, including
//! MS-OXOCAL recurrence blobs.

use p2m_core::domain::{Fidelity, MapiItem, Rendered};
use p2m_core::error::{Error, ErrorCode, Result};
use sha2::{Digest, Sha256};

const CRLF: &str = "\r\n";

/// Render an appointment as a single VCALENDAR object.
pub fn render_appointment(item: &MapiItem) -> Result<Rendered> {
    let mut warnings = Vec::new();
    let mut fidelity = Fidelity::Exact;

    let start = item
        .time(0x820D)
        .or_else(|| item.time(0x0E06))
        .ok_or_else(|| Error::new(ErrorCode::PstPropertyInvalid, "Termin ohne Startzeit"))?;
    let mut end = item.time(0x820E).unwrap_or(start + 3600);
    if end <= start {
        end = start + 3600;
        fidelity = Fidelity::Converted;
        warnings.push("Terminende korrigiert".to_string());
    }

    let all_day = item.bool(0x8215).unwrap_or(false)
        || (end - start) >= 86_400 && is_local_midnight(start) && is_local_midnight(end);
    if all_day {
        // All-day values are UTC instants of local midnight. Keep the instant
        // and render its local date; rounding to the UTC day would shift the
        // event one day earlier in positive time zones.
        let all_day_end = if end <= start { start + 86_400 } else { end };
        return render_all_day(item, start, all_day_end, &mut warnings, fidelity);
    }

    let uid = uid_for(item, start);
    let sequence = item.i32(0x8201).unwrap_or(0).max(0);
    let busy = item.i32(0x8205).unwrap_or(2);
    let subject = item.subject();
    let description = item.body().unwrap_or("");
    let location = item.string(0x8208).unwrap_or("");

    let mut lines = Vec::new();
    lines.push("BEGIN:VCALENDAR".to_string());
    lines.push("VERSION:2.0".to_string());
    lines.push("PRODID:-//pst2mailcow//pst2mailcow 0.1.0//DE".to_string());
    lines.push("CALSCALE:GREGORIAN".to_string());
    lines.push("X-WR-TIMEZONE:UTC".to_string());
    lines.push("BEGIN:VEVENT".to_string());
    lines.push(format!("UID:{uid}"));
    lines.push(format!(
        "DTSTAMP:{}",
        utc_stamp(item.time(0x3008).unwrap_or(start))
    ));
    lines.push(format!("DTSTART:{}", utc_stamp(start)));
    lines.push(format!("DTEND:{}", utc_stamp(end)));
    lines.push(format!("SUMMARY:{}", escape_text(subject)));
    if !description.trim().is_empty() {
        lines.push(format!("DESCRIPTION:{}", escape_text(description)));
    }
    if !location.trim().is_empty() {
        lines.push(format!("LOCATION:{}", escape_text(location)));
    }
    lines.push(format!("SEQUENCE:{sequence}"));
    lines.push("STATUS:CONFIRMED".to_string());
    lines.push("CLASS:PUBLIC".to_string());
    lines.push(format!(
        "TRANSP:{}",
        if busy == 0 { "TRANSPARENT" } else { "OPAQUE" }
    ));
    match busy {
        0 => lines.push("X-MICROSOFT-CDO-BUSYSTATUS:FREE".to_string()),
        1 => lines.push("X-MICROSOFT-CDO-BUSYSTATUS:TENTATIVE".to_string()),
        3 => lines.push("X-MICROSOFT-CDO-BUSYSTATUS:OOF".to_string()),
        _ => lines.push("X-MICROSOFT-CDO-BUSYSTATUS:BUSY".to_string()),
    }
    if let Some(created) = item.time(0x3007) {
        lines.push(format!("CREATED:{}", utc_stamp(created)));
    }
    if let Some(modified) = item.time(0x3008) {
        lines.push(format!("LAST-MODIFIED:{}", utc_stamp(modified)));
    }
    if let Some(categories) = categories(item) {
        lines.push(format!("CATEGORIES:{}", escape_text(&categories)));
    }

    if let Some(address) = organizer_address(item) {
        let name = item.string(0x0C1A).unwrap_or("");
        lines.push(format!(
            "ORGANIZER;SCHEDULE-AGENT=CLIENT{}:mailto:{}",
            if name.trim().is_empty() {
                String::new()
            } else {
                format!(";CN={}", escape_param(name))
            },
            address
        ));
    }

    for recipient in &item.recipients {
        let Some(address) = recipient.smtp_address() else {
            continue;
        };
        let role = match recipient.i32(0x0C15).unwrap_or(1) {
            2 => "OPT-PARTICIPANT",
            3 => "NON-PARTICIPANT",
            _ => "REQ-PARTICIPANT",
        };
        let partstat = match recipient.i32(0x5A00).unwrap_or(0) {
            3 => "ACCEPTED",
            4 => "DECLINED",
            2 => "TENTATIVE",
            _ => "NEEDS-ACTION",
        };
        let name = recipient.string(0x3001).unwrap_or("");
        lines.push(format!(
            "ATTENDEE;SCHEDULE-AGENT=CLIENT;ROLE={role};PARTSTAT={partstat};RSVP=TRUE{}:mailto:{}",
            if name.trim().is_empty() {
                String::new()
            } else {
                format!(";CN={}", escape_param(name))
            },
            address
        ));
    }

    match item.bytes(0x8216) {
        Some(blob) if !blob.is_empty() => match parse_recurrence(blob, start, false) {
            Ok(recur) => {
                lines.extend(recur.lines);
                if recur.modified > 0 {
                    warnings.push(format!(
                        "{} geänderte Wiederholungstermine nicht als Overrides übernommen (CAL-404)",
                        recur.modified
                    ));
                    fidelity = Fidelity::Degraded;
                }
            }
            Err(e) => {
                warnings.push(format!("Wiederholung nicht übernommen: {e}"));
                fidelity = Fidelity::Degraded;
            }
        },
        _ => {}
    }

    if let (Some(true), Some(minutes)) = (item.bool(0x8503), item.i32(0x8501)) {
        if minutes > 0 && minutes < 60 * 24 * 30 {
            lines.push("BEGIN:VALARM".to_string());
            lines.push("ACTION:DISPLAY".to_string());
            lines.push(format!("TRIGGER:-PT{minutes}M"));
            lines.push(format!("DESCRIPTION:{}", escape_text(subject)));
            lines.push("END:VALARM".to_string());
            fidelity = Fidelity::Converted;
        }
    }

    lines.push("X-P2M-FIDELITY:".to_string() + fidelity.as_str());
    lines.push("END:VEVENT".to_string());
    lines.push("END:VCALENDAR".to_string());

    let text = fold_lines(&lines);
    Ok(Rendered {
        bytes: text.into_bytes(),
        content_type: "text/calendar; charset=utf-8".to_string(),
        fidelity,
        warnings: warnings.clone(),
        resource_name: Some(format!("{}.ics", safe_resource(&uid))),
    })
}

fn render_all_day(
    item: &MapiItem,
    start: i64,
    end: i64,
    warnings: &mut Vec<String>,
    mut fidelity: Fidelity,
) -> Result<Rendered> {
    let uid = uid_for(item, start);
    let subject = item.subject();
    let sequence = item.i32(0x8201).unwrap_or(0).max(0);
    let mut lines = vec![
        "BEGIN:VCALENDAR".to_string(),
        "VERSION:2.0".to_string(),
        "PRODID:-//pst2mailcow//pst2mailcow 0.1.0//DE".to_string(),
        "CALSCALE:GREGORIAN".to_string(),
        "X-WR-TIMEZONE:UTC".to_string(),
        "BEGIN:VEVENT".to_string(),
        format!("UID:{uid}"),
        format!("DTSTAMP:{}", utc_stamp(item.time(0x3008).unwrap_or(start))),
        format!("DTSTART;VALUE=DATE:{}", date_only(start)),
        format!("DTEND;VALUE=DATE:{}", date_only(end)),
        format!("SUMMARY:{}", escape_text(subject)),
        format!("SEQUENCE:{sequence}"),
        "STATUS:CONFIRMED".to_string(),
        "TRANSP:TRANSPARENT".to_string(),
        "X-MICROSOFT-CDO-ALLDAYEVENT:TRUE".to_string(),
    ];
    if let Some(body) = item.body().filter(|s| !s.trim().is_empty()) {
        lines.push(format!("DESCRIPTION:{}", escape_text(body)));
    }
    if let Some(location) = item.string(0x8208).filter(|s| !s.trim().is_empty()) {
        lines.push(format!("LOCATION:{}", escape_text(location)));
    }
    if let Some(blob) = item.bytes(0x8216).filter(|b| !b.is_empty()) {
        match parse_recurrence(blob, start, true) {
            Ok(recur) => {
                lines.extend(recur.lines);
                if recur.modified > 0 {
                    warnings.push(format!(
                        "{} geänderte Ganztagstermine nicht als Overrides übernommen",
                        recur.modified
                    ));
                    fidelity = Fidelity::Degraded;
                }
            }
            Err(e) => {
                warnings.push(format!("Wiederholung nicht übernommen: {e}"));
                fidelity = Fidelity::Degraded;
            }
        }
    }
    lines.push("END:VEVENT".to_string());
    lines.push("END:VCALENDAR".to_string());
    let text = fold_lines(&lines);
    Ok(Rendered {
        bytes: text.into_bytes(),
        content_type: "text/calendar; charset=utf-8".to_string(),
        fidelity,
        warnings: warnings.clone(),
        resource_name: Some(format!("{}.ics", safe_resource(&uid))),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use p2m_core::domain::MapiValue;

    fn appointment() -> MapiItem {
        let mut item = MapiItem::default();
        item.properties
            .insert(0x0037, MapiValue::Str("Team-Termin".into()));
        item.properties
            .insert(0x820D, MapiValue::Time(1_700_000_000));
        item.properties
            .insert(0x820E, MapiValue::Time(1_700_003_600));
        item.properties
            .insert(0x8208, MapiValue::Str("Raum 1".into()));
        item.properties
            .insert(0x0C1F, MapiValue::Str("orga@example.de".into()));
        item.properties
            .insert(0x0C1A, MapiValue::Str("Orga".into()));
        item
    }

    #[test]
    fn renders_event_with_utc_and_resource() {
        let rendered = render_appointment(&appointment()).unwrap();
        let text = String::from_utf8(rendered.bytes).unwrap();
        assert!(text.contains("BEGIN:VEVENT"));
        assert!(text.contains("DTSTART:20231114T221320Z"));
        assert!(text.contains("SUMMARY:Team-Termin"));
        assert!(text.contains("LOCATION:Raum 1"));
        assert!(rendered.resource_name.as_deref().unwrap().ends_with(".ics"));
    }

    #[test]
    fn weekly_recurrence_becomes_rrule() {
        let mut blob = vec![0u8; 52];
        blob[0..2].copy_from_slice(&0x3004u16.to_le_bytes());
        blob[2..4].copy_from_slice(&0x3004u16.to_le_bytes());
        blob[4..6].copy_from_slice(&0x200Bu16.to_le_bytes());
        blob[6..8].copy_from_slice(&0x0001u16.to_le_bytes());
        blob[8..10].copy_from_slice(&0u16.to_le_bytes());
        blob[14..18].copy_from_slice(&1u32.to_le_bytes());
        blob[22..26].copy_from_slice(&0x0Au32.to_le_bytes()); // Monday + Wednesday
        blob[26..30].copy_from_slice(&0x2022u32.to_le_bytes());
        blob[30..34].copy_from_slice(&10u32.to_le_bytes());
        let mut item = appointment();
        item.properties.insert(0x8216, MapiValue::Bytes(blob));
        let rendered = render_appointment(&item).unwrap();
        let text = String::from_utf8(rendered.bytes).unwrap();
        assert!(
            text.contains("RRULE:FREQ=WEEKLY;BYDAY=MO,WE;COUNT=10"),
            "{text}"
        );
    }
}

struct ParsedRecurrence {
    lines: Vec<String>,
    modified: u32,
}

fn parse_recurrence(
    blob: &[u8],
    start: i64,
    all_day: bool,
) -> std::result::Result<ParsedRecurrence, String> {
    if blob.len() < 52 {
        return Err("Wiederholungsblob zu kurz (CAL-401)".to_string());
    }
    let mut r = Reader { data: blob, pos: 0 };
    let reader_version = r.u16();
    let writer_version = r.u16();
    if reader_version != 0x3004 || writer_version != 0x3004 {
        return Err(format!(
            "Unbekannte Wiederholungsversion {reader_version:04X}/{writer_version:04X}"
        ));
    }
    let freq = r.u16();
    let pattern = r.u16();
    let calendar_type = r.u16();
    if calendar_type != 0 && calendar_type != 1 && calendar_type != 2 {
        return Err(format!(
            "Kalendertyp {calendar_type} nicht unterstützt (CAL-402)"
        ));
    }
    let _first_date = r.u32();
    let period = r.u32().max(1);
    let _sliding = r.u32();

    let specific_len = match pattern {
        0x0000 => 0,
        0x0001 | 0x0002 | 0x0004 | 0x000A | 0x000C => 4,
        0x0003 | 0x000B => 8,
        other => return Err(format!("Muster {other:04X} nicht unterstützt")),
    };
    let day_mask = if specific_len >= 4 { r.u32() } else { 0 };
    let nth = if specific_len == 8 { r.u32() } else { 0 };

    let end_type = r.u32();
    let occurrence_count = r.u32();
    let _first_dow = r.u32();
    let deleted_count = r.u32() as usize;
    let mut deleted = Vec::with_capacity(deleted_count.min(10_000));
    for _ in 0..deleted_count {
        deleted.push(r.u32());
    }
    let modified_count = r.u32();
    for _ in 0..modified_count {
        let _ = r.u32();
    }
    let end_date = r.u32();

    let interval = match freq {
        0x200A => (period / 1440).max(1),
        0x200B => period.max(1),
        0x200C | 0x200D => period.max(1),
        other => return Err(format!("Frequenz {other:04X} nicht unterstützt")),
    };

    let mut parts: Vec<String> = Vec::new();
    match freq {
        0x200A => {
            parts.push("FREQ=DAILY".to_string());
            if interval > 1 {
                parts.push(format!("INTERVAL={interval}"));
            }
        }
        0x200B => {
            parts.push("FREQ=WEEKLY".to_string());
            if interval > 1 {
                parts.push(format!("INTERVAL={interval}"));
            }
            let days = weekdays(day_mask);
            if !days.is_empty() {
                parts.push(format!("BYDAY={}", days.join(",")));
            }
        }
        0x200C => {
            parts.push("FREQ=MONTHLY".to_string());
            if interval > 1 {
                parts.push(format!("INTERVAL={interval}"));
            }
            match pattern {
                0x0002 | 0x000A => parts.push(format!("BYMONTHDAY={}", day_mask.max(1))),
                0x0003 | 0x000B => {
                    let weekday = weekdays(day_mask);
                    if weekday.is_empty() {
                        return Err("Monatsmuster ohne Wochentag".to_string());
                    }
                    let n = if nth == 5 {
                        "-1".to_string()
                    } else {
                        nth.clamp(1, 4).to_string()
                    };
                    let byday: Vec<String> = weekday.iter().map(|d| format!("{n}{d}")).collect();
                    parts.push(format!("BYDAY={}", byday.join(",")));
                }
                0x0004 | 0x000C => parts.push("BYMONTHDAY=-1".to_string()),
                other => return Err(format!("Monatsmuster {other:04X} nicht unterstützt")),
            }
        }
        0x200D => {
            parts.push("FREQ=YEARLY".to_string());
            let month = if all_day {
                local_stamp(start).month() as u32
            } else {
                month_of(start)
            };
            parts.push(format!("BYMONTH={month}"));
            match pattern {
                0x0002 | 0x000A => parts.push(format!("BYMONTHDAY={}", day_mask.max(1))),
                0x0003 | 0x000B => {
                    let weekday = weekdays(day_mask);
                    if weekday.is_empty() {
                        return Err("Jahresmuster ohne Wochentag".to_string());
                    }
                    let n = if nth == 5 {
                        "-1".to_string()
                    } else {
                        nth.clamp(1, 4).to_string()
                    };
                    let byday: Vec<String> = weekday.iter().map(|d| format!("{n}{d}")).collect();
                    parts.push(format!("BYDAY={}", byday.join(",")));
                }
                other => return Err(format!("Jahresmuster {other:04X} nicht unterstützt")),
            }
        }
        _ => unreachable!(),
    }

    match end_type {
        0x0000_2021 => {
            parts.push(format!(
                "UNTIL={}",
                utc_stamp(minutes_to_unix(end_date) + 86_399)
            ));
        }
        0x0000_2022 => {
            if occurrence_count > 0 {
                parts.push(format!("COUNT={occurrence_count}"));
            }
        }
        0x0000_2023 | 0xFFFF_FFFF => {}
        other => return Err(format!("Endetyp {other:08X} nicht unterstützt")),
    }

    let mut lines = vec![format!("RRULE:{}", parts.join(";"))];
    for date in deleted {
        let ts = minutes_to_unix(date);
        if all_day {
            lines.push(format!("EXDATE;VALUE=DATE:{}", date_only(ts)));
        } else {
            lines.push(format!("EXDATE:{}", utc_stamp(ts)));
        }
    }
    Ok(ParsedRecurrence {
        lines,
        modified: modified_count,
    })
}

struct Reader<'a> {
    data: &'a [u8],
    pos: usize,
}

impl Reader<'_> {
    fn u16(&mut self) -> u16 {
        let v = self
            .data
            .get(self.pos..self.pos + 2)
            .map(|b| u16::from_le_bytes([b[0], b[1]]))
            .unwrap_or(0);
        self.pos += 2;
        v
    }

    fn u32(&mut self) -> u32 {
        let v = self
            .data
            .get(self.pos..self.pos + 4)
            .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
            .unwrap_or(0);
        self.pos += 4;
        v
    }
}

fn weekdays(mask: u32) -> Vec<&'static str> {
    let mut out = Vec::new();
    for (bit, day) in [
        (0x01, "SU"),
        (0x02, "MO"),
        (0x04, "TU"),
        (0x08, "WE"),
        (0x10, "TH"),
        (0x20, "FR"),
        (0x40, "SA"),
    ] {
        if mask & bit != 0 {
            out.push(day);
        }
    }
    out
}

fn minutes_to_unix(minutes: u32) -> i64 {
    (minutes as i64) * 60 - 11_644_473_600
}

fn month_of(ts: i64) -> u32 {
    let stamp = jiff::Timestamp::from_second(ts).unwrap_or(jiff::Timestamp::UNIX_EPOCH);
    stamp.to_zoned(jiff::tz::TimeZone::UTC).month() as u32
}

fn local_stamp(ts: i64) -> jiff::Zoned {
    jiff::Timestamp::from_second(ts)
        .unwrap_or(jiff::Timestamp::UNIX_EPOCH)
        .to_zoned(jiff::tz::TimeZone::system())
}

fn is_local_midnight(ts: i64) -> bool {
    local_stamp(ts).strftime("%H%M%S").to_string() == "000000"
}

fn safe_resource(uid: &str) -> String {
    let mut out: String = uid
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '@') {
                c
            } else {
                '_'
            }
        })
        .take(120)
        .collect();
    if out.is_empty() {
        out.push_str("termin");
    }
    out
}

fn uid_for(item: &MapiItem, start: i64) -> String {
    if let Some(id) = item.string(0x1035) {
        let cleaned: String = id
            .chars()
            .filter(|c| c.is_ascii_graphic() && *c != '<' && *c != '>')
            .take(120)
            .collect();
        if cleaned.contains('@') {
            return cleaned;
        }
    }
    let mut h = Sha256::new();
    h.update(item.subject().as_bytes());
    h.update(start.to_le_bytes());
    h.update(item.string(0x0C1F).unwrap_or("").as_bytes());
    format!("p2m-{}@pst2mailcow.local", &hex::encode(h.finalize())[..32])
}

fn organizer_address(item: &MapiItem) -> Option<&str> {
    item.string(0x0C1F)
        .or_else(|| item.string(0x0C1E))
        .filter(|s| s.contains('@'))
}

fn categories(item: &MapiItem) -> Option<String> {
    let v = item.categories();
    if v.is_empty() {
        None
    } else {
        Some(v.join(","))
    }
}

fn utc_stamp(ts: i64) -> String {
    let stamp = jiff::Timestamp::from_second(ts).unwrap_or(jiff::Timestamp::UNIX_EPOCH);
    stamp
        .to_zoned(jiff::tz::TimeZone::UTC)
        .strftime("%Y%m%dT%H%M%SZ")
        .to_string()
}

fn date_only(ts: i64) -> String {
    // All-day DATE values are local calendar dates, not UTC dates.
    local_stamp(ts).strftime("%Y%m%d").to_string()
}

fn escape_text(value: &str) -> String {
    value
        .replace('\\', "\\\\")
        .replace(';', "\\;")
        .replace(',', "\\,")
        .replace("\r\n", "\\n")
        .replace(['\n', '\r'], "\\n")
}

fn escape_param(value: &str) -> String {
    format!("\"{}\"", escape_text(value).replace('"', "'"))
}

fn fold_lines(lines: &[String]) -> String {
    let mut out = String::new();
    for line in lines {
        let mut current = String::new();
        let mut len = 0usize;
        for ch in line.chars() {
            let ch_len = ch.len_utf8();
            if len + ch_len > 73 && !current.is_empty() {
                out.push_str(&current);
                out.push_str(CRLF);
                out.push(' ');
                current.clear();
                len = 1;
            }
            current.push(ch);
            len += ch_len;
        }
        out.push_str(&current);
        out.push_str(CRLF);
    }
    out
}
