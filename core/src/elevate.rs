//! Administrator rights. Whole-PC mode needs them; with the "ask once" tasks below the whole app
//! runs with them, asking only the first time.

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

// ---- "ask once": a scheduled task that starts the app with administrator rights ----
//
// Windows only lets a program get administrator rights through the UAC prompt, every time,
// unless the user once creates a scheduled task set to "run with highest privileges". Starting
// that task gives the rights with no prompt, so the app asks once (to create the tasks) and from
// then on every launch goes through the task. A second task starts it at sign-in, if wanted.

pub const TASK: &str = "TwinTunnel";
pub const TASK_LOGON: &str = "TwinTunnel at sign-in";

#[cfg(windows)]
fn schtasks(args: &[&str]) -> std::io::Result<std::process::Output> {
    use std::os::windows::process::CommandExt;
    std::process::Command::new("schtasks").args(args).creation_flags(0x0800_0000).output()
}

#[cfg(windows)]
pub fn task_exists(name: &str) -> bool {
    schtasks(&["/query", "/tn", name]).map(|o| o.status.success()).unwrap_or(false)
}

/// Starts the app through its task (with administrator rights, no prompt).
#[cfg(windows)]
pub fn run_task() -> anyhow::Result<()> {
    let o = schtasks(&["/run", "/tn", TASK])?;
    anyhow::ensure!(o.status.success(), "couldn't start the TwinTunnel task: {}", String::from_utf8_lossy(&o.stderr).trim());
    Ok(())
}

#[cfg(windows)]
fn task_xml(exe: &str, logon: bool) -> String {
    let esc = |s: &str| s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;");
    let user = format!("{}\\{}", std::env::var("USERDOMAIN").unwrap_or_default(), std::env::var("USERNAME").unwrap_or_default());
    let trigger = if logon {
        format!("<LogonTrigger><Enabled>true</Enabled><UserId>{}</UserId><Delay>PT5S</Delay></LogonTrigger>", esc(&user))
    } else {
        String::new()
    };
    let args = if logon { "--from-task --tray" } else { "--from-task" };
    format!(
        r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <RegistrationInfo><Description>Starts TwinTunnel with administrator rights, without asking every time.</Description></RegistrationInfo>
  <Triggers>{trigger}</Triggers>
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
  <Actions Context="Author"><Exec><Command>{exe}</Command><Arguments>{args}</Arguments></Exec></Actions>
</Task>"#,
        user = esc(&user),
        exe = esc(exe),
    )
}

#[cfg(windows)]
fn create_task(name: &str, exe: &std::path::Path, logon: bool) -> anyhow::Result<()> {
    // schtasks reads the task as UTF-16 with a byte-order mark
    let xml = task_xml(&exe.to_string_lossy(), logon);
    let mut bytes = vec![0xFF, 0xFE];
    for u in xml.encode_utf16() {
        bytes.extend_from_slice(&u.to_le_bytes());
    }
    let path = std::env::temp_dir().join(format!("twintunnel-task-{}.xml", std::process::id()));
    std::fs::write(&path, bytes)?;
    let o = schtasks(&["/create", "/tn", name, "/xml", &path.to_string_lossy(), "/f"]);
    let _ = std::fs::remove_file(&path);
    let o = o?;
    anyhow::ensure!(o.status.success(), "couldn't create the {name} task: {}", String::from_utf8_lossy(&o.stderr).trim());
    Ok(())
}

/// Creates (or refreshes, e.g. after an update moved the exe) the tasks. Needs admin.
#[cfg(windows)]
pub fn install_tasks(start_at_signin: bool) -> anyhow::Result<()> {
    let exe = std::env::current_exe()?;
    create_task(TASK, &exe, false)?;
    set_start_at_signin_with(&exe, start_at_signin)
}

#[cfg(windows)]
fn set_start_at_signin_with(exe: &std::path::Path, on: bool) -> anyhow::Result<()> {
    if on {
        create_task(TASK_LOGON, exe, true)
    } else {
        if task_exists(TASK_LOGON) {
            let o = schtasks(&["/delete", "/tn", TASK_LOGON, "/f"])?;
            anyhow::ensure!(o.status.success(), "couldn't remove the sign-in task: {}", String::from_utf8_lossy(&o.stderr).trim());
        }
        Ok(())
    }
}

#[cfg(windows)]
pub fn set_start_at_signin(on: bool) -> anyhow::Result<()> {
    anyhow::ensure!(is_admin(), "Restart TwinTunnel as administrator to change this");
    set_start_at_signin_with(&std::env::current_exe()?, on)
}

/// Back to asking for administrator rights only when whole-PC mode needs them.
#[cfg(windows)]
pub fn remove_tasks() -> anyhow::Result<()> {
    anyhow::ensure!(is_admin(), "Restart TwinTunnel as administrator to change this");
    for t in [TASK, TASK_LOGON] {
        if task_exists(t) {
            let o = schtasks(&["/delete", "/tn", t, "/f"])?;
            anyhow::ensure!(o.status.success(), "couldn't remove the {t} task: {}", String::from_utf8_lossy(&o.stderr).trim());
        }
    }
    Ok(())
}

#[cfg(not(windows))]
pub fn task_exists(_name: &str) -> bool {
    false
}
#[cfg(not(windows))]
pub fn run_task() -> anyhow::Result<()> {
    anyhow::bail!("only on Windows")
}
#[cfg(not(windows))]
pub fn install_tasks(_start_at_signin: bool) -> anyhow::Result<()> {
    anyhow::bail!("only on Windows")
}
#[cfg(not(windows))]
pub fn set_start_at_signin(_on: bool) -> anyhow::Result<()> {
    anyhow::bail!("only on Windows")
}
#[cfg(not(windows))]
pub fn remove_tasks() -> anyhow::Result<()> {
    anyhow::bail!("only on Windows")
}
