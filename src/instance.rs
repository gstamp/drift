use crate::launch::LaunchRequest;
use std::sync::mpsc::Receiver;

pub enum InstanceAction {
    Primary(Receiver<LaunchRequest>),
    Forwarded,
    Independent,
}

pub fn is_running() -> bool {
    #[cfg(windows)]
    {
        windows_instance::is_running()
    }
    #[cfg(not(windows))]
    {
        false
    }
}

pub fn start_or_forward(request: &LaunchRequest) -> InstanceAction {
    #[cfg(windows)]
    {
        windows_instance::start_or_forward(request)
    }
    #[cfg(not(windows))]
    {
        let _ = request;
        InstanceAction::Independent
    }
}

#[cfg(windows)]
mod windows_instance {
    use super::InstanceAction;
    use crate::launch::LaunchRequest;
    use std::ffi::c_void;
    use std::ptr::null_mut;
    use std::sync::mpsc;
    use std::thread;
    use windows_sys::Win32::Foundation::{
        CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, ERROR_PIPE_CONNECTED, GENERIC_READ,
        GENERIC_WRITE, HANDLE, INVALID_HANDLE_VALUE,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        CreateFileW, ReadFile, WriteFile, FILE_ATTRIBUTE_NORMAL, OPEN_EXISTING, PIPE_ACCESS_DUPLEX,
    };
    use windows_sys::Win32::System::Pipes::{
        ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, WaitNamedPipeW,
        PIPE_READMODE_MESSAGE, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_MESSAGE,
        PIPE_UNLIMITED_INSTANCES, PIPE_WAIT,
    };
    use windows_sys::Win32::System::Threading::CreateMutexW;

    const PIPE_NAME: &str = r"\\.\pipe\Drift.Launch.v1";
    const MUTEX_NAME: &str = r"Local\Drift.SingleInstance.v1";
    const RUNNING_MUTEX_NAME: &str = r"Local\Drift.Running.v1";
    const MAX_MESSAGE: usize = 64 * 1024;

    pub fn is_running() -> bool {
        use windows_sys::Win32::Foundation::CloseHandle;
        use windows_sys::Win32::System::Threading::{OpenMutexW, SYNCHRONIZATION_SYNCHRONIZE};

        for name in [RUNNING_MUTEX_NAME, MUTEX_NAME] {
            let mutex_name = wide(name);
            // SAFETY: mutex_name is NUL-terminated and lives for the call. A non-null result is a handle this function owns, and it is closed below.
            let mutex = unsafe { OpenMutexW(SYNCHRONIZATION_SYNCHRONIZE, 0, mutex_name.as_ptr()) };
            if !mutex.is_null() {
                // SAFETY: mutex is the handle OpenMutexW returned above, owned here and closed once before returning.
                unsafe { CloseHandle(mutex) };
                return true;
            }
        }
        false
    }

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(Some(0)).collect()
    }

    pub fn start_or_forward(request: &LaunchRequest) -> InstanceAction {
        // Keep a process-presence mutex open for every UI process, including
        // independent new-window launches, so installer cleanup can refuse to
        // run while any Drift window is still active.
        let presence_name = wide(RUNNING_MUTEX_NAME);
        // SAFETY: The handle is kept open on purpose so the presence mutex lasts for the life of the process. It has no Drop, so it is never closed.
        let _presence_handle = unsafe { CreateMutexW(null_mut(), 0, presence_name.as_ptr()) };

        // Every launch tries to own the single-instance mutex, so whichever
        // window starts first also runs the launch pipe. A later launch either
        // hands its work to that window or opens a window of its own.
        let mutex_name = wide(MUTEX_NAME);
        // SAFETY: presence_name is NUL-terminated. CreateMutexW returns an owned handle, or null, and null is checked below.
        let mutex = unsafe { CreateMutexW(null_mut(), 0, mutex_name.as_ptr()) };
        if mutex.is_null() {
            return InstanceAction::Independent;
        }
        // SAFETY: GetLastError is read straight after CreateMutexW on this thread, which reports whether the mutex already existed.
        if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
            // SAFETY: mutex is the handle from CreateMutexW above. It is closed once, because another instance already owns the mutex.
            unsafe {
                CloseHandle(mutex);
            }
            if crate::launch::should_forward_to_running_instance(request) && forward(request) {
                InstanceAction::Forwarded
            } else {
                InstanceAction::Independent
            }
        } else {
            let (sender, receiver) = mpsc::channel();
            let mutex_handle = mutex as isize;
            thread::spawn(move || serve(sender, mutex_handle));
            InstanceAction::Primary(receiver)
        }
    }

    fn forward(request: &LaunchRequest) -> bool {
        let Ok(message) = serde_json::to_vec(request) else {
            return false;
        };
        if message.len() > MAX_MESSAGE {
            return false;
        }
        let pipe_name = wide(PIPE_NAME);
        let mut pipe: HANDLE = INVALID_HANDLE_VALUE;
        for _ in 0..20 {
            // SAFETY: pipe_name is NUL-terminated and lives for the call. WaitNamedPipeW only waits and does not keep the pointer.
            unsafe {
                WaitNamedPipeW(pipe_name.as_ptr(), 150);
                pipe = CreateFileW(
                    pipe_name.as_ptr(),
                    GENERIC_READ | GENERIC_WRITE,
                    0,
                    null_mut(),
                    OPEN_EXISTING,
                    FILE_ATTRIBUTE_NORMAL,
                    null_mut(),
                );
            }
            if pipe != INVALID_HANDLE_VALUE {
                break;
            }
            thread::sleep(std::time::Duration::from_millis(50));
        }
        if pipe == INVALID_HANDLE_VALUE {
            return false;
        }
        let mut written = 0u32;
        // SAFETY: pipe is the handle CreateFileW returned and was checked against INVALID_HANDLE_VALUE above. message is live for the call, and its length is passed.
        let wrote = unsafe {
            WriteFile(
                pipe,
                message.as_ptr(),
                message.len() as u32,
                &mut written,
                null_mut(),
            )
        } != 0;
        let mut ack = [0u8; 2];
        let mut read = 0u32;
        let acknowledged = wrote
            // SAFETY: pipe is still open here. ack is a live two-byte buffer and its length is passed, so the read stays inside it.
            && unsafe {
                ReadFile(
                    pipe,
                    ack.as_mut_ptr(),
                    ack.len() as u32,
                    &mut read,
                    null_mut(),
                )
            } != 0
            && read == 2
            && ack == *b"OK";
        // SAFETY: pipe is the handle opened above, closed exactly once on this path.
        unsafe {
            CloseHandle(pipe);
        }
        acknowledged
    }

    fn serve(sender: mpsc::Sender<LaunchRequest>, mutex_handle: isize) {
        let pipe_name = wide(PIPE_NAME);
        loop {
            // SAFETY: pipe_name is NUL-terminated and lives for the loop. The arguments are plain values, and the result is checked against INVALID_HANDLE_VALUE below.
            let pipe = unsafe {
                CreateNamedPipeW(
                    pipe_name.as_ptr(),
                    PIPE_ACCESS_DUPLEX,
                    PIPE_TYPE_MESSAGE
                        | PIPE_READMODE_MESSAGE
                        | PIPE_WAIT
                        | PIPE_REJECT_REMOTE_CLIENTS,
                    PIPE_UNLIMITED_INSTANCES,
                    MAX_MESSAGE as u32,
                    MAX_MESSAGE as u32,
                    0,
                    null_mut(),
                )
            };
            if pipe == INVALID_HANDLE_VALUE {
                break;
            }
            // SAFETY: ConnectNamedPipe takes an owned pipe handle checked above. GetLastError is read right after it on this thread.
            let connected = unsafe { ConnectNamedPipe(pipe, null_mut()) } != 0
                // SAFETY: GetLastError is read straight after ConnectNamedPipe on this thread, which reports ERROR_PIPE_CONNECTED.
                || unsafe { GetLastError() } == ERROR_PIPE_CONNECTED;
            if connected {
                let mut bytes = vec![0u8; MAX_MESSAGE];
                let mut read = 0u32;
                // SAFETY: pipe is connected (checked above). bytes is a live buffer and its length is passed, so the read stays inside it. read is the count the call reports.
                let received = unsafe {
                    ReadFile(
                        pipe,
                        bytes.as_mut_ptr(),
                        bytes.len() as u32,
                        &mut read,
                        null_mut(),
                    )
                } != 0;
                let accepted = received
                    && serde_json::from_slice::<LaunchRequest>(&bytes[..read as usize])
                        .ok()
                        .is_some_and(|request| sender.send(request).is_ok());
                if accepted {
                    let mut written = 0u32;
                    // SAFETY: pipe is connected, and written is a live out-parameter. The two bytes are the static acknowledgement.
                    unsafe {
                        WriteFile(pipe, b"OK".as_ptr(), 2, &mut written, null_mut());
                    }
                }
            }
            // SAFETY: pipe is the handle from CreateNamedPipeW above. It is disconnected and closed once per loop iteration.
            unsafe {
                DisconnectNamedPipe(pipe);
                CloseHandle(pipe);
            }
        }
        // SAFETY: mutex_handle is the single-instance mutex kept open for the life of this server. It is closed once, when the server stops.
        unsafe {
            CloseHandle(mutex_handle as *mut c_void);
        }
    }
}
