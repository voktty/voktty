use super::*;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::process::Command;
use std::ptr::{null, null_mut};
use windows_sys::Win32::Foundation::WAIT_OBJECT_0;
use windows_sys::Win32::System::Threading::{
    CreateProcessW, DeleteProcThreadAttributeList, GetExitCodeProcess,
    InitializeProcThreadAttributeList, UpdateProcThreadAttribute, WaitForSingleObject,
    CREATE_NO_WINDOW, EXTENDED_STARTUPINFO_PRESENT, LPPROC_THREAD_ATTRIBUTE_LIST,
    PROCESS_INFORMATION, PROC_THREAD_ATTRIBUTE_JOB_LIST, STARTUPINFOEXW,
};

struct Attributes(LPPROC_THREAD_ATTRIBUTE_LIST);

impl Drop for Attributes {
    fn drop(&mut self) {
        unsafe { DeleteProcThreadAttributeList(self.0) };
    }
}

fn launch_leader(job: &ProcessJob) -> io::Result<OwnedHandle> {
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
            null(),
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
        .args(["--list", "--exact", "no_matching_test"])
        .status()
        .unwrap();
    assert!(status.success());
}

#[test]
fn creation_assigns_leader_and_immediate_descendant_without_a_gate() {
    let job = ProcessJob::create().unwrap();
    assert_eq!(job.process_counts().unwrap(), (0, 0));
    let leader = launch_leader(&job).unwrap();
    let mut code = 0;
    unsafe {
        assert_eq!(
            WaitForSingleObject(leader.as_raw_handle(), 10_000),
            WAIT_OBJECT_0
        );
        assert_ne!(GetExitCodeProcess(leader.as_raw_handle(), &mut code), 0);
    }
    assert_eq!(code, 0);
    assert_eq!(job.process_counts().unwrap(), (2, 0));
}
