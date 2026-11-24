//! Windows integration helpers: Task Scheduler elevated autostart and Windows Communications ducking preference.

use std::ffi::c_void;
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::Command;

use dualmix_core::log;
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::Security::{GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation};
use windows::Win32::System::Registry::{
    HKEY_CURRENT_USER, KEY_SET_VALUE, KEY_WRITE, REG_DWORD, REG_OPTION_NON_VOLATILE,
    RRF_RT_REG_DWORD, RegCloseKey, RegCreateKeyExW, RegDeleteValueW, RegGetValueW, RegOpenKeyExW,
    RegSetValueExW,
};
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
use windows::core::w;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const TASK_NAME: &str = "DualMix";
const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const DUCKING_KEY: &str = r"Software\Microsoft\Multimedia\Audio";
const DUCKING_VAL: &str = "UserDuckingPreference";

/// True when the current process runs with an elevated (Administrator) token.
pub fn is_elevated() -> bool {
    unsafe {
        let mut tok = HANDLE::default();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut tok).is_err() {
            return false;
        }
        let mut elev = TOKEN_ELEVATION::default();
        let mut len = 0u32;
        let ok = GetTokenInformation(
            tok,
            TokenElevation,
            Some(&mut elev as *mut _ as *mut c_void),
            std::mem::size_of::<TOKEN_ELEVATION>() as u32,
            &mut len,
        )
        .is_ok();
        let _ = CloseHandle(tok);
        ok && elev.TokenIsElevated != 0
    }
}

fn query_task_xml() -> Option<String> {
    let out = Command::new("schtasks.exe")
        .args(["/Query", "/TN", TASK_NAME, "/XML"])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .ok()?;
    if out.status.success() {
        Some(String::from_utf8_lossy(&out.stdout).into_owned())
    } else {
        None
    }
}

pub fn task_is_highest() -> bool {
    query_task_xml().is_some_and(|xml| {
        xml.contains("<RunLevel>HighestAvailable</RunLevel>") && !xml.contains("<Enabled>false</Enabled>")
    })
}

pub fn launch_via_task() -> bool {
    run_schtasks(&["/Run", "/TN", TASK_NAME]).is_ok()
}

#[allow(dead_code)]
pub fn autostart_is_enabled() -> bool {
    // Check Scheduled Task first
    if run_schtasks(&["/Query", "/TN", TASK_NAME]).is_ok() {
        return true;
    }
    false
}

/// True when the scheduled task exists, is enabled, and points to the current executable with `--supervise --tray`
/// (and has `HighestAvailable` whenever we are currently elevated).
pub fn autostart_is_current() -> bool {
    let Ok(exe) = std::env::current_exe() else {
        return false;
    };
    let Some(xml) = query_task_xml() else {
        return false;
    };
    let exe_str = exe.to_string_lossy();
    let exe_esc = escape_xml(&exe_str);
    let has_exe = xml.to_ascii_lowercase().contains(&exe_str.to_ascii_lowercase())
        || xml.to_ascii_lowercase().contains(&exe_esc.to_ascii_lowercase());
    let has_args = xml.contains("--supervise --tray");
    let disabled = xml.contains("<Enabled>false</Enabled>");
    let highest_ok = !is_elevated() || xml.contains("<RunLevel>HighestAvailable</RunLevel>");
    has_exe && has_args && !disabled && highest_ok
}

pub fn autostart_set(enabled: bool) {
    remove_legacy_run_key();
    if enabled {
        let Ok(exe) = std::env::current_exe() else { return };
        let elevated = is_elevated();
        // Never downgrade an existing HighestAvailable task to LeastPrivilege from a non-elevated run.
        if !elevated && task_is_highest() && autostart_is_current() {
            return;
        }
        let Some(user) = current_user_id() else { return };
        let xml = build_task_xml(&user, &exe, elevated);
        let tmp = std::env::temp_dir().join(format!("dualmix-task-{}.xml", std::process::id()));
        if std::fs::write(&tmp, encode_utf16_le_bom(&xml)).is_err() {
            return;
        }
        let xml_path = tmp.to_string_lossy().to_string();
        let res = run_schtasks(&["/Create", "/TN", TASK_NAME, "/XML", &xml_path, "/F"]);
        let _ = std::fs::remove_file(&tmp);
        if let Err(e) = res {
            log::warn(format!("Failed to register autostart task: {e}"));
        } else {
            log::info(format!("Autostart scheduled task registered (highest={elevated})"));
        }
    } else {
        let _ = run_schtasks(&["/Delete", "/TN", TASK_NAME, "/F"]);
    }
}

fn current_user_id() -> Option<String> {
    let domain = std::env::var("USERDOMAIN").ok();
    let user = std::env::var("USERNAME").ok()?;
    Some(match domain {
        Some(d) if !d.is_empty() => format!("{d}\\{user}"),
        _ => user,
    })
}

fn escape_xml(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

fn encode_utf16_le_bom(s: &str) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(2 + s.len() * 2);
    bytes.push(0xFF);
    bytes.push(0xFE);
    for u in s.encode_utf16() {
        bytes.extend_from_slice(&u.to_le_bytes());
    }
    bytes
}

fn build_task_xml(user: &str, exe: &Path, highest: bool) -> String {
    let exe_esc = escape_xml(&exe.to_string_lossy());
    let work_esc = escape_xml(&exe.parent().unwrap_or(Path::new(".")).to_string_lossy());
    let user_esc = escape_xml(user);
    let run_level = if highest { "HighestAvailable" } else { "LeastPrivilege" };
    // Use --supervise --tray so the audio engine starts minimized and self-restarts on unexpected crash.
    format!(
        r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <Principals>
    <Principal id="Author">
      <UserId>{user_esc}</UserId>
      <LogonType>InteractiveToken</LogonType>
      <RunLevel>{run_level}</RunLevel>
    </Principal>
  </Principals>
  <Triggers>
    <LogonTrigger>
      <Enabled>true</Enabled>
      <UserId>{user_esc}</UserId>
    </LogonTrigger>
  </Triggers>
  <Settings>
    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
    <AllowHardTerminate>false</AllowHardTerminate>
    <StartWhenAvailable>true</StartWhenAvailable>
    <RunOnlyIfNetworkAvailable>false</RunOnlyIfNetworkAvailable>
    <AllowStartOnDemand>true</AllowStartOnDemand>
    <Enabled>true</Enabled>
    <ExecutionTimeLimit>PT0S</ExecutionTimeLimit>
    <Priority>4</Priority>
  </Settings>
  <Actions Context="Author">
    <Exec>
      <Command>{exe_esc}</Command>
      <Arguments>--supervise --tray</Arguments>
      <WorkingDirectory>{work_esc}</WorkingDirectory>
    </Exec>
  </Actions>
</Task>"#
    )
}

fn run_schtasks(args: &[&str]) -> Result<(), String> {
    let out = Command::new("schtasks.exe")
        .args(args)
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|e| e.to_string())?;
    if out.status.success() {
        Ok(())
    } else {
        let stderr = String::from_utf8_lossy(&out.stderr);
        let stdout = String::from_utf8_lossy(&out.stdout);
        Err(format!("{}{}", stdout.trim(), stderr.trim()))
    }
}

fn remove_legacy_run_key() {
    unsafe {
        let mut hkey = Default::default();
        if RegOpenKeyExW(
            HKEY_CURRENT_USER,
            w!(r"Software\Microsoft\Windows\CurrentVersion\Run"),
            0,
            KEY_SET_VALUE,
            &mut hkey,
        )
        .is_ok()
        {
            let _ = RegDeleteValueW(hkey, w!("DualMix"));
            let _ = RegCloseKey(hkey);
        }
    }
    let _ = RUN_KEY;
}

/// Reads Windows "Communications -> Do nothing" ducking setting (`3` = Do nothing).
pub fn is_ducking_disabled() -> bool {
    let mut val = 0u32;
    let mut size = std::mem::size_of::<u32>() as u32;
    let ok = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!(r"Software\Microsoft\Multimedia\Audio"),
            w!("UserDuckingPreference"),
            RRF_RT_REG_DWORD,
            None,
            Some(&mut val as *mut u32 as *mut _),
            Some(&mut size),
        )
    };
    ok.is_ok() && val == 3
}

/// Sets Windows Communications ducking preference (`3` = Do nothing, `0` = Mute all other sounds / default 80% = `1`).
pub fn set_ducking_disabled(disabled: bool) {
    let val: u32 = if disabled { 3 } else { 1 };
    let mut hkey = Default::default();
    let mut disp = Default::default();
    unsafe {
        if RegCreateKeyExW(
            HKEY_CURRENT_USER,
            w!(r"Software\Microsoft\Multimedia\Audio"),
            0,
            None,
            REG_OPTION_NON_VOLATILE,
            KEY_WRITE,
            None,
            &mut hkey,
            Some(&mut disp),
        )
        .is_ok()
        {
            let bytes = val.to_le_bytes();
            let _ = RegSetValueExW(hkey, w!("UserDuckingPreference"), 0, REG_DWORD, Some(&bytes));
            let _ = RegCloseKey(hkey);
        }
    }
    let _ = (DUCKING_KEY, DUCKING_VAL);
}
