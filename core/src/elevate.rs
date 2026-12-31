//! Administrator rights for Whole PC and program routing. The saved task is on demand.
//! Ordinary launches and sign-in use the desktop token until routing needs elevation.

#[cfg(windows)]
pub fn is_admin() -> bool {
    unsafe { windows_sys::Win32::UI::Shell::IsUserAnAdmin() != 0 }
}

#[cfg(not(windows))]
pub fn is_admin() -> bool {
    // SAFETY: geteuid has no preconditions.
    unsafe { libc_geteuid() == 0 }
}

#[cfg(not(windows))]
unsafe extern "C" {
    #[link_name = "geteuid"]
    fn libc_geteuid() -> u32;
}

/// Starts this program again with administrator rights (the Windows UAC prompt) and the given
/// arguments. Returns once the new copy is launched; the caller should then exit.
#[cfg(windows)]
pub fn relaunch_as_admin(args: &str) -> anyhow::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    let wide = |s: &std::ffi::OsStr| s.encode_wide().chain(std::iter::once(0)).collect::<Vec<u16>>();
    let exe = std::env::current_exe()?;
    let (verb, file, params) = (wide("runas".as_ref()), wide(exe.as_os_str()), wide(args.as_ref()));
    let rc = unsafe { ShellExecuteW(std::ptr::null_mut(), verb.as_ptr(), file.as_ptr(), params.as_ptr(), std::ptr::null(), SW_SHOWNORMAL) };
    // ShellExecute returns a value > 32 on success; 5 means the user said no to the prompt.
    match rc as isize {
        r if r > 32 => Ok(()),
        5 => anyhow::bail!("Administrator permission was not given"),
        r => anyhow::bail!("could not restart with administrator rights (error {r})"),
    }
}

#[cfg(not(windows))]
pub fn relaunch_as_admin(_args: &str) -> anyhow::Result<()> {
    anyhow::bail!("restart the app with sudo to use whole-PC mode")
}

// TASK_LOGON is retained only to migrate installations from earlier releases.
pub const TASK: &str = "TwinTunnel";
pub const TASK_LOGON: &str = "TwinTunnel at sign-in";

#[cfg(windows)]
pub fn system_directory() -> std::io::Result<std::path::PathBuf> {
    use std::os::windows::ffi::OsStringExt;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetSystemDirectoryW(path: *mut u16, size: u32) -> u32;
    }
    let mut path = [0u16; 260];
    let len = unsafe { GetSystemDirectoryW(path.as_mut_ptr(), path.len() as u32) } as usize;
    if len == 0 || len >= path.len() { return Err(std::io::Error::last_os_error()); }
    Ok(std::ffi::OsString::from_wide(&path[..len]).into())
}

#[cfg(windows)]
const UNSAFE_TASK: &str = "Windows will ask for administrator permission each time because programs without administrator rights can change this installation.";

#[cfg(windows)]
mod acl {
    use std::ffi::c_void;
    use std::os::windows::{ffi::OsStrExt, fs::MetadataExt};
    use std::path::Path;
    use std::ptr::null_mut;
    use windows_sys::Win32::Foundation::{LocalFree, GENERIC_WRITE};
    use windows_sys::Win32::Security::*;

    #[link(name = "advapi32")]
    unsafe extern "system" {
        fn GetNamedSecurityInfoW(name: *const u16, kind: u32, info: u32, owner: *mut PSID,
            group: *mut PSID, dacl: *mut *mut ACL, sacl: *mut *mut ACL, descriptor: *mut *mut c_void) -> u32;
        fn ConvertStringSidToSidW(s: *const u16, sid: *mut PSID) -> i32;
        fn ConvertStringSecurityDescriptorToSecurityDescriptorW(s: *const u16, revision: u32,
            descriptor: *mut *mut c_void, size: *mut u32) -> i32;
    }

    pub(super) struct Local(*mut c_void);

    impl Drop for Local {
        fn drop(&mut self) {
            unsafe { LocalFree(self.0); }
        }
    }

    fn wide(s: &std::ffi::OsStr) -> Vec<u16> {
        s.encode_wide().chain([0]).collect()
    }

    fn trusted_sid(sid: PSID, installer: PSID) -> bool {
        !sid.is_null() && unsafe {
            IsWellKnownSid(sid, WinBuiltinAdministratorsSid) != 0
                || IsWellKnownSid(sid, WinLocalSystemSid) != 0
                || EqualSid(sid, installer) != 0
        }
    }

    /// `above`: a folder further up. Everyone may make new folders in C:\, which can't touch what's
    /// already there; only rights to delete, rename or take over count for those.
    fn protected(path: &Path, installer: PSID, above: bool) -> Option<bool> {
        const TAKE_OVER: u32 = 0x1000_0000 | 0x000d_0000 | 0x40;
        let mut write = if above { TAKE_OVER } else { TAKE_OVER | GENERIC_WRITE | 0x116 };
        // a drive itself can't be deleted or renamed, and many PCs give everyone "modify" on C:\
        if path.parent().is_none() { write &= !0x1_0000; }
        if std::fs::symlink_metadata(path).ok()?.file_attributes() & 0x400 != 0 {
            return Some(false);
        }
        let mut owner = null_mut();
        let mut dacl: *mut ACL = null_mut();
        let mut descriptor = Local(null_mut());
        let rc = unsafe {
            GetNamedSecurityInfoW(wide(path.as_os_str()).as_ptr(), 1, OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
                &mut owner, null_mut(), &mut dacl, null_mut(), &mut descriptor.0)
        };
        if rc != 0 || owner.is_null() { return None; }
        if dacl.is_null() || !trusted_sid(owner, installer) { return Some(false); }
        for i in 0..unsafe { (*dacl).AceCount } as u32 {
            let mut ace: *mut c_void = null_mut();
            if unsafe { GetAce(dacl, i, &mut ace) } == 0 { return None; }
            let header = unsafe { &*ace.cast::<ACE_HEADER>() };
            // Only allow ACEs can grant write access. Unknown forms fail closed.
            match header.AceType {
                1 | 6 | 10 | 12 => continue,
                0 | 5 | 9 | 11 => {}
                _ => return None,
            }
            if header.AceSize < 8 { return None; }
            let mask = unsafe { ace.cast::<u32>().add(1).read() };
            // an inherit-only entry says nothing about this object: what it left below is checked there
            if mask & write == 0 || header.AceFlags & 8 != 0 { continue; }
            let mut offset = 8;
            if matches!(header.AceType, 5 | 11) {
                if header.AceSize < 12 { return None; }
                let flags = unsafe { ace.cast::<u32>().add(2).read() };
                offset = 12 + 16 * (flags & 1 != 0) as usize + 16 * (flags & 2 != 0) as usize;
            }
            if (header.AceSize as usize) < offset + 8 { return None; }
            let sid = unsafe { ace.cast::<u8>().add(offset) };
            let size = 8 + 4 * unsafe { *sid.add(1) } as usize;
            if (header.AceSize as usize) < offset + size { return None; }
            let sid = sid.cast();
            if !trusted_sid(sid, installer) { return Some(false); }
        }
        Some(true)
    }

    pub(super) fn safe_exe(path: &Path) -> bool {
        checked_exe(path) == Some(true)
    }

    pub(super) fn checked_exe(path: &Path) -> Option<bool> {
        use std::path::{Component, Prefix};
        if !matches!(path.components().next(), Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)))
            || !path.is_absolute()
        { return Some(false); }
        if !std::fs::metadata(path).ok()?.is_file() { return Some(false); }
        let mut installer = Local(null_mut());
        let sid = wide("S-1-5-80-956008885-3418522649-1831038044-1853292631-2271478464".as_ref());
        if unsafe { ConvertStringSidToSidW(sid.as_ptr(), &mut installer.0) } == 0 { return None; }
        let dll = path.with_file_name("wintun.dll");
        for (i, ancestor) in path.ancestors().enumerate() {
            if !protected(ancestor, installer.0, i > 1)? { return Some(false); }
        }
        match std::fs::symlink_metadata(&dll) {
            Ok(_) => protected(&dll, installer.0, false),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Some(true),
            Err(_) => None,
        }
    }

    pub(super) fn write_task(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
        use std::io::Write;
        use std::os::windows::io::FromRawHandle;
        use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
        use windows_sys::Win32::Storage::FileSystem::{CreateFileW, CREATE_NEW, FILE_ATTRIBUTE_NORMAL};

        let mut descriptor = Local(null_mut());
        let sddl = wide("O:BAG:BAD:P(A;;FA;;;SY)(A;;FA;;;BA)".as_ref());
        if unsafe { ConvertStringSecurityDescriptorToSecurityDescriptorW(sddl.as_ptr(), 1, &mut descriptor.0, null_mut()) } == 0 {
            return Err(std::io::Error::last_os_error());
        }
        let attributes = SECURITY_ATTRIBUTES { nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: descriptor.0, bInheritHandle: 0 };
        let handle = unsafe { CreateFileW(wide(path.as_os_str()).as_ptr(), GENERIC_WRITE, 0,
            &attributes, CREATE_NEW, FILE_ATTRIBUTE_NORMAL, null_mut()) };
        if handle == INVALID_HANDLE_VALUE { return Err(std::io::Error::last_os_error()); }
        let mut file = unsafe { std::fs::File::from_raw_handle(handle) };
        let result = file.write_all(bytes);
        drop(file);
        if result.is_err() { let _ = std::fs::remove_file(path); }
        result
    }
}

#[cfg(windows)]
fn schtasks(args: &[&str]) -> std::io::Result<std::process::Output> {
    use std::io::{self, Read};
    use std::os::windows::process::CommandExt;
    use std::process::{Output, Stdio};
    use std::time::{Duration, Instant};
    let mut child = std::process::Command::new(system_directory()?.join("schtasks.exe"))
        .args(args).creation_flags(0x0800_0000).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()?;
    let mut stdout = child.stdout.take().unwrap();
    let mut stderr = child.stderr.take().unwrap();
    std::thread::scope(|scope| {
        let out = scope.spawn(move || {
            let mut bytes = Vec::new();
            stdout.read_to_end(&mut bytes)?;
            Ok::<_, io::Error>(bytes)
        });
        let err = scope.spawn(move || {
            let mut bytes = Vec::new();
            stderr.read_to_end(&mut bytes)?;
            Ok::<_, io::Error>(bytes)
        });
        let until = Instant::now() + Duration::from_secs(15);
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break Ok(status),
                Ok(None) if Instant::now() < until => std::thread::sleep(Duration::from_millis(25)),
                Ok(None) => break Err(io::Error::new(io::ErrorKind::TimedOut, "Windows Task Scheduler didn't respond")),
                Err(e) => break Err(e),
            }
        };
        if status.is_err() {
            let _ = child.kill();
            let _ = child.wait();
        }
        Ok(Output { status: status?, stdout: out.join().unwrap()?, stderr: err.join().unwrap()? })
    })
}

/// Confirm absence with a successful listing. A failed named query alone can't prove it.
#[cfg(windows)]
pub fn task_status(name: &str) -> std::io::Result<bool> {
    if schtasks(&["/query", "/tn", name])?.status.success() { return Ok(true); }
    listed_task_status(name, schtasks(&["/query", "/fo", "CSV", "/nh"])?)
}

#[cfg(windows)]
fn listed_task_status(name: &str, out: std::process::Output) -> std::io::Result<bool> {
    if !out.status.success() {
        return Err(std::io::Error::other(format!("schtasks /query failed ({}): {}", out.status,
            String::from_utf8_lossy(&out.stderr).trim())));
    }
    let text = if out.stdout.starts_with(&[0xff, 0xfe]) || out.stdout.get(1) == Some(&0) {
        scheduler_text(&out.stdout).ok_or_else(|| std::io::Error::other("schtasks /query returned invalid UTF-16"))?
    } else {
        // The task name is ASCII, even when the listing contains names in the local code page.
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    if !text.lines().any(|line| line.starts_with('"') && line.contains("\",\"")) {
        return Err(std::io::Error::other("Could not verify the Windows task list"));
    }
    Ok(text.lines().any(|line| {
        let entry = line.split(',').next().unwrap_or("").trim_matches('"');
        entry.strip_prefix('\\').unwrap_or(entry).eq_ignore_ascii_case(name)
    }))
}

#[cfg(all(test, windows))]
#[test]
fn scheduler_failure_is_neither_a_signin_request_nor_confirmed_absence() {
    use std::os::windows::process::ExitStatusExt;
    use std::process::{ExitStatus, Output};
    let status = |code, text: &str| listed_task_status(TASK_LOGON, Output {
        status: ExitStatus::from_raw(code), stdout: text.as_bytes().to_vec(), stderr: vec![],
    });
    let enabled = r#""\TwinTunnel at sign-in","N/A","Ready""#;
    assert_eq!(status(0, enabled).unwrap(), true);
    assert_eq!(status(0, r#""\TwinTunnel","N/A","Ready""#).unwrap(), false);
    assert!(status(1, enabled).is_err());
    assert!(status(0, "").is_err());
    assert!(status(0, "unreadable").is_err());
}

/// Read without repairing files before acquiring the data lock. Never infer consent from
/// unreadable state or a stale backup. Normal startup will report or repair damaged settings.
#[cfg(windows)]
pub fn startup_settings(dir: &std::path::Path) -> anyhow::Result<crate::engine::Settings> {
    let path = dir.join("settings.json");
    match std::fs::read(crate::store::current(&path)) {
        Ok(bytes) => Ok(serde_json::from_slice(&bytes)?),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound && !path.try_exists()? => Ok(Default::default()),
        Err(e) => Err(e.into()),
    }
}

#[cfg(windows)]
fn action_path(xml: &str) -> Option<std::path::PathBuf> {
    let (_, actions) = xml.split_once("<Actions")?;
    let (_, actions) = actions.split_once('>')?;
    let (actions, _) = actions.split_once("</Actions>")?;
    let action = actions.trim().strip_prefix("<Exec>")?.strip_suffix("</Exec>")?.trim();
    let (command, rest) = action.strip_prefix("<Command>")?.split_once("</Command>")?;
    let args = rest.trim().strip_prefix("<Arguments>")?.strip_suffix("</Arguments>")?.trim();
    if !matches!(args, "--from-task" | "--from-task --tray") || command.contains('<') { return None; }
    Some(command.replace("&quot;", "\"").replace("&apos;", "'").replace("&lt;", "<").replace("&gt;", ">").replace("&amp;", "&").into())
}

#[cfg(windows)]
fn scheduler_text(bytes: &[u8]) -> Option<String> {
    let bom = bytes.strip_prefix(&[0xff, 0xfe]);
    if bom.is_some() || bytes.get(1) == Some(&0) {
        let bytes = bom.unwrap_or(bytes);
        if bytes.len() % 2 != 0 { return None; }
        String::from_utf16(&bytes.chunks_exact(2).map(|p| u16::from_le_bytes([p[0], p[1]])).collect::<Vec<_>>()).ok()
    } else {
        String::from_utf8(bytes.to_vec()).ok()
    }
}

#[cfg(windows)]
fn inspected_action(output: std::io::Result<std::process::Output>) -> Option<std::path::PathBuf> {
    let out = output.ok()?;
    if !out.status.success() { return None; }
    action_path(&scheduler_text(&out.stdout)?)
}

#[cfg(windows)]
fn task_action(name: &str) -> Option<std::path::PathBuf> {
    inspected_action(schtasks(&["/query", "/tn", name, "/xml"]))
}

#[cfg(windows)]
fn verified_unsafe(path: Option<std::path::PathBuf>) -> bool {
    path.as_deref().and_then(acl::checked_exe) == Some(false)
}

#[cfg(windows)]
pub fn task_for_current_exe() -> bool {
    let Ok(exe) = std::env::current_exe() else { return false };
    let Some(target) = task_action(TASK) else { return false };
    target.as_os_str().eq_ignore_ascii_case(exe.as_os_str()) && acl::safe_exe(&exe)
}

#[cfg(windows)]
pub fn remove_unsafe_tasks() -> anyhow::Result<()> {
    for name in [TASK, TASK_LOGON] {
        if verified_unsafe(task_action(name)) {
            delete_task(name)?;
        }
    }
    Ok(())
}

#[cfg(windows)]
fn delete_task(name: &str) -> anyhow::Result<()> {
    let o = schtasks(&["/delete", "/tn", name, "/f"])?;
    anyhow::ensure!(o.status.success(), "Couldn't remove the {name} task");
    Ok(())
}

/// Starts the app through its task (with administrator rights, no prompt).
#[cfg(windows)]
pub fn run_task() -> anyhow::Result<()> {
    anyhow::ensure!(task_for_current_exe(), "{UNSAFE_TASK}");
    let o = schtasks(&["/run", "/tn", TASK])?;
    anyhow::ensure!(o.status.success(), "couldn't start the TwinTunnel task: {}", String::from_utf8_lossy(&o.stderr).trim());
    Ok(())
}

#[cfg(windows)]
fn task_xml(exe: &str, user: &str) -> String {
    let esc = |s: &str| s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;");
    format!(
        r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <RegistrationInfo>
    <Description>Starts TwinTunnel with administrator rights, without asking every time.</Description>
    <SecurityDescriptor>O:BAG:BAD:P(A;;FA;;;SY)(A;;FA;;;BA)(A;;FRFX;;;{user})</SecurityDescriptor>
  </RegistrationInfo>
  <Principals><Principal id="Author"><UserId>{user}</UserId><LogonType>InteractiveToken</LogonType><RunLevel>HighestAvailable</RunLevel></Principal></Principals>
  <Settings>
    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
    <AllowHardTerminate>true</AllowHardTerminate>
    <StartWhenAvailable>false</StartWhenAvailable>
    <RunOnlyIfNetworkAvailable>false</RunOnlyIfNetworkAvailable>
    <IdleSettings><StopOnIdleEnd>false</StopOnIdleEnd><RestartOnIdle>false</RestartOnIdle></IdleSettings>
    <AllowStartOnDemand>true</AllowStartOnDemand>
    <Enabled>true</Enabled>
    <Hidden>false</Hidden>
    <RunOnlyIfIdle>false</RunOnlyIfIdle>
    <WakeToRun>false</WakeToRun>
    <ExecutionTimeLimit>PT0S</ExecutionTimeLimit>
    <Priority>7</Priority>
  </Settings>
  <Actions Context="Author"><Exec><Command>{exe}</Command><Arguments>--from-task --tray</Arguments></Exec></Actions>
</Task>"#,
        user = esc(user),
        exe = esc(exe),
    )
}

#[cfg(windows)]
fn create_task(name: &str, exe: &std::path::Path) -> anyhow::Result<()> {
    use anyhow::Context;
    // schtasks reads the task as UTF-16 with a byte-order mark
    let xml = task_xml(&exe.to_string_lossy(), &user_sid().context("Get the Windows account for the task")?);
    let mut bytes = vec![0xFF, 0xFE];
    for u in xml.encode_utf16() {
        bytes.extend_from_slice(&u.to_le_bytes());
    }
    anyhow::ensure!(acl::safe_exe(exe), "{UNSAFE_TASK}");
    let path = exe.with_file_name(format!("task-{}.xml", uuid::Uuid::new_v4()));
    acl::write_task(&path, &bytes).context("Write the temporary task XML")?;
    let o = schtasks(&["/create", "/tn", name, "/xml", &path.to_string_lossy(), "/f"]);
    let _ = std::fs::remove_file(&path);
    let o = o.context("Run schtasks /create")?;
    anyhow::ensure!(o.status.success(), "couldn't create the {name} task ({}): {}", o.status,
        String::from_utf8_lossy(&o.stderr).trim());
    Ok(())
}

#[cfg(windows)]
pub fn install_main_task() -> anyhow::Result<()> {
    anyhow::ensure!(is_admin(), "Restart TwinTunnel as administrator to change this");
    create_task(TASK, &std::env::current_exe()?)
}

/// Task existence alone does not mean the user enabled sign-in. Only migrate
/// the legacy action when both the task and its logon trigger are enabled.
#[cfg(windows)]
fn legacy_signin_xml(xml: &str) -> Option<bool> {
    fn enabled(section: &str) -> Option<bool> {
        // Task Scheduler omits default-valued settings and triggers when it re-exports XML.
        let Some((_, rest)) = section.split_once("<Enabled>") else {
            return (!section.contains("<Enabled") && !section.contains("</Enabled>")).then_some(true);
        };
        let (value, tail) = rest.split_once("</Enabled>")?;
        if tail.contains("<Enabled") { return None; }
        match value.trim() {
            "true" | "1" => Some(true),
            "false" | "0" => Some(false),
            _ => None,
        }
    }
    let settings = xml.split_once("<Settings>")?.1.split_once("</Settings>")?.0;
    let triggers = xml.split_once("<Triggers>")?.1.split_once("</Triggers>")?.0;
    let logon = triggers.trim().strip_prefix("<LogonTrigger>")?.strip_suffix("</LogonTrigger>")?;
    if logon.contains("<LogonTrigger>") || action_path(xml).is_none() {
        return None;
    }
    Some(enabled(settings)? && enabled(logon)?)
}

#[cfg(windows)]
pub fn legacy_signin_enabled() -> std::io::Result<bool> {
    if !task_status(TASK_LOGON)? { return Ok(false); }
    let result = schtasks(&["/query", "/tn", TASK_LOGON, "/xml"])?;
    if result.status.success() {
        if let Some(state) = scheduler_text(&result.stdout).and_then(|xml| legacy_signin_xml(&xml)) {
            return Ok(state);
        }
    }
    Err(std::io::Error::other("Could not verify the sign-in task. Its settings were left unchanged."))
}

#[cfg(not(windows))]
pub fn legacy_signin_enabled() -> std::io::Result<bool> { Ok(false) }

#[cfg(all(test, windows))]
#[test]
fn legacy_signin_respects_disabled_tasks_and_triggers() {
    let xml = r#"<Task><Triggers><LogonTrigger><Enabled>true</Enabled></LogonTrigger></Triggers>
      <Settings><Enabled>true</Enabled></Settings>
      <Actions><Exec><Command>app.exe</Command><Arguments>--from-task --tray</Arguments></Exec></Actions></Task>"#;
    assert_eq!(legacy_signin_xml(xml), Some(true));
    let defaults = xml.replace("<Enabled>true</Enabled>", "");
    assert_eq!(legacy_signin_xml(&defaults), Some(true));
    assert_eq!(legacy_signin_xml(&xml.replace("<Enabled>true</Enabled>", "<Enabled/>")), None);
    assert_eq!(legacy_signin_xml(&xml.replace("<Enabled>true</Enabled>", "<Enabled>true</Enabled><Enabled>false</Enabled>")), None);
    for tag in ["LogonTrigger", "Settings"] {
        let start = format!("<{tag}><Enabled>");
        assert_eq!(legacy_signin_xml(&xml.replace(&format!("{start}true"), &format!("{start}false"))), Some(false));
        assert_eq!(legacy_signin_xml(&xml.replace(&start, "")), None);
    }
    assert_eq!(legacy_signin_xml("<Task/>"), None);
}

/// Move a confirmed legacy sign-in trigger to the ordinary user Run entry before removing it.
#[cfg(windows)]
pub fn migrate_signin(exe: &std::path::Path) -> anyhow::Result<()> {
    anyhow::ensure!(is_admin(), "Administrator rights required to migrate sign-in");
    if task_status(TASK_LOGON)? {
        if legacy_signin_enabled()? {
            crate::assoc::set_run_at_signin(exe, true)?;
        }
        delete_task(TASK_LOGON)?;
    }
    Ok(())
}

#[cfg(windows)]
const DESKTOP_PRIMARY_TOKEN_ACCESS: windows_sys::Win32::Security::TOKEN_ACCESS_MASK = {
    use windows_sys::Win32::Security::{TOKEN_ADJUST_DEFAULT, TOKEN_ADJUST_SESSIONID, TOKEN_ASSIGN_PRIMARY, TOKEN_DUPLICATE, TOKEN_QUERY};
    // CreateProcessWithTokenW can return access denied without both adjust rights on this handle.
    TOKEN_QUERY | TOKEN_DUPLICATE | TOKEN_ASSIGN_PRIMARY | TOKEN_ADJUST_DEFAULT | TOKEN_ADJUST_SESSIONID
};

#[cfg(windows)]
fn desktop_token() -> anyhow::Result<std::os::windows::io::OwnedHandle> {
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use std::ptr::null_mut;
    use windows_sys::Win32::Security::*;
    use windows_sys::Win32::System::Threading::*;
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetShellWindow, GetWindowThreadProcessId};

    let error = |api| anyhow::Error::from(std::io::Error::last_os_error()).context(api);
    let window = unsafe { GetShellWindow() };
    anyhow::ensure!(!window.is_null(), "GetShellWindow returned no desktop window");
    let mut pid = 0;
    if unsafe { GetWindowThreadProcessId(window, &mut pid) } == 0 {
        return Err(error("GetWindowThreadProcessId"));
    }
    let shell = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if shell.is_null() { return Err(error("OpenProcess for desktop shell")); }
    let shell = unsafe { OwnedHandle::from_raw_handle(shell) };
    let mut token = null_mut();
    if unsafe { OpenProcessToken(shell.as_raw_handle(), TOKEN_QUERY | TOKEN_DUPLICATE, &mut token) } == 0 {
        return Err(error("OpenProcessToken for desktop shell"));
    }
    let token = unsafe { OwnedHandle::from_raw_handle(token) };
    anyhow::ensure!(!token_elevated(token.as_raw_handle())?, "The Windows desktop is running as administrator");
    Ok(token)
}

#[cfg(windows)]
fn token_elevated(token: windows_sys::Win32::Foundation::HANDLE) -> anyhow::Result<bool> {
    use windows_sys::Win32::Security::*;
    let mut elevation: TOKEN_ELEVATION = unsafe { std::mem::zeroed() };
    let mut length = 0;
    if unsafe { GetTokenInformation(token, TokenElevation, (&mut elevation as *mut TOKEN_ELEVATION).cast(),
        std::mem::size_of::<TOKEN_ELEVATION>() as u32, &mut length) } == 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    Ok(elevation.TokenIsElevated != 0)
}

#[cfg(windows)]
pub fn same_desktop_user() -> anyhow::Result<bool> {
    use std::os::windows::io::AsRawHandle;
    Ok(token_sid(desktop_token()?.as_raw_handle())? == user_sid()?)
}

/// Start a user-installed program using the desktop shell's ordinary token.
#[cfg(windows)]
pub fn start_as_desktop_user(exe: &std::path::Path, args: &[&std::ffi::OsStr], wait_ms: Option<u32>) -> anyhow::Result<()> {
    use anyhow::Context;
    use std::os::windows::{ffi::OsStrExt, io::{AsRawHandle, FromRawHandle, OwnedHandle}};
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::Security::*;
    use windows_sys::Win32::System::Threading::*;
    let token = desktop_token()?;
    let error = |api| anyhow::Error::from(std::io::Error::last_os_error()).context(api);
    let wide = |s: &std::ffi::OsStr| s.encode_wide().chain([0]).collect::<Vec<_>>();
    let mut primary = null_mut();
    if unsafe { DuplicateTokenEx(token.as_raw_handle(), DESKTOP_PRIMARY_TOKEN_ACCESS,
        null(), SecurityImpersonation, TokenPrimary, &mut primary) } == 0 {
        return Err(error("DuplicateTokenEx for desktop user"));
    }
    let primary = unsafe { OwnedHandle::from_raw_handle(primary) };
    let file = wide(exe.as_os_str());
    let mut command = Vec::new();
    for arg in std::iter::once(exe.as_os_str()).chain(args.iter().copied()) {
        if !command.is_empty() { command.push(b' ' as u16); }
        append_quoted(&mut command, arg)?;
    }
    command.push(0);
    let cwd = wide(system_directory().context("GetSystemDirectoryW for desktop user launch")?.as_os_str());
    let mut startup: STARTUPINFOW = unsafe { std::mem::zeroed() };
    startup.cb = std::mem::size_of::<STARTUPINFOW>() as u32;
    let mut info: PROCESS_INFORMATION = unsafe { std::mem::zeroed() };
    if unsafe { CreateProcessWithTokenW(primary.as_raw_handle(), 0, file.as_ptr(), command.as_mut_ptr(), 0,
        null(), cwd.as_ptr(), &startup, &mut info) } == 0 {
        return Err(error("CreateProcessWithTokenW for desktop user"));
    }
    let process = unsafe { OwnedHandle::from_raw_handle(info.hProcess) };
    drop(unsafe { OwnedHandle::from_raw_handle(info.hThread) });
    if let Some(wait) = wait_ms {
        desktop_wait_result(unsafe { WaitForSingleObject(process.as_raw_handle(), wait) }, wait)?;
        let mut code = 0;
        if unsafe { GetExitCodeProcess(process.as_raw_handle(), &mut code) } == 0 {
            return Err(error("GetExitCodeProcess for desktop user program"));
        }
        anyhow::ensure!(code == 0, "The desktop user program exited with code {code} (0x{code:08X})");
    }
    Ok(())
}

#[cfg(all(test, windows))]
#[test]
fn desktop_primary_token_keeps_the_verified_access_mask() {
    assert_eq!(DESKTOP_PRIMARY_TOKEN_ACCESS, 0x018b);
}

#[cfg(windows)]
fn desktop_wait_result(status: u32, wait_ms: u32) -> anyhow::Result<()> {
    use windows_sys::Win32::Foundation::{WAIT_FAILED, WAIT_OBJECT_0, WAIT_TIMEOUT};
    match status {
        WAIT_OBJECT_0 => Ok(()),
        WAIT_FAILED => Err(anyhow::Error::from(std::io::Error::last_os_error())
            .context("WaitForSingleObject for desktop user program")),
        WAIT_TIMEOUT => anyhow::bail!("The desktop user program did not exit within {wait_ms} ms"),
        _ => anyhow::bail!("WaitForSingleObject returned unexpected status 0x{status:08X}"),
    }
}

#[cfg(all(test, windows))]
#[test]
fn desktop_wait_reports_timeout_and_win32_error_separately() {
    use windows_sys::Win32::Foundation::{ERROR_INVALID_HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT};
    use windows_sys::Win32::System::Threading::WaitForSingleObject;
    assert!(desktop_wait_result(WAIT_OBJECT_0, 0).is_ok());
    let timeout = desktop_wait_result(WAIT_TIMEOUT, 20_000).unwrap_err();
    assert!(timeout.to_string().contains("20000 ms"));
    let failed = desktop_wait_result(unsafe { WaitForSingleObject(std::ptr::null_mut(), 0) }, 0).unwrap_err();
    assert!(failed.to_string().contains("WaitForSingleObject"));
    assert_eq!(failed.downcast_ref::<std::io::Error>().unwrap().raw_os_error(), Some(ERROR_INVALID_HANDLE as i32));
}

#[cfg(windows)]
fn append_quoted(command: &mut Vec<u16>, arg: &std::ffi::OsStr) -> anyhow::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    anyhow::ensure!(!arg.encode_wide().any(|c| c == 0 || c == b'"' as u16), "Invalid Windows argument");
    command.push(b'"' as u16);
    command.extend(arg.encode_wide());
    // Backslashes immediately before the closing quote must be doubled, including drive roots.
    let trailing = command.iter().rev().take_while(|&&ch| ch == b'\\' as u16).count();
    command.extend(std::iter::repeat_n(b'\\' as u16, trailing));
    command.push(b'"' as u16);
    Ok(())
}

#[cfg(all(test, windows))]
#[test]
fn desktop_command_quotes_drive_roots_and_rejects_embedded_delimiters() {
    let mut command = vec![];
    append_quoted(&mut command, "C:\\".as_ref()).unwrap();
    assert_eq!(String::from_utf16(&command).unwrap(), "\"C:\\\\\"");
    assert!(append_quoted(&mut command, "a\"b".as_ref()).is_err());
    assert!(append_quoted(&mut command, "a\0b".as_ref()).is_err());
}

#[cfg(windows)]
fn current_token() -> anyhow::Result<std::os::windows::io::OwnedHandle> {
    use std::os::windows::io::{FromRawHandle, OwnedHandle};
    use windows_sys::Win32::Security::TOKEN_QUERY;
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
    let mut token = std::ptr::null_mut();
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    Ok(unsafe { OwnedHandle::from_raw_handle(token) })
}

#[cfg(windows)]
fn user_sid() -> anyhow::Result<String> {
    use std::os::windows::io::AsRawHandle;
    token_sid(current_token()?.as_raw_handle())
}

/// A shell action requires a confirmed ordinary token. A failed query is not permission.
#[cfg(windows)]
pub fn process_elevated() -> anyhow::Result<bool> {
    use std::os::windows::io::AsRawHandle;
    token_elevated(current_token()?.as_raw_handle())
}

#[cfg(windows)]
fn token_sid(token: windows_sys::Win32::Foundation::HANDLE) -> anyhow::Result<String> {
    use std::ffi::c_void;
    use std::ptr::null_mut;
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::*;
    #[link(name = "advapi32")]
    unsafe extern "system" {
        fn ConvertSidToStringSidW(sid: *mut c_void, text: *mut *mut u16) -> i32;
    }
    let error = std::io::Error::last_os_error;
    let mut size = 0;
    unsafe { GetTokenInformation(token, TokenUser, null_mut(), 0, &mut size); }
    anyhow::ensure!(size > 0, "Couldn't find the Windows account for the task");
    let mut buffer = vec![0usize; (size as usize).div_ceil(std::mem::size_of::<usize>())];
    if unsafe { GetTokenInformation(token, TokenUser, buffer.as_mut_ptr().cast(), size, &mut size) } == 0 {
        return Err(error().into());
    }
    let mut text = null_mut();
    let user = unsafe { &*buffer.as_ptr().cast::<TOKEN_USER>() };
    if unsafe { ConvertSidToStringSidW(user.User.Sid, &mut text) } == 0 { return Err(error().into()); }
    let mut len = 0;
    while unsafe { *text.add(len) } != 0 { len += 1; }
    let sid = String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(text, len) });
    unsafe { LocalFree(text.cast()); }
    Ok(sid)
}

/// Back to asking for administrator rights only when whole-PC mode needs them.
#[cfg(windows)]
pub fn remove_tasks() -> anyhow::Result<()> {
    anyhow::ensure!(is_admin(), "Restart TwinTunnel as administrator to change this");
    for t in [TASK, TASK_LOGON] {
        if task_status(t)? {
            delete_task(t)?;
        }
    }
    Ok(())
}

#[cfg(all(test, windows))]
#[test]
fn task_action_requires_one_exec_and_preserves_escaped_paths() {
    let path = "C:\\Program Files\\Twin & Tunnel\\twintunnel.exe";
    let xml = task_xml(path, "S-1-5-21-1");
    assert!(!xml.contains("LogonTrigger"));
    assert!(xml.contains("<Arguments>--from-task --tray</Arguments>"));
    assert_eq!(action_path(&xml).unwrap(), std::path::Path::new(path));
    assert!(action_path(&xml.replace("</Exec>", "</Exec><Exec><Command>other.exe</Command></Exec>")).is_none());
}

#[cfg(all(test, windows))]
#[test]
fn task_cleanup_requires_a_readable_action() {
    use std::io::{Error, ErrorKind};
    use std::os::windows::process::ExitStatusExt;
    use std::process::{ExitStatus, Output};
    let output = |code, stdout| Ok(Output { status: ExitStatus::from_raw(code), stdout, stderr: vec![] });
    let xml = task_xml("relative.exe", "S-1-5-21-1").into_bytes();
    let unsafe_action = |result| verified_unsafe(inspected_action(result));
    assert!(unsafe_action(output(0, xml.clone())));
    assert!(!unsafe_action(output(1, xml)));
    assert!(!unsafe_action(output(0, b"<Actions>".to_vec())));
    assert!(!unsafe_action(output(0, vec![0xff, 0xfe, 0])));
    assert!(!unsafe_action(Err(Error::from(ErrorKind::TimedOut))));
    assert!(!unsafe_action(Err(Error::from(ErrorKind::PermissionDenied))));
}

#[cfg(not(windows))]
pub fn task_for_current_exe() -> bool {
    false
}

#[cfg(not(windows))]
pub fn task_status(_name: &str) -> std::io::Result<bool> {
    Ok(false)
}
#[cfg(not(windows))]
pub fn run_task() -> anyhow::Result<()> {
    anyhow::bail!("only on Windows")
}
#[cfg(not(windows))]
pub fn remove_tasks() -> anyhow::Result<()> {
    anyhow::bail!("only on Windows")
}
