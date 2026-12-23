//! Asks GitHub whether a newer Soundstage release exists. Failures are silent: an offline
//! machine simply never shows the "update available" link.

const HOST: &str = "api.github.com";
const PATH: &str = "/repos/NithishRamamourthy/Soundstage/releases/latest";
/// Only release pages of this repository are ever offered as a link.
pub const ALLOWED_PREFIX: &str = "https://github.com/NithishRamamourthy/Soundstage/releases/";

pub fn current() -> &'static str {
    env!("SOUNDSTAGE_VERSION")
}

fn parse_version(s: &str) -> Option<(u32, u32, u32)> {
    let s = s.trim_start_matches(['v', 'V']);
    let mut it = s.split('.').map(|p| p.trim().parse::<u32>());
    let a = it.next()?.ok()?;
    let b = it.next().unwrap_or(Ok(0)).ok()?;
    let c = it.next().unwrap_or(Ok(0)).ok()?;
    Some((a, b, c))
}

/// The newer version and its release page, if there is one.
pub fn find_newer() -> Option<(String, String)> {
    let body = sys::get(HOST, PATH)?;
    let doc: serde_json::Value = serde_json::from_slice(&body).ok()?;
    let tag = doc.get("tag_name")?.as_str()?;
    let remote = parse_version(tag)?;
    let here = parse_version(current())?;
    if remote <= here {
        return None;
    }
    let mut url = doc
        .get("html_url")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    if !url
        .to_lowercase()
        .starts_with(&ALLOWED_PREFIX.to_lowercase())
    {
        url = format!("{}latest", ALLOWED_PREFIX);
    }
    let shown = tag.trim_start_matches(['v', 'V']).to_string();
    Some((shown, url))
}

#[cfg(windows)]
mod sys {
    use crate::win::wide;
    use std::ffi::c_void;
    use windows::core::PCWSTR;
    use windows::Win32::Networking::WinHttp::*;

    struct H(*mut c_void);
    impl Drop for H {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe {
                    let _ = WinHttpCloseHandle(self.0);
                }
            }
        }
    }

    pub fn get(host: &str, path: &str) -> Option<Vec<u8>> {
        unsafe {
            let agent = wide("Soundstage");
            let session = H(WinHttpOpen(
                PCWSTR(agent.as_ptr()),
                WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
                PCWSTR::null(),
                PCWSTR::null(),
                0,
            ));
            if session.0.is_null() {
                return None;
            }
            let _ = WinHttpSetTimeouts(session.0, 10_000, 10_000, 10_000, 10_000);
            let host_w = wide(host);
            let connect = H(WinHttpConnect(
                session.0,
                PCWSTR(host_w.as_ptr()),
                INTERNET_DEFAULT_HTTPS_PORT,
                0,
            ));
            if connect.0.is_null() {
                return None;
            }
            let (verb, path_w) = (wide("GET"), wide(path));
            let request = H(WinHttpOpenRequest(
                connect.0,
                PCWSTR(verb.as_ptr()),
                PCWSTR(path_w.as_ptr()),
                PCWSTR::null(),
                PCWSTR::null(),
                std::ptr::null(),
                WINHTTP_FLAG_SECURE,
            ));
            if request.0.is_null() {
                return None;
            }
            let headers: Vec<u16> = "Accept: application/vnd.github+json\r\n"
                .encode_utf16()
                .collect();
            let _ = WinHttpAddRequestHeaders(request.0, &headers, WINHTTP_ADDREQ_FLAG_ADD);
            WinHttpSendRequest(request.0, None, None, 0, 0, 0).ok()?;
            WinHttpReceiveResponse(request.0, std::ptr::null_mut()).ok()?;
            let mut status = 0u32;
            let mut len = 4u32;
            let mut index = 0u32;
            WinHttpQueryHeaders(
                request.0,
                WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
                PCWSTR::null(),
                Some(&mut status as *mut u32 as *mut c_void),
                &mut len,
                &mut index,
            )
            .ok()?;
            if status != 200 {
                return None;
            }
            let mut body = Vec::new();
            let mut chunk = vec![0u8; 16 * 1024];
            loop {
                let mut read = 0u32;
                WinHttpReadData(
                    request.0,
                    chunk.as_mut_ptr() as *mut c_void,
                    chunk.len() as u32,
                    &mut read,
                )
                .ok()?;
                if read == 0 {
                    break;
                }
                body.extend_from_slice(&chunk[..read as usize]);
                if body.len() > 4 * 1024 * 1024 {
                    return None;
                }
            }
            Some(body)
        }
    }
}

#[cfg(not(windows))]
mod sys {
    pub fn get(_host: &str, _path: &str) -> Option<Vec<u8>> {
        None
    }
}
