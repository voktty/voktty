use super::*;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::process::Command;
use std::ptr::{null, null_mut};
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::WAIT_OBJECT_0;
use windows_sys::Win32::System::JobObjects::IsProcessInJob;
use windows_sys::Win32::System::Threading::{
    CreateProcessW, DeleteProcThreadAttributeList, GetExitCodeProcess,
    InitializeProcThreadAttributeList, UpdateProcThreadAttribute, WaitForSingleObject,
    CREATE_NO_WINDOW, EXTENDED_STARTUPINFO_PRESENT, LPPROC_THREAD_ATTRIBUTE_LIST,
    PROCESS_INFORMATION, PROCESS_QUERY_INFORMATION, PROC_THREAD_ATTRIBUTE_JOB_LIST, STARTUPINFOEXW,
};

struct Attributes(LPPROC_THREAD_ATTRIBUTE_LIST);

impl Drop for Attributes {
    fn drop(&mut self) {
        unsafe { DeleteProcThreadAttributeList(self.0) };
    }
}

fn launch_leader(job: &ProcessJob, directory: &std::path::Path) -> io::Result<OwnedHandle> {
    let cwd: Vec<u16> = directory.as_os_str().encode_wide().chain([0]).collect();
    let exe: Vec<u16> = std::env::current_exe()?
        .as_os_str()
        .encode_wide()
        .chain([0])
        .collect();
    let mut args: Vec<u16> = format!(
        "fixture --ignored --exact {}::immediate_descendant\0",
        module_path!().split_once("::").unwrap().1
    )
    .encode_utf16()
    .collect();
    let mut bytes = 0;
    unsafe { InitializeProcThreadAttributeList(null_mut(), 1, 0, &mut bytes) };
    if bytes == 0 {
        return Err(io::Error::last_os_error());
    }
    let mut storage = vec![0usize; bytes.div_ceil(size_of::<usize>())];
    let list = storage.as_mut_ptr().cast();
    // The aligned storage and job handle must outlive the attribute list.
    unsafe {
        if InitializeProcThreadAttributeList(list, 1, 0, &mut bytes) == 0 {
            return Err(io::Error::last_os_error());
        }
        let attributes = Attributes(list);
        if UpdateProcThreadAttribute(
            attributes.0,
            0,
            PROC_THREAD_ATTRIBUTE_JOB_LIST as usize,
            std::ptr::from_ref(&job.handle).cast(),
            size_of::<HANDLE>(),
            null_mut(),
            null(),
        ) == 0
        {
            return Err(io::Error::last_os_error());
        }
        let mut startup = STARTUPINFOEXW::default();
        startup.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
        startup.lpAttributeList = attributes.0;
        let mut process = PROCESS_INFORMATION::default();
        if CreateProcessW(
            exe.as_ptr(),
            args.as_mut_ptr(),
            null(),
            null(),
            FALSE,
            EXTENDED_STARTUPINFO_PRESENT | CREATE_NO_WINDOW,
            null(),
            cwd.as_ptr(),
            &startup.StartupInfo,
            &mut process,
        ) == 0
        {
            return Err(io::Error::last_os_error());
        }
        CloseHandle(process.hThread);
        Ok(OwnedHandle::from_raw_handle(process.hProcess))
    }
}

#[test]
#[ignore = "launched by the job creation test"]
fn immediate_descendant() {
    let status = Command::new(std::env::current_exe().unwrap())
        .args(["--ignored", "--exact"])
        .arg(format!(
            "{}::report_membership",
            module_path!().split_once("::").unwrap().1
        ))
        .status()
        .unwrap();
    assert!(status.success());
}

fn wait_until(mut ready: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !ready() {
        assert!(Instant::now() < deadline, "job fixture timed out");
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
#[ignore = "launched by the immediate descendant fixture"]
fn report_membership() {
    assert!(std::path::Path::new("probe").exists());
    std::fs::write("pid.tmp", std::process::id().to_string()).unwrap();
    std::fs::rename("pid.tmp", "pid").unwrap();
    wait_until(|| std::path::Path::new("release").exists());
}

#[test]
fn creation_assigns_leader_and_immediate_descendant_without_a_gate() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    std::fs::write(root.join("probe"), []).unwrap();
    let job = ProcessJob::create().unwrap();
    assert_eq!(job.process_counts().unwrap(), (0, 0));
    let leader = launch_leader(&job, root).unwrap();
    // Check both live processes directly. Job accounting can include auxiliary processes.
    let path = root.join("pid");
    wait_until(|| path.exists());
    let pid = std::fs::read_to_string(path).unwrap().parse().unwrap();
    let handle = unsafe { OpenProcess(PROCESS_QUERY_INFORMATION, FALSE, pid) };
    assert!(!handle.is_null(), "{}", io::Error::last_os_error());
    let descendant = unsafe { OwnedHandle::from_raw_handle(handle) };
    for process in [&leader, &descendant] {
        let mut member = FALSE;
        let ok = unsafe { IsProcessInJob(process.as_raw_handle(), job.handle, &mut member) };
        assert_ne!(ok, FALSE, "{}", io::Error::last_os_error());
        assert_ne!(member, FALSE);
    }
    std::fs::write(root.join("release"), []).unwrap();
    let mut code = 0;
    unsafe {
        assert_eq!(
            WaitForSingleObject(leader.as_raw_handle(), 10_000),
            WAIT_OBJECT_0
        );
        assert_ne!(GetExitCodeProcess(leader.as_raw_handle(), &mut code), 0);
    }
    assert_eq!(code, 0);
    wait_until(|| job.active_processes().unwrap() == 0);
}
