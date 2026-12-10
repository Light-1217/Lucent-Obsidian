//! Windows-button power section: lock, sleep, restart, shut down. Restart and shut down are only
//! sent after the in-menu confirmation step. `LUCENT_POWER_DRY_RUN=1` logs the action to
//! exit.log instead of running it (end-to-end checks never power the machine off).

use std::os::windows::process::CommandExt;
use std::process::Command;

use windows::Win32::System::Power::SetSuspendState;
use windows::Win32::System::Shutdown::LockWorkStation;
use windows::Win32::System::Threading::CREATE_NO_WINDOW;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PowerAction {
    Lock,
    Sleep,
    Restart,
    Shutdown,
}

impl PowerAction {
    pub fn parse(raw: &str) -> Option<PowerAction> {
        match raw {
            "lock" => Some(PowerAction::Lock),
            "sleep" => Some(PowerAction::Sleep),
            "restart" => Some(PowerAction::Restart),
            "shutdown" => Some(PowerAction::Shutdown),
            _ => None,
        }
    }

    /// `shutdown.exe` arguments (restart / shut down only). The normal session-end path runs, so
    /// WM_QUERYENDSESSION restores the taskbar before Windows goes down.
    fn shutdown_args(self) -> Option<[&'static str; 3]> {
        match self {
            PowerAction::Restart => Some(["/r", "/t", "0"]),
            PowerAction::Shutdown => Some(["/s", "/t", "0"]),
            PowerAction::Lock | PowerAction::Sleep => None,
        }
    }
}

fn dry_run() -> bool {
    std::env::var("LUCENT_POWER_DRY_RUN").is_ok_and(|v| v == "1")
}

/// `SetSuspendState` needs the shutdown privilege, which a user's token holds but starts with switched off.
fn enable_shutdown_privilege() -> windows::core::Result<()> {
    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::Security::{AdjustTokenPrivileges, LUID_AND_ATTRIBUTES, LookupPrivilegeValueW, SE_PRIVILEGE_ENABLED, SE_SHUTDOWN_NAME, TOKEN_ADJUST_PRIVILEGES, TOKEN_PRIVILEGES};
    use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
    unsafe {
        let mut token = HANDLE::default();
        OpenProcessToken(GetCurrentProcess(), TOKEN_ADJUST_PRIVILEGES, &mut token)?;
        let mut wanted = TOKEN_PRIVILEGES { PrivilegeCount: 1, Privileges: [LUID_AND_ATTRIBUTES { Attributes: SE_PRIVILEGE_ENABLED, ..Default::default() }] };
        let done = LookupPrivilegeValueW(None, SE_SHUTDOWN_NAME, &mut wanted.Privileges[0].Luid)
            .and_then(|()| AdjustTokenPrivileges(token, false, Some(&wanted), 0, None, None));
        let _ = CloseHandle(token);
        done
    }
}

pub fn run(action: PowerAction) -> Result<(), String> {
    if dry_run() {
        super::exit_log(&format!("power action (dry run): {action:?}"));
        return Ok(());
    }
    if let Some(args) = action.shutdown_args() {
        return Command::new("shutdown.exe")
            .args(args)
            .creation_flags(CREATE_NO_WINDOW.0)
            .spawn()
            .map(|_| ())
            .map_err(|e| format!("shutdown.exe: {e}"));
    }
    unsafe {
        match action {
            PowerAction::Lock => LockWorkStation().map_err(|e| e.to_string()),
            // Sleep (not hibernate), wake events allowed.
            _ => {
                enable_shutdown_privilege().map_err(|e| format!("shutdown privilege: {e}"))?;
                if SetSuspendState(false, false, false) {
                    Ok(())
                } else {
                    Err("SetSuspendState failed".into())
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::PowerAction;

    #[test]
    fn only_known_actions_parse_and_only_restart_shutdown_use_shutdown_exe() {
        assert_eq!(PowerAction::parse("lock"), Some(PowerAction::Lock));
        assert_eq!(PowerAction::parse("sleep"), Some(PowerAction::Sleep));
        assert_eq!(PowerAction::parse("hibernate"), None);
        assert_eq!(PowerAction::parse("Shutdown"), None);
        assert_eq!(PowerAction::Restart.shutdown_args(), Some(["/r", "/t", "0"]));
        assert_eq!(PowerAction::Shutdown.shutdown_args(), Some(["/s", "/t", "0"]));
        assert_eq!(PowerAction::Lock.shutdown_args(), None);
        assert_eq!(PowerAction::Sleep.shutdown_args(), None);
    }

    #[test]
    fn sleep_can_switch_the_shutdown_privilege_on() {
        use windows::Win32::Foundation::{CloseHandle, HANDLE};
        use windows::Win32::Security::{LUID_AND_ATTRIBUTES, LookupPrivilegeValueW, PRIVILEGE_SET, PrivilegeCheck, SE_SHUTDOWN_NAME, TOKEN_QUERY};
        use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
        super::enable_shutdown_privilege().unwrap();
        let mut on = windows::core::BOOL(0);
        unsafe {
            let mut token = HANDLE::default();
            OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).unwrap();
            let mut set = PRIVILEGE_SET { PrivilegeCount: 1, Control: 1, Privilege: [LUID_AND_ATTRIBUTES::default()] };
            LookupPrivilegeValueW(None, SE_SHUTDOWN_NAME, &mut set.Privilege[0].Luid).unwrap();
            PrivilegeCheck(token, &mut set, &mut on).unwrap();
            let _ = CloseHandle(token);
        }
        assert!(on.as_bool(), "the shutdown privilege is still off");
    }
}

/// Windows' battery saver (Energy saver) is on right now.
pub fn battery_saver() -> bool {
    let mut status = windows::Win32::System::Power::SYSTEM_POWER_STATUS::default();
    unsafe { windows::Win32::System::Power::GetSystemPowerStatus(&mut status) }.is_ok() && status.SystemStatusFlag == 1
}

/// Turns battery saver on or off through its threshold: 100 % starts it at once (on battery), 20 % is Windows' default.
// shortcut: no public API toggles it directly; on mains power Windows only applies it once the PC runs on battery.
pub fn set_battery_saver(on: bool) -> Result<(), String> {
    let level = if on { "100" } else { "20" };
    for args in [&["/setdcvalueindex", "SCHEME_CURRENT", "SUB_ENERGYSAVER", "ESBATTTHRESHOLD", level][..], &["/setactive", "SCHEME_CURRENT"][..]] {
        let ok = Command::new("powercfg").args(args).creation_flags(CREATE_NO_WINDOW.0).status().map_err(|e| e.to_string())?.success();
        if !ok {
            return Err(format!("powercfg {}", args.join(" ")));
        }
    }
    Ok(())
}
