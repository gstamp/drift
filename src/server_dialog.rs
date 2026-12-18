//! The add-server dialog's steps, without any UI.
//!
//! [`AddServer`] decides what the dialog shows and which background work to
//! start. The window runs the work (`server_ui.rs`) and hands each result
//! back with the generation it was started under; a result from an older
//! generation (the user went back or cancelled meanwhile) is dropped.

use std::time::{Duration, Instant};

use crate::portable_devices::{PortableError, PortableErrorKind};
use crate::webdav::accounts::{AccountKind, DavAccount};
use crate::webdav::login_flow::{LoginFlow, LoginGrant, ServerProbe};

/// Nextcloud keeps a browser sign-in open for 20 minutes.
pub(crate) const BROWSER_TIMEOUT: Duration = Duration::from_secs(20 * 60);

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Step {
    /// Typing the server address.
    Address,
    /// Finding out what kind of server it is.
    Probing,
    /// A Nextcloud server: sign in with the browser, or with an app password.
    Nextcloud { product: String, version: String },
    /// Asking the server for a browser sign-in.
    StartingBrowser,
    /// Waiting while the user approves Drift in the browser.
    Browser { login_url: String, started: Instant },
    /// A user name and password. On Nextcloud, an app password.
    Password { kind: AccountKind },
    /// Checking the sign-in and saving the account.
    Saving { from_browser: bool },
}

/// Background work the dialog asks the window to run.
#[derive(Clone, PartialEq, Eq)]
pub(crate) enum Work {
    Probe {
        address: String,
    },
    StartBrowser {
        server_url: String,
    },
    SignIn {
        server_url: String,
        kind: AccountKind,
        login_name: String,
        password: String,
        replace: Option<String>,
    },
    FinishBrowser {
        grant: LoginGrant,
        replace: Option<String>,
    },
}

impl std::fmt::Debug for Work {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Probe { address } => f.debug_struct("Probe").field("address", address).finish(),
            Self::StartBrowser { server_url } => f
                .debug_struct("StartBrowser")
                .field("server_url", server_url)
                .finish(),
            Self::SignIn {
                server_url,
                kind,
                login_name,
                ..
            } => f
                .debug_struct("SignIn")
                .field("server_url", server_url)
                .field("kind", kind)
                .field("login_name", login_name)
                .finish_non_exhaustive(),
            Self::FinishBrowser { grant, .. } => f
                .debug_struct("FinishBrowser")
                .field("grant", grant)
                .finish_non_exhaustive(),
        }
    }
}

/// What to do after a poll of the browser sign-in.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum PollNext {
    /// Not approved yet: poll again.
    Again,
    /// The dialog moved on (approved, failed, timed out or cancelled).
    Stop,
    /// Approved: save the account.
    Finish(Work),
}

/// An account being signed in to again: its ID is kept, so open tabs work.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SignInAgain {
    pub(crate) account_id: String,
    pub(crate) name: String,
    pub(crate) login_name: String,
}

#[derive(Debug)]
pub(crate) struct AddServer {
    step: Step,
    /// The normalized server URL, once a probe found it.
    server_url: Option<String>,
    /// The Nextcloud step to go back to from the browser or password steps.
    nextcloud: Option<(String, String)>,
    /// Whether the typed address named `http://` or `https://` itself.
    typed_scheme: bool,
    again: Option<SignInAgain>,
    error: Option<String>,
    generation: u64,
}

impl AddServer {
    pub(crate) fn new() -> Self {
        Self {
            step: Step::Address,
            server_url: None,
            nextcloud: None,
            typed_scheme: false,
            again: None,
            error: None,
            generation: 0,
        }
    }

    /// Sign in to `account` again. Starts by probing its server, so the
    /// dialog opens on the right sign-in method.
    pub(crate) fn sign_in_again(account: &DavAccount) -> (Self, Work) {
        let mut dialog = Self::new();
        dialog.again = Some(SignInAgain {
            account_id: account.id.clone(),
            name: account.display_name.clone(),
            login_name: account.login_name.clone(),
        });
        let address = match account.kind {
            AccountKind::Nextcloud => account.server_url.clone(),
            AccountKind::Webdav => account.dav_url.clone(),
        };
        let work = dialog.submit(&address, "", "");
        (dialog, work.unwrap_or(Work::Probe { address }))
    }

    pub(crate) fn step(&self) -> &Step {
        &self.step
    }

    pub(crate) fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    pub(crate) fn clear_error(&mut self) {
        self.error = None;
    }

    pub(crate) fn server_url(&self) -> Option<&str> {
        self.server_url.as_deref()
    }

    /// A warning for the password step when the password would cross the
    /// internet unencrypted: plain `http://` to a host that is not on the
    /// local network.
    pub(crate) fn cleartext_warning(&self) -> Option<String> {
        let url = self.server_url.as_deref()?;
        if !url.get(..7)?.eq_ignore_ascii_case("http://") {
            return None;
        }
        let host = crate::webdav::path::url_host(url);
        if is_local_host(host) {
            return None;
        }
        Some(format!(
            "{host} doesn't use HTTPS, so this password would be sent unencrypted. Only continue \
             on a network you trust."
        ))
    }

    /// Which sign-in the password step asks for: a Nextcloud app password,
    /// or a plain WebDAV password.
    pub(crate) fn password_kind(&self) -> AccountKind {
        if self.nextcloud.is_some() {
            AccountKind::Nextcloud
        } else {
            AccountKind::Webdav
        }
    }

    /// The Nextcloud product name and version the probe found.
    pub(crate) fn nextcloud_version(&self) -> Option<(&str, &str)> {
        self.nextcloud
            .as_ref()
            .map(|(product, version)| (product.as_str(), version.as_str()))
    }

    pub(crate) fn again(&self) -> Option<&SignInAgain> {
        self.again.as_ref()
    }

    pub(crate) fn generation(&self) -> u64 {
        self.generation
    }

    /// Work is running and the dialog waits for it.
    pub(crate) fn busy(&self) -> bool {
        matches!(
            self.step,
            Step::Probing | Step::StartingBrowser | Step::Saving { .. }
        )
    }

    /// Whether a stray click outside the dialog may close it. Not while a
    /// sign-in is under way, which a misclick would throw away.
    pub(crate) fn dismissable(&self) -> bool {
        matches!(self.step, Step::Address | Step::Nextcloud { .. })
    }

    fn begin(&mut self, step: Step) -> u64 {
        self.generation += 1;
        self.step = step;
        self.error = None;
        self.generation
    }

    fn replace_id(&self) -> Option<String> {
        self.again.as_ref().map(|again| again.account_id.clone())
    }

    /// The primary action: Enter, or the dialog's main button.
    pub(crate) fn submit(&mut self, address: &str, login: &str, password: &str) -> Option<Work> {
        match self.step.clone() {
            Step::Address => {
                let address = address.trim();
                if address.is_empty() {
                    self.error = Some("Type the address of your server.".into());
                    return None;
                }
                if address.chars().any(char::is_whitespace) {
                    self.error = Some("A server address can't contain spaces.".into());
                    return None;
                }
                let lower = address.to_ascii_lowercase();
                if lower.contains("://")
                    && !(lower.starts_with("http://") || lower.starts_with("https://"))
                {
                    self.error =
                        Some("Use an address that starts with https:// or http://.".into());
                    return None;
                }
                self.typed_scheme = lower.starts_with("http://") || lower.starts_with("https://");
                self.begin(Step::Probing);
                Some(Work::Probe {
                    address: address.to_string(),
                })
            }
            Step::Nextcloud { .. } => self.choose_browser(),
            Step::Password { kind } => {
                let login = login.trim();
                if login.is_empty() {
                    self.error = Some("Type your user name.".into());
                    return None;
                }
                if password.is_empty() {
                    self.error = Some(match kind {
                        AccountKind::Nextcloud => "Paste the app password.".into(),
                        AccountKind::Webdav => "Type your password.".into(),
                    });
                    return None;
                }
                let server_url = self.server_url.clone()?;
                self.begin(Step::Saving {
                    from_browser: false,
                });
                Some(Work::SignIn {
                    server_url,
                    kind,
                    login_name: login.to_string(),
                    password: password.to_string(),
                    replace: self.replace_id(),
                })
            }
            Step::Probing | Step::StartingBrowser | Step::Browser { .. } | Step::Saving { .. } => {
                None
            }
        }
    }

    /// Sign in with the browser, from the Nextcloud step.
    pub(crate) fn choose_browser(&mut self) -> Option<Work> {
        if !matches!(self.step, Step::Nextcloud { .. }) {
            return None;
        }
        let server_url = self.server_url.clone()?;
        self.begin(Step::StartingBrowser);
        Some(Work::StartBrowser { server_url })
    }

    /// Use an app password instead of the browser, from the Nextcloud step.
    pub(crate) fn choose_app_password(&mut self) {
        if matches!(self.step, Step::Nextcloud { .. }) {
            self.begin(Step::Password {
                kind: AccountKind::Nextcloud,
            });
        }
    }

    /// The login name to fill in when the password step opens.
    pub(crate) fn suggested_login(&self) -> Option<&str> {
        self.again.as_ref().map(|again| again.login_name.as_str())
    }

    /// Back, or Cancel inside a step: leave the browser wait or the password
    /// step for the step before it. Returns false when there is nothing to go
    /// back to, so the caller closes the dialog.
    pub(crate) fn back(&mut self) -> bool {
        match self.step {
            Step::Address => false,
            Step::Probing => {
                self.begin(Step::Address);
                true
            }
            Step::StartingBrowser | Step::Browser { .. } => {
                self.back_to_nextcloud();
                true
            }
            Step::Password { .. } | Step::Saving { .. } => {
                if self.nextcloud.is_some() {
                    self.back_to_nextcloud();
                } else {
                    self.begin(Step::Address);
                }
                true
            }
            Step::Nextcloud { .. } => {
                self.begin(Step::Address);
                true
            }
        }
    }

    fn back_to_nextcloud(&mut self) {
        match self.nextcloud.clone() {
            Some((product, version)) => {
                self.begin(Step::Nextcloud { product, version });
            }
            None => {
                self.begin(Step::Address);
            }
        }
    }

    fn fail(&mut self, step: Step, error: String) {
        self.step = step;
        self.error = Some(error);
    }

    pub(crate) fn probe_done(
        &mut self,
        generation: u64,
        result: Result<ServerProbe, PortableError>,
    ) {
        if generation != self.generation || self.step != Step::Probing {
            return;
        }
        match result {
            Ok(ServerProbe::Nextcloud {
                server_url,
                version,
                product,
            }) => {
                self.server_url = Some(server_url);
                self.nextcloud = Some((product.clone(), version.clone()));
                self.step = Step::Nextcloud { product, version };
            }
            Ok(ServerProbe::PlainWebDav { server_url }) => {
                self.server_url = Some(server_url);
                self.nextcloud = None;
                self.step = Step::Password {
                    kind: AccountKind::Webdav,
                };
            }
            Err(error) => {
                let message = describe_error(&error, self.typed_scheme);
                self.fail(Step::Address, message);
            }
        }
    }

    /// The server started a browser sign-in. Returns the flow to open and
    /// poll, or `None` when the result is stale or failed.
    pub(crate) fn browser_started(
        &mut self,
        generation: u64,
        now: Instant,
        result: Result<LoginFlow, PortableError>,
    ) -> Option<LoginFlow> {
        if generation != self.generation || self.step != Step::StartingBrowser {
            return None;
        }
        match result {
            Ok(flow) => {
                self.step = Step::Browser {
                    login_url: flow.login_url.clone(),
                    started: now,
                };
                Some(flow)
            }
            Err(error) => {
                let step = self.nextcloud_step();
                self.fail(step, describe_error(&error, self.typed_scheme));
                None
            }
        }
    }

    /// The browser could not be opened: say so, but keep waiting, since the
    /// user can open the link by hand.
    pub(crate) fn browser_not_opened(&mut self, detail: &str) {
        if matches!(self.step, Step::Browser { .. }) {
            self.error = Some(format!(
                "Drift could not open your browser ({detail}). Copy the link below into it."
            ));
        }
    }

    pub(crate) fn poll_done(
        &mut self,
        generation: u64,
        now: Instant,
        result: Result<Option<LoginGrant>, PortableError>,
    ) -> PollNext {
        if generation != self.generation {
            return PollNext::Stop;
        }
        let Step::Browser { started, .. } = self.step else {
            return PollNext::Stop;
        };
        match result {
            Ok(Some(grant)) => {
                self.begin(Step::Saving { from_browser: true });
                PollNext::Finish(Work::FinishBrowser {
                    grant,
                    replace: self.replace_id(),
                })
            }
            // A dropped connection between polls is not worth giving up for;
            // the timeout still ends the wait.
            Ok(None)
            | Err(PortableError {
                kind: PortableErrorKind::Disconnected,
                ..
            }) if now.saturating_duration_since(started) < BROWSER_TIMEOUT => PollNext::Again,
            Ok(None)
            | Err(PortableError {
                kind: PortableErrorKind::Disconnected,
                ..
            }) => {
                let step = self.nextcloud_step();
                self.generation += 1;
                self.fail(
                    step,
                    "The browser sign-in expired after 20 minutes. Try again.".into(),
                );
                PollNext::Stop
            }
            Err(error) => {
                let step = self.nextcloud_step();
                self.generation += 1;
                self.fail(step, describe_error(&error, self.typed_scheme));
                PollNext::Stop
            }
        }
    }

    /// Checking and saving the account finished. Returns the account when
    /// the dialog is done.
    pub(crate) fn saved(
        &mut self,
        generation: u64,
        result: Result<DavAccount, PortableError>,
    ) -> Option<DavAccount> {
        if generation != self.generation {
            return None;
        }
        let Step::Saving { from_browser } = self.step else {
            return None;
        };
        match result {
            Ok(account) => Some(account),
            Err(error) => {
                let step = if from_browser {
                    self.nextcloud_step()
                } else {
                    Step::Password {
                        kind: self.password_kind(),
                    }
                };
                self.fail(step, describe_error(&error, self.typed_scheme));
                None
            }
        }
    }

    fn nextcloud_step(&self) -> Step {
        match self.nextcloud.clone() {
            Some((product, version)) => Step::Nextcloud { product, version },
            None => Step::Address,
        }
    }
}

/// An error in words for the dialog. Most backend messages are already
/// plain; this drops OS error codes and adds the one hint people need most.
/// Whether `host` is this PC or on the local network: loopback, private and
/// link-local addresses, carrier-grade NAT (used by Tailscale), single-label
/// names and local-only suffixes.
fn is_local_host(host: &str) -> bool {
    use std::net::IpAddr;
    let host = host.trim_start_matches('[').trim_end_matches(']');
    if let Ok(address) = host.parse::<IpAddr>() {
        return match address {
            IpAddr::V4(v4) => {
                let [a, b, ..] = v4.octets();
                v4.is_loopback()
                    || v4.is_private()
                    || v4.is_link_local()
                    || (a == 100 && (64..128).contains(&b))
            }
            IpAddr::V6(v6) => {
                let first = v6.segments()[0];
                v6.is_loopback() || (first & 0xfe00) == 0xfc00 || (first & 0xffc0) == 0xfe80
            }
        };
    }
    let host = host.to_ascii_lowercase();
    !host.contains('.')
        || [".local", ".lan", ".home.arpa", ".internal", ".localhost"]
            .iter()
            .any(|suffix| host.ends_with(suffix))
}

pub(crate) fn describe_error(error: &PortableError, typed_scheme: bool) -> String {
    let mut message = strip_os_error(&error.message);
    // SChannel's reasons ("The token supplied to the function is invalid")
    // mean nothing to people; that the secure connection failed is enough.
    if let Some(index) = message.find(" securely: ") {
        message.truncate(index + " securely".len());
    }
    // Messages that start with a host name keep it as typed.
    if !message.ends_with(['.', '!', '?']) {
        message.push('.');
    }
    // An HTTPS handshake or connection that fails on a server that answers
    // is often a plain-HTTP server; a name that does not resolve is not.
    let lower = message.to_lowercase();
    let maybe_http = lower.contains("securely")
        || lower.contains("refused")
        || lower.contains("connection failed")
        || lower.contains("reset");
    if error.kind == PortableErrorKind::Disconnected && !typed_scheme && maybe_http {
        message.push_str(" If the server doesn't use HTTPS, type http:// before its address.");
    }
    message
}

/// Drop Windows' " (os error 10061)" and similar suffixes.
fn strip_os_error(message: &str) -> String {
    let mut text = message.trim().to_string();
    while let Some(start) = text.find(" (os error ") {
        let Some(length) = text[start..].find(')') else {
            break;
        };
        text.replace_range(start..start + length + 1, "");
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flow() -> LoginFlow {
        LoginFlow {
            login_url: "https://cloud.example.com/login/v2/flow/abc".into(),
            poll_endpoint: "https://cloud.example.com/login/v2/poll".into(),
            poll_token: "token".into(),
            server_url: "https://cloud.example.com".into(),
        }
    }

    fn grant() -> LoginGrant {
        LoginGrant {
            server_url: "https://cloud.example.com".into(),
            login_name: "jane".into(),
            app_password: "app-pw".into(),
        }
    }

    fn nextcloud_probe() -> ServerProbe {
        ServerProbe::Nextcloud {
            server_url: "https://cloud.example.com".into(),
            version: "35.0.4".into(),
            product: "Nextcloud".into(),
        }
    }

    fn at_nextcloud() -> AddServer {
        let mut dialog = AddServer::new();
        dialog.submit("cloud.example.com", "", "");
        dialog.probe_done(dialog.generation(), Ok(nextcloud_probe()));
        dialog
    }

    fn account() -> DavAccount {
        DavAccount::nextcloud(
            "a1".into(),
            "Jane on cloud.example.com".into(),
            "https://cloud.example.com",
            "jane".into(),
            "jane".into(),
        )
    }

    #[test]
    fn an_empty_or_odd_address_is_refused_before_any_request() {
        let mut dialog = AddServer::new();
        assert_eq!(dialog.submit("  ", "", ""), None);
        assert!(dialog.error().unwrap().contains("address"));
        assert_eq!(dialog.submit("my server", "", ""), None);
        assert!(dialog.error().unwrap().contains("spaces"));
        assert_eq!(dialog.submit("ftp://files", "", ""), None);
        assert!(dialog.error().unwrap().contains("https://"));
        assert_eq!(dialog.step(), &Step::Address);
    }

    #[test]
    fn a_nextcloud_probe_offers_the_browser_then_waits_for_approval() {
        let mut dialog = AddServer::new();
        assert_eq!(
            dialog.submit(" cloud.example.com ", "", ""),
            Some(Work::Probe {
                address: "cloud.example.com".into()
            })
        );
        assert!(dialog.busy());
        dialog.probe_done(dialog.generation(), Ok(nextcloud_probe()));
        assert_eq!(
            dialog.step(),
            &Step::Nextcloud {
                product: "Nextcloud".into(),
                version: "35.0.4".into()
            }
        );
        assert_eq!(dialog.server_url(), Some("https://cloud.example.com"));

        // Enter on the Nextcloud step signs in with the browser.
        assert_eq!(
            dialog.submit("", "", ""),
            Some(Work::StartBrowser {
                server_url: "https://cloud.example.com".into()
            })
        );
        let start = Instant::now();
        let generation = dialog.generation();
        assert_eq!(
            dialog.browser_started(generation, start, Ok(flow())),
            Some(flow())
        );
        assert!(matches!(dialog.step(), Step::Browser { .. }));
        assert_eq!(
            dialog.poll_done(generation, start, Ok(None)),
            PollNext::Again
        );
        // A dropped connection while polling keeps waiting.
        assert_eq!(
            dialog.poll_done(
                generation,
                start,
                Err(PortableError::new(PortableErrorKind::Disconnected, "gone"))
            ),
            PollNext::Again
        );
        assert_eq!(
            dialog.poll_done(generation, start, Ok(Some(grant()))),
            PollNext::Finish(Work::FinishBrowser {
                grant: grant(),
                replace: None
            })
        );
        assert_eq!(dialog.step(), &Step::Saving { from_browser: true });
        assert_eq!(
            dialog.saved(dialog.generation(), Ok(account())),
            Some(account())
        );
    }

    #[test]
    fn plain_http_warns_only_for_hosts_off_the_local_network() {
        let warning_for = |url: &str| {
            let mut dialog = AddServer::new();
            dialog.server_url = Some(url.into());
            dialog.cleartext_warning()
        };
        let warning = warning_for("http://cloud.example.com").unwrap();
        assert!(warning.contains("cloud.example.com"), "{warning}");
        assert!(warning_for("HTTP://dav.example.org:8080/dav").is_some());
        assert!(warning_for("http://8.8.8.8").is_some());
        assert!(warning_for("http://[2001:db8::1]:80").is_some());
        for local in [
            "https://cloud.example.com",
            "http://zoe:8089",
            "http://localhost",
            "http://127.0.0.1:8080",
            "http://192.168.4.190:8089",
            "http://10.0.0.5",
            "http://172.20.1.1",
            "http://100.87.29.63:8089",
            "http://nas.local",
            "http://files.home.arpa",
            "http://[::1]:8080",
            "http://[fd7a:115c:a1e0::1]",
        ] {
            assert_eq!(warning_for(local), None, "{local}");
        }
        assert_eq!(AddServer::new().cleartext_warning(), None);
    }

    #[test]
    fn the_browser_wait_times_out_after_twenty_minutes() {
        let mut dialog = at_nextcloud();
        dialog.choose_browser();
        let start = Instant::now();
        let generation = dialog.generation();
        dialog.browser_started(generation, start, Ok(flow()));
        let late = start + BROWSER_TIMEOUT;
        assert_eq!(dialog.poll_done(generation, late, Ok(None)), PollNext::Stop);
        assert!(matches!(dialog.step(), Step::Nextcloud { .. }));
        assert!(dialog.error().unwrap().contains("20 minutes"));
        // A poll answer that arrives after the timeout is ignored.
        assert_eq!(
            dialog.poll_done(generation, late, Ok(Some(grant()))),
            PollNext::Stop
        );
    }

    #[test]
    fn cancelling_the_browser_wait_drops_late_answers() {
        let mut dialog = at_nextcloud();
        dialog.choose_browser();
        let start = Instant::now();
        let generation = dialog.generation();
        dialog.browser_started(generation, start, Ok(flow()));
        assert!(dialog.back());
        assert!(matches!(dialog.step(), Step::Nextcloud { .. }));
        assert_eq!(
            dialog.poll_done(generation, start, Ok(Some(grant()))),
            PollNext::Stop
        );
        assert!(matches!(dialog.step(), Step::Nextcloud { .. }));
        // Back again reaches the address, and once more closes the dialog.
        assert!(dialog.back());
        assert_eq!(dialog.step(), &Step::Address);
        assert!(!dialog.back());
    }

    #[test]
    fn the_app_password_path_checks_fields_then_signs_in() {
        let mut dialog = at_nextcloud();
        dialog.choose_app_password();
        assert_eq!(
            dialog.step(),
            &Step::Password {
                kind: AccountKind::Nextcloud
            }
        );
        assert_eq!(dialog.submit("", "", "pw"), None);
        assert!(dialog.error().unwrap().contains("user name"));
        assert_eq!(dialog.submit("", "jane", ""), None);
        assert!(dialog.error().unwrap().contains("app password"));
        let work = dialog.submit("", " jane ", "app-pw").unwrap();
        assert_eq!(
            work,
            Work::SignIn {
                server_url: "https://cloud.example.com".into(),
                kind: AccountKind::Nextcloud,
                login_name: "jane".into(),
                password: "app-pw".into(),
                replace: None,
            }
        );
        assert!(!format!("{work:?}").contains("app-pw"));
        // A rejected password returns to the password step with the reason.
        let rejected = PortableError::new(
            PortableErrorKind::SignInRequired,
            "That user name and password did not work on cloud.example.com",
        );
        assert_eq!(dialog.saved(dialog.generation(), Err(rejected)), None);
        assert_eq!(
            dialog.step(),
            &Step::Password {
                kind: AccountKind::Nextcloud
            }
        );
        assert_eq!(
            dialog.error(),
            Some("That user name and password did not work on cloud.example.com.")
        );
        // Back from the password step returns to the Nextcloud choice.
        assert!(dialog.back());
        assert!(matches!(dialog.step(), Step::Nextcloud { .. }));
    }

    #[test]
    fn a_plain_webdav_server_goes_straight_to_the_password_step() {
        let mut dialog = AddServer::new();
        dialog.submit("https://nas.example.com/dav", "", "");
        dialog.probe_done(
            dialog.generation(),
            Ok(ServerProbe::PlainWebDav {
                server_url: "https://nas.example.com/dav".into(),
            }),
        );
        assert_eq!(
            dialog.step(),
            &Step::Password {
                kind: AccountKind::Webdav
            }
        );
        assert_eq!(dialog.submit("", "me", ""), None);
        assert_eq!(dialog.error(), Some("Type your password."));
        assert!(dialog.back());
        assert_eq!(dialog.step(), &Step::Address);
    }

    #[test]
    fn an_unreachable_server_returns_to_the_address_with_a_hint() {
        let mut dialog = AddServer::new();
        dialog.submit("zoe:8089", "", "");
        dialog.probe_done(
            dialog.generation(),
            Err(PortableError::new(
                PortableErrorKind::Disconnected,
                "Could not reach zoe securely: the handshake failed (os error -2146893018)",
            )),
        );
        assert_eq!(dialog.step(), &Step::Address);
        assert_eq!(
            dialog.error(),
            Some(
                "Could not reach zoe securely. If the server doesn't use HTTPS, type http:// \
                 before its address."
            )
        );
        // With a scheme typed, there is no hint.
        dialog.submit("https://zoe:8089", "", "");
        dialog.probe_done(
            dialog.generation(),
            Err(PortableError::new(
                PortableErrorKind::Disconnected,
                "Could not reach zoe: the server name was not found",
            )),
        );
        assert_eq!(
            dialog.error(),
            Some("Could not reach zoe: the server name was not found.")
        );
    }

    #[test]
    fn an_unknown_host_gets_no_https_hint() {
        let mut dialog = AddServer::new();
        dialog.submit("nohost.invalid", "", "");
        dialog.probe_done(
            dialog.generation(),
            Err(PortableError::new(
                PortableErrorKind::Disconnected,
                "Could not reach nohost.invalid: No such host is known. (os error 11001)",
            )),
        );
        assert_eq!(
            dialog.error(),
            Some("Could not reach nohost.invalid: No such host is known.")
        );
    }

    #[test]
    fn a_stale_probe_after_going_back_is_ignored() {
        let mut dialog = AddServer::new();
        dialog.submit("cloud.example.com", "", "");
        let stale = dialog.generation();
        assert!(dialog.back());
        dialog.probe_done(stale, Ok(nextcloud_probe()));
        assert_eq!(dialog.step(), &Step::Address);
        assert_eq!(dialog.server_url(), None);
    }

    #[test]
    fn signing_in_again_keeps_the_account_and_probes_its_server() {
        let (mut dialog, work) = AddServer::sign_in_again(&account());
        assert_eq!(
            work,
            Work::Probe {
                address: "https://cloud.example.com".into()
            }
        );
        assert_eq!(dialog.again().unwrap().account_id, "a1");
        assert_eq!(dialog.suggested_login(), Some("jane"));
        dialog.probe_done(dialog.generation(), Ok(nextcloud_probe()));
        dialog.choose_app_password();
        assert_eq!(
            dialog.submit("", "jane", "pw"),
            Some(Work::SignIn {
                server_url: "https://cloud.example.com".into(),
                kind: AccountKind::Nextcloud,
                login_name: "jane".into(),
                password: "pw".into(),
                replace: Some("a1".into()),
            })
        );
    }

    #[test]
    fn only_quiet_steps_close_on_an_outside_click() {
        let mut dialog = AddServer::new();
        assert!(dialog.dismissable());
        dialog.submit("cloud.example.com", "", "");
        assert!(!dialog.dismissable());
        dialog.probe_done(dialog.generation(), Ok(nextcloud_probe()));
        assert!(dialog.dismissable());
        dialog.choose_app_password();
        assert!(!dialog.dismissable());
    }

    #[test]
    fn os_error_codes_are_dropped() {
        assert_eq!(
            strip_os_error("refused (os error 10061) twice (os error 1)"),
            "refused twice"
        );
    }
}
