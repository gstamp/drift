//! Bounded, user-restricted named-pipe transport. UI ownership changes only on commit.
use crate::{config::ClosedTab, tab_workspace::Placement};
use serde::{Deserialize, Serialize};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc, Arc,
};
use std::time::Duration;

pub const VERSION: u32 = 1;
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum Command {
    Hover {
        x: i32,
        y: i32,
        copy: bool,
        label: String,
        sequence: u64,
    },
    Leave,
    Prepare {
        snapshot: Box<ClosedTab>,
        placement: Option<Placement>,
        replace_initial: bool,
    },
    Commit,
    Status,
    Abort,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Request {
    pub version: u32,
    pub session: String,
    pub command: Command,
}
impl Request {
    pub fn new(session: String, command: Command) -> Self {
        Self {
            version: VERSION,
            session,
            command,
        }
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum Reply {
    Target {
        placement: Option<Placement>,
        sequence: u64,
    },
    Prepared,
    Committed,
    Unknown,
    Rejected(String),
}
pub struct Incoming {
    pub request: Request,
    pub reply: mpsc::Sender<Reply>,
}
pub struct Server {
    pub incoming: mpsc::Receiver<Incoming>,
    alive: Arc<AtomicBool>,
}
impl Drop for Server {
    fn drop(&mut self) {
        self.alive.store(false, Ordering::Release);
    }
}

/// Why moving a tab between windows failed. The message is the text the UI shows, kept as written.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{message}")]
pub struct TabTransferError {
    pub kind: TabTransferErrorKind,
    message: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum TabTransferErrorKind {
    /// The operation failed, or the platform or a helper reported an error.
    Failed,
}

impl TabTransferError {
    pub fn new(kind: TabTransferErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
        }
    }

    pub fn failed(message: impl Into<String>) -> Self {
        Self::new(TabTransferErrorKind::Failed, message)
    }
}

impl From<String> for TabTransferError {
    fn from(message: String) -> Self {
        Self::failed(message)
    }
}

impl From<&str> for TabTransferError {
    fn from(message: &str) -> Self {
        Self::failed(message)
    }
}

#[cfg(windows)]
mod pipe {
    use super::*;
    use std::{
        ffi::c_void,
        ptr::{null, null_mut},
    };
    use windows_sys::Win32::{
        Foundation::*,
        Security::{Authorization::*, *},
        Storage::FileSystem::*,
        System::{Pipes::*, Threading::*, IO::*},
    };
    const MAX_MESSAGE: usize = 4 * 1024 * 1024;
    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(Some(0)).collect()
    }
    fn name(pid: u32) -> Vec<u16> {
        wide(&format!(r"\\.\pipe\Drift.TabTransfer.v1.{pid}"))
    }
    struct Handle(HANDLE);
    impl Drop for Handle {
        fn drop(&mut self) {
            // SAFETY: self.0 is the handle this wrapper owns, closed exactly once when the wrapper drops.
            unsafe {
                CloseHandle(self.0);
            }
        }
    }
    struct Security(*mut c_void);
    impl Drop for Security {
        fn drop(&mut self) {
            // SAFETY: self.0 is the descriptor from ConvertStringSecurityDescriptorToSecurityDescriptorW, freed exactly once here.
            unsafe {
                LocalFree(self.0);
            }
        }
    }
    fn security() -> Result<Security, TabTransferError> {
        // SAFETY: The token, SID and descriptor are checked before use. The first GetTokenInformation call only reports the size, so its result is not checked. The second is checked. The SID string is freed below, and the descriptor is owned by the returned Security.
        unsafe {
            let mut token = null_mut();
            if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
                return Err("Could not read process identity".into());
            }
            let token = Handle(token);
            let mut len = 0;
            GetTokenInformation(token.0, TokenUser, null_mut(), 0, &mut len);
            let mut buffer = vec![0usize; (len as usize).div_ceil(std::mem::size_of::<usize>())];
            if GetTokenInformation(
                token.0,
                TokenUser,
                buffer.as_mut_ptr().cast(),
                len,
                &mut len,
            ) == 0
            {
                return Err("Could not read Windows user".into());
            }
            let user = &*(buffer.as_ptr() as *const TOKEN_USER);
            let mut sid = null_mut();
            if ConvertSidToStringSidW(user.User.Sid, &mut sid) == 0 {
                return Err("Could not encode Windows user".into());
            }
            let mut n = 0;
            while *sid.add(n) != 0 {
                n += 1;
            }
            let sid_text = String::from_utf16_lossy(std::slice::from_raw_parts(sid, n));
            LocalFree(sid.cast());
            let sddl = wide(&format!("D:P(A;;GA;;;{sid_text})"));
            let mut descriptor = null_mut();
            if ConvertStringSecurityDescriptorToSecurityDescriptorW(
                sddl.as_ptr(),
                SDDL_REVISION_1,
                &mut descriptor,
                null_mut(),
            ) == 0
            {
                return Err("Could not restrict tab-transfer pipe".into());
            }
            Ok(Security(descriptor))
        }
    }
    fn event() -> Result<Handle, TabTransferError> {
        // SAFETY: CreateEventW takes null pointers and returns an owned event handle, which is checked for null below.
        let h = unsafe { CreateEventW(null(), 1, 0, null()) };
        if h.is_null() {
            Err("Could not create pipe event".into())
        } else {
            Ok(Handle(h))
        }
    }
    fn finish(
        handle: HANDLE,
        overlapped: &mut OVERLAPPED,
        started: bool,
        timeout: u32,
    ) -> Result<u32, TabTransferError> {
        // SAFETY: overlapped and handle belong to the caller and are live for the call. GetLastError is read right after the preceding I/O call on this thread. On timeout the pending I/O is cancelled and waited for before returning, so the kernel never writes into overlapped after this returns.
        unsafe {
            if !started && GetLastError() != ERROR_IO_PENDING {
                return Err(TabTransferError::failed(
                    std::io::Error::last_os_error().to_string(),
                ));
            }
            if !started && WaitForSingleObject(overlapped.hEvent, timeout) != WAIT_OBJECT_0 {
                CancelIoEx(handle, overlapped);
                WaitForSingleObject(overlapped.hEvent, INFINITE);
                return Err("Tab transfer timed out".into());
            }
            let mut count = 0;
            if GetOverlappedResult(handle, overlapped, &mut count, 0) == 0 {
                return Err(TabTransferError::failed(
                    std::io::Error::last_os_error().to_string(),
                ));
            }
            Ok(count)
        }
    }
    fn write(handle: HANDLE, bytes: &[u8]) -> Result<(), TabTransferError> {
        let event = event()?;
        let mut overlapped = OVERLAPPED {
            hEvent: event.0,
            ..Default::default()
        };
        // SAFETY: handle is the open pipe. bytes and overlapped are live until finish() waits for the operation to complete, and the length is passed.
        let started = unsafe {
            WriteFile(
                handle,
                bytes.as_ptr(),
                bytes.len() as u32,
                null_mut(),
                &mut overlapped,
            )
        } != 0;
        let count = finish(handle, &mut overlapped, started, 2000)?;
        if count as usize != bytes.len() {
            return Err("Incomplete tab-transfer write".into());
        }
        Ok(())
    }
    fn read(handle: HANDLE) -> Result<Vec<u8>, TabTransferError> {
        let event = event()?;
        let mut overlapped = OVERLAPPED {
            hEvent: event.0,
            ..Default::default()
        };
        let mut bytes = vec![0u8; MAX_MESSAGE];
        // SAFETY: handle is the open pipe. The buffer and overlapped stay live until finish() waits for the read to complete.
        let started = unsafe {
            ReadFile(
                handle,
                bytes.as_mut_ptr(),
                bytes.len() as u32,
                null_mut(),
                &mut overlapped,
            )
        } != 0;
        let count = finish(handle, &mut overlapped, started, 2000)?;
        bytes.truncate(count as usize);
        Ok(bytes)
    }
    pub fn call(pid: u32, request: &Request) -> Result<Reply, TabTransferError> {
        let bytes =
            serde_json::to_vec(request).map_err(|e| TabTransferError::failed(e.to_string()))?;
        if bytes.len() > MAX_MESSAGE {
            return Err("Tab snapshot is too large to transfer".into());
        }
        let name = name(pid);
        let started = std::time::Instant::now();
        let handle = loop {
            // SAFETY: name is NUL-terminated and lives for the call. The returned handle is checked against INVALID_HANDLE_VALUE below.
            let handle = unsafe {
                CreateFileW(
                    name.as_ptr(),
                    GENERIC_READ | GENERIC_WRITE,
                    0,
                    null(),
                    OPEN_EXISTING,
                    FILE_FLAG_OVERLAPPED,
                    null_mut(),
                )
            };
            if handle != INVALID_HANDLE_VALUE {
                break handle;
            }
            let error = std::io::Error::last_os_error();
            if !matches!(error.raw_os_error(), Some(code) if code == ERROR_FILE_NOT_FOUND as i32 || code == ERROR_PIPE_BUSY as i32)
                || started.elapsed() >= Duration::from_millis(200)
            {
                return Err(TabTransferError::failed(error.to_string()));
            }
            // WaitNamedPipe returns immediately if the server is between instances.
            // Retry that short gap as well as waiting for an occupied instance.
            let remaining = Duration::from_millis(200).saturating_sub(started.elapsed());
            // SAFETY: name is NUL-terminated and lives for the call. WaitNamedPipeW only waits and keeps no pointer.
            unsafe {
                WaitNamedPipeW(name.as_ptr(), remaining.as_millis().max(1) as u32);
            }
            std::thread::sleep(Duration::from_millis(2));
        };
        let handle = Handle(handle);
        let mode = PIPE_READMODE_MESSAGE;
        // SAFETY: handle.0 is the pipe handle just opened. mode is a live u32 that the API reads, and the optional pointers are null.
        if unsafe { SetNamedPipeHandleState(handle.0, &mode, null_mut(), null_mut()) } == 0 {
            return Err(TabTransferError::failed(
                std::io::Error::last_os_error().to_string(),
            ));
        }
        write(handle.0, &bytes)?;
        let bytes = read(handle.0)?;
        // Acknowledge receipt before the server disconnects its message pipe.
        write(handle.0, b"OK")?;
        serde_json::from_slice(&bytes).map_err(|e| TabTransferError::failed(e.to_string()))
    }
    pub fn start() -> Result<Server, TabTransferError> {
        let security = security()?;
        let descriptor = security.0 as usize;
        let (tx, rx) = mpsc::channel();
        let alive = Arc::new(AtomicBool::new(true));
        let running = alive.clone();
        std::thread::Builder::new()
            .name("drift-tab-transfer".into())
            .spawn(move || {
                let _security = Security(descriptor as *mut c_void);
                let attributes = SECURITY_ATTRIBUTES {
                    nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
                    lpSecurityDescriptor: descriptor as *mut c_void,
                    bInheritHandle: 0,
                };
                let name = name(std::process::id());
                while running.load(Ordering::Acquire) {
                    // SAFETY: name is NUL-terminated and lives for the call. The returned handle is checked against INVALID_HANDLE_VALUE below.
                    let handle = unsafe {
                        CreateNamedPipeW(
                            name.as_ptr(),
                            PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED,
                            PIPE_TYPE_MESSAGE
                                | PIPE_READMODE_MESSAGE
                                | PIPE_WAIT
                                | PIPE_REJECT_REMOTE_CLIENTS,
                            1,
                            MAX_MESSAGE as u32,
                            MAX_MESSAGE as u32,
                            0,
                            &attributes,
                        )
                    };
                    if handle == INVALID_HANDLE_VALUE {
                        break;
                    }
                    let handle = Handle(handle);
                    let Ok(event) = event() else {
                        break;
                    };
                    let mut overlapped = OVERLAPPED {
                        hEvent: event.0,
                        ..Default::default()
                    };
                    // SAFETY: handle.0 is the pipe created above, and overlapped stays live until finish() waits for the connection.
                    let connected = unsafe { ConnectNamedPipe(handle.0, &mut overlapped) } != 0;
                    // SAFETY: GetLastError is read straight after ConnectNamedPipe on this thread, which reports whether a client is already connected.
                    let already = !connected && unsafe { GetLastError() } == ERROR_PIPE_CONNECTED;
                    if !already && finish(handle.0, &mut overlapped, connected, 250).is_err() {
                        continue;
                    }
                    let response = read(handle.0)
                        .and_then(|bytes| {
                            let request: Request = serde_json::from_slice(&bytes)
                                .map_err(|e| TabTransferError::failed(e.to_string()))?;
                            if request.version != VERSION {
                                return Err("Incompatible Drift tab protocol".into());
                            }
                            let (reply_tx, reply_rx) = mpsc::channel();
                            tx.send(Incoming {
                                request,
                                reply: reply_tx,
                            })
                            .map_err(|e| TabTransferError::failed(e.to_string()))?;
                            reply_rx
                                .recv_timeout(Duration::from_secs(2))
                                .map_err(|_| "Drift window did not answer".into())
                        })
                        .unwrap_or_else(|error| Reply::Rejected(error.to_string()));
                    if let Ok(bytes) = serde_json::to_vec(&response) {
                        if write(handle.0, &bytes).is_ok() {
                            let _ = read(handle.0);
                        }
                    }
                    // SAFETY: handle.0 is the pipe created above. It is disconnected once per loop iteration.
                    unsafe {
                        DisconnectNamedPipe(handle.0);
                    }
                }
            })
            .map_err(|e| TabTransferError::failed(e.to_string()))?;
        // The worker now owns the descriptor.
        std::mem::forget(security);
        Ok(Server {
            incoming: rx,
            alive,
        })
    }
}
#[cfg(windows)]
pub use pipe::{call, start};
#[cfg(not(windows))]
pub fn start() -> Result<Server, TabTransferError> {
    Err("Desktop tab transfer requires Windows".into())
}
#[cfg(not(windows))]
pub fn call(_: u32, _: &Request) -> Result<Reply, TabTransferError> {
    Err("Desktop tab transfer requires Windows".into())
}

/// Commit is idempotent. A missing acknowledgement is resolved through status.
pub fn transfer(
    pid: u32,
    session: String,
    snapshot: ClosedTab,
    placement: Option<Placement>,
    replace_initial: bool,
) -> Result<(), TabTransferError> {
    let request = |command| Request::new(session.clone(), command);
    match call(
        pid,
        &request(Command::Prepare {
            snapshot: Box::new(snapshot),
            placement,
            replace_initial,
        }),
    )? {
        Reply::Prepared => {}
        Reply::Committed => return Ok(()),
        Reply::Rejected(e) => return Err(TabTransferError::failed(e)),
        _ => return Err("Destination did not prepare the tab".into()),
    }
    match call(pid, &request(Command::Commit)) {
        Ok(Reply::Committed) => Ok(()),
        Ok(Reply::Rejected(e)) => {
            let _ = call(pid, &request(Command::Abort));
            Err(TabTransferError::failed(e))
        }
        _ => match call(pid, &request(Command::Status)) {
            Ok(Reply::Committed) => Ok(()),
            _ => Err("Could not confirm tab transfer; source tab retained".into()),
        },
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    #[test]
    fn named_pipe_round_trip_handles_acknowledgement_and_invalid_versions() {
        let server = start().unwrap();
        let worker = std::thread::spawn(move || {
            for _ in 0..3 {
                let message = server
                    .incoming
                    .recv_timeout(Duration::from_secs(5))
                    .unwrap();
                let response = match message.request.command {
                    Command::Prepare { .. } => Reply::Prepared,
                    Command::Commit | Command::Status => Reply::Committed,
                    _ => Reply::Unknown,
                };
                message.reply.send(response).unwrap();
            }
            // Keep the pipe open until the caller has received its final response.
            std::thread::sleep(Duration::from_millis(100));
        });
        let pid = std::process::id();
        let started = std::time::Instant::now();
        loop {
            // An invalid version is answered by the transport, never the UI.
            let request = Request {
                version: VERSION + 1,
                session: "invalid".into(),
                command: Command::Status,
            };
            match call(pid, &request) {
                Ok(Reply::Rejected(_)) => break,
                Err(_) if started.elapsed() < Duration::from_secs(2) => {
                    std::thread::sleep(Duration::from_millis(10))
                }
                other => panic!("Pipe did not start: {other:?}"),
            }
        }
        let snapshot = crate::Drift::empty_tab_snapshot("This PC".into());
        transfer(pid, "round-trip".into(), snapshot, None, false).unwrap();
        assert!(matches!(
            call(pid, &Request::new("round-trip".into(), Command::Status)),
            Ok(Reply::Committed)
        ));
        let oversized = Request::new(
            "too-large".into(),
            Command::Hover {
                x: 0,
                y: 0,
                copy: false,
                label: "x".repeat(5 * 1024 * 1024),
                sequence: 1,
            },
        );
        assert!(call(pid, &oversized)
            .unwrap_err()
            .message
            .contains("too large"));
        worker.join().unwrap();
    }
}
