//! Minimal RTSP/1.0 message framing, as used by Wi-Fi Display.

use std::fmt::Write as _;

use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncReadExt};

use crate::Error;

/// Largest message we accept, headers plus body.
const MAX_MESSAGE: usize = 64 * 1024;

/// An RTSP request or response.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Message {
    Request(Request),
    Response(Response),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    pub method: String,
    pub uri: String,
    pub headers: Vec<(String, String)>,
    pub body: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Response {
    pub status: u16,
    pub reason: String,
    pub headers: Vec<(String, String)>,
    pub body: String,
}

fn header<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
    headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(name))
        .map(|(_, v)| v.as_str())
}

impl Request {
    pub fn new(method: &str, uri: &str) -> Self {
        Request {
            method: method.into(),
            uri: uri.into(),
            headers: Vec::new(),
            body: String::new(),
        }
    }

    pub fn header(mut self, name: &str, value: impl Into<String>) -> Self {
        self.headers.push((name.into(), value.into()));
        self
    }

    /// Sets a `text/parameters` body.
    pub fn parameters(mut self, body: impl Into<String>) -> Self {
        self.body = body.into();
        self
    }

    pub fn get(&self, name: &str) -> Option<&str> {
        header(&self.headers, name)
    }

    pub fn cseq(&self) -> Option<u32> {
        self.get("CSeq")?.trim().parse().ok()
    }

    /// Serializes with the given CSeq.
    pub fn encode(&self, cseq: u32) -> String {
        let mut s = format!("{} {} RTSP/1.0\r\nCSeq: {cseq}\r\n", self.method, self.uri);
        encode_rest(&mut s, &self.headers, &self.body);
        s
    }
}

impl Response {
    pub fn ok() -> Self {
        Response::status(200, "OK")
    }

    pub fn status(status: u16, reason: &str) -> Self {
        Response {
            status,
            reason: reason.into(),
            headers: Vec::new(),
            body: String::new(),
        }
    }

    pub fn header(mut self, name: &str, value: impl Into<String>) -> Self {
        self.headers.push((name.into(), value.into()));
        self
    }

    pub fn get(&self, name: &str) -> Option<&str> {
        header(&self.headers, name)
    }

    pub fn cseq(&self) -> Option<u32> {
        self.get("CSeq")?.trim().parse().ok()
    }

    /// Serializes, answering the request with `cseq`.
    pub fn encode(&self, cseq: u32) -> String {
        let mut s = format!(
            "RTSP/1.0 {} {}\r\nCSeq: {cseq}\r\n",
            self.status, self.reason
        );
        encode_rest(&mut s, &self.headers, &self.body);
        s
    }
}

fn encode_rest(s: &mut String, headers: &[(String, String)], body: &str) {
    for (k, v) in headers {
        let _ = write!(s, "{k}: {v}\r\n");
    }
    if !body.is_empty() {
        let _ = write!(
            s,
            "Content-Type: text/parameters\r\nContent-Length: {}\r\n",
            body.len()
        );
    }
    s.push_str("\r\n");
    s.push_str(body);
}

/// Reads one message. Returns `Ok(None)` when the peer closed the connection
/// between messages.
pub async fn read_message<R: AsyncBufRead + Unpin>(r: &mut R) -> Result<Option<Message>, Error> {
    let mut lines = Vec::new();
    let mut total = 0;
    loop {
        let mut line = String::new();
        let n = r.read_line(&mut line).await?;
        if n == 0 {
            return if lines.is_empty() {
                Ok(None)
            } else {
                Err(Error::Protocol("connection closed mid-message".into()))
            };
        }
        total += n;
        if total > MAX_MESSAGE {
            return Err(Error::Protocol("message too large".into()));
        }
        let line = line.trim_end_matches(['\r', '\n']).to_string();
        if line.is_empty() {
            if lines.is_empty() {
                continue; // stray blank line between messages
            }
            break;
        }
        lines.push(line);
    }

    let start = lines.remove(0);
    let headers: Vec<(String, String)> = lines
        .iter()
        .filter_map(|l| l.split_once(':'))
        .map(|(k, v)| (k.trim().to_string(), v.trim().to_string()))
        .collect();
    let len: usize = header(&headers, "Content-Length")
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    if total + len > MAX_MESSAGE {
        return Err(Error::Protocol("message too large".into()));
    }
    let mut body = vec![0; len];
    r.read_exact(&mut body).await?;
    let body = String::from_utf8_lossy(&body).into_owned();

    if let Some(rest) = start.strip_prefix("RTSP/1.0 ") {
        let (code, reason) = rest.split_once(' ').unwrap_or((rest, ""));
        let status = code
            .parse()
            .map_err(|_| Error::Protocol(format!("bad status line: {start}")))?;
        Ok(Some(Message::Response(Response {
            status,
            reason: reason.into(),
            headers,
            body,
        })))
    } else {
        let mut parts = start.split(' ');
        match (parts.next(), parts.next(), parts.next()) {
            (Some(method), Some(uri), Some("RTSP/1.0")) => Ok(Some(Message::Request(Request {
                method: method.into(),
                uri: uri.into(),
                headers,
                body,
            }))),
            _ => Err(Error::Protocol(format!("bad request line: {start}"))),
        }
    }
}

/// Parses a `text/parameters` body into `(name, value)` pairs.
pub fn parse_parameters(body: &str) -> Vec<(String, String)> {
    body.lines()
        .filter_map(|l| {
            let l = l.trim();
            if l.is_empty() {
                return None;
            }
            Some(match l.split_once(':') {
                Some((k, v)) => (k.trim().to_string(), v.trim().to_string()),
                None => (l.to_string(), String::new()),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn parse(s: &str) -> Message {
        let mut r = tokio::io::BufReader::new(s.as_bytes());
        read_message(&mut r).await.unwrap().unwrap()
    }

    #[tokio::test]
    async fn round_trips_a_request_with_body() {
        let req = Request::new("SET_PARAMETER", "rtsp://localhost/wfd1.0")
            .parameters("wfd_trigger_method: SETUP\r\n");
        let text = req.encode(5);
        assert!(text.starts_with("SET_PARAMETER rtsp://localhost/wfd1.0 RTSP/1.0\r\nCSeq: 5\r\n"));
        let Message::Request(back) = parse(&text).await else {
            panic!()
        };
        assert_eq!(back.method, "SET_PARAMETER");
        assert_eq!(back.cseq(), Some(5));
        assert_eq!(back.body, "wfd_trigger_method: SETUP\r\n");
    }

    #[tokio::test]
    async fn parses_a_response() {
        let m =
            parse("RTSP/1.0 200 OK\r\nCSeq: 1\r\nPublic: org.wfa.wfd1.0, GET_PARAMETER\r\n\r\n")
                .await;
        let Message::Response(r) = m else { panic!() };
        assert_eq!(r.status, 200);
        assert_eq!(r.cseq(), Some(1));
        assert_eq!(r.get("public"), Some("org.wfa.wfd1.0, GET_PARAMETER"));
    }

    #[tokio::test]
    async fn reads_back_to_back_messages() {
        let s = "RTSP/1.0 200 OK\r\nCSeq: 1\r\n\r\nOPTIONS * RTSP/1.0\r\nCSeq: 1\r\n\r\n";
        let mut r = tokio::io::BufReader::new(s.as_bytes());
        assert!(matches!(
            read_message(&mut r).await.unwrap(),
            Some(Message::Response(_))
        ));
        assert!(matches!(
            read_message(&mut r).await.unwrap(),
            Some(Message::Request(_))
        ));
        assert!(read_message(&mut r).await.unwrap().is_none());
    }

    #[test]
    fn parses_parameter_bodies() {
        let p = parse_parameters("wfd_audio_codecs: AAC 00000001 00\r\nwfd_idr_request\r\n");
        assert_eq!(p[0], ("wfd_audio_codecs".into(), "AAC 00000001 00".into()));
        assert_eq!(p[1], ("wfd_idr_request".into(), String::new()));
    }
}
