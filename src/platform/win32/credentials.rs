//! Safe wrappers over Windows Credential Manager generic credentials.
//!
//! Credentials are per user and kept by Windows (encrypted with the user's
//! logon secret). Callers pass and receive owned Rust strings and bytes.

use std::io;

use windows_sys::Win32::Foundation::{ERROR_NOT_FOUND, FILETIME};
use windows_sys::Win32::Security::Credentials::{
    CredDeleteW, CredFree, CredReadW, CredWriteW, CREDENTIALW, CRED_PERSIST_LOCAL_MACHINE,
    CRED_TYPE_GENERIC,
};

/// The largest secret a generic credential holds (`CRED_MAX_CREDENTIAL_BLOB_SIZE`).
pub const MAX_SECRET_BYTES: usize = 5 * 512;

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(Some(0)).collect()
}

/// Create or replace the generic credential `target`. It persists across
/// logons on this machine.
pub fn write_generic(target: &str, user: &str, secret: &[u8]) -> io::Result<()> {
    if secret.len() > MAX_SECRET_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "The secret is too long for Credential Manager",
        ));
    }
    let mut target_w = wide(target);
    let mut user_w = wide(user);
    let mut blob = secret.to_vec();
    let credential = CREDENTIALW {
        Flags: 0,
        Type: CRED_TYPE_GENERIC,
        TargetName: target_w.as_mut_ptr(),
        Comment: std::ptr::null_mut(),
        LastWritten: FILETIME {
            dwLowDateTime: 0,
            dwHighDateTime: 0,
        },
        CredentialBlobSize: blob.len() as u32,
        CredentialBlob: if blob.is_empty() {
            std::ptr::null_mut()
        } else {
            blob.as_mut_ptr()
        },
        Persist: CRED_PERSIST_LOCAL_MACHINE,
        AttributeCount: 0,
        Attributes: std::ptr::null_mut(),
        TargetAlias: std::ptr::null_mut(),
        UserName: user_w.as_mut_ptr(),
    };
    // SAFETY: every pointer in credential points into target_w, user_w or blob, which are NUL-terminated (the strings) or sized by CredentialBlobSize (the blob) and outlive the call. CredWriteW copies the data and keeps no pointer.
    let written = unsafe { CredWriteW(&credential, 0) };
    // Wipe the copy of the secret this function made.
    blob.iter_mut().for_each(|byte| *byte = 0);
    if written == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// The secret of the generic credential `target`, or `None` when there is none.
pub fn read_generic(target: &str) -> io::Result<Option<Vec<u8>>> {
    let target_w = wide(target);
    let mut credential: *mut CREDENTIALW = std::ptr::null_mut();
    // SAFETY: target_w is NUL-terminated and lives for the call. On success CredReadW stores a buffer it allocated in credential, which is freed with CredFree below.
    let found = unsafe { CredReadW(target_w.as_ptr(), CRED_TYPE_GENERIC, 0, &mut credential) };
    if found == 0 {
        let error = io::Error::last_os_error();
        if error.raw_os_error() == Some(ERROR_NOT_FOUND as i32) {
            return Ok(None);
        }
        return Err(error);
    }
    if credential.is_null() {
        return Ok(None);
    }
    // SAFETY: credential is the non-null CREDENTIALW CredReadW returned. Its blob pointer and size describe one allocation owned by that buffer, read here before CredFree releases it.
    let secret = unsafe {
        let record = &*credential;
        if record.CredentialBlob.is_null() || record.CredentialBlobSize == 0 {
            Vec::new()
        } else {
            std::slice::from_raw_parts(record.CredentialBlob, record.CredentialBlobSize as usize)
                .to_vec()
        }
    };
    // SAFETY: credential came from CredReadW and is freed exactly once. Nothing refers to it afterwards.
    unsafe { CredFree(credential as *const core::ffi::c_void) };
    Ok(Some(secret))
}

/// Delete the generic credential `target`. Returns false when there was none.
pub fn delete_generic(target: &str) -> io::Result<bool> {
    let target_w = wide(target);
    // SAFETY: target_w is NUL-terminated and lives for the call.
    if unsafe { CredDeleteW(target_w.as_ptr(), CRED_TYPE_GENERIC, 0) } == 0 {
        let error = io::Error::last_os_error();
        if error.raw_os_error() == Some(ERROR_NOT_FOUND as i32) {
            return Ok(false);
        }
        return Err(error);
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_generic_credential_round_trips_and_deletes() {
        let target = format!(
            "Drift/Test/{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        );
        assert_eq!(read_generic(&target).unwrap(), None);
        write_generic(&target, "jane", "s3cret-ü".as_bytes()).unwrap();
        assert_eq!(
            read_generic(&target).unwrap().as_deref(),
            Some("s3cret-ü".as_bytes())
        );
        write_generic(&target, "jane", b"replaced").unwrap();
        assert_eq!(
            read_generic(&target).unwrap().as_deref(),
            Some(&b"replaced"[..])
        );
        assert!(delete_generic(&target).unwrap());
        assert!(!delete_generic(&target).unwrap());
        assert_eq!(read_generic(&target).unwrap(), None);
    }
}
