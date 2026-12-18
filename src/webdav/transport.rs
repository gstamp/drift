//! The HTTP port the WebDAV client talks through.
//!
//! [`DavTransport`] is deliberately small: a method, a URL, headers and an
//! optional body in; a status, headers and a streaming body out. The real
//! implementation is ureq; tests use the fake in this module's `fake` part,
//! which records requests and replays canned responses.

use std::io::Read;
use std::sync::OnceLock;
use std::time::Duration;

/// A request body. A reader body states its length so the request carries a
/// `Content-Length` rather than chunked transfer encoding, which some PHP
/// servers (Nextcloud behind PHP-FPM among them) store as an empty file.
pub enum DavBody<'a> {
    Empty,
    Bytes(&'a [u8]),
    Reader {
        reader: &'a mut dyn Read,
        length: u64,
    },
}

pub struct DavRequest<'a> {
    pub method: &'static str,
    pub url: String,
    pub headers: Vec<(&'static str, String)>,
    pub body: DavBody<'a>,
}

pub struct DavResponse {
    pub status: u16,
    #[cfg_attr(
        not(test),
        allow(dead_code, reason = "only tests read response headers")
    )]
    pub headers: Vec<(String, String)>,
    pub body: Box<dyn Read>,
}

impl DavResponse {
    #[cfg(test)]
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }

    /// Read the whole body as text, replacing invalid UTF-8.
    pub fn text(mut self) -> Result<String, TransportError> {
        let mut bytes = Vec::new();
        self.body
            .read_to_end(&mut bytes)
            .map_err(TransportError::from_io)?;
        Ok(match String::from_utf8(bytes) {
            Ok(text) => text,
            Err(error) => String::from_utf8_lossy(error.as_bytes()).into_owned(),
        })
    }

    pub fn is_success(&self) -> bool {
        (200..300).contains(&self.status)
    }
}

/// Why a request got no HTTP answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TransportError {
    /// DNS failed, the connection was refused or dropped.
    Unreachable(String),
    TimedOut,
    /// The TLS handshake failed: a bad certificate, or no common protocol.
    Tls(String),
    Cancelled,
    Other(String),
}

impl TransportError {
    pub fn from_io(error: std::io::Error) -> Self {
        use std::io::ErrorKind;
        // Windows reports name lookup failures as WSA codes with no
        // matching ErrorKind: WSAHOST_NOT_FOUND, WSATRY_AGAIN,
        // WSANO_RECOVERY and WSANO_DATA.
        if matches!(error.raw_os_error(), Some(11001..=11004)) {
            return Self::Unreachable(error.to_string());
        }
        match error.kind() {
            ErrorKind::TimedOut => Self::TimedOut,
            ErrorKind::Interrupted => Self::Cancelled,
            ErrorKind::ConnectionRefused
            | ErrorKind::ConnectionReset
            | ErrorKind::ConnectionAborted
            | ErrorKind::NotConnected
            | ErrorKind::BrokenPipe
            | ErrorKind::UnexpectedEof
            | ErrorKind::HostUnreachable
            | ErrorKind::NetworkUnreachable
            | ErrorKind::NetworkDown
            | ErrorKind::AddrNotAvailable => Self::Unreachable(error.to_string()),
            _ => match error
                .get_ref()
                .and_then(|inner| inner.downcast_ref::<ureq::Error>())
            {
                Some(inner) => Self::from_ureq_ref(inner),
                None => Self::Other(error.to_string()),
            },
        }
    }

    fn from_ureq(error: ureq::Error) -> Self {
        match error {
            ureq::Error::Io(error) => Self::from_io(error),
            other => Self::from_ureq_ref(&other),
        }
    }

    fn from_ureq_ref(error: &ureq::Error) -> Self {
        match error {
            ureq::Error::HostNotFound => Self::Unreachable("the server name was not found".into()),
            ureq::Error::ConnectionFailed => Self::Unreachable("the connection failed".into()),
            ureq::Error::Timeout(_) => Self::TimedOut,
            ureq::Error::Tls(message) => Self::Tls((*message).to_string()),
            ureq::Error::NativeTls(error) => Self::Tls(error.to_string()),
            ureq::Error::Der(error) => Self::Tls(error.to_string()),
            ureq::Error::TlsRequired => Self::Tls("the server requires a secure connection".into()),
            other => Self::Other(other.to_string()),
        }
    }
}

pub trait DavTransport: Send + Sync {
    fn send(&self, request: DavRequest<'_>) -> Result<DavResponse, TransportError>;
}

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// A read that gets nothing for this long means the connection is dead.
/// There is no overall timeout: a large transfer may take hours, and a
/// chunked upload's final MOVE can take minutes while the server assembles.
const READ_TIMEOUT: Duration = Duration::from_secs(300);
const WRITE_TIMEOUT: Duration = Duration::from_secs(120);

/// ureq over native-tls, which is SChannel on Windows with the system root
/// store. One transport per account keeps its connections alive between
/// requests. The agent, and with it the TLS connector, is built on the first
/// request, never at startup.
pub struct UreqTransport {
    agent: OnceLock<ureq::Agent>,
    read_timeout: Duration,
}

impl Default for UreqTransport {
    fn default() -> Self {
        Self {
            agent: OnceLock::new(),
            read_timeout: READ_TIMEOUT,
        }
    }
}

/// Sign-in requests are small, and someone is waiting on each one, so a
/// silent server fails fast instead of after the transfer timeout.
const INTERACTIVE_READ_TIMEOUT: Duration = Duration::from_secs(20);

impl UreqTransport {
    pub fn new() -> Self {
        Self::default()
    }

    /// A transport for sign-in, probing and sign-out, with a short read timeout.
    pub fn interactive() -> Self {
        Self {
            agent: OnceLock::new(),
            read_timeout: INTERACTIVE_READ_TIMEOUT,
        }
    }

    fn agent(&self) -> &ureq::Agent {
        self.agent.get_or_init(|| {
            let tls = ureq::tls::TlsConfig::builder()
                .provider(ureq::tls::TlsProvider::NativeTls)
                .root_certs(ureq::tls::RootCerts::PlatformVerifier)
                .build();
            let config = ureq::Agent::config_builder()
                .http_status_as_error(false)
                .allow_non_standard_methods(true)
                .user_agent(concat!("Drift/", env!("CARGO_PKG_VERSION"), " (Windows)"))
                .timeout_resolve(Some(CONNECT_TIMEOUT))
                .timeout_connect(Some(CONNECT_TIMEOUT))
                .timeout_per_read(Some(self.read_timeout))
                .timeout_per_write(Some(WRITE_TIMEOUT))
                .tls_config(tls)
                .build();
            ureq::Agent::new_with_config(config)
        })
    }
}

impl DavTransport for UreqTransport {
    fn send(&self, request: DavRequest<'_>) -> Result<DavResponse, TransportError> {
        use ureq::http;
        let method = http::Method::from_bytes(request.method.as_bytes())
            .map_err(|error| TransportError::Other(error.to_string()))?;
        let mut builder = http::Request::builder().method(method).uri(&request.url);
        for (name, value) in &request.headers {
            builder = builder.header(*name, value);
        }
        let response = match request.body {
            DavBody::Empty => builder
                .body(())
                .map_err(|error| TransportError::Other(error.to_string()))
                .and_then(|request| self.agent().run(request).map_err(TransportError::from_ureq)),
            DavBody::Bytes(bytes) => builder
                .body(bytes)
                .map_err(|error| TransportError::Other(error.to_string()))
                .and_then(|request| self.agent().run(request).map_err(TransportError::from_ureq)),
            DavBody::Reader { reader, length } => builder
                .header("Content-Length", length.to_string())
                .body(ureq::SendBody::from_reader(reader))
                .map_err(|error| TransportError::Other(error.to_string()))
                .and_then(|request| self.agent().run(request).map_err(TransportError::from_ureq)),
        }?;
        let (parts, body) = response.into_parts();
        let headers = parts
            .headers
            .iter()
            .filter_map(|(name, value)| {
                value
                    .to_str()
                    .ok()
                    .map(|value| (name.as_str().to_string(), value.to_string()))
            })
            .collect();
        Ok(DavResponse {
            status: parts.status.as_u16(),
            headers,
            body: Box::new(body.into_reader()),
        })
    }
}

#[cfg(test)]
pub mod fake {
    //! A transport that records each request and answers from a queue.

    use super::{DavBody, DavRequest, DavResponse, DavTransport, TransportError};
    use std::collections::VecDeque;
    use std::sync::{Arc, Mutex};

    #[derive(Clone, Debug)]
    pub struct Recorded {
        pub method: String,
        pub url: String,
        pub headers: Vec<(String, String)>,
        pub body: Vec<u8>,
    }

    impl Recorded {
        pub fn header(&self, name: &str) -> Option<&str> {
            self.headers
                .iter()
                .find(|(key, _)| key.eq_ignore_ascii_case(name))
                .map(|(_, value)| value.as_str())
        }
    }

    type Canned = Result<(u16, Vec<(String, String)>, Vec<u8>), TransportError>;

    #[derive(Default)]
    struct State {
        responses: VecDeque<Canned>,
        requests: Vec<Recorded>,
    }

    #[derive(Clone, Default)]
    pub struct FakeTransport(Arc<Mutex<State>>);

    impl FakeTransport {
        pub fn new() -> Self {
            Self::default()
        }

        pub fn respond(&self, status: u16, body: impl Into<Vec<u8>>) -> &Self {
            self.respond_with(status, &[], body)
        }

        pub fn respond_with(
            &self,
            status: u16,
            headers: &[(&str, &str)],
            body: impl Into<Vec<u8>>,
        ) -> &Self {
            let headers = headers
                .iter()
                .map(|(name, value)| (name.to_string(), value.to_string()))
                .collect();
            self.0
                .lock()
                .unwrap()
                .responses
                .push_back(Ok((status, headers, body.into())));
            self
        }

        pub fn fail(&self, error: TransportError) -> &Self {
            self.0.lock().unwrap().responses.push_back(Err(error));
            self
        }

        pub fn requests(&self) -> Vec<Recorded> {
            self.0.lock().unwrap().requests.clone()
        }
    }

    impl DavTransport for FakeTransport {
        fn send(&self, request: DavRequest<'_>) -> Result<DavResponse, TransportError> {
            let body = match request.body {
                DavBody::Empty => Vec::new(),
                DavBody::Bytes(bytes) => bytes.to_vec(),
                DavBody::Reader { reader, length } => {
                    let mut bytes = Vec::new();
                    reader
                        .read_to_end(&mut bytes)
                        .map_err(TransportError::from_io)?;
                    assert_eq!(bytes.len() as u64, length, "reader body length");
                    bytes
                }
            };
            let mut state = self.0.lock().unwrap();
            state.requests.push(Recorded {
                method: request.method.to_string(),
                url: request.url.clone(),
                headers: request
                    .headers
                    .iter()
                    .map(|(name, value)| (name.to_string(), value.clone()))
                    .collect(),
                body,
            });
            let canned = state.responses.pop_front().unwrap_or_else(|| {
                Err(TransportError::Other(format!(
                    "no canned response for {} {}",
                    request.method, request.url
                )))
            });
            canned.map(|(status, headers, body)| DavResponse {
                status,
                headers,
                body: Box::new(std::io::Cursor::new(body)),
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::fake::FakeTransport;
    use super::*;

    #[test]
    fn response_headers_are_found_case_insensitively() {
        let fake = FakeTransport::new();
        fake.respond_with(201, &[("OC-FileId", "00042oc"), ("ETag", "\"e1\"")], "");
        let response = fake
            .send(DavRequest {
                method: "PUT",
                url: "https://h/x".into(),
                headers: Vec::new(),
                body: DavBody::Bytes(b"x"),
            })
            .unwrap();
        assert!(response.is_success());
        assert_eq!(response.header("oc-fileid"), Some("00042oc"));
        assert_eq!(response.header("etag"), Some("\"e1\""));
        assert_eq!(response.header("missing"), None);
    }

    #[test]
    fn io_failures_map_to_transport_errors() {
        use std::io::{Error, ErrorKind};
        assert_eq!(
            TransportError::from_io(Error::from(ErrorKind::TimedOut)),
            TransportError::TimedOut
        );
        assert!(matches!(
            TransportError::from_io(Error::from(ErrorKind::ConnectionRefused)),
            TransportError::Unreachable(_)
        ));
        assert_eq!(
            TransportError::from_io(Error::from(ErrorKind::Interrupted)),
            TransportError::Cancelled
        );
        // WSAHOST_NOT_FOUND: an unknown server name.
        assert!(matches!(
            TransportError::from_io(Error::from_raw_os_error(11001)),
            TransportError::Unreachable(_)
        ));
    }
}
