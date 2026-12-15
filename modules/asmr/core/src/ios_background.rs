//! Narrow interface to the Foundation download coordinator on iOS.
//!
//! URLs and tokens cross this boundary once, while a download is scheduled.
//! Snapshots returned to the UI contain only non-secret transfer metadata.

#[cfg(target_os = "ios")]
mod native {
    use super::TransferSnapshot;
    use std::ffi::{CStr, CString, c_char, c_int};

    unsafe extern "C" {
        fn asmr_bg_init();
        fn asmr_bg_start(
            transfer: *const c_char,
            job: *const c_char,
            url: *const c_char,
            agent: *const c_char,
            expected: u64,
            allow_cellular: c_int,
            error: *mut c_char,
            error_length: usize,
        ) -> c_int;
        fn asmr_bg_snapshot() -> *mut c_char;
        fn asmr_bg_remove(transfer: *const c_char) -> c_int;
        fn asmr_bg_free(text: *mut c_char);
        fn asmr_bg_set_callback(callback: Option<unsafe extern "C" fn()>);
        fn asmr_bg_keychain_set(
            job: *const c_char,
            value: *const c_char,
            error: *mut c_char,
            error_length: usize,
        ) -> c_int;
        fn asmr_bg_keychain_get(job: *const c_char) -> *mut c_char;
        fn asmr_bg_keychain_remove(job: *const c_char);
        fn asmr_bg_begin_processing() -> u64;
        fn asmr_bg_end_processing(identifier: u64);
    }

    fn text(value: &str) -> CString {
        CString::new(value.replace('\0', "")).unwrap_or_else(|_| CString::new("").unwrap())
    }

    fn take_string(pointer: *mut c_char) -> String {
        if pointer.is_null() {
            return String::new();
        }
        let value = unsafe { CStr::from_ptr(pointer) }
            .to_string_lossy()
            .into_owned();
        unsafe { asmr_bg_free(pointer) };
        value
    }

    pub fn initialize() {
        unsafe { asmr_bg_init() };
    }

    pub fn set_callback(callback: Option<unsafe extern "C" fn()>) {
        unsafe { asmr_bg_set_callback(callback) };
    }

    pub fn start(
        transfer: &str,
        job: &str,
        url: &str,
        user_agent: &str,
        expected: u64,
        allow_cellular: bool,
    ) -> Result<(), String> {
        let (transfer, job, url, agent) = (text(transfer), text(job), text(url), text(user_agent));
        let mut error = [0 as c_char; 1024];
        let result = unsafe {
            asmr_bg_start(
                transfer.as_ptr(),
                job.as_ptr(),
                url.as_ptr(),
                agent.as_ptr(),
                expected,
                if allow_cellular { 1 } else { 0 },
                error.as_mut_ptr(),
                error.len(),
            )
        };
        if result == 0 {
            Ok(())
        } else {
            let message = unsafe { CStr::from_ptr(error.as_ptr()) }
                .to_string_lossy()
                .into_owned();
            Err(if message.is_empty() {
                "无法开始后台下载".into()
            } else {
                message
            })
        }
    }

    pub fn snapshot() -> Vec<TransferSnapshot> {
        let raw = take_string(unsafe { asmr_bg_snapshot() });
        serde_json::from_str(&raw).unwrap_or_else(|_| Vec::new())
    }

    pub fn remove(transfer: &str) -> bool {
        let transfer = text(transfer);
        unsafe { asmr_bg_remove(transfer.as_ptr()) == 0 }
    }

    pub fn credential_set(job: &str, value: &str) -> Result<(), String> {
        let (job, value) = (text(job), text(value));
        let mut error = [0 as c_char; 512];
        let result = unsafe {
            asmr_bg_keychain_set(
                job.as_ptr(),
                value.as_ptr(),
                error.as_mut_ptr(),
                error.len(),
            )
        };
        if result == 0 {
            Ok(())
        } else {
            Err(unsafe { CStr::from_ptr(error.as_ptr()) }
                .to_string_lossy()
                .into_owned())
        }
    }

    pub fn credential_get(job: &str) -> String {
        let job = text(job);
        take_string(unsafe { asmr_bg_keychain_get(job.as_ptr()) })
    }

    pub fn credential_remove(job: &str) {
        let job = text(job);
        unsafe { asmr_bg_keychain_remove(job.as_ptr()) };
    }

    pub fn begin_processing() -> u64 {
        unsafe { asmr_bg_begin_processing() }
    }

    pub fn end_processing(identifier: u64) {
        unsafe { asmr_bg_end_processing(identifier) };
    }
}

#[cfg(not(target_os = "ios"))]
mod native {
    use super::TransferSnapshot;

    pub fn set_callback(_: Option<unsafe extern "C" fn()>) {}
    pub fn start(
        _transfer: &str,
        _job: &str,
        _url: &str,
        _user_agent: &str,
        _expected: u64,
        _allow_cellular: bool,
    ) -> Result<(), String> {
        Err("系统后台下载只支持 iOS".into())
    }
    pub fn snapshot() -> Vec<TransferSnapshot> {
        Vec::new()
    }
    pub fn remove(_: &str) -> bool {
        false
    }
    pub fn credential_set(_: &str, _: &str) -> Result<(), String> {
        Ok(())
    }
    pub fn credential_get(_: &str) -> String {
        String::new()
    }
    pub fn credential_remove(_: &str) {}
    pub fn begin_processing() -> u64 {
        0
    }
    pub fn end_processing(_: u64) {}
}

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct TransferSnapshot {
    #[serde(default)]
    pub transfer: String,
    #[serde(default)]
    pub job: String,
    #[serde(default)]
    pub phase: String,
    #[serde(default)]
    pub bytes: u64,
    #[serde(default)]
    pub expected: u64,
    #[serde(default)]
    pub total: u64,
    #[serde(default)]
    pub allow_cellular: bool,
    #[serde(default)]
    pub message: String,
    #[serde(default)]
    pub error_kind: String,
}

#[cfg(target_os = "ios")]
pub fn initialize() {
    native::initialize()
}

pub fn set_callback(callback: Option<unsafe extern "C" fn()>) {
    native::set_callback(callback)
}

pub fn start(
    transfer: &str,
    job: &str,
    url: &str,
    user_agent: &str,
    expected: u64,
    allow_cellular: bool,
) -> Result<(), String> {
    native::start(transfer, job, url, user_agent, expected, allow_cellular)
}

pub fn snapshot() -> Vec<TransferSnapshot> {
    native::snapshot()
}

pub fn remove(transfer: &str) -> bool {
    native::remove(transfer)
}

pub fn credential_set(job: &str, value: &str) -> Result<(), String> {
    native::credential_set(job, value)
}

pub fn credential_get(job: &str) -> String {
    native::credential_get(job)
}

pub fn credential_remove(job: &str) {
    native::credential_remove(job)
}

pub fn begin_processing() -> u64 {
    native::begin_processing()
}

pub fn end_processing(identifier: u64) {
    native::end_processing(identifier)
}
