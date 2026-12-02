//! Deterministic RFC 5322 / MIME rendering of Outlook messages.

use std::fmt::Write as _;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as B64;
use p2m_core::domain::{Fidelity, MapiAttachment, MapiItem, MapiRecipient, Rendered};
use p2m_core::error::{Error, ErrorCode, Result};
use sha2::{Digest, Sha256};
use unicode_normalization::UnicodeNormalization;

const CRLF: &str = "\r\n";

/// Render one message. Attachments are embedded recursively up to depth 3.
pub fn render_message(item: &MapiItem) -> Result<Rendered> {
    render_message_at(item, 0)
}

fn render_message_at(item: &MapiItem, depth: usize) -> Result<Rendered> {
    let mut warnings = Vec::new();
    let mut fidelity = Fidelity::Exact;

    let from = sender(item);
    let mut to = Vec::new();
    let mut cc = Vec::new();
    let mut bcc = Vec::new();
    for r in &item.recipients {
        let Some(address) = r.smtp_address() else {
            continue;
        };
        let formatted = format_address(r.string(0x3001), address);
        match r.i32(0x0C15).unwrap_or(1) {
            2 => cc.push(formatted),
            3 => bcc.push(formatted),
            _ => to.push(formatted),
        }
    }
    if to.is_empty() {
        warnings.push("Kein Empfänger mit SMTP-Adresse vorhanden".to_string());
        fidelity = Fidelity::Degraded;
    }

    let subject = item.subject();
    let date = item.time(0x0039).or_else(|| item.time(0x0E06));
    let message_id = message_id(item);

    let (body_entity, body_fidelity) = build_body(item, &mut warnings)?;
    fidelity = worse(fidelity, body_fidelity);

    let (file_attachments, inline_attachments) = split_attachments(item, depth, &mut warnings)?;
    let mut root = body_entity;

    if !file_attachments.is_empty() || !inline_attachments.is_empty() {
        let boundary = boundary_for(item, "mixed");
        let mut parts = Vec::new();
        if inline_attachments.is_empty() {
            parts.push(root);
        } else {
            let rel_boundary = boundary_for(item, "related");
            let mut rel = String::new();
            let _ = write!(
                rel,
                "Content-Type: multipart/related; boundary=\"{}\"{}",
                rel_boundary, CRLF
            );
            rel.push_str(CRLF);
            rel.push_str("--");
            rel.push_str(&rel_boundary);
            rel.push_str(CRLF);
            rel.push_str(&root);
            rel.push_str(CRLF);
            for att in inline_attachments {
                rel.push_str("--");
                rel.push_str(&rel_boundary);
                rel.push_str(CRLF);
                rel.push_str(&attachment_entity(&att, depth)?);
                rel.push_str(CRLF);
            }
            rel.push_str("--");
            rel.push_str(&rel_boundary);
            rel.push_str("--");
            rel.push_str(CRLF);
            parts.push(rel);
        }
        for att in file_attachments {
            parts.push(attachment_entity(&att, depth)?);
        }
        let mut mixed = String::new();
        let _ = write!(
            mixed,
            "Content-Type: multipart/mixed; boundary=\"{}\"{}",
            boundary, CRLF
        );
        mixed.push_str(CRLF);
        for part in parts {
            mixed.push_str("--");
            mixed.push_str(&boundary);
            mixed.push_str(CRLF);
            mixed.push_str(&part);
            mixed.push_str(CRLF);
        }
        mixed.push_str("--");
        mixed.push_str(&boundary);
        mixed.push_str("--");
        mixed.push_str(CRLF);
        root = mixed;
    }

    let mut out = String::new();
    write_header(&mut out, "MIME-Version", "1.0");
    if let Some(ts) = date {
        write_header(&mut out, "Date", &rfc5322_date(ts));
    }
    write_header(&mut out, "From", &from);
    if !to.is_empty() {
        write_header(&mut out, "To", &to.join(", "));
    }
    if !cc.is_empty() {
        write_header(&mut out, "Cc", &cc.join(", "));
    }
    if !bcc.is_empty() {
        // Never write Bcc into the stored message; it would leak recipients.
        warnings.push(format!(
            "{} Bcc-Empfänger nicht in den Header geschrieben",
            bcc.len()
        ));
    }
    write_header(&mut out, "Subject", &header_text(subject));
    write_header(&mut out, "Message-ID", &message_id);
    if let Some(irt) = item.string(0x1042) {
        if !irt.trim().is_empty() {
            write_header(&mut out, "In-Reply-To", &clean_header(irt));
        }
    }
    if let Some(references) = item.string(0x1039) {
        if !references.trim().is_empty() {
            write_header(&mut out, "References", &clean_header(references));
        }
    }
    write_header(&mut out, "X-Mailer", "pst2mailcow 0.1.0");
    write_header(&mut out, "X-P2M-Fidelity", fidelity.as_str());
    out.push_str(&root);

    Ok(Rendered {
        bytes: out.into_bytes(),
        content_type: "message/rfc822".to_string(),
        fidelity,
        warnings,
        resource_name: None,
    })
}

fn build_body(item: &MapiItem, warnings: &mut Vec<String>) -> Result<(String, Fidelity)> {
    let mut fidelity = Fidelity::Exact;
    let html = item
        .html()
        .map(|b| String::from_utf8_lossy(b).into_owned())
        .filter(|s| !s.trim().is_empty());
    let mut plain = item
        .body()
        .map(ToOwned::to_owned)
        .filter(|s| !s.trim().is_empty());

    if plain.is_none() && html.is_none() {
        if let Some(rtf) = item.rtf_compressed() {
            match compressed_rtf::decompress_rtf(rtf) {
                Ok(text) => {
                    plain = Some(rtf_to_text(&text));
                    fidelity = Fidelity::Reconstructed;
                    warnings.push("RTF-Inhalt nach Text konvertiert (MIME-302)".to_string());
                }
                Err(e) => {
                    warnings.push(format!("RTF-Kompression nicht lesbar: {e} (MIME-302)"));
                    fidelity = Fidelity::Degraded;
                }
            }
        }
    }

    let plain = plain.unwrap_or_default();
    let plain_entity = format!(
        "Content-Type: text/plain; charset=utf-8{crlf}Content-Transfer-Encoding: quoted-printable{crlf}{crlf}{}",
        qp_encode(plain.as_bytes()),
        crlf = CRLF
    );

    let Some(html) = html else {
        return Ok((plain_entity, fidelity));
    };

    let html_entity = format!(
        "Content-Type: text/html; charset=utf-8{crlf}Content-Transfer-Encoding: quoted-printable{crlf}{crlf}{}",
        qp_encode(html.as_bytes()),
        crlf = CRLF
    );
    if plain.trim().is_empty() {
        return Ok((html_entity, fidelity));
    }

    let boundary = boundary_for(item, "alt");
    let mut alt = String::new();
    let _ = write!(
        alt,
        "Content-Type: multipart/alternative; boundary=\"{}\"{}",
        boundary, CRLF
    );
    alt.push_str(CRLF);
    alt.push_str("--");
    alt.push_str(&boundary);
    alt.push_str(CRLF);
    alt.push_str(&plain_entity);
    alt.push_str(CRLF);
    alt.push_str("--");
    alt.push_str(&boundary);
    alt.push_str(CRLF);
    alt.push_str(&html_entity);
    alt.push_str(CRLF);
    alt.push_str("--");
    alt.push_str(&boundary);
    alt.push_str("--");
    alt.push_str(CRLF);
    Ok((alt, fidelity))
}

fn split_attachments(
    item: &MapiItem,
    depth: usize,
    warnings: &mut Vec<String>,
) -> Result<(Vec<MapiAttachment>, Vec<MapiAttachment>)> {
    let mut files = Vec::new();
    let mut inline = Vec::new();
    for att in &item.attachments {
        if att.data.is_none() && att.embedded.is_none() {
            if att.filename().is_some() {
                warnings.push(format!(
                    "Anhang ohne Daten übersprungen: {}",
                    att.filename().unwrap_or("?")
                ));
            }
            continue;
        }
        if att
            .data
            .as_ref()
            .is_some_and(|d| d.len() > 50 * 1024 * 1024)
        {
            warnings.push(format!(
                "Anhang größer als 50 MiB übersprungen: {} (MIME-303)",
                att.filename().unwrap_or("?")
            ));
            continue;
        }
        if att.embedded.is_some() && depth >= 3 {
            warnings.push("Verschachtelter Anhang zu tief, übersprungen".to_string());
            continue;
        }
        if att.is_inline() {
            inline.push(att.clone());
        } else {
            files.push(att.clone());
        }
    }
    let _ = item;
    Ok((files, inline))
}

fn attachment_entity(att: &MapiAttachment, depth: usize) -> Result<String> {
    let filename = att
        .filename()
        .map(sanitize_filename)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "anhang.bin".to_string());
    let mime = att
        .mime_type()
        .filter(|m| m.contains('/') && !m.contains(['\r', '\n']))
        .map(ToOwned::to_owned)
        .unwrap_or_else(|| sniff_mime_type(&filename).to_string());

    let data = if let Some(data) = &att.data {
        data.clone()
    } else if let Some(embedded) = &att.embedded {
        render_message_at(embedded, depth + 1)?.bytes
    } else {
        return Err(Error::new(
            ErrorCode::PstItemUnreadable,
            "Anhang ohne Inhalt",
        ));
    };

    let disposition = if att.is_inline() {
        "inline"
    } else {
        "attachment"
    };
    let mut out = String::new();
    write_header(&mut out, "Content-Type", &mime);
    let ascii_name = ascii_fallback(&filename);
    if filename.is_ascii() {
        write_header(
            &mut out,
            "Content-Disposition",
            &format!("{disposition}; filename=\"{}\"", escape_quoted(&ascii_name)),
        );
    } else {
        write_header(
            &mut out,
            "Content-Disposition",
            &format!(
                "{disposition}; filename=\"{}\"; filename*=UTF-8''{}",
                escape_quoted(&ascii_name),
                percent_encode(&filename)
            ),
        );
    }
    if let Some(cid) = att.content_id() {
        write_header(&mut out, "Content-ID", &format!("<{}>", clean_header(cid)));
    }
    write_header(&mut out, "Content-Transfer-Encoding", "base64");
    if att.embedded.is_none() {
        write_header(
            &mut out,
            "X-P2M-SHA256",
            &hex::encode(Sha256::digest(&data)),
        );
    }
    out.push_str(CRLF);
    out.push_str(&base64_wrapped(&data));
    Ok(out)
}

fn sender(item: &MapiItem) -> String {
    let address = item
        .string(0x0C1F)
        .or_else(|| item.string(0x0C1E))
        .filter(|s| s.contains('@'))
        .unwrap_or("unknown@invalid.local");
    let name = item.string(0x0C1A).filter(|s| !s.trim().is_empty());
    format_address(name, address)
}

fn format_address(name: Option<&str>, address: &str) -> String {
    let address = clean_header(address);
    match name.map(str::trim).filter(|n| !n.is_empty()) {
        Some(name) => format!("{} <{}>", display_name(name), address),
        None => address,
    }
}

fn display_name(value: &str) -> String {
    let value = clean_header(value);
    if !value.is_ascii() {
        return header_text(&value);
    }
    if value.chars().any(|c| {
        matches!(
            c,
            ',' | ';' | '<' | '>' | '@' | '(' | ')' | '[' | ']' | ':' | '\\' | '"'
        )
    }) {
        format!("\"{}\"", escape_quoted(&value))
    } else {
        value
    }
}

fn message_id(item: &MapiItem) -> String {
    if let Some(id) = item.string(0x1035) {
        let id = id.trim();
        if id.contains('@') && !id.contains(['<', '>', '\r', '\n', ' ']) {
            return format!("<{id}>");
        }
    }
    let mut h = Sha256::new();
    h.update(item.subject().as_bytes());
    h.update(item.string(0x0C1F).unwrap_or("").as_bytes());
    h.update(item.bytes(0x1000).unwrap_or_default());
    for recipient in &item.recipients {
        if let Some(address) = recipient.smtp_address() {
            h.update(address.as_bytes());
        }
    }
    if let Some(date) = item.time(0x0039) {
        h.update(date.to_le_bytes());
    }
    let hex = hex::encode(h.finalize());
    format!("<{}@pst2mailcow.local>", &hex[..24])
}

fn boundary_for(item: &MapiItem, kind: &str) -> String {
    let mut h = Sha256::new();
    h.update(kind.as_bytes());
    h.update(item.subject().as_bytes());
    if let Some(ts) = item.time(0x0039) {
        h.update(ts.to_le_bytes());
    }
    let hex = hex::encode(h.finalize());
    format!("=_p2m_{}_{}", kind, &hex[..16])
}

fn write_header(out: &mut String, name: &str, value: &str) {
    let value = clean_header(value);
    let folded = fold_header(name, &value);
    out.push_str(&folded);
    out.push_str(CRLF);
}

fn fold_header(name: &str, value: &str) -> String {
    let mut out = String::new();
    out.push_str(name);
    out.push_str(": ");
    let mut line_len = name.len() + 2;
    let mut first = true;
    for token in value.split_inclusive(' ') {
        let token_len = token.len();
        if !first && line_len + token_len > 76 {
            out.push_str(CRLF);
            out.push(' ');
            line_len = 1;
        }
        out.push_str(token);
        line_len += token_len;
        first = false;
    }
    out
}

pub fn clean_header(value: &str) -> String {
    value
        .chars()
        .map(|c| match c {
            '\r' | '\n' | '\t' => ' ',
            c if c.is_control() => ' ',
            c => c,
        })
        .collect::<String>()
        .trim()
        .to_string()
}

fn header_text(value: &str) -> String {
    let value = clean_header(value);
    if value.is_ascii() {
        return value;
    }
    let normalized = value.nfc().collect::<String>();
    // RFC 2047 encoded words are limited to 75 characters. 45 UTF-8 bytes
    // produce at most 60 base64 characters plus the 12-character wrapper.
    let mut words = Vec::new();
    let mut chunk = String::new();
    for ch in normalized.chars() {
        if !chunk.is_empty() && chunk.len() + ch.len_utf8() > 45 {
            words.push(format!("=?UTF-8?B?{}?=", B64.encode(chunk.as_bytes())));
            chunk.clear();
        }
        chunk.push(ch);
    }
    if !chunk.is_empty() {
        words.push(format!("=?UTF-8?B?{}?=", B64.encode(chunk.as_bytes())));
    }
    words.join(" ")
}

fn ascii_fallback(name: &str) -> String {
    let mut out: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_graphic() || c == ' ' || c == '.' {
                c
            } else {
                '_'
            }
        })
        .collect();
    if out.is_empty() {
        out.push_str("anhang.bin");
    }
    out
}

fn sanitize_filename(name: &str) -> String {
    let name = name
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(name)
        .replace(['\r', '\n', '\0'], "");
    let name: String = name.chars().take(200).collect();
    if name.trim().is_empty() {
        "anhang.bin".to_string()
    } else {
        name
    }
}

fn escape_quoted(value: &str) -> String {
    value.replace('\\', "\\\\").replace('"', "\\\"")
}

fn percent_encode(value: &str) -> String {
    let mut out = String::new();
    for byte in value.as_bytes() {
        match *byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                out.push(*byte as char)
            }
            b => {
                let _ = write!(out, "%{b:02X}");
            }
        }
    }
    out
}

fn sniff_mime_type(name: &str) -> &'static str {
    let ext = name.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    match ext.as_str() {
        "txt" => "text/plain",
        "html" | "htm" => "text/html",
        "pdf" => "application/pdf",
        "doc" => "application/msword",
        "docx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        "xls" => "application/vnd.ms-excel",
        "xlsx" => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        "ppt" => "application/vnd.ms-powerpoint",
        "pptx" => "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        "jpg" | "jpeg" => "image/jpeg",
        "png" => "image/png",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "zip" => "application/zip",
        "ics" => "text/calendar",
        "vcf" => "text/vcard",
        _ => "application/octet-stream",
    }
}

/// RFC 2045 quoted-printable with CRLF line endings.
pub fn qp_encode(input: &[u8]) -> String {
    let mut out = String::new();
    let mut line_len = 0usize;
    let bytes = normalize_newlines(input);
    for (idx, &b) in bytes.iter().enumerate() {
        let next_is_newline = bytes.get(idx + 1).is_none_or(|n| *n == b'\n');
        let encode = match b {
            b'=' => true,
            b if b < 0x20 && b != b'\n' && b != b'\t' => true,
            b if b > 0x7E => true,
            b' ' | b'\t' if next_is_newline => true,
            _ => false,
        };
        if b == b'\n' {
            out.push_str(CRLF);
            line_len = 0;
            continue;
        }
        let token = if encode {
            format!("={b:02X}")
        } else {
            (b as char).to_string()
        };
        if line_len + token.len() > 73 {
            out.push('=');
            out.push_str(CRLF);
            line_len = 0;
        }
        out.push_str(&token);
        line_len += token.len();
    }
    out
}

fn normalize_newlines(input: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(input.len());
    let mut i = 0;
    while i < input.len() {
        if input[i] == b'\r' {
            if input.get(i + 1) == Some(&b'\n') {
                i += 2;
            } else {
                i += 1;
            }
            out.push(b'\n');
        } else {
            out.push(input[i]);
            i += 1;
        }
    }
    out
}

/// Base64 with 76-character lines and CRLF.
pub fn base64_wrapped(data: &[u8]) -> String {
    let encoded = B64.encode(data);
    let mut out = String::with_capacity(encoded.len() + encoded.len() / 76 * 2 + 2);
    for chunk in encoded.as_bytes().chunks(76) {
        out.push_str(std::str::from_utf8(chunk).unwrap_or(""));
        out.push_str(CRLF);
    }
    out
}

fn rfc5322_date(ts: i64) -> String {
    let stamp = jiff::Timestamp::from_second(ts).unwrap_or(jiff::Timestamp::UNIX_EPOCH);
    stamp
        .to_zoned(jiff::tz::TimeZone::UTC)
        .strftime("%a, %d %b %Y %H:%M:%S +0000")
        .to_string()
}

fn ugly_rtf_to_text(rtf: &str) -> String {
    let mut out = String::new();
    let mut chars = rtf.chars().peekable();
    let mut skip_group = false;
    while let Some(c) = chars.next() {
        match c {
            '{' => {}
            '}' => skip_group = false,
            '\\' => {
                let mut word = String::new();
                while let Some(&n) = chars.peek() {
                    if n.is_ascii_alphabetic() {
                        word.push(n);
                        chars.next();
                    } else {
                        break;
                    }
                }
                match word.as_str() {
                    "par" | "line" => out.push('\n'),
                    "tab" => out.push('\t'),
                    "star" => skip_group = true,
                    "u" => {
                        let mut num = String::new();
                        while let Some(&n) = chars.peek() {
                            if n.is_ascii_digit() || n == '-' {
                                num.push(n);
                                chars.next();
                            } else {
                                break;
                            }
                        }
                        if let Ok(v) = num.parse::<i32>() {
                            let ch = char::from_u32(v.rem_euclid(65536) as u32).unwrap_or('?');
                            out.push(ch);
                            // Skip the ANSI fallback character.
                            let _ = chars.next();
                        }
                    }
                    _ => {}
                }
                while let Some(&n) = chars.peek() {
                    if n == ' ' || n.is_ascii_digit() || n == '-' {
                        chars.next();
                    } else {
                        break;
                    }
                }
                if chars.peek() == Some(&' ') {
                    chars.next();
                }
                if !skip_group && out.ends_with('\n') && out.ends_with("\n\n") {
                    // Keep it simple.
                }
            }
            '\r' | '\n' => {}
            c if !c.is_control() => out.push(c),
            _ => {}
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn rtf_to_text(rtf: &str) -> String {
    ugly_rtf_to_text(rtf)
}

fn worse(a: Fidelity, b: Fidelity) -> Fidelity {
    use Fidelity::*;
    match (a, b) {
        (Unsupported, _) | (_, Unsupported) => Unsupported,
        (Degraded, _) | (_, Degraded) => Degraded,
        (Converted, _) | (_, Converted) => Converted,
        (Reconstructed, _) | (_, Reconstructed) => Reconstructed,
        _ => Exact,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use p2m_core::domain::{MapiAttachment, MapiItem, MapiValue};

    fn item() -> MapiItem {
        let mut item = MapiItem::default();
        item.properties
            .insert(0x001A, MapiValue::Str("IPM.Note".into()));
        item.properties
            .insert(0x0037, MapiValue::Str("Prüfung & Test".into()));
        item.properties
            .insert(0x1000, MapiValue::Str("Hallo Welt\nZeile 2".into()));
        item.properties
            .insert(0x0C1F, MapiValue::Str("absender@example.de".into()));
        item.properties
            .insert(0x0C1A, MapiValue::Str("Absender".into()));
        item.properties
            .insert(0x0039, MapiValue::Time(1_700_000_000));
        item.recipients
            .push(recipient("empfänger@example.de", "Empfänger", 1));
        item
    }

    #[test]
    fn renders_headers_and_body() {
        let rendered = render_message(&item()).unwrap();
        let text = String::from_utf8(rendered.bytes).unwrap();
        assert!(
            text.contains("From: Absender <absender@example.de>"),
            "{text}"
        );
        assert!(text.contains("To:"));
        assert!(text.contains("Subject: =?UTF-8?B?"));
        assert!(text.contains("Content-Type: text/plain; charset=utf-8"));
        assert!(text.contains("Hallo Welt"));
        assert!(!text.contains("Bcc:"));
    }

    #[test]
    fn attachment_is_base64_and_named() {
        let mut item = item();
        item.attachments.push(MapiAttachment {
            properties: [
                (0x3707, MapiValue::Str("bericht.pdf".into())),
                (0x370E, MapiValue::Str("application/pdf".into())),
            ]
            .into_iter()
            .collect(),
            data: Some(b"%PDF-1.4 test".to_vec()),
            embedded: None,
        });
        let rendered = render_message(&item).unwrap();
        let text = String::from_utf8(rendered.bytes).unwrap();
        assert!(text.contains("multipart/mixed"));
        assert!(text.contains("filename=\"bericht.pdf\""));
        assert!(text.contains("JVBERi0xLjQgdGVzdA=="));
    }

    #[test]
    fn quoted_printable_encodes_equals_and_umlauts() {
        let value = qp_encode("ä = 1\n".as_bytes());
        assert!(value.contains("=C3=A4"));
        assert!(value.contains("=3D"));
        assert!(value.contains("\r\n"));
    }

    #[test]
    fn display_name_with_comma_is_quoted() {
        assert_eq!(
            format_address(Some("Doe, John"), "john@example.de"),
            "\"Doe, John\" <john@example.de>"
        );
    }

    #[test]
    fn long_subject_uses_short_encoded_words() {
        let subject = "Grüße ".repeat(40);
        let encoded = header_text(&subject);
        for word in encoded.split(' ') {
            assert!(word.len() <= 75, "encoded word too long: {}", word.len());
            assert!(word.starts_with("=?UTF-8?B?") && word.ends_with("?="));
        }
    }
}

/// Compose a minimal text-only message for tests and diagnostics.
pub fn plain_message(to: &str, subject: &str, body: &str) -> Vec<u8> {
    format!(
        "MIME-Version: 1.0\r\nTo: {}\r\nSubject: {}\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Transfer-Encoding: quoted-printable\r\n\r\n{}",
        clean_header(to),
        header_text(subject),
        qp_encode(body.as_bytes())
    )
    .into_bytes()
}

/// Helper for tests.
pub fn recipient(address: &str, name: &str, kind: i32) -> MapiRecipient {
    let mut r = MapiRecipient::default();
    r.properties.insert(
        0x39FE,
        p2m_core::domain::MapiValue::Str(address.to_string()),
    );
    r.properties
        .insert(0x3001, p2m_core::domain::MapiValue::Str(name.to_string()));
    r.properties
        .insert(0x0C15, p2m_core::domain::MapiValue::I32(kind));
    r
}
