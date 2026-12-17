//! Opening a web address in the user's default browser.

use std::io;

/// Open `url` in the default browser. Only `http` and `https` addresses are
/// accepted: the shell would run a program or open a file for anything else,
/// and the addresses opened here come from servers.
#[cfg_attr(test, allow(dead_code, reason = "tests never open a browser"))]
pub fn open_in_browser(url: &str) -> io::Result<()> {
    use windows_sys::Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL};

    if !is_web_address(url) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "the address is not a web address",
        ));
    }
    let verb: Vec<u16> = "open".encode_utf16().chain(Some(0)).collect();
    let target: Vec<u16> = url.encode_utf16().chain(Some(0)).collect();
    // SAFETY: verb and target are NUL-terminated UTF-16 buffers that outlive
    // the call, and ShellExecuteW does not keep them. The other pointers are
    // null, which it accepts.
    let result = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            verb.as_ptr(),
            target.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            SW_SHOWNORMAL,
        )
    };
    // ShellExecuteW returns a value above 32 on success.
    if result as isize > 32 {
        Ok(())
    } else {
        Err(io::Error::other(format!(
            "Windows could not open a browser (code {})",
            result as isize
        )))
    }
}

/// `http://` or `https://` followed by a host, with no characters the shell
/// could treat as something else.
pub fn is_web_address(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    let rest = lower
        .strip_prefix("https://")
        .or_else(|| lower.strip_prefix("http://"));
    rest.is_some_and(|rest| !rest.is_empty() && !rest.starts_with('/'))
        && !url
            .chars()
            .any(|c| c.is_control() || c.is_whitespace() || c == '"')
}

#[cfg(test)]
mod tests {
    use super::is_web_address;

    #[test]
    fn only_web_addresses_are_opened() {
        assert!(is_web_address(
            "https://cloud.example.com/login/v2/flow/abc"
        ));
        assert!(is_web_address("HTTP://zoe:8089/login"));
        for url in [
            "file:///C:/Windows/System32/calc.exe",
            "C:\\Windows\\notepad.exe",
            "https://",
            "https:///path",
            "https://host/a b",
            "https://host/\"x",
            "javascript:alert(1)",
        ] {
            assert!(!is_web_address(url), "{url}");
        }
    }
}
