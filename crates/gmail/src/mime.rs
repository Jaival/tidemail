//! MIME helpers for `format=full` payloads.

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};

use crate::{Error, Payload};

/// Decode Gmail's base64url (padding tolerated).
pub fn decode_base64url(data: &str) -> Result<Vec<u8>, Error> {
    URL_SAFE_NO_PAD
        .decode(data.trim_end_matches('='))
        .map_err(|e| Error::Parse(format!("base64url: {e}")))
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Bodies {
    pub html: Option<String>,
    pub text: Option<String>,
}

/// An attachment or inline (`cid:`) part.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttachmentInfo {
    pub part_id: Option<String>,
    pub filename: String,
    pub mime_type: String,
    pub size: u64,
    /// For `attachments.get`. `None` when the data is inline in the payload.
    pub attachment_id: Option<String>,
    /// `Content-ID` without angle brackets; referenced by `cid:` URLs.
    pub content_id: Option<String>,
}

fn is_body_candidate(p: &Payload, mime: &str) -> bool {
    p.mime_type.eq_ignore_ascii_case(mime) && p.filename.is_empty() && p.parts.is_empty()
}

fn charset(p: &Payload) -> Option<&str> {
    let ct = p.header("Content-Type")?;
    let idx = ct.to_ascii_lowercase().find("charset=")? + "charset=".len();
    Some(ct[idx..].split(';').next()?.trim().trim_matches('"'))
}

fn decode_part(p: &Payload) -> Result<Option<String>, Error> {
    let Some(data) = p.body.data.as_deref() else {
        return Ok(None);
    };
    let bytes = decode_base64url(data)?;
    let enc = charset(p)
        .and_then(|c| encoding_rs::Encoding::for_label(c.as_bytes()))
        .unwrap_or(encoding_rs::UTF_8);
    Ok(Some(enc.decode(&bytes).0.into_owned()))
}

/// The text of a message or of one of its parts (attachments excluded).
///
/// The parts of a `multipart/alternative` are forms of one text: the first of
/// each kind. Other containers hold pieces of one text (Apple Mail splits it
/// around a file, mailing lists add a footer): all of them, in order. A mail
/// inside the mail counts only when there is no other text.
pub fn extract_bodies(p: &Payload) -> Result<Bodies, Error> {
    if is_body_candidate(p, "text/html") {
        return Ok(Bodies { html: decode_part(p)?, text: None });
    }
    if is_body_candidate(p, "text/plain") {
        return Ok(Bodies { html: None, text: decode_part(p)? });
    }
    let mime = p.mime_type.to_ascii_lowercase();
    let (mails, parts): (Vec<_>, Vec<_>) = p
        .parts
        .iter()
        .partition(|c| c.mime_type.to_ascii_lowercase().starts_with("message/"));
    let mut found = with_text(&parts)?;
    if found.is_empty() {
        found = with_text(&mails)?;
        found.truncate(1);
    }
    if mime == "multipart/alternative" {
        return Ok(Bodies {
            html: found.iter_mut().find_map(|b| b.html.take()),
            text: found.iter_mut().find_map(|b| b.text.take()),
        });
    }
    let html = found.iter().any(|b| b.html.is_some()).then(|| {
        found
            .iter()
            .map(|b| match b {
                Bodies { html: Some(h), .. } => h.clone(),
                b => text_as_html(b.text.as_deref().unwrap_or_default()),
            })
            .collect()
    });
    // A piece without a plain form is missing here: the HTML has all of them.
    let texts: Option<Vec<String>> = found.into_iter().map(|b| b.text).collect();
    Ok(Bodies {
        html,
        text: texts.filter(|t| !t.is_empty()).map(|t| t.join("\n\n")),
    })
}

/// The bodies of `parts`, without the blank ones.
fn with_text(parts: &[&Payload]) -> Result<Vec<Bodies>, Error> {
    let filled = |s: Option<String>| s.filter(|s| !s.trim().is_empty());
    let mut out = Vec::new();
    for p in parts {
        let b = extract_bodies(p)?;
        let b = Bodies { html: filled(b.html), text: filled(b.text) };
        if b != Bodies::default() {
            out.push(b);
        }
    }
    Ok(out)
}

fn text_as_html(text: &str) -> String {
    let text = text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    format!("<div style=\"white-space: pre-wrap\">{text}</div>")
}

fn collect(p: &Payload, out: &mut Vec<AttachmentInfo>) {
    if !p.parts.is_empty() {
        for c in &p.parts {
            collect(c, out);
        }
        return;
    }
    let content_id = p.header("Content-ID").map(|v| {
        v.trim()
            .trim_start_matches('<')
            .trim_end_matches('>')
            .to_string()
    });
    // Plain body parts (no filename, no Content-ID) are not attachments.
    if p.filename.is_empty() && content_id.is_none() {
        return;
    }
    out.push(AttachmentInfo {
        part_id: p.part_id.clone(),
        filename: p.filename.clone(),
        mime_type: p.mime_type.clone(),
        size: p.body.size,
        attachment_id: p.body.attachment_id.clone(),
        content_id,
    });
}

/// Attachments and inline `cid:` parts, with sizes.
pub fn list_attachments(root: &Payload) -> Vec<AttachmentInfo> {
    let mut out = Vec::new();
    collect(root, &mut out);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn b64(s: &[u8]) -> String {
        URL_SAFE_NO_PAD.encode(s)
    }

    fn payload() -> Payload {
        serde_json::from_value(json!({
            "mimeType": "multipart/mixed",
            "parts": [
                {"partId": "0", "mimeType": "multipart/alternative", "parts": [
                    {"partId": "0.0", "mimeType": "text/plain",
                     "headers": [{"name": "Content-Type", "value": "text/plain; charset=iso-8859-1"}],
                     "body": {"size": 4, "data": b64(&[0x63, 0x61, 0x66, 0xE9])}},
                    {"partId": "0.1", "mimeType": "multipart/related", "parts": [
                        {"partId": "0.1.0", "mimeType": "text/html",
                         "headers": [{"name": "Content-Type", "value": "text/html; charset=\"UTF-8\""}],
                         "body": {"size": 20, "data": b64("<p>héllo <img src=cid:logo></p>".as_bytes())}},
                        {"partId": "0.1.1", "mimeType": "image/png", "filename": "logo.png",
                         "headers": [{"name": "Content-ID", "value": "<logo>"}],
                         "body": {"size": 1234, "attachmentId": "att-logo"}}
                    ]}
                ]},
                {"partId": "1", "mimeType": "application/pdf", "filename": "bill.pdf",
                 "body": {"size": 99999, "attachmentId": "att-pdf"}},
                {"partId": "2", "mimeType": "text/plain", "filename": "notes.txt",
                 "body": {"size": 5, "attachmentId": "att-txt"}}
            ]
        }))
        .unwrap()
    }

    #[test]
    fn decodes_base64url_with_and_without_padding() {
        assert_eq!(decode_base64url("aGk_").unwrap(), b"hi?");
        assert_eq!(decode_base64url("aGk=").unwrap(), b"hi");
        assert!(decode_base64url("!!").is_err());
    }

    #[test]
    fn picks_bodies_honouring_charset_and_skipping_attachments() {
        let b = extract_bodies(&payload()).unwrap();
        assert_eq!(b.text.as_deref(), Some("café"));
        assert!(b.html.unwrap().starts_with("<p>héllo"));
    }

    #[test]
    fn lists_attachments_and_inline_parts() {
        let a = list_attachments(&payload());
        let names: Vec<_> = a.iter().map(|x| x.filename.as_str()).collect();
        assert_eq!(names, ["logo.png", "bill.pdf", "notes.txt"]);
        assert_eq!(a[0].content_id.as_deref(), Some("logo"));
        assert_eq!(a[0].size, 1234);
        assert_eq!(a[1].attachment_id.as_deref(), Some("att-pdf"));
        assert_eq!(a[1].content_id, None);
    }

    fn part(mime: &str, text: &str) -> serde_json::Value {
        json!({"mimeType": mime, "body": {"size": text.len(), "data": b64(text.as_bytes())}})
    }

    fn bodies(mime: &str, parts: &[serde_json::Value]) -> Bodies {
        let p = json!({"mimeType": mime, "parts": parts});
        extract_bodies(&serde_json::from_value(p).unwrap()).unwrap()
    }

    #[test]
    fn text_around_a_file_is_joined() {
        let pdf = json!({"mimeType": "application/pdf", "filename": "bill.pdf",
                         "body": {"size": 9, "attachmentId": "a"}});
        let b = bodies(
            "multipart/mixed",
            &[part("text/html", "<p>before</p>"), pdf.clone(), part("text/html", "<p>after</p>")],
        );
        assert_eq!(b.html.as_deref(), Some("<p>before</p><p>after</p>"));
        assert_eq!(b.text, None);
        let b = bodies("multipart/mixed", &[part("text/plain", "before"), pdf, part("text/plain", "after")]);
        assert_eq!(b.html, None);
        assert_eq!(b.text.as_deref(), Some("before\n\nafter"));
    }

    #[test]
    fn a_footer_joins_both_forms_of_the_text() {
        let both = json!({"mimeType": "multipart/alternative", "parts": [
            part("text/plain", "hi"), part("text/html", "<p>hi</p>")
        ]});
        let footer = part("text/plain", "-- \nlist <a@b.c>");
        let b = bodies("multipart/mixed", &[both, part("text/plain", " \n"), footer.clone()]);
        assert_eq!(
            b.html.as_deref(),
            Some("<p>hi</p><div style=\"white-space: pre-wrap\">-- \nlist &lt;a@b.c&gt;</div>")
        );
        assert_eq!(b.text.as_deref(), Some("hi\n\n-- \nlist <a@b.c>"));
        // The plain text would be the footer alone: leave it to the HTML.
        let b = bodies("multipart/mixed", &[part("text/html", "<p>hi</p>"), footer.clone()]);
        assert_eq!(b.text, None);
        // An empty HTML form does not hide the plain one.
        let both = json!({"mimeType": "multipart/alternative", "parts": [
            part("text/plain", "hi"), part("text/html", " ")
        ]});
        let b = bodies("multipart/mixed", &[both, footer]);
        assert_eq!((b.html, b.text.as_deref()), (None, Some("hi\n\n-- \nlist <a@b.c>")));
    }

    #[test]
    fn a_mail_inside_the_mail_is_not_its_text() {
        let inner = json!({"mimeType": "message/rfc822", "parts": [part("text/html", "<p>old</p>")]});
        let b = bodies("multipart/mixed", &[part("text/plain", "see below"), inner.clone()]);
        assert_eq!((b.html, b.text.as_deref()), (None, Some("see below")));
        let b = bodies("multipart/mixed", &[inner]);
        assert_eq!(b.html.as_deref(), Some("<p>old</p>"));
    }

    #[test]
    fn single_part_message() {
        let p: Payload = serde_json::from_value(json!({
            "mimeType": "text/plain", "body": {"size": 2, "data": b64(b"ok")}
        }))
        .unwrap();
        let b = extract_bodies(&p).unwrap();
        assert_eq!(b.text.as_deref(), Some("ok"));
        assert_eq!(b.html, None);
        assert!(list_attachments(&p).is_empty());
    }
}
