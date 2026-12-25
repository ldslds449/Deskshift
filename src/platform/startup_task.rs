//! Start at sign-in with a Task Scheduler task.
//!
//! Windows runs the programs of the `Run` registry key one after another,
//! many seconds after sign-in. A task starts right away. Creating one for
//! the own sign-in needs no admin rights.

use anyhow::{Context, Result};
use std::path::{Path, PathBuf};
use windows::Win32::Foundation::ERROR_FILE_NOT_FOUND;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::System::TaskScheduler::{
    IExecAction, IRegisteredTask, ITaskFolder, ITaskService, TASK_CREATE_OR_UPDATE,
    TASK_LOGON_INTERACTIVE_TOKEN, TaskScheduler,
};
use windows::Win32::System::Variant::VARIANT;
use windows::core::{BSTR, Interface};

struct Scheduler {
    folder: ITaskFolder,
    /// `DOMAIN\user`
    user: String,
    /// Every user of this PC has a task of their own.
    task: BSTR,
}

impl Scheduler {
    fn connect() -> Result<Self> {
        crate::audio::win32::com_init();
        let none = VARIANT::default();
        unsafe {
            let service: ITaskService =
                CoCreateInstance(&TaskScheduler, None, CLSCTX_INPROC_SERVER)?;
            service.Connect(&none, &none, &none, &none)?;
            let name = String::from_utf16_lossy(&service.ConnectedUser()?);
            let domain = String::from_utf16_lossy(&service.ConnectedDomain()?);
            Ok(Self {
                folder: service.GetFolder(&BSTR::from("\\"))?,
                user: format!("{domain}\\{name}"),
                // Keep in sync with DeskShift.iss.
                task: BSTR::from(format!("DeskShift startup - {name}")),
            })
        }
    }

    fn get(&self) -> Result<Option<IRegisteredTask>> {
        match unsafe { self.folder.GetTask(&self.task) } {
            Ok(t) => Ok(Some(t)),
            Err(e) if e.code() == ERROR_FILE_NOT_FOUND.to_hresult() => Ok(None),
            Err(e) => Err(e).context("reading the startup task"),
        }
    }
}

/// The program the task starts, and whether the task is enabled.
fn target(task: &IRegisteredTask) -> Result<(PathBuf, bool)> {
    unsafe {
        let action: IExecAction = task.Definition()?.Actions()?.get_Item(1)?.cast()?;
        let mut path = BSTR::new();
        action.Path(&mut path)?;
        Ok((
            PathBuf::from(String::from_utf16_lossy(&path)),
            task.Enabled()?.as_bool(),
        ))
    }
}

pub fn current() -> Result<Option<(PathBuf, bool)>> {
    Scheduler::connect()?
        .get()?
        .as_ref()
        .map(target)
        .transpose()
}

/// Create the task, or replace the one of another copy.
pub fn create(exe: &Path) -> Result<()> {
    let s = Scheduler::connect()?;
    let none = VARIANT::default();
    let xml = xml(&s.user, &exe.display().to_string());
    unsafe {
        s.folder.RegisterTask(
            &s.task,
            &BSTR::from(xml),
            TASK_CREATE_OR_UPDATE.0,
            &none,
            &none,
            TASK_LOGON_INTERACTIVE_TOKEN,
            &none,
        )
    }
    .context("creating the startup task")?;
    Ok(())
}

pub fn remove() -> Result<()> {
    let s = Scheduler::connect()?;
    if s.get()?.is_some() {
        unsafe { s.folder.DeleteTask(&s.task, 0) }.context("removing the startup task")?;
    }
    Ok(())
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// The defaults would stop the program after three days, not start it on
/// battery power, and run it with a low priority.
fn xml(user: &str, exe: &str) -> String {
    let (user, exe) = (escape(user), escape(exe));
    format!(
        r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <RegistrationInfo>
    <Description>Starts DeskShift when you sign in. Change this in DeskShift under Settings.</Description>
  </RegistrationInfo>
  <Triggers>
    <LogonTrigger><UserId>{user}</UserId></LogonTrigger>
  </Triggers>
  <Principals>
    <Principal id="Author">
      <UserId>{user}</UserId>
      <LogonType>InteractiveToken</LogonType>
      <RunLevel>LeastPrivilege</RunLevel>
    </Principal>
  </Principals>
  <Settings>
    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
    <IdleSettings>
      <StopOnIdleEnd>false</StopOnIdleEnd>
      <RestartOnIdle>false</RestartOnIdle>
    </IdleSettings>
    <ExecutionTimeLimit>PT0S</ExecutionTimeLimit>
    <Priority>5</Priority>
  </Settings>
  <Actions Context="Author">
    <Exec><Command>{exe}</Command></Exec>
  </Actions>
</Task>"#
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn special_characters_in_paths_are_escaped() {
        let x = xml(r"PC\a&b", r"C:\R&D <x>\deskshift.exe");
        assert!(x.contains(r"<Command>C:\R&amp;D &lt;x&gt;\deskshift.exe</Command>"));
        assert_eq!(x.matches(r"<UserId>PC\a&amp;b</UserId>").count(), 2);
    }

    /// Windows checks the definition without storing anything.
    #[test]
    fn windows_accepts_the_definition() {
        use windows::Win32::System::TaskScheduler::TASK_VALIDATE_ONLY;
        let s = Scheduler::connect().unwrap();
        let none = VARIANT::default();
        let xml = BSTR::from(xml(&s.user, r"C:\R&D\deskshift.exe"));
        let name = BSTR::from("DeskShift test");
        unsafe {
            // Validation returns no task, which the bindings report as an
            // error with a success code.
            if let Err(e) = s.folder.RegisterTask(
                &name,
                &xml,
                TASK_VALIDATE_ONLY.0,
                &none,
                &none,
                TASK_LOGON_INTERACTIVE_TOKEN,
                &none,
            ) {
                assert!(e.code().is_ok(), "{e:?}");
            }
            assert!(s.folder.GetTask(&name).is_err());
        }
    }
}
