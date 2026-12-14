//! Windows pipes, job objects and process launch for headless Chrome.
use super::*;
use std::{
    ffi::c_void,
    os::windows::{
        ffi::OsStrExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle, RawHandle},
    },
};
type Handle = *mut c_void;
const PROC_THREAD_ATTRIBUTE_JOB_LIST: usize = 0x0002000D;
#[repr(C)]
struct Security {
    size: u32,
    descriptor: Handle,
    inherit: i32,
}
#[repr(C)]
struct Startup {
    cb: u32,
    reserved: *mut u16,
    desktop: *mut u16,
    title: *mut u16,
    x: u32,
    y: u32,
    x_size: u32,
    y_size: u32,
    x_chars: u32,
    y_chars: u32,
    fill: u32,
    flags: u32,
    show: u16,
    cb_reserved2: u16,
    reserved2: *mut u8,
    stdin: Handle,
    stdout: Handle,
    stderr: Handle,
}
#[repr(C)]
struct StartupEx {
    startup: Startup,
    attributes: Handle,
}
struct Attributes {
    storage: Vec<usize>,
}
impl Attributes {
    fn for_handles(handles: &mut [Handle], job_handle: &mut RawHandle) -> Result<Self> {
        let mut size = 0;
        unsafe {
            InitializeProcThreadAttributeList(std::ptr::null_mut(), 2, 0, &mut size);
        }
        if size == 0 {
            return Err(error());
        }
        let mut storage = vec![0usize; size.div_ceil(std::mem::size_of::<usize>())];
        if unsafe {
            InitializeProcThreadAttributeList(storage.as_mut_ptr().cast(), 2, 0, &mut size)
        } == 0
        {
            return Err(error());
        }
        let mut attributes = Self { storage };
        if unsafe {
            UpdateProcThreadAttribute(
                attributes.as_mut_ptr(),
                0,
                0x00020002,
                handles.as_mut_ptr().cast(),
                std::mem::size_of_val(handles),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        } == 0
        {
            return Err(error());
        }
        if unsafe {
            UpdateProcThreadAttribute(
                attributes.as_mut_ptr(),
                0,
                PROC_THREAD_ATTRIBUTE_JOB_LIST,
                (job_handle as *mut RawHandle).cast(),
                std::mem::size_of::<RawHandle>(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        } == 0
        {
            return Err(error());
        }
        Ok(attributes)
    }
    fn as_mut_ptr(&mut self) -> Handle {
        self.storage.as_mut_ptr().cast()
    }
}
impl Drop for Attributes {
    fn drop(&mut self) {
        unsafe {
            DeleteProcThreadAttributeList(self.as_mut_ptr());
        }
    }
}
#[repr(C)]
struct ProcessInfo {
    process: Handle,
    thread: Handle,
    pid: u32,
    tid: u32,
}
#[repr(C)]
struct BasicLimits {
    process_time: i64,
    job_time: i64,
    flags: u32,
    minimum_working_set: usize,
    maximum_working_set: usize,
    active_processes: u32,
    affinity: usize,
    priority: u32,
    scheduling: u32,
}
#[repr(C)]
struct ExtendedLimits {
    basic: BasicLimits,
    io: [u64; 6],
    process_memory: usize,
    job_memory: usize,
    peak_process_memory: usize,
    peak_job_memory: usize,
}
#[repr(C)]
struct JobProcessIds {
    assigned_processes: u32,
    process_ids_in_list: u32,
    ids: [usize; 1024],
}
#[link(name = "kernel32")]
unsafe extern "system" {
    fn CreateJobObjectW(security: Handle, name: *const u16) -> Handle;
    fn SetInformationJobObject(job: Handle, class: i32, info: Handle, size: u32) -> i32;
    fn IsProcessInJob(process: Handle, job: Handle, result: *mut i32) -> i32;
    fn AssignProcessToJobObject(job: Handle, process: Handle) -> i32;
    fn TerminateJobObject(job: Handle, code: u32) -> i32;
    fn QueryInformationJobObject(
        job: Handle,
        class: i32,
        info: Handle,
        size: u32,
        returned_size: *mut u32,
    ) -> i32;
    fn ResumeThread(thread: Handle) -> u32;
    fn InitializeProcThreadAttributeList(
        list: Handle,
        count: u32,
        flags: u32,
        size: *mut usize,
    ) -> i32;
    fn UpdateProcThreadAttribute(
        list: Handle,
        flags: u32,
        attribute: usize,
        value: Handle,
        size: usize,
        previous: Handle,
        returned_size: *mut usize,
    ) -> i32;
    fn DeleteProcThreadAttributeList(list: Handle);
    fn CreatePipe(read: *mut Handle, write: *mut Handle, security: *mut Security, size: u32)
        -> i32;
    fn SetHandleInformation(handle: Handle, mask: u32, flags: u32) -> i32;
    fn CreateProcessW(
        application: *const u16,
        command: *mut u16,
        process_security: Handle,
        thread_security: Handle,
        inherit: i32,
        flags: u32,
        environment: Handle,
        directory: *const u16,
        startup: *mut Startup,
        info: *mut ProcessInfo,
    ) -> i32;
    fn PeekNamedPipe(
        pipe: Handle,
        buffer: Handle,
        size: u32,
        read: *mut u32,
        available: *mut u32,
        remaining: *mut u32,
    ) -> i32;
    fn CancelSynchronousIo(thread: Handle) -> i32;
    fn TerminateProcess(process: Handle, code: u32) -> i32;
    fn WaitForSingleObject(handle: Handle, milliseconds: u32) -> u32;
}
fn error() -> String {
    std::io::Error::last_os_error().to_string()
}
fn pipe() -> Result<(fs::File, fs::File)> {
    let mut security = Security {
        size: std::mem::size_of::<Security>() as u32,
        descriptor: std::ptr::null_mut(),
        inherit: 1,
    };
    let (mut read, mut write) = (std::ptr::null_mut(), std::ptr::null_mut());
    if unsafe { CreatePipe(&mut read, &mut write, &mut security, 65536) } == 0 {
        return Err(error());
    }
    Ok(unsafe {
        (
            fs::File::from_raw_handle(read),
            fs::File::from_raw_handle(write),
        )
    })
}
fn quote(value: &std::ffi::OsStr) -> Vec<u16> {
    let mut out = vec![34];
    let mut slashes = 0;
    for c in value.encode_wide() {
        if c == 92 {
            slashes += 1;
            continue;
        }
        out.extend(std::iter::repeat_n(
            92,
            if c == 34 { slashes * 2 + 1 } else { slashes },
        ));
        slashes = 0;
        out.push(c);
    }
    out.extend(std::iter::repeat_n(92, slashes * 2));
    out.push(34);
    out
}
pub(super) struct CaptureChannel {
    read: fs::File,
    write: fs::File,
    pending: std::collections::VecDeque<u8>,
}
pub(super) struct ChromeProcess {
    handle: OwnedHandle,
    job: OwnedHandle,
}
impl CaptureChannel {
    pub(super) fn spawn(mut command: Command) -> Result<(Self, ChromeProcess)> {
        crate::child_env::screenshot_env(&mut command);
        command.arg("--remote-debugging-pipe");
        let (child_read, write) = pipe()?;
        let (read, child_write) = pipe()?;
        for parent in [&read, &write] {
            if unsafe { SetHandleInformation(parent.as_raw_handle(), 1, 0) } == 0 {
                return Err(error());
            }
        }
        let mut block = build_windows_crt_fd_block(
            child_read.as_raw_handle() as usize,
            child_write.as_raw_handle() as usize,
        );
        let mut inherited = [child_read.as_raw_handle(), child_write.as_raw_handle()];
        let raw_job = unsafe { CreateJobObjectW(std::ptr::null_mut(), std::ptr::null()) };
        if raw_job.is_null() {
            return Err(error());
        }
        let job = unsafe { OwnedHandle::from_raw_handle(raw_job) };
        let mut limits: ExtendedLimits = unsafe { std::mem::zeroed() };
        limits.basic.flags = 0x2000 | 0x200; // KILL_ON_JOB_CLOSE | JOB_MEMORY
        limits.job_memory = MAX_CHROME_RSS_BYTES as usize;
        if unsafe {
            SetInformationJobObject(
                job.as_raw_handle(),
                9,
                (&mut limits as *mut ExtendedLimits).cast(),
                std::mem::size_of::<ExtendedLimits>() as u32,
            )
        } == 0
        {
            return Err(error());
        }
        // Attach at creation so a launcher crash cannot orphan the suspended renderer.
        // Both attribute values stay on the stack until the list is deleted.
        let mut job_handle = job.as_raw_handle();
        let mut attributes = Attributes::for_handles(&mut inherited, &mut job_handle)?;
        let mut startup: StartupEx = unsafe { std::mem::zeroed() };
        startup.startup.cb = std::mem::size_of::<StartupEx>() as u32;
        startup.startup.cb_reserved2 = block.len() as u16;
        startup.startup.reserved2 = block.as_mut_ptr();
        startup.attributes = attributes.as_mut_ptr();
        // No console or inherited standard streams; only CDP descriptors are used.
        let application: Vec<_> = command.get_program().encode_wide().chain(Some(0)).collect();
        let mut line = quote(command.get_program());
        for arg in command.get_args() {
            line.push(32);
            line.extend(quote(arg));
        }
        line.push(0);
        // CreateProcessW receives only the explicit environment installed above.
        let env: std::collections::BTreeMap<_, _> = command
            .get_envs()
            .filter_map(|(key, value)| Some((key.to_string_lossy().to_uppercase(), (key, value?))))
            .collect();
        let mut environment = Vec::<u16>::new();
        for (_, (key, value)) in env {
            environment.extend(key.encode_wide());
            environment.push(61);
            environment.extend(value.encode_wide());
            environment.push(0);
        }
        environment.push(0);
        if environment.len() == 1 {
            environment.push(0);
        }
        let directory = command.get_current_dir().map(|p| {
            p.as_os_str()
                .encode_wide()
                .chain(Some(0))
                .collect::<Vec<_>>()
        });
        let mut info: ProcessInfo = unsafe { std::mem::zeroed() };
        if unsafe {
            CreateProcessW(
                application.as_ptr(),
                line.as_mut_ptr(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                1,
                0x08000000 | 0x400 | 0x00080000 | 0x4,
                environment.as_mut_ptr().cast(),
                directory.as_ref().map_or(std::ptr::null(), |d| d.as_ptr()),
                &mut startup.startup,
                &mut info,
            )
        } == 0
        {
            return Err(format!("Could not start screenshot renderer: {}", error()));
        }
        drop(attributes);
        let handle = unsafe { OwnedHandle::from_raw_handle(info.process) };
        let thread = unsafe { OwnedHandle::from_raw_handle(info.thread) };
        let mut in_job = 0;
        if unsafe { IsProcessInJob(handle.as_raw_handle(), job.as_raw_handle(), &mut in_job) } == 0
            || (in_job == 0
                && unsafe { AssignProcessToJobObject(job.as_raw_handle(), handle.as_raw_handle()) }
                    == 0)
        {
            let assignment_error = error();
            if unsafe { TerminateProcess(handle.as_raw_handle(), 1) } == 0 {
                return Err(format!(
                    "{assignment_error}; could not terminate unassigned renderer: {}",
                    error()
                ));
            }
            wait_for_renderer(handle.as_raw_handle(), Duration::from_secs(2))
                .map_err(|cleanup| format!("{assignment_error}; {cleanup}"))?;
            return Err(assignment_error);
        }
        let process = ChromeProcess { handle, job };
        if unsafe { ResumeThread(thread.as_raw_handle()) } == u32::MAX {
            let resume_error = error();
            process.teardown()?;
            return Err(resume_error);
        }
        drop(thread);
        drop((child_read, child_write));
        Ok((
            Self {
                read,
                write,
                pending: Default::default(),
            },
            process,
        ))
    }
    pub(super) fn send(&mut self, value: &Value, deadline: std::time::Instant) -> Result<()> {
        use std::io::Write;
        let mut message = serde_json::to_vec(value).map_err(|e| e.to_string())?;
        if message.len() > MAX_CDP_MESSAGE {
            return Err("Renderer command exceeds the message limit.".into());
        }
        message.push(0);
        let mut file = self.write.try_clone().map_err(|e| e.to_string())?;
        let thread = std::thread::spawn(move || file.write_all(&message));
        // Synchronous anonymous-pipe writes can block. Cancel the owning thread's
        // pending I/O at the deadline and join it before releasing any handles.
        let mut expired = false;
        while !thread.is_finished() {
            if std::time::Instant::now() >= deadline {
                expired = true;
                unsafe {
                    CancelSynchronousIo(thread.as_raw_handle());
                }
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        let result = thread.join().map_err(|_| "Renderer pipe writer failed.")?;
        if expired {
            return Err("Design screenshot timed out.".into());
        }
        result.map_err(|e| e.to_string())
    }
    pub(super) fn receive(&mut self, deadline: std::time::Instant) -> Result<Value> {
        use std::io::Read;
        let mut message = Vec::new();
        loop {
            if std::time::Instant::now() >= deadline {
                return Err("Design screenshot timed out.".into());
            }
            while let Some(byte) = self.pending.pop_front() {
                if byte == 0 {
                    return serde_json::from_slice(&message).map_err(|e| e.to_string());
                }
                if message.len() == MAX_CDP_MESSAGE {
                    return Err("Renderer response exceeds the 12 MiB message limit.".into());
                }
                message.push(byte);
            }
            let mut available = 0;
            if unsafe {
                PeekNamedPipe(
                    self.read.as_raw_handle(),
                    std::ptr::null_mut(),
                    0,
                    std::ptr::null_mut(),
                    &mut available,
                    std::ptr::null_mut(),
                )
            } == 0
            {
                return Err(error());
            }
            if available == 0 {
                std::thread::sleep(Duration::from_millis(1));
                continue;
            }
            let mut bytes = [0; 8192];
            let count = (available as usize).min(bytes.len());
            let n = self
                .read
                .read(&mut bytes[..count])
                .map_err(|e| e.to_string())?;
            if n == 0 {
                return Err("Renderer closed before capture.".into());
            }
            self.pending.extend(&bytes[..n]);
        }
    }
}
fn wait_for_renderer(handle: Handle, timeout: Duration) -> Result<()> {
    const WAIT_OBJECT_0: u32 = 0;
    const WAIT_TIMEOUT: u32 = 258;
    const WAIT_FAILED: u32 = u32::MAX;

    match unsafe { WaitForSingleObject(handle, timeout.as_millis() as u32) } {
        WAIT_OBJECT_0 => Ok(()),
        WAIT_TIMEOUT => Err("Timed out waiting for the renderer process.".into()),
        WAIT_FAILED => Err(format!(
            "Could not wait for the renderer process: {}",
            error()
        )),
        status => Err(format!("Unexpected renderer process wait status: {status}")),
    }
}
impl ChromeProcess {
    pub(super) fn finish<T>(self, captured: Result<T>) -> Result<T> {
        self.teardown()?;
        captured
    }

    fn teardown(&self) -> Result<()> {
        const JOB_OBJECT_BASIC_PROCESS_ID_LIST: i32 = 3;
        // Closing the job handle also enforces KILL_ON_JOB_CLOSE on early errors.
        let job = self.job.as_raw_handle();
        let timeout = Duration::from_secs(2);
        let deadline = std::time::Instant::now() + timeout;
        if unsafe { TerminateJobObject(job, 1) } == 0 {
            return Err(format!("Could not terminate renderer job: {}", error()));
        }
        let remaining = deadline.saturating_duration_since(std::time::Instant::now());
        wait_for_renderer(self.handle.as_raw_handle(), remaining)?;

        loop {
            let mut processes = JobProcessIds {
                assigned_processes: 0,
                process_ids_in_list: 0,
                ids: [0; 1024],
            };
            if unsafe {
                QueryInformationJobObject(
                    job,
                    JOB_OBJECT_BASIC_PROCESS_ID_LIST,
                    (&mut processes as *mut JobProcessIds).cast(),
                    std::mem::size_of::<JobProcessIds>() as u32,
                    std::ptr::null_mut(),
                )
            } == 0
            {
                return Err(format!(
                    "Could not query renderer job processes: {}",
                    error()
                ));
            }
            if processes.process_ids_in_list == 0 {
                return Ok(());
            }
            let remaining = deadline.saturating_duration_since(std::time::Instant::now());
            if remaining.is_zero() {
                return Err("Renderer job still has processes after teardown deadline.".into());
            }
            std::thread::sleep(remaining.min(Duration::from_millis(10)));
        }
    }
}
