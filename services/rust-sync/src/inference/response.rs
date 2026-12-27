use crate::http::find_double_crlf;
use crate::protocol::{ErrorKind, ErrorStage, InferResponse};

use super::error::classify_status;

pub(super) type ParseErr = (ErrorStage, ErrorKind, String, Option<u16>);

pub(super) fn parse_response(buf: &[u8]) -> Option<Result<InferResponse, ParseErr>> {
    let (status, body) = split_response(buf)?;
    Some(decode_body(status, body))
}

fn split_response(buf: &[u8]) -> Option<(u16, &[u8])> {
    let head_end = find_double_crlf(buf)? + 4;
    let head = std::str::from_utf8(&buf[..head_end]).ok()?;
    let mut lines = head.split("\r\n");
    let status: u16 = lines
        .next()
        .and_then(|l| l.split(' ').nth(1))
        .and_then(|c| c.parse().ok())
        .unwrap_or(0);
    let content_len: usize = lines
        .clone()
        .find_map(|l| {
            let (k, v) = l.split_once(':')?;
            k.trim()
                .eq_ignore_ascii_case("content-length")
                .then(|| v.trim().parse().ok())?
        })
        .unwrap_or(0);
    if buf.len() < head_end + content_len {
        return None;
    }
    Some((status, &buf[head_end..head_end + content_len]))
}

fn decode_body(status: u16, body: &[u8]) -> Result<InferResponse, ParseErr> {
    if !(200..300).contains(&status) {
        let kind = classify_status(status);
        return Err((
            ErrorStage::InferenceRequest,
            kind,
            format!("inference returned status {status}"),
            Some(status),
        ));
    }
    match serde_json::from_slice::<InferResponse>(body) {
        Ok(infer) => Ok(infer),
        Err(e) => Err((
            ErrorStage::InferenceResponseParse,
            ErrorKind::ParseError,
            e.to_string(),
            Some(status),
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BODY: &str = r#"{"rms":0.5,"zero_crossings":3,"checksum":9,"samples":320,"transcript":"now","audio_bytes":640}"#;

    fn response(status_line: &str, body: &str) -> Vec<u8> {
        format!(
            "HTTP/1.1 {status_line}\r\nContent-Type: application/json\r\ncontent-length: {}\r\n\r\n{body}",
            body.len()
        )
        .into_bytes()
    }

    #[test]
    fn incomplete_head_or_body_needs_more_bytes() {
        assert!(parse_response(b"HTTP/1.1 200 OK\r\nContent-Le").is_none());
        let full = response("200 OK", BODY);
        assert!(parse_response(&full[..full.len() - 1]).is_none());
    }

    #[test]
    fn complete_2xx_response_decodes() {
        let parsed = parse_response(&response("200 OK", BODY)).unwrap().unwrap();
        assert_eq!(parsed.checksum, 9);
        assert_eq!(parsed.transcript, "now");
    }

    #[test]
    fn non_2xx_maps_status_to_error_kind() {
        let (stage, kind, _, status) = parse_response(&response("429 Too Many", ""))
            .unwrap()
            .unwrap_err();
        assert!(matches!(stage, ErrorStage::InferenceRequest));
        assert!(matches!(kind, ErrorKind::Http429));
        assert_eq!(status, Some(429));
        let (_, kind, _, _) = parse_response(&response("503 Unavailable", ""))
            .unwrap()
            .unwrap_err();
        assert!(matches!(kind, ErrorKind::Http5xx));
    }

    #[test]
    fn malformed_json_is_a_parse_error() {
        let (stage, kind, _, status) = parse_response(&response("200 OK", "{nope"))
            .unwrap()
            .unwrap_err();
        assert!(matches!(stage, ErrorStage::InferenceResponseParse));
        assert!(matches!(kind, ErrorKind::ParseError));
        assert_eq!(status, Some(200));
    }
}
