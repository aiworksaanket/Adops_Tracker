//! Current-user DPAPI storage for the service account key.
//!
//! `CryptProtectData` is called with `CRYPTPROTECT_UI_FORBIDDEN` and without
//! `CRYPTPROTECT_LOCAL_MACHINE`, so another Windows account on this PC cannot
//! decrypt the blob. The blob is written to a file under `%APPDATA%\AdOpsTracker\`.

#![allow(unsafe_code)]

use std::ptr;

use windows::Win32::Foundation::{LocalFree, HLOCAL};
use windows::Win32::Security::Cryptography::{
    CryptProtectData, CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
};
use zeroize::Zeroize;

use crate::auth::file_store::BlobCipher;
use crate::error::Error;

/// Win32 `CRYPTPROTECT_LOCAL_MACHINE`. Must not be set.
const CRYPTPROTECT_LOCAL_MACHINE: u32 = 0x4;
const DPAPI_FLAGS: u32 = CRYPTPROTECT_UI_FORBIDDEN;

const _: () = assert!(DPAPI_FLAGS & CRYPTPROTECT_LOCAL_MACHINE == 0);

#[derive(Debug, Default)]
pub struct DpapiCipher;

impl BlobCipher for DpapiCipher {
    fn protect(&self, plaintext: &[u8]) -> Result<Vec<u8>, Error> {
        protect(plaintext).map_err(|err| Error::SecretStore {
            code: Some(err.code),
        })
    }

    fn unprotect(&self, blob: &[u8]) -> Result<Vec<u8>, Error> {
        unprotect(blob).map_err(|_| Error::KeyUnavailable)
    }
}

struct DpapiError {
    code: i32,
}

fn protect(plaintext: &[u8]) -> Result<Vec<u8>, DpapiError> {
    let mut input = blob_from(plaintext)?;
    let mut output = CRYPT_INTEGER_BLOB::default();
    let result = unsafe {
        CryptProtectData(
            &input,
            windows::core::PCWSTR::null(),
            None,
            None,
            None,
            DPAPI_FLAGS,
            &mut output,
        )
    };
    let _ = &mut input;
    result.map_err(map_windows)?;
    copy_and_free(&output, false)
}

fn unprotect(blob: &[u8]) -> Result<Vec<u8>, DpapiError> {
    let mut input = blob_from(blob)?;
    let mut output = CRYPT_INTEGER_BLOB::default();
    let result =
        unsafe { CryptUnprotectData(&input, None, None, None, None, DPAPI_FLAGS, &mut output) };
    let _ = &mut input;
    result.map_err(map_windows)?;
    copy_and_free(&output, true)
}

fn blob_from(bytes: &[u8]) -> Result<CRYPT_INTEGER_BLOB, DpapiError> {
    let len = u32::try_from(bytes.len()).map_err(|_| DpapiError { code: -1 })?;
    Ok(CRYPT_INTEGER_BLOB {
        cbData: len,
        pbData: bytes.as_ptr() as *mut u8,
    })
}

fn copy_and_free(blob: &CRYPT_INTEGER_BLOB, zero_source: bool) -> Result<Vec<u8>, DpapiError> {
    if blob.pbData.is_null() || blob.cbData == 0 {
        return Err(DpapiError { code: -1 });
    }
    let len = blob.cbData as usize;
    let mut bytes = unsafe { std::slice::from_raw_parts(blob.pbData, len) }.to_vec();
    if zero_source {
        unsafe { ptr::write_bytes(blob.pbData, 0, len) };
    }
    let freed = unsafe { LocalFree(Some(HLOCAL(blob.pbData.cast()))) };
    if !freed.is_invalid() {
        bytes.zeroize();
        return Err(DpapiError { code: -1 });
    }
    Ok(bytes)
}

fn map_windows(err: windows::core::Error) -> DpapiError {
    DpapiError { code: err.code().0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_is_not_plaintext() {
        let cipher = DpapiCipher;
        let plain = b"service-account-key-roundtrip-not-for-logging";
        let blob = cipher.protect(plain).expect("protect");
        assert_ne!(blob.as_slice(), plain.as_slice());
        let back = cipher.unprotect(&blob).expect("unprotect");
        assert_eq!(back, plain);
    }
}
