//! WinHTTP transport for update checks and downloads.
//!
//! This is the only module in `wxp-update` that uses `unsafe`: it wraps
//! WinHTTP session/connect/request handles in RAII guards, configures
//! timeouts and redirect policy, checks HTTP status codes, and enforces body or
//! file size limits while streaming.

use std::ffi::c_void;
use std::io::Write;
use std::mem::size_of;
use std::ptr;

use anyhow::{Context, Result, anyhow, bail};
use windows::Win32::Foundation::GetLastError;
use windows::Win32::Networking::WinHttp::{
    WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_FLAG_SECURE, WINHTTP_OPEN_REQUEST_FLAGS,
    WINHTTP_OPTION_REDIRECT_POLICY, WINHTTP_OPTION_REDIRECT_POLICY_DISALLOW_HTTPS_TO_HTTP,
    WINHTTP_QUERY_CONTENT_LENGTH, WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_STATUS_CODE,
    WinHttpCloseHandle, WinHttpConnect, WinHttpOpen, WinHttpOpenRequest, WinHttpQueryDataAvailable,
    WinHttpQueryHeaders, WinHttpReadData, WinHttpReceiveResponse, WinHttpSendRequest,
    WinHttpSetOption, WinHttpSetTimeouts,
};
use windows::core::PCWSTR;

use crate::url::Url;

/// Resolve, connect and send timeout (milliseconds).
const RESOLVE_CONNECT_SEND_TIMEOUT_MS: i32 = 10_000;
/// Receive timeout (milliseconds).
const RECEIVE_TIMEOUT_MS: i32 = 30_000;
const READ_BUFFER_BYTES: usize = 32 * 1024;

/// Owns a WinHTTP handle and closes it on drop.
struct Handle {
    raw: *mut c_void,
}

impl Handle {
    fn new(raw: *mut c_void, operation: &str) -> Result<Self> {
        if raw.is_null() {
            // SAFETY: GetLastError has no preconditions and reports the
            // WinHTTP call failure that just happened on this thread.
            let code = unsafe { GetLastError() }.0;
            bail!("{operation} failed (Win32 error {code})");
        }
        Ok(Self { raw })
    }

    fn raw(&self) -> *mut c_void {
        self.raw
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: `self.raw` is a live WinHTTP handle created by
        // WinHttpOpen/WinHttpConnect/WinHttpOpenRequest and owned exclusively
        // by this guard; it is closed exactly once here.
        unsafe {
            let _ = WinHttpCloseHandle(self.raw);
        }
    }
}

/// An open HTTP response whose handles stay alive for the duration of reading.
///
/// Fields are declared in closing order: request, connection, session.
struct Response {
    request: Handle,
    _connect: Handle,
    _session: Handle,
    content_length: Option<u64>,
}

impl Response {
    fn open(url: &Url) -> Result<Self> {
        let agent = wide(&format!("WinExplorerPlus/{}", env!("CARGO_PKG_VERSION")));
        // SAFETY: `agent` is a NUL-terminated UTF-16 string that outlives the
        // call; null proxy pointers select the system automatic proxy.
        let session = Handle::new(
            unsafe {
                WinHttpOpen(
                    PCWSTR(agent.as_ptr()),
                    WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
                    PCWSTR::null(),
                    PCWSTR::null(),
                    0,
                )
            },
            "WinHttpOpen",
        )?;
        // SAFETY: `session` is a live handle returned by WinHttpOpen.
        unsafe {
            WinHttpSetTimeouts(
                session.raw(),
                RESOLVE_CONNECT_SEND_TIMEOUT_MS,
                RESOLVE_CONNECT_SEND_TIMEOUT_MS,
                RESOLVE_CONNECT_SEND_TIMEOUT_MS,
                RECEIVE_TIMEOUT_MS,
            )
        }
        .with_context(|| format!("configure WinHTTP timeouts for {url}"))?;

        let redirect_policy = WINHTTP_OPTION_REDIRECT_POLICY_DISALLOW_HTTPS_TO_HTTP.to_ne_bytes();
        // SAFETY: `session` is a live session handle; `redirect_policy` is a
        // 4-byte buffer that outlives the call.
        unsafe {
            WinHttpSetOption(
                Some(session.raw().cast_const()),
                WINHTTP_OPTION_REDIRECT_POLICY,
                Some(&redirect_policy),
            )
        }
        .with_context(|| format!("configure WinHTTP redirect policy for {url}"))?;

        let host = wide(url.host());
        // SAFETY: `session` is live and `host` is NUL-terminated; the returned
        // connection handle is wrapped immediately.
        let connect = Handle::new(
            unsafe { WinHttpConnect(session.raw(), PCWSTR(host.as_ptr()), url.port(), 0) },
            "WinHttpConnect",
        )?;

        let verb = wide("GET");
        let path = wide(url.path());
        let flags = if url.is_secure() {
            WINHTTP_FLAG_SECURE
        } else {
            WINHTTP_OPEN_REQUEST_FLAGS(0)
        };
        // SAFETY: `connect` is live; verb/path are NUL-terminated and the
        // nullable referrer/accept-types arguments are null as documented.
        let request = Handle::new(
            unsafe {
                WinHttpOpenRequest(
                    connect.raw(),
                    PCWSTR(verb.as_ptr()),
                    PCWSTR(path.as_ptr()),
                    PCWSTR::null(),
                    PCWSTR::null(),
                    ptr::null(),
                    flags,
                )
            },
            "WinHttpOpenRequest",
        )?;

        // SAFETY: `request` is live; GET has no optional headers or body.
        unsafe { WinHttpSendRequest(request.raw(), None, None, 0, 0, 0) }
            .with_context(|| format!("send GET request to {url}"))?;
        // SAFETY: `request` is live and reserved must be null.
        unsafe { WinHttpReceiveResponse(request.raw(), ptr::null_mut()) }
            .with_context(|| format!("receive response from {url}"))?;

        let status =
            query_status(request.raw()).with_context(|| format!("read HTTP status from {url}"))?;
        if status != 200 {
            bail!("GET {url} returned HTTP status {status}");
        }
        let content_length = query_content_length(request.raw());
        Ok(Self {
            request,
            _connect: connect,
            _session: session,
            content_length,
        })
    }

    fn read_chunk(&mut self, buffer: &mut [u8]) -> Result<usize> {
        let mut available: u32 = 0;
        // SAFETY: `self.request` is a live request handle and `available` is a
        // valid writable u32.
        unsafe { WinHttpQueryDataAvailable(self.request.raw(), &mut available) }
            .context("query available response data")?;
        if available == 0 {
            return Ok(0);
        }
        let want = buffer.len().min(available as usize).min(u32::MAX as usize);
        if want == 0 {
            return Ok(0);
        }
        let mut read: u32 = 0;
        // SAFETY: `self.request` is live; `buffer` is valid for at least `want`
        // bytes and `read` is a valid writable u32.
        unsafe {
            WinHttpReadData(
                self.request.raw(),
                buffer.as_mut_ptr().cast::<c_void>(),
                want as u32,
                &mut read,
            )
        }
        .context("read response data")?;
        Ok(read as usize)
    }
}

/// Downloads `url` into memory, rejecting bodies larger than `max_bytes`.
pub(crate) fn fetch_bytes(url: &Url, max_bytes: usize) -> Result<Vec<u8>> {
    let mut response = Response::open(url)?;
    if let Some(length) = response.content_length
        && length > max_bytes as u64
    {
        bail!("response from {url} is too large ({length} bytes, limit {max_bytes})");
    }
    let mut body = Vec::new();
    let mut buffer = [0_u8; READ_BUFFER_BYTES];
    loop {
        let read = response.read_chunk(&mut buffer)?;
        if read == 0 {
            break;
        }
        let new_len = body
            .len()
            .checked_add(read)
            .ok_or_else(|| anyhow!("response from {url} is too large"))?;
        if new_len > max_bytes {
            bail!("response from {url} exceeds the {max_bytes}-byte limit");
        }
        body.extend_from_slice(&buffer[..read]);
    }
    Ok(body)
}

/// Streams `url` into `writer`, invoking `on_chunk` for every received chunk,
/// and rejects downloads larger than `max_bytes`.
pub(crate) fn fetch_to_writer<W: Write, F: FnMut(&[u8])>(
    url: &Url,
    writer: &mut W,
    max_bytes: u64,
    mut on_chunk: F,
) -> Result<u64> {
    let mut response = Response::open(url)?;
    if let Some(length) = response.content_length
        && length > max_bytes
    {
        bail!("download from {url} is too large ({length} bytes, limit {max_bytes})");
    }
    let mut total: u64 = 0;
    let mut buffer = [0_u8; READ_BUFFER_BYTES];
    loop {
        let read = response.read_chunk(&mut buffer)?;
        if read == 0 {
            break;
        }
        total = total
            .checked_add(read as u64)
            .ok_or_else(|| anyhow!("download from {url} is too large"))?;
        if total > max_bytes {
            bail!("download from {url} exceeds the {max_bytes}-byte limit");
        }
        writer
            .write_all(&buffer[..read])
            .with_context(|| format!("write downloaded data from {url}"))?;
        on_chunk(&buffer[..read]);
    }
    Ok(total)
}

fn query_status(request: *mut c_void) -> Result<u32> {
    let mut status: u32 = 0;
    let mut length = size_of::<u32>() as u32;
    // SAFETY: `request` is live; `status` is a writable u32 for `length`
    // bytes and the header index pointer is null as required for a single
    // value query.
    unsafe {
        WinHttpQueryHeaders(
            request,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            PCWSTR::null(),
            Some((&mut status as *mut u32).cast::<c_void>()),
            &mut length,
            ptr::null_mut(),
        )
    }
    .context("query HTTP status code")?;
    Ok(status)
}

fn query_content_length(request: *mut c_void) -> Option<u64> {
    let mut length: u32 = 0;
    let mut buffer_length = size_of::<u32>() as u32;
    // SAFETY: `request` is live; `length` is a writable u32 for
    // `buffer_length` bytes and the header index pointer is null.
    let result = unsafe {
        WinHttpQueryHeaders(
            request,
            WINHTTP_QUERY_CONTENT_LENGTH | WINHTTP_QUERY_FLAG_NUMBER,
            PCWSTR::null(),
            Some((&mut length as *mut u32).cast::<c_void>()),
            &mut buffer_length,
            ptr::null_mut(),
        )
    };
    result.ok().map(|()| u64::from(length))
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}
