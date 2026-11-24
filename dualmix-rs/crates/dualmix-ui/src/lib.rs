//! Native Win32/GDI+ OSD, notification tray icon, Fluent 2 WebView2 UI, and IPC helpers.

#[cfg(windows)]
pub mod dialogs;
#[cfg(windows)]
pub mod osd;
#[cfg(windows)]
pub mod tray;
#[cfg(windows)]
pub mod webwin;

pub const INSTANCE_MUTEX: &str = "Local\\DualMix.SingleInstance.7f3c2a";
pub const SHOW_EVENT: &str = "Local\\DualMix.ShowWindow.7f3c2a";
pub const EXIT_EVENT: &str = "Local\\DualMix.Exit.7f3c2a";

#[cfg(windows)]
fn with_ipc_sa<R>(f: impl FnOnce(Option<*const windows::Win32::Security::SECURITY_ATTRIBUTES>) -> R) -> R {
    use std::ffi::c_void;
    use windows::Win32::Foundation::{CloseHandle, HANDLE, HLOCAL, LocalFree};
    use windows::Win32::Security::Authorization::{
        ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
    };
    use windows::Win32::Security::{
        GetTokenInformation, PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER, TokenUser,
    };
    use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
    use windows::core::{HSTRING, PCWSTR, PWSTR};

    unsafe {
        let mut sd = PSECURITY_DESCRIPTOR::default();
        let mut tok = HANDLE::default();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut tok).is_ok() {
            let mut needed = 0u32;
            let _ = GetTokenInformation(tok, TokenUser, None, 0, &mut needed);
            if needed > 0 {
                let mut buf = vec![0u8; needed as usize];
                if GetTokenInformation(tok, TokenUser, Some(buf.as_mut_ptr() as *mut c_void), needed, &mut needed).is_ok() {
                    let tu = &*(buf.as_ptr() as *const TOKEN_USER);
                    let mut sid_pw = PWSTR::null();
                    if ConvertSidToStringSidW(tu.User.Sid, &mut sid_pw).is_ok() && !sid_pw.is_null() {
                        if let Ok(sid_str) = sid_pw.to_string() {
                            // Allow same-user Medium/Low processes to open/signal IPC objects when DualMix runs elevated.
                            let sddl = HSTRING::from(format!("D:(A;;GA;;;SY)(A;;GA;;;BA)(A;;GA;;;{sid_str})S:(ML;;NW;;;LW)"));
                            let _ = ConvertStringSecurityDescriptorToSecurityDescriptorW(
                                PCWSTR(sddl.as_ptr()),
                                SDDL_REVISION_1,
                                &mut sd,
                                None,
                            );
                        }
                        let _ = LocalFree(HLOCAL(sid_pw.0 as *mut c_void));
                    }
                }
            }
            let _ = CloseHandle(tok);
        }
        let res = if !sd.0.is_null() {
            let sa = SECURITY_ATTRIBUTES {
                nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
                lpSecurityDescriptor: sd.0,
                bInheritHandle: false.into(),
            };
            f(Some(&sa as *const _))
        } else {
            f(None)
        };
        if !sd.0.is_null() {
            let _ = LocalFree(HLOCAL(sd.0));
        }
        res
    }
}

#[cfg(windows)]
pub fn create_shared_mutex(name: &str, initial_owner: bool) -> windows::core::Result<windows::Win32::Foundation::HANDLE> {
    use windows::Win32::System::Threading::CreateMutexW;
    use windows::core::HSTRING;

    let hname = HSTRING::from(name);
    with_ipc_sa(|sa| unsafe { CreateMutexW(sa, initial_owner, &hname) })
}

#[cfg(windows)]
pub fn create_shared_event(name: &str) -> windows::core::Result<windows::Win32::Foundation::HANDLE> {
    use windows::Win32::System::Threading::CreateEventW;
    use windows::core::HSTRING;

    let hname = HSTRING::from(name);
    with_ipc_sa(|sa| unsafe { CreateEventW(sa, false, false, &hname) })
}

#[cfg(windows)]
pub fn signal_exit_existing() -> bool {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{EVENT_MODIFY_STATE, OpenEventW, SetEvent};
    use windows::core::HSTRING;

    let name = HSTRING::from(EXIT_EVENT);
    unsafe {
        if let Ok(h) = OpenEventW(EVENT_MODIFY_STATE, false, &name) {
            let _ = SetEvent(h);
            let _ = CloseHandle(h);
            return true;
        }
    }
    false
}

#[cfg(not(windows))]
pub fn signal_exit_existing() -> bool {
    false
}

#[cfg(windows)]
pub fn signal_show_existing() -> bool {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{EVENT_MODIFY_STATE, OpenEventW, SetEvent};
    use windows::core::HSTRING;

    let name = HSTRING::from(SHOW_EVENT);
    unsafe {
        if let Ok(h) = OpenEventW(EVENT_MODIFY_STATE, false, &name) {
            let _ = SetEvent(h);
            let _ = CloseHandle(h);
            return true;
        }
    }
    false
}

#[cfg(not(windows))]
pub fn signal_show_existing() -> bool {
    false
}

#[cfg(windows)]
pub fn is_app_running() -> bool {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{OpenMutexW, SYNCHRONIZATION_ACCESS_RIGHTS};
    use windows::core::HSTRING;

    let name = HSTRING::from(INSTANCE_MUTEX);
    unsafe {
        if let Ok(h) = OpenMutexW(SYNCHRONIZATION_ACCESS_RIGHTS(0x0010_0000), false, &name) {
            let _ = CloseHandle(h);
            return true;
        }
    }
    false
}

#[cfg(not(windows))]
pub fn is_app_running() -> bool {
    false
}
