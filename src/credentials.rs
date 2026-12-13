pub use platform::{load, store};

#[cfg(windows)]
mod platform {
    use std::{io, ptr};
    use windows_sys::Win32::{Foundation::ERROR_NOT_FOUND, Security::Credentials::*};

    fn target(account: &str) -> Vec<u16> {
        format!("VirtualDiary/AI/{account}\0")
            .encode_utf16()
            .collect()
    }

    fn error() -> io::Error {
        io::Error::last_os_error()
    }

    pub fn load(account: &str) -> Result<String, String> {
        let mut credential = ptr::null_mut();
        if unsafe {
            CredReadW(
                target(account).as_ptr(),
                CRED_TYPE_GENERIC,
                0,
                &mut credential,
            )
        } == 0
        {
            let err = error();
            return if err.raw_os_error() == Some(ERROR_NOT_FOUND as i32) {
                Ok(String::new())
            } else {
                Err(err.to_string())
            };
        }
        unsafe {
            let result = if (*credential).CredentialBlobSize == 0 {
                Ok(String::new())
            } else {
                let bytes = std::slice::from_raw_parts(
                    (*credential).CredentialBlob,
                    (*credential).CredentialBlobSize as usize,
                );
                std::str::from_utf8(bytes)
                    .map(str::to_owned)
                    .map_err(|_| "凭据格式无效".to_owned())
            };
            CredFree(credential.cast());
            result
        }
    }

    pub fn store(account: &str, key: &str) -> Result<(), String> {
        let mut name = target(account);
        if key.is_empty() {
            if unsafe { CredDeleteW(name.as_ptr(), CRED_TYPE_GENERIC, 0) } == 0 {
                let err = error();
                if err.raw_os_error() != Some(ERROR_NOT_FOUND as i32) {
                    return Err(err.to_string());
                }
            }
            return Ok(());
        }
        let item = CREDENTIALW {
            Type: CRED_TYPE_GENERIC,
            TargetName: name.as_mut_ptr(),
            CredentialBlob: key.as_ptr() as *mut u8,
            CredentialBlobSize: key.len().try_into().map_err(|_| "密钥过长")?,
            Persist: CRED_PERSIST_LOCAL_MACHINE,
            ..unsafe { std::mem::zeroed() }
        };
        if unsafe { CredWriteW(&item, 0) } == 0 {
            return Err(error().to_string());
        }
        Ok(())
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use security_framework::passwords::{
        delete_generic_password, get_generic_password, set_generic_password,
    };
    const SERVICE: &str = "VirtualDiary/AI";
    const NOT_FOUND: i32 = -25300;
    pub fn load(account: &str) -> Result<String, String> {
        match get_generic_password(SERVICE, account) {
            Ok(bytes) => String::from_utf8(bytes).map_err(|_| "凭据格式无效".into()),
            Err(e) if e.code() == NOT_FOUND => Ok(String::new()),
            Err(e) => Err(e.to_string()),
        }
    }
    pub fn store(account: &str, key: &str) -> Result<(), String> {
        if key.is_empty() {
            match delete_generic_password(SERVICE, account) {
                Err(e) if e.code() == NOT_FOUND => Ok(()),
                r => r.map_err(|e| e.to_string()),
            }
        } else {
            set_generic_password(SERVICE, account, key.as_bytes()).map_err(|e| e.to_string())
        }
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
mod platform {
    pub fn load(_: &str) -> Result<String, String> {
        Ok(String::new())
    }
    pub fn store(_: &str, _: &str) -> Result<(), String> {
        Err("当前系统仅支持本次会话".into())
    }
}

#[cfg(all(test, any(windows, target_os = "macos")))]
mod tests {
    use super::*;
    #[test]
    fn system_vault_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let name = format!("test-{}", dir.path().file_name().unwrap().to_string_lossy());
        assert!(load(&name).unwrap().is_empty());
        store(&name, "dummy-one").unwrap();
        assert_eq!(load(&name).unwrap(), "dummy-one");
        store(&name, "dummy-two").unwrap();
        assert_eq!(load(&name).unwrap(), "dummy-two");
        store(&name, "").unwrap();
        assert!(load(&name).unwrap().is_empty());
    }
}
