//! One signed-in connection to an account, and the mapping from HTTP
//! answers to [`PortableError`]s.

use std::sync::Arc;

use base64::Engine as _;

use super::accounts::DavAccount;
use super::path;
use super::transport::{DavBody, DavRequest, DavResponse, DavTransport, TransportError};
use crate::portable_devices::{PortableError, PortableErrorKind};

pub struct DavClient {
    pub account: DavAccount,
    authorization: String,
    transport: Arc<dyn DavTransport>,
}

impl DavClient {
    pub fn new(account: DavAccount, password: &str, transport: Arc<dyn DavTransport>) -> Self {
        let authorization = basic_auth(&account.login_name, password);
        Self {
            account,
            authorization,
            transport,
        }
    }

    /// The URL of a file or folder path below the account's root.
    pub fn url(&self, item: &str) -> String {
        path::url_for(&self.account.dav_url, item)
    }

    /// A folder's URL with its trailing slash, which servers such as Apache
    /// mod_dav otherwise answer with a redirect.
    pub fn folder_url(&self, folder: &str) -> String {
        let mut url = self.url(folder);
        if !url.ends_with('/') {
            url.push('/');
        }
        url
    }

    pub fn host(&self) -> &str {
        path::url_host(&self.account.dav_url)
    }

    pub fn send(
        &self,
        method: &'static str,
        url: String,
        mut headers: Vec<(&'static str, String)>,
        body: DavBody<'_>,
    ) -> Result<DavResponse, PortableError> {
        headers.push(("Authorization", self.authorization.clone()));
        self.transport
            .send(DavRequest {
                method,
                url,
                headers,
                body,
            })
            .map_err(|error| transport_error(error, self.host()))
    }

    /// The error for an unexpected status about `what` (an item name).
    pub fn status_error(&self, status: u16, what: &str) -> PortableError {
        status_error(status, what, &self.account.display_name)
    }
}

pub fn basic_auth(user: &str, password: &str) -> String {
    format!(
        "Basic {}",
        base64::engine::general_purpose::STANDARD.encode(format!("{user}:{password}"))
    )
}

fn reason(status: u16) -> &'static str {
    ureq::http::StatusCode::from_u16(status)
        .ok()
        .and_then(|code| code.canonical_reason())
        .unwrap_or("")
}

/// Map an HTTP status to the error kinds portable operations react to.
pub fn status_error(status: u16, what: &str, account: &str) -> PortableError {
    use PortableErrorKind::*;
    let (kind, message) = match status {
        401 => (
            SignInRequired,
            format!("The server did not accept the saved sign-in for {account}. Sign in again."),
        ),
        403 => (
            AccessDenied,
            format!("The server does not allow this for {what}"),
        ),
        404 | 410 => (NotFound, format!("{what} is no longer on the server")),
        409 => (
            NotFound,
            format!("The folder holding {what} is no longer on the server"),
        ),
        // Overwrite: F or If-None-Match: * refused: the name is taken. The
        // portable transfers report taken names as plain failures.
        412 => (Other, format!("{what} already exists")),
        413 => (Full, format!("{what} is larger than the server accepts")),
        423 => (AccessDenied, format!("{what} is locked on the server")),
        507 => (Full, "There is not enough space on the server".to_string()),
        500..=599 => (
            Other,
            format!("The server had a problem ({status} {})", reason(status)).replace(" )", ")"),
        ),
        _ => (
            Other,
            format!("The server answered {status} {}", reason(status))
                .trim_end()
                .to_string(),
        ),
    };
    PortableError::new(kind, message)
}

/// Map a failure to get any answer at all.
pub fn transport_error(error: TransportError, host: &str) -> PortableError {
    match error {
        TransportError::Unreachable(detail) => PortableError::new(
            PortableErrorKind::Disconnected,
            format!("Could not reach {host}: {detail}"),
        ),
        TransportError::TimedOut => PortableError::new(
            PortableErrorKind::Disconnected,
            format!("Could not reach {host}: the server stopped responding"),
        ),
        TransportError::Tls(detail) => PortableError::new(
            PortableErrorKind::Disconnected,
            format!("Could not reach {host} securely: {detail}"),
        ),
        TransportError::Cancelled => {
            PortableError::new(PortableErrorKind::Cancelled, "The transfer was cancelled")
        }
        TransportError::Other(detail) => PortableError::new(
            PortableErrorKind::Other,
            format!("Could not talk to {host}: {detail}"),
        ),
    }
}

/// Map an I/O failure while a response body streams in.
pub fn body_error(error: std::io::Error, host: &str) -> PortableError {
    transport_error(TransportError::from_io(error), host)
}

#[cfg(test)]
mod tests {
    use super::*;
    use PortableErrorKind::*;

    #[test]
    fn statuses_map_to_the_kinds_transfers_react_to() {
        let cases = [
            (401, SignInRequired),
            (403, AccessDenied),
            (404, NotFound),
            (409, NotFound),
            (412, Other),
            (423, AccessDenied),
            (507, Full),
            (500, Other),
            (418, Other),
        ];
        for (status, kind) in cases {
            assert_eq!(
                status_error(status, "a.txt", "Cloud").kind,
                kind,
                "{status}"
            );
        }
        assert!(status_error(401, "a.txt", "Cloud")
            .message
            .contains("Sign in again"));
        assert!(status_error(412, "a.txt", "Cloud")
            .message
            .contains("already exists"));
        assert_eq!(
            status_error(502, "x", "Cloud").message,
            "The server had a problem (502 Bad Gateway)"
        );
    }

    #[test]
    fn transport_failures_name_the_host() {
        let unreachable = transport_error(
            TransportError::Unreachable("refused".into()),
            "cloud.example.com",
        );
        assert_eq!(unreachable.kind, Disconnected);
        assert!(unreachable
            .message
            .starts_with("Could not reach cloud.example.com"));
        for error in [
            TransportError::TimedOut,
            TransportError::Tls("bad certificate".into()),
        ] {
            let mapped = transport_error(error, "h");
            assert_eq!(mapped.kind, Disconnected);
            assert!(mapped.message.contains("Could not reach h"));
        }
        assert_eq!(
            transport_error(TransportError::Cancelled, "h").kind,
            Cancelled
        );
        assert_eq!(
            transport_error(TransportError::Other("x".into()), "h").kind,
            Other
        );
        let reset = std::io::Error::from(std::io::ErrorKind::ConnectionReset);
        assert_eq!(body_error(reset, "h").kind, Disconnected);
    }

    #[test]
    fn basic_auth_encodes_user_and_password() {
        assert_eq!(basic_auth("jane", "pw:1"), "Basic amFuZTpwdzox");
    }
}
