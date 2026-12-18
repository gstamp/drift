//! Nextcloud sign-in without a password field: Login Flow v2, plus the
//! server probe and app-password revocation around it.
//!
//! Every function blocks on the network and is meant for a worker thread.
//! The settings UI drives them: [`probe`] the URL, [`start`] a flow and open
//! its browser URL, [`poll`] until the user approves, [`account_for`] to look
//! up the real user ID, then save the account and its app password.

use std::time::Duration;

use serde::Deserialize;

use super::accounts::DavAccount;
use super::client::{basic_auth, status_error, transport_error};
use super::path;
use super::transport::{DavBody, DavRequest, DavResponse, DavTransport};
use crate::portable_devices::{PortableError, PortableErrorKind};

/// How often to poll while the browser sign-in is open. Nextcloud keeps a
/// flow for 20 minutes.
pub const POLL_INTERVAL: Duration = Duration::from_secs(2);

/// What [`probe`] found at a server URL.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ServerProbe {
    Nextcloud {
        /// The base URL to use, normalized.
        server_url: String,
        version: String,
        product: String,
    },
    /// No Nextcloud status page: set the server up as plain WebDAV.
    PlainWebDav { server_url: String },
}

/// A started Login Flow v2.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LoginFlow {
    /// Open this in the user's browser.
    pub login_url: String,
    pub poll_endpoint: String,
    pub poll_token: String,
    /// The address the user typed and the probe checked. The account is
    /// saved under this, not the address the server reports for itself.
    pub server_url: String,
}

/// What a finished flow hands back.
#[derive(Clone, PartialEq, Eq)]
pub struct LoginGrant {
    pub server_url: String,
    pub login_name: String,
    pub app_password: String,
}

impl std::fmt::Debug for LoginGrant {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LoginGrant")
            .field("server_url", &self.server_url)
            .field("login_name", &self.login_name)
            .field("app_password", &"<hidden>")
            .finish()
    }
}

/// Make a typed server address into a base URL: `https://` is assumed, and
/// a trailing slash or `/index.php` is dropped.
pub fn normalize_server_url(input: &str) -> String {
    let trimmed = input.trim();
    let mut url = if trimmed.contains("://") {
        trimmed.to_string()
    } else {
        format!("https://{trimmed}")
    };
    loop {
        let before = url.len();
        url = url.trim_end_matches('/').to_string();
        if let Some(stripped) = url.strip_suffix("/index.php") {
            url = stripped.to_string();
        }
        if url.len() == before {
            break;
        }
    }
    url
}

fn send(
    transport: &dyn DavTransport,
    method: &'static str,
    url: String,
    headers: Vec<(&'static str, String)>,
    body: DavBody<'_>,
) -> Result<DavResponse, PortableError> {
    let host = path::url_host(&url).to_string();
    transport
        .send(DavRequest {
            method,
            url,
            headers,
            body,
        })
        .map_err(|error| transport_error(error, &host))
}

fn read_json<T: for<'de> Deserialize<'de>>(response: DavResponse) -> Result<T, PortableError> {
    let text = response
        .text()
        .map_err(|error| transport_error(error, "the server"))?;
    serde_json::from_str(&text)
        .map_err(|_| PortableError::other("The server's answer was not what Nextcloud sends"))
}

#[derive(Deserialize)]
struct Status {
    installed: Option<bool>,
    #[serde(default)]
    versionstring: String,
    #[serde(default)]
    version: String,
    #[serde(default)]
    productname: String,
}

/// Tell a Nextcloud server from plain WebDAV by its `status.php`.
pub fn probe(transport: &dyn DavTransport, server_url: &str) -> Result<ServerProbe, PortableError> {
    let server_url = normalize_server_url(server_url);
    let response = send(
        transport,
        "GET",
        format!("{server_url}/status.php"),
        vec![("Accept", "application/json".into())],
        DavBody::Empty,
    )?;
    if response.status == 200 {
        if let Ok(status) = read_json::<Status>(response) {
            if status.installed.is_some() {
                let version = if status.versionstring.is_empty() {
                    status.version
                } else {
                    status.versionstring
                };
                let product = if status.productname.is_empty() {
                    "Nextcloud".to_string()
                } else {
                    status.productname
                };
                return Ok(ServerProbe::Nextcloud {
                    server_url,
                    version,
                    product,
                });
            }
        }
    }
    Ok(ServerProbe::PlainWebDav { server_url })
}

#[derive(Deserialize)]
struct StartAnswer {
    poll: PollInfo,
    login: String,
}

#[derive(Deserialize)]
struct PollInfo {
    token: String,
    endpoint: String,
}

/// Start a browser sign-in. Open the returned `login_url`, then [`poll`].
pub fn start(transport: &dyn DavTransport, server_url: &str) -> Result<LoginFlow, PortableError> {
    let server_url = normalize_server_url(server_url);
    let response = send(
        transport,
        "POST",
        format!("{server_url}/index.php/login/v2"),
        vec![("Accept", "application/json".into())],
        DavBody::Empty,
    )?;
    if response.status != 200 {
        return Err(match response.status {
            404 => PortableError::new(
                PortableErrorKind::NotSupported,
                "This server does not offer Nextcloud browser sign-in",
            ),
            status => status_error(status, "Sign-in", &server_url),
        });
    }
    let answer: StartAnswer = read_json(response)?;
    Ok(LoginFlow {
        login_url: answer.login,
        poll_endpoint: with_origin_of(&server_url, &answer.poll.endpoint),
        poll_token: answer.poll.token,
        server_url,
    })
}

/// `url` moved onto `base`'s scheme, host and port. A Nextcloud behind a TLS
/// proxy without `overwriteprotocol` names itself `http://`, and the poll
/// answer carries the app password, so the scheme the user's address was
/// checked with is kept.
fn with_origin_of(base: &str, url: &str) -> String {
    fn split(url: &str) -> (&str, &str) {
        let Some(scheme_end) = url.find("://") else {
            return ("", url);
        };
        let rest_start = scheme_end + 3;
        match url[rest_start..].find('/') {
            Some(slash) => url.split_at(rest_start + slash),
            None => (url, ""),
        }
    }
    let (base_origin, _) = split(base);
    let (origin, rest) = split(url);
    if origin.is_empty() || base_origin.is_empty() {
        return url.to_string();
    }
    format!("{base_origin}{rest}")
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GrantAnswer {
    login_name: String,
    app_password: String,
}

/// Ask whether the user has approved the sign-in yet. `None` until then.
pub fn poll(
    transport: &dyn DavTransport,
    flow: &LoginFlow,
) -> Result<Option<LoginGrant>, PortableError> {
    let body = format!("token={}", form_encode(&flow.poll_token));
    let response = send(
        transport,
        "POST",
        flow.poll_endpoint.clone(),
        vec![
            ("Content-Type", "application/x-www-form-urlencoded".into()),
            ("Accept", "application/json".into()),
        ],
        DavBody::Bytes(body.as_bytes()),
    )?;
    match response.status {
        200 => {
            // `answer.server` is ignored: see `LoginFlow::server_url`.
            let answer: GrantAnswer = read_json(response)?;
            Ok(Some(LoginGrant {
                server_url: flow.server_url.clone(),
                login_name: answer.login_name,
                app_password: answer.app_password,
            }))
        }
        404 => Ok(None),
        status => Err(status_error(
            status,
            "Sign-in",
            path::url_host(&flow.poll_endpoint),
        )),
    }
}

fn form_encode(value: &str) -> String {
    path::encode_segment(value)
}

#[derive(Deserialize)]
struct OcsUser {
    ocs: OcsUserBody,
}

#[derive(Deserialize)]
struct OcsUserBody {
    data: OcsUserData,
}

#[derive(Deserialize)]
struct OcsUserData {
    id: String,
    // Nextcloud sends both spellings; an alias would make serde reject the
    // answer as a duplicate field.
    #[serde(rename = "display-name", default)]
    display_name: Option<String>,
    #[serde(default)]
    displayname: Option<String>,
}

/// The user ID and display name for a sign-in. DAV paths use the ID, which
/// is not always the login name.
pub fn user_info(
    transport: &dyn DavTransport,
    server_url: &str,
    login_name: &str,
    password: &str,
) -> Result<(String, Option<String>), PortableError> {
    let server_url = normalize_server_url(server_url);
    let response = send(
        transport,
        "GET",
        format!("{server_url}/ocs/v1.php/cloud/user?format=json"),
        vec![
            ("OCS-APIRequest", "true".into()),
            ("Accept", "application/json".into()),
            ("Authorization", basic_auth(login_name, password)),
        ],
        DavBody::Empty,
    )?;
    if response.status != 200 {
        return Err(status_error(response.status, "Your account", &server_url));
    }
    let user: OcsUser = read_json(response)?;
    let data = user.ocs.data;
    Ok((data.id, data.display_name.or(data.displayname)))
}

/// Check that `dav_url` is a WebDAV folder that accepts this user name and
/// password: one `PROPFIND` of the folder itself.
pub fn check_access(
    transport: &dyn DavTransport,
    dav_url: &str,
    login_name: &str,
    password: &str,
) -> Result<(), PortableError> {
    let mut url = dav_url.trim().to_string();
    if !url.ends_with('/') {
        url.push('/');
    }
    let host = path::url_host(&url).to_string();
    let response = send(
        transport,
        "PROPFIND",
        url,
        vec![
            ("Depth", "0".into()),
            ("Content-Type", "application/xml; charset=utf-8".into()),
            ("Authorization", basic_auth(login_name, password)),
        ],
        DavBody::Bytes(super::propfind::PROPFIND_BODY.as_bytes()),
    )?;
    match response.status {
        207 => Ok(()),
        401 => Err(PortableError::new(
            PortableErrorKind::SignInRequired,
            format!("That user name and password did not work on {host}"),
        )),
        403 => Err(PortableError::new(
            PortableErrorKind::AccessDenied,
            format!("{host} refused access to that folder"),
        )),
        // A web page, a redirect to one, or a method the server does not
        // know: there is a web server here, but no WebDAV folder.
        200..=399 | 404 | 405 | 501 => Err(PortableError::new(
            PortableErrorKind::NotSupported,
            format!("There is no WebDAV folder at that address on {host}. Check the address."),
        )),
        status => Err(status_error(status, "That folder", &host)),
    }
}

/// Build the account for a finished sign-in, looking up its user ID. The
/// caller saves it and stores `grant.app_password` in the secret store.
pub fn account_for(
    transport: &dyn DavTransport,
    grant: &LoginGrant,
) -> Result<DavAccount, PortableError> {
    let (user_id, display) = user_info(
        transport,
        &grant.server_url,
        &grant.login_name,
        &grant.app_password,
    )?;
    let host = path::url_host(&grant.server_url).to_string();
    let display_name = match display.filter(|name| !name.trim().is_empty()) {
        Some(name) => format!("{name} on {host}"),
        None => host,
    };
    Ok(DavAccount::nextcloud(
        super::random_id(),
        display_name,
        &grant.server_url,
        grant.login_name.clone(),
        user_id,
    ))
}

/// Revoke the app password on the server, for when an account is removed.
pub fn revoke(
    transport: &dyn DavTransport,
    account: &DavAccount,
    password: &str,
) -> Result<(), PortableError> {
    let response = send(
        transport,
        "DELETE",
        format!("{}/ocs/v2.php/core/apppassword", account.server_url),
        vec![
            ("OCS-APIRequest", "true".into()),
            ("Accept", "application/json".into()),
            ("Authorization", basic_auth(&account.login_name, password)),
        ],
        DavBody::Empty,
    )?;
    match response.status {
        200..=299 => Ok(()),
        status => Err(status_error(
            status,
            "The app password",
            &account.display_name,
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::webdav::transport::fake::FakeTransport;

    #[test]
    fn server_urls_are_normalized() {
        assert_eq!(
            normalize_server_url(" cloud.example.com/ "),
            "https://cloud.example.com"
        );
        assert_eq!(
            normalize_server_url("http://h/nextcloud/index.php/"),
            "http://h/nextcloud"
        );
    }

    #[test]
    fn probe_tells_nextcloud_from_plain_webdav() {
        let fake = FakeTransport::new();
        fake.respond(
            200,
            r#"{"installed":true,"maintenance":false,"needsDbUpgrade":false,"version":"30.0.4.1","versionstring":"30.0.4","edition":"","productname":"Nextcloud","extendedSupport":false}"#,
        )
        .respond(404, "<html>Not found</html>")
        .respond(200, "<html>A login page</html>");
        assert_eq!(
            probe(&fake, "cloud.example.com").unwrap(),
            ServerProbe::Nextcloud {
                server_url: "https://cloud.example.com".into(),
                version: "30.0.4".into(),
                product: "Nextcloud".into(),
            }
        );
        assert_eq!(
            probe(&fake, "https://nas/").unwrap(),
            ServerProbe::PlainWebDav {
                server_url: "https://nas".into()
            }
        );
        assert!(matches!(
            probe(&fake, "https://other").unwrap(),
            ServerProbe::PlainWebDav { .. }
        ));
        assert_eq!(
            fake.requests()[0].url,
            "https://cloud.example.com/status.php"
        );
    }

    /// A Nextcloud behind a TLS proxy reports itself as `http://`. The app
    /// password must neither come back nor be used over plain HTTP.
    #[test]
    fn a_browser_sign_in_keeps_the_checked_https_address() {
        let fake = FakeTransport::new();
        fake.respond(
            200,
            r#"{"poll":{"token":"tok","endpoint":"http://cloud.example.com/login/v2/poll"},"login":"http://cloud.example.com/login/v2/flow/abc"}"#,
        )
        .respond(
            200,
            r#"{"server":"http://evil.example.net","loginName":"jane","appPassword":"app-pw"}"#,
        );
        let flow = start(&fake, "https://cloud.example.com").unwrap();
        assert_eq!(
            flow.poll_endpoint,
            "https://cloud.example.com/login/v2/poll"
        );
        let grant = poll(&fake, &flow).unwrap().unwrap();
        assert_eq!(grant.server_url, "https://cloud.example.com");
        assert_eq!(
            fake.requests()[1].url,
            "https://cloud.example.com/login/v2/poll"
        );
    }

    /// Nextcloud 35 sends both `displayname` and `display-name` in one answer.
    #[test]
    fn user_info_reads_a_real_nextcloud_answer_with_both_display_name_keys() {
        let fake = FakeTransport::new();
        fake.respond(
            200,
            r#"{"ocs":{"meta":{"status":"ok","statuscode":100,"message":"OK"},"data":{"enabled":true,"id":"drift","quota":{"free":-3},"displayname":"Drift Tester","display-name":"Drift Tester","displaynameScope":"v2-federated"}}}"#,
        );
        let (id, display) = user_info(&fake, "http://zoe:8089", "drift", "pw").unwrap();
        assert_eq!(id, "drift");
        assert_eq!(display.as_deref(), Some("Drift Tester"));
    }

    #[test]
    fn a_login_flow_starts_polls_and_resolves_the_user_id() {
        let fake = FakeTransport::new();
        fake.respond(
            200,
            r#"{"poll":{"token":"tok+/=","endpoint":"https://cloud.example.com/login/v2/poll"},"login":"https://cloud.example.com/login/v2/flow/abc"}"#,
        )
        .respond(404, "")
        .respond(
            200,
            r#"{"server":"https://cloud.example.com","loginName":"jane@example.com","appPassword":"app-pw"}"#,
        )
        .respond(
            200,
            r#"{"ocs":{"meta":{"status":"ok","statuscode":100},"data":{"id":"jane","display-name":"Jane Doe","quota":{"free":1}}}}"#,
        );
        let flow = start(&fake, "https://cloud.example.com/").unwrap();
        assert_eq!(
            flow.login_url,
            "https://cloud.example.com/login/v2/flow/abc"
        );
        assert_eq!(poll(&fake, &flow).unwrap(), None);
        let grant = poll(&fake, &flow).unwrap().unwrap();
        assert_eq!(grant.login_name, "jane@example.com");
        assert_eq!(grant.app_password, "app-pw");
        assert!(!format!("{grant:?}").contains("app-pw"));
        let account = account_for(&fake, &grant).unwrap();
        assert_eq!(account.user_id, "jane");
        assert_eq!(account.login_name, "jane@example.com");
        assert_eq!(
            account.dav_url,
            "https://cloud.example.com/remote.php/dav/files/jane/"
        );
        assert_eq!(account.display_name, "Jane Doe on cloud.example.com");

        let requests = fake.requests();
        assert_eq!(requests[0].method, "POST");
        assert_eq!(
            requests[0].url,
            "https://cloud.example.com/index.php/login/v2"
        );
        assert_eq!(requests[1].url, "https://cloud.example.com/login/v2/poll");
        assert_eq!(requests[1].body, b"token=tok%2B%2F%3D");
        assert_eq!(
            requests[1].header("Content-Type"),
            Some("application/x-www-form-urlencoded")
        );
        assert_eq!(
            requests[3].url,
            "https://cloud.example.com/ocs/v1.php/cloud/user?format=json"
        );
        assert_eq!(requests[3].header("OCS-APIRequest"), Some("true"));
        assert_eq!(
            requests[3].header("Authorization"),
            Some(&*basic_auth("jane@example.com", "app-pw"))
        );
    }

    #[test]
    fn servers_without_login_flow_say_so() {
        let fake = FakeTransport::new();
        fake.respond(404, "");
        assert_eq!(
            start(&fake, "https://nas").unwrap_err().kind,
            PortableErrorKind::NotSupported
        );
    }

    #[test]
    fn revoking_deletes_the_app_password() {
        let fake = FakeTransport::new();
        fake.respond(200, r#"{"ocs":{"meta":{"status":"ok"},"data":[]}}"#)
            .respond(401, "");
        let account = DavAccount::nextcloud(
            "a1".into(),
            "Cloud".into(),
            "https://cloud.example.com",
            "jane".into(),
            "jane".into(),
        );
        revoke(&fake, &account, "pw").unwrap();
        let request = &fake.requests()[0];
        assert_eq!(request.method, "DELETE");
        assert_eq!(
            request.url,
            "https://cloud.example.com/ocs/v2.php/core/apppassword"
        );
        assert_eq!(request.header("OCS-APIRequest"), Some("true"));
        assert_eq!(
            revoke(&fake, &account, "pw").unwrap_err().kind,
            PortableErrorKind::SignInRequired
        );
    }
}
