//! A blocking HTTP(S) GET over WinHTTP: the system's TLS, certificates and
//! proxy settings, and no extra dependencies. Redirects are followed.

use std::ffi::c_void;
use std::mem::{size_of, zeroed};
use std::ptr::{null, null_mut};

use windows_sys::Win32::Foundation::GetLastError;
use windows_sys::Win32::Networking::WinHttp::{
    URL_COMPONENTS, WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_FLAG_SECURE,
    WINHTTP_INTERNET_SCHEME_HTTPS, WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_STATUS_CODE,
    WinHttpCloseHandle, WinHttpConnect, WinHttpCrackUrl, WinHttpOpen, WinHttpOpenRequest,
    WinHttpQueryHeaders, WinHttpReadData, WinHttpReceiveResponse, WinHttpSendRequest,
    WinHttpSetTimeouts,
};
use windows_sys::w;

/// Closes a WinHTTP handle when dropped.
struct Handle(*mut c_void);

impl Drop for Handle {
    fn drop(&mut self) {
        unsafe { WinHttpCloseHandle(self.0) };
    }
}

fn unreachable_server(step: &str) -> String {
    let code = unsafe { GetLastError() };
    format!("could not reach the update server ({step}, error {code})")
}

fn open(handle: *mut c_void, step: &str) -> Result<Handle, String> {
    if handle.is_null() {
        Err(unreachable_server(step))
    } else {
        Ok(Handle(handle))
    }
}

fn wide(text: &[u16]) -> Vec<u16> {
    text.iter().copied().chain(Some(0)).collect()
}

/// GET `url`. Fails on a non-2xx answer and on a body larger than `limit`.
pub fn get(url: &str, limit: usize) -> Result<Vec<u8>, String> {
    let url_w: Vec<u16> = url.encode_utf16().collect();

    // Ask for pointers into `url_w` rather than copies.
    let mut parts: URL_COMPONENTS = unsafe { zeroed() };
    parts.dwStructSize = size_of::<URL_COMPONENTS>() as u32;
    parts.dwHostNameLength = u32::MAX;
    parts.dwUrlPathLength = u32::MAX;
    parts.dwExtraInfoLength = u32::MAX;
    if unsafe { WinHttpCrackUrl(url_w.as_ptr(), url_w.len() as u32, 0, &mut parts) } == 0 {
        return Err(format!("not a usable address: {url}"));
    }
    let slice = |ptr: *const u16, len: u32| -> &[u16] {
        if ptr.is_null() {
            &[]
        } else {
            unsafe { std::slice::from_raw_parts(ptr, len as usize) }
        }
    };
    let host = wide(slice(parts.lpszHostName, parts.dwHostNameLength));
    let mut path = slice(parts.lpszUrlPath, parts.dwUrlPathLength).to_vec();
    path.extend_from_slice(slice(parts.lpszExtraInfo, parts.dwExtraInfoLength));
    let path = wide(&path);
    let secure = parts.nScheme == WINHTTP_INTERNET_SCHEME_HTTPS;

    unsafe {
        let agent: Vec<u16> = concat!("rectwin/", env!("CARGO_PKG_VERSION"), "\0")
            .encode_utf16()
            .collect();
        let session = open(
            WinHttpOpen(
                agent.as_ptr(),
                WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
                null(),
                null(),
                0,
            ),
            "session",
        )?;
        // Resolve, connect, send, receive (per read), in milliseconds.
        WinHttpSetTimeouts(session.0, 15_000, 15_000, 30_000, 60_000);
        let connection = open(
            WinHttpConnect(session.0, host.as_ptr(), parts.nPort, 0),
            "connect",
        )?;
        let flags = if secure { WINHTTP_FLAG_SECURE } else { 0 };
        let request = open(
            WinHttpOpenRequest(
                connection.0,
                w!("GET"),
                path.as_ptr(),
                null(),
                null(),
                null(),
                flags,
            ),
            "request",
        )?;
        if WinHttpSendRequest(request.0, null(), 0, null(), 0, 0, 0) == 0 {
            return Err(unreachable_server("send"));
        }
        if WinHttpReceiveResponse(request.0, null_mut()) == 0 {
            return Err(unreachable_server("receive"));
        }

        let mut status = 0u32;
        let mut size = size_of::<u32>() as u32;
        let queried = WinHttpQueryHeaders(
            request.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            null(),
            (&raw mut status).cast(),
            &mut size,
            null_mut(),
        );
        if queried == 0 {
            return Err(unreachable_server("status"));
        }
        if !(200..300).contains(&status) {
            return Err(format!("the update server answered {status}"));
        }

        let mut body = Vec::new();
        let mut chunk = vec![0u8; 64 * 1024];
        loop {
            let mut read = 0u32;
            let ok = WinHttpReadData(
                request.0,
                chunk.as_mut_ptr().cast(),
                chunk.len() as u32,
                &mut read,
            );
            if ok == 0 {
                return Err("the download was cut short".into());
            }
            if read == 0 {
                return Ok(body);
            }
            body.extend_from_slice(&chunk[..read as usize]);
            if body.len() > limit {
                return Err("the download is larger than an update can be".into());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;

    /// A loopback server answering `/hello` and redirecting `/moved` to it.
    fn serve() -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { return };
                let mut buf = [0u8; 4096];
                let n = stream.read(&mut buf).unwrap_or(0);
                let request = String::from_utf8_lossy(&buf[..n]).to_string();
                let path = request.split_whitespace().nth(1).unwrap_or("");
                let response = match path {
                    "/hello?x=1" => "HTTP/1.1 200 OK\r\nContent-Length: 11\r\nConnection: close\r\n\r\nhello world".to_string(),
                    "/moved" => "HTTP/1.1 302 Found\r\nLocation: /hello?x=1\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_string(),
                    _ => "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_string(),
                };
                let _ = stream.write_all(response.as_bytes());
            }
        });
        base
    }

    #[test]
    fn gets_follows_redirects_and_reports_failures() {
        let base = serve();
        assert_eq!(
            get(&format!("{base}/hello?x=1"), 1024).unwrap(),
            b"hello world"
        );
        assert_eq!(get(&format!("{base}/moved"), 1024).unwrap(), b"hello world");
        assert!(
            get(&format!("{base}/nope"), 1024)
                .unwrap_err()
                .contains("answered 404")
        );
        assert!(
            get(&format!("{base}/hello?x=1"), 5)
                .unwrap_err()
                .contains("larger than")
        );
        assert!(
            get("not a url", 10)
                .unwrap_err()
                .contains("not a usable address")
        );
        // Nothing listens here.
        assert!(
            get("http://127.0.0.1:1/x", 10)
                .unwrap_err()
                .contains("could not reach")
        );
    }
}
