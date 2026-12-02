//! vCard 3.0 rendering for Outlook contacts.

use std::fmt::Write as _;

use p2m_core::domain::{Fidelity, ItemKind, MapiItem, Rendered};
use p2m_core::error::{Error, ErrorCode, Result};
use sha2::{Digest, Sha256};

const CRLF: &str = "\r\n";

/// Render a contact or distribution list. Native SOGo `VLIST` objects are
/// intentionally not emulated; distribution lists are reported as unsupported.
pub fn render_contact(item: &MapiItem, kind: ItemKind) -> Result<Rendered> {
    if kind == ItemKind::DistributionList {
        return Ok(Rendered {
            bytes: Vec::new(),
            content_type: "text/vcard; charset=utf-8".to_string(),
            fidelity: Fidelity::Unsupported,
            warnings: vec![
                "Verteilerlisten benötigen SOGo-VLIST und werden in v1 nicht importiert (VCF-503)"
                    .to_string(),
            ],
            resource_name: None,
        });
    }

    let mut warnings = Vec::new();
    let mut fidelity = Fidelity::Exact;

    let given = item.string(0x3A06).unwrap_or("");
    let surname = item.string(0x3A08).unwrap_or("");
    let middle = item.string(0x3A44).unwrap_or("");
    let prefix = item.string(0x3A45).unwrap_or("");
    let suffix = item.string(0x3A05).unwrap_or("");
    let file_as = item.string(0x8005).unwrap_or("");
    let company = item.string(0x3A16).unwrap_or("");

    let mut display = item.string(0x3001).unwrap_or("").trim().to_string();
    if display.is_empty() {
        display = format!("{given} {surname}").trim().to_string();
    }
    if display.is_empty() {
        display = company.trim().to_string();
    }
    if display.is_empty() {
        if let Some(email) = first_email(item) {
            display = email.to_string();
            warnings.push("Kontakt ohne Namen, E-Mail als FN verwendet".to_string());
            fidelity = Fidelity::Degraded;
        } else {
            return Err(Error::new(
                ErrorCode::VcfMissingFn,
                "Kontakt ohne FN und ohne E-Mail",
            ));
        }
    }

    let uid = uid_for(item, &display);
    let mut lines = vec![
        "BEGIN:VCARD".to_string(),
        "VERSION:3.0".to_string(),
        format!("UID:{uid}"),
        format!("FN:{}", escape(&display)),
        format!(
            "N:{};{};{};{};{}",
            escape(surname),
            escape(given),
            escape(middle),
            escape(prefix),
            escape(suffix)
        ),
    ];
    if !file_as.trim().is_empty() {
        lines.push(format!("SORT-STRING:{}", escape(file_as)));
    }
    if !company.trim().is_empty() {
        lines.push(format!("ORG:{}", escape(company)));
    }
    if let Some(title) = item.string(0x3A17).filter(|s| !s.trim().is_empty()) {
        lines.push(format!("TITLE:{}", escape(title)));
    }
    if let Some(department) = item.string(0x3A18).filter(|s| !s.trim().is_empty()) {
        lines.push(format!("X-P2M-DEPARTMENT:{}", escape(department)));
    }

    for (id, label) in [(0x8083, "WORK"), (0x8084, "HOME"), (0x8085, "OTHER")] {
        if let Some(email) = item.string(id).filter(|s| s.contains('@')) {
            lines.push(format!("EMAIL;TYPE=INTERNET,{}:{}", label, escape(email)));
        }
    }
    if let Some(email) = item.string(0x3A4F).filter(|s| s.contains('@')) {
        lines.push(format!("EMAIL;TYPE=INTERNET:{}", escape(email)));
    }

    for (id, ty) in [
        (0x3A09, "WORK,VOICE"),
        (0x3A1B, "WORK,FAX"),
        (0x3A1F, "CELL,VOICE"),
        (0x3A0D, "HOME,VOICE"),
        (0x3A25, "HOME,FAX"),
        (0x3A1C, "CELL,VOICE"),
        (0x3A1D, "PAGER"),
        (0x3A1E, "WORK,VOICE"),
    ] {
        if let Some(phone) = item.string(id).filter(|s| !s.trim().is_empty()) {
            let phone = phone.trim();
            if !lines
                .iter()
                .any(|l| l.ends_with(&format!(":{}", escape(phone))))
            {
                lines.push(format!("TEL;TYPE={}:{}", ty, escape(phone)));
            }
        }
    }

    let street = item.string(0x3A5D).unwrap_or("");
    let city = item.string(0x3A59).unwrap_or("");
    let region = item.string(0x3A5C).unwrap_or("");
    let postal = item.string(0x3A5A).unwrap_or("");
    let country = item.string(0x3A5B).unwrap_or("");
    let pobox = item.string(0x3A5F).unwrap_or("");
    let extended = item.string(0x3A60).unwrap_or("");
    if [street, city, region, postal, country, pobox, extended]
        .iter()
        .any(|s| !s.trim().is_empty())
    {
        lines.push(format!(
            "ADR;TYPE=WORK:{};{};{};{};{};{};{}",
            escape(pobox),
            escape(extended),
            escape(street),
            escape(city),
            escape(region),
            escape(postal),
            escape(country)
        ));
    }

    if let Some(url) = item.string(0x3A4F).filter(|s| s.starts_with("http")) {
        lines.push(format!("URL:{}", escape(url)));
    }
    if let Some(birthday) = item.time(0x3A42) {
        lines.push(format!("BDAY:{}", date_only(birthday)));
    }
    if let Some(note) = item.string(0x1000).filter(|s| !s.trim().is_empty()) {
        lines.push(format!("NOTE:{}", escape(note)));
    }
    if let Some(categories) = categories(item) {
        lines.push(format!("CATEGORIES:{}", escape(&categories)));
    }
    if let Some(rev) = item.time(0x3008) {
        lines.push(format!("REV:{}", utc_stamp(rev)));
    }

    lines.push(format!("X-P2M-FIDELITY:{}", fidelity.as_str()));
    lines.push("END:VCARD".to_string());
    Ok(Rendered {
        bytes: fold_lines(&lines).into_bytes(),
        content_type: "text/vcard; charset=utf-8".to_string(),
        fidelity,
        warnings,
        resource_name: Some(format!("{}.vcf", safe_resource(&uid))),
    })
}

fn first_email(item: &MapiItem) -> Option<&str> {
    [0x8083, 0x8084, 0x8085, 0x3A4F]
        .iter()
        .find_map(|id| item.string(*id).filter(|s| s.contains('@')))
}

fn uid_for(item: &MapiItem, display: &str) -> String {
    if let Some(uid) = item.string(0x1035).filter(|s| !s.trim().is_empty()) {
        let cleaned: String = uid
            .chars()
            .filter(|c| c.is_ascii_graphic() && *c != '<' && *c != '>')
            .take(120)
            .collect();
        if !cleaned.is_empty() {
            return cleaned;
        }
    }
    let mut h = Sha256::new();
    h.update(display.as_bytes());
    h.update(item.string(0x8083).unwrap_or("").as_bytes());
    h.update(item.string(0x3A09).unwrap_or("").as_bytes());
    format!("p2m-{}@pst2mailcow.local", &hex::encode(h.finalize())[..32])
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
        out.push_str("kontakt");
    }
    out
}

fn categories(item: &MapiItem) -> Option<String> {
    let v = item.categories();
    if v.is_empty() {
        None
    } else {
        Some(v.join(","))
    }
}

fn escape(value: &str) -> String {
    value
        .replace('\\', "\\\\")
        .replace(';', "\\;")
        .replace(',', "\\,")
        .replace("\r\n", "\\n")
        .replace(['\n', '\r'], "\\n")
}

fn date_only(ts: i64) -> String {
    let stamp = jiff::Timestamp::from_second(ts).unwrap_or(jiff::Timestamp::UNIX_EPOCH);
    stamp
        .to_zoned(jiff::tz::TimeZone::UTC)
        .strftime("%Y-%m-%d")
        .to_string()
}

fn utc_stamp(ts: i64) -> String {
    let stamp = jiff::Timestamp::from_second(ts).unwrap_or(jiff::Timestamp::UNIX_EPOCH);
    stamp
        .to_zoned(jiff::tz::TimeZone::UTC)
        .strftime("%Y%m%dT%H%M%SZ")
        .to_string()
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

#[cfg(test)]
mod tests {
    use super::*;
    use p2m_core::domain::MapiValue;

    #[test]
    fn renders_vcard_30() {
        let mut item = MapiItem::default();
        item.properties
            .insert(0x3A06, MapiValue::Str("Erika".into()));
        item.properties
            .insert(0x3A08, MapiValue::Str("Mustermann".into()));
        item.properties
            .insert(0x8083, MapiValue::Str("erika@example.de".into()));
        item.properties
            .insert(0x3A16, MapiValue::Str("Beispiel GmbH".into()));
        let rendered = render_contact(&item, ItemKind::Contact).unwrap();
        let text = String::from_utf8(rendered.bytes).unwrap();
        assert!(text.starts_with("BEGIN:VCARD\r\nVERSION:3.0\r\n"));
        assert!(text.contains("FN:Erika Mustermann"));
        assert!(text.contains("N:Mustermann;Erika;;;"));
        assert!(text.contains("EMAIL;TYPE=INTERNET,WORK:erika@example.de"));
        assert!(text.contains("ORG:Beispiel GmbH"));
        assert!(text.ends_with("END:VCARD\r\n"));
    }

    #[test]
    fn distribution_list_is_unsupported() {
        let rendered = render_contact(&MapiItem::default(), ItemKind::DistributionList).unwrap();
        assert_eq!(rendered.fidelity, Fidelity::Unsupported);
        assert!(rendered.resource_name.is_none());
    }

    #[test]
    fn missing_fn_and_email_fails() {
        let error = render_contact(&MapiItem::default(), ItemKind::Contact).unwrap_err();
        assert_eq!(error.code, ErrorCode::VcfMissingFn);
    }
}

/// Render a minimal vCard, used by tests.
pub fn basic_vcard(fn_name: &str, email: &str) -> String {
    let mut out = String::new();
    let _ = write!(
        out,
        "BEGIN:VCARD{crlf}VERSION:3.0{crlf}FN:{}{crlf}EMAIL;TYPE=INTERNET:{}{crlf}END:VCARD{crlf}",
        escape(fn_name),
        escape(email),
        crlf = CRLF
    );
    out
}
