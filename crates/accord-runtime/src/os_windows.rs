//! Windows-specific OS runtime helpers: CSPRNG, retry-wrapped filesystem
//! operations, and Job-Object process-tree execution with zero-polling waits.

use std::ffi::{c_char, c_void};
use std::fs;
use std::hash::{BuildHasher, RandomState};
use std::io::{self, Read};
use std::os::windows::fs::MetadataExt;
use std::os::windows::io::AsRawHandle;
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::ptr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicPtr, AtomicU8, AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use super::{POST_EXIT_GRACE, PROCESS_CAPTURE_LIMIT, ProcessOutcome};
use crate::holdable;

const CREATE_SUSPENDED: u32 = 0x0000_0004;
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const JOB_OBJECT_EXTENDED_LIMIT_INFORMATION_CLASS: u32 = 9;
const JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE: u32 = 0x0000_2000;
const WAIT_OBJECT_0: u32 = 0x0000_0000;
const WAIT_TIMEOUT: u32 = 0x0000_0102;
const LOAD_LIBRARY_SEARCH_SYSTEM32: u32 = 0x0000_0800;
const FILE_ATTRIBUTE_READONLY: u32 = 0x0000_0001;
const ERROR_ACCESS_DENIED: i32 = 5;
const ERROR_SHARING_VIOLATION: i32 = 32;
const ERROR_DIR_NOT_EMPTY: i32 = 145;

const RETRY_LIMIT: Duration = Duration::from_millis(2000);
const RETRY_DELAYS_MS: &[u64] = &[5, 10, 20, 50];

#[repr(C)]
struct JobObjectBasicLimitInformation {
    per_process_user_time_limit: i64,
    per_job_user_time_limit: i64,
    limit_flags: u32,
    minimum_working_set_size: usize,
    maximum_working_set_size: usize,
    active_process_limit: u32,
    affinity: usize,
    priority_class: u32,
    scheduling_class: u32,
}

#[repr(C)]
struct IoCounters {
    read_operation_count: u64,
    write_operation_count: u64,
    other_operation_count: u64,
    read_transfer_count: u64,
    write_transfer_count: u64,
    other_transfer_count: u64,
}

#[repr(C)]
struct JobObjectExtendedLimitInformation {
    basic_limit_information: JobObjectBasicLimitInformation,
    io_info: IoCounters,
    process_memory_limit: usize,
    job_memory_limit: usize,
    peak_process_memory_used: usize,
    peak_job_memory_used: usize,
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn CreateJobObjectW(lp_job_attributes: *mut c_void, lp_name: *const u16) -> *mut c_void;
    fn SetInformationJobObject(
        h_job: *mut c_void,
        job_object_information_class: u32,
        lp_job_object_information: *const c_void,
        cb_job_object_information_length: u32,
    ) -> i32;
    fn AssignProcessToJobObject(h_job: *mut c_void, h_process: *mut c_void) -> i32;
    fn TerminateJobObject(h_job: *mut c_void, u_exit_code: u32) -> i32;
    fn CloseHandle(h_object: *mut c_void) -> i32;
    fn CreateEventW(
        lp_event_attributes: *mut c_void,
        b_manual_reset: i32,
        b_initial_state: i32,
        lp_name: *const u16,
    ) -> *mut c_void;
    fn SetEvent(h_event: *mut c_void) -> i32;
    fn WaitForMultipleObjects(
        n_count: u32,
        lp_handles: *const *mut c_void,
        b_wait_all: i32,
        dw_milliseconds: u32,
    ) -> u32;
    fn WaitForSingleObject(h_handle: *mut c_void, dw_milliseconds: u32) -> u32;
    fn CancelSynchronousIo(h_thread: *mut c_void) -> i32;
    fn GetModuleHandleW(lp_module_name: *const u16) -> *mut c_void;
    fn LoadLibraryExW(
        lp_lib_file_name: *const u16,
        h_file: *mut c_void,
        dw_flags: u32,
    ) -> *mut c_void;
    fn GetProcAddress(h_module: *mut c_void, lp_proc_name: *const c_char) -> *mut c_void;
}

/// RAII wrapper around a Win32 `HANDLE`.
struct OwnedHandle(*mut c_void);

unsafe impl Send for OwnedHandle {}
unsafe impl Sync for OwnedHandle {}

impl OwnedHandle {
    fn new(raw: *mut c_void) -> Option<Self> {
        if raw.is_null() { None } else { Some(Self(raw)) }
    }

    fn raw(&self) -> *mut c_void {
        self.0
    }
}

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        unsafe {
            CloseHandle(self.0);
        }
    }
}

const UNAVAILABLE: *mut c_void = ptr::dangling_mut::<c_void>();

type ProcessPrngFn = unsafe extern "system" fn(*mut u8, usize) -> i32;
type NtResumeProcessFn = unsafe extern "system" fn(*mut c_void) -> i32;

static PROCESS_PRNG: AtomicPtr<c_void> = AtomicPtr::new(ptr::null_mut());
static NT_RESUME_PROCESS: AtomicPtr<c_void> = AtomicPtr::new(ptr::null_mut());
static FALLBACK_COUNTER: AtomicU64 = AtomicU64::new(1);

fn resolve_process_prng() -> Option<ProcessPrngFn> {
    let cached = PROCESS_PRNG.load(Ordering::Acquire);
    if cached == UNAVAILABLE {
        return None;
    }
    if !cached.is_null() {
        return Some(unsafe { std::mem::transmute::<*mut c_void, ProcessPrngFn>(cached) });
    }
    let dll: Vec<u16> = "bcryptprimitives.dll\0".encode_utf16().collect();
    let proc = unsafe {
        let module = LoadLibraryExW(dll.as_ptr(), ptr::null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32);
        if module.is_null() {
            ptr::null_mut()
        } else {
            GetProcAddress(module, c"ProcessPrng".as_ptr())
        }
    };
    if proc.is_null() {
        PROCESS_PRNG.store(UNAVAILABLE, Ordering::Release);
        None
    } else {
        PROCESS_PRNG.store(proc, Ordering::Release);
        Some(unsafe { std::mem::transmute::<*mut c_void, ProcessPrngFn>(proc) })
    }
}

fn resolve_nt_resume_process() -> Option<NtResumeProcessFn> {
    let cached = NT_RESUME_PROCESS.load(Ordering::Acquire);
    if cached == UNAVAILABLE {
        return None;
    }
    if !cached.is_null() {
        return Some(unsafe { std::mem::transmute::<*mut c_void, NtResumeProcessFn>(cached) });
    }
    let dll: Vec<u16> = "ntdll.dll\0".encode_utf16().collect();
    let proc = unsafe {
        let module = GetModuleHandleW(dll.as_ptr());
        if module.is_null() {
            ptr::null_mut()
        } else {
            GetProcAddress(module, c"NtResumeProcess".as_ptr())
        }
    };
    if proc.is_null() {
        NT_RESUME_PROCESS.store(UNAVAILABLE, Ordering::Release);
        None
    } else {
        NT_RESUME_PROCESS.store(proc, Ordering::Release);
        Some(unsafe { std::mem::transmute::<*mut c_void, NtResumeProcessFn>(proc) })
    }
}

/// Fills `buf` with 16 OS-random bytes via `bcryptprimitives.dll!ProcessPrng`,
/// falling back to process-unique hashing only if the system DLL is absent.
pub(super) fn fill_random_bytes(buf: &mut [u8; 16]) {
    if let Some(prng) = resolve_process_prng()
        && unsafe { prng(buf.as_mut_ptr(), buf.len()) } != 0
    {
        return;
    }
    let seq = FALLBACK_COUNTER.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id();
    let a = RandomState::new().hash_one((pid, seq, 0u8));
    let b = RandomState::new().hash_one((pid, seq, 1u8));
    buf[..8].copy_from_slice(&a.to_le_bytes());
    buf[8..].copy_from_slice(&b.to_le_bytes());
}

fn retry_windows<F>(mut op: F, retryable: impl Fn(&io::Error) -> bool) -> io::Result<()>
where
    F: FnMut() -> io::Result<()>,
{
    let start = Instant::now();
    let mut attempt = 0usize;
    loop {
        match op() {
            Ok(()) => return Ok(()),
            Err(err) => {
                if !retryable(&err) || start.elapsed() >= RETRY_LIMIT {
                    return Err(err);
                }
                let delay_ms = RETRY_DELAYS_MS[attempt.min(RETRY_DELAYS_MS.len() - 1)];
                attempt += 1;
                thread::sleep(Duration::from_millis(delay_ms));
            }
        }
    }
}

/// Atomically replaces `dst` with `src`, retrying transient Defender/indexer
/// sharing locks (`ERROR_ACCESS_DENIED` / `ERROR_SHARING_VIOLATION`) unless
/// `dst` itself has `FILE_ATTRIBUTE_READONLY`.
pub(super) fn replace_file(src: &Path, dst: &Path) -> io::Result<()> {
    retry_windows(
        || fs::rename(src, dst),
        |err| match err.raw_os_error() {
            Some(ERROR_SHARING_VIOLATION) => true,
            Some(ERROR_ACCESS_DENIED) => {
                let readonly = fs::symlink_metadata(dst)
                    .map(|m| (m.file_attributes() & FILE_ATTRIBUTE_READONLY) != 0)
                    .unwrap_or(false);
                !readonly
            }
            _ => false,
        },
    )
}

/// Recursively deletes `path`, retrying transient Windows AV and post-kill
/// handle teardown races (`ERROR_ACCESS_DENIED`, `ERROR_SHARING_VIOLATION`,
/// `ERROR_DIR_NOT_EMPTY`).
pub(super) fn remove_dir_all(path: &str) -> io::Result<()> {
    retry_windows(
        || fs::remove_dir_all(path),
        |err| {
            matches!(
                err.raw_os_error(),
                Some(ERROR_ACCESS_DENIED | ERROR_SHARING_VIOLATION | ERROR_DIR_NOT_EMPTY)
            )
        },
    )
}

fn create_kill_on_close_job() -> Option<OwnedHandle> {
    let job = OwnedHandle::new(unsafe { CreateJobObjectW(ptr::null_mut(), ptr::null()) })?;
    let info = JobObjectExtendedLimitInformation {
        basic_limit_information: JobObjectBasicLimitInformation {
            per_process_user_time_limit: 0,
            per_job_user_time_limit: 0,
            limit_flags: JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
            minimum_working_set_size: 0,
            maximum_working_set_size: 0,
            active_process_limit: 0,
            affinity: 0,
            priority_class: 0,
            scheduling_class: 0,
        },
        io_info: IoCounters {
            read_operation_count: 0,
            write_operation_count: 0,
            other_operation_count: 0,
            read_transfer_count: 0,
            write_transfer_count: 0,
            other_transfer_count: 0,
        },
        process_memory_limit: 0,
        job_memory_limit: 0,
        peak_process_memory_used: 0,
        peak_job_memory_used: 0,
    };
    let ok = unsafe {
        SetInformationJobObject(
            job.raw(),
            JOB_OBJECT_EXTENDED_LIMIT_INFORMATION_CLASS,
            (&raw const info).cast::<c_void>(),
            size_of::<JobObjectExtendedLimitInformation>() as u32,
        )
    };
    if ok == 0 { None } else { Some(job) }
}

fn create_manual_event() -> Option<OwnedHandle> {
    OwnedHandle::new(unsafe { CreateEventW(ptr::null_mut(), 1, 0, ptr::null()) })
}

struct PipeSync {
    overflow: OwnedHandle,
    done: OwnedHandle,
    remaining: AtomicU8,
    failed: AtomicBool,
}

enum PipeResult {
    Ok(Vec<u8>),
    Failed,
}

fn spawn_pipe_reader(
    pipe: impl Read + Send + 'static,
    sync: Arc<PipeSync>,
) -> io::Result<thread::JoinHandle<PipeResult>> {
    thread::Builder::new().spawn(move || {
        let mut data = Vec::new();
        let res = match pipe.take(PROCESS_CAPTURE_LIMIT + 1).read_to_end(&mut data) {
            Ok(_) if data.len() as u64 <= PROCESS_CAPTURE_LIMIT => PipeResult::Ok(data),
            _ => {
                sync.failed.store(true, Ordering::Release);
                unsafe {
                    SetEvent(sync.overflow.raw());
                }
                PipeResult::Failed
            }
        };
        if sync.remaining.fetch_sub(1, Ordering::AcqRel) == 1 {
            unsafe {
                SetEvent(sync.done.raw());
            }
        }
        res
    })
}

fn remaining_ms(deadline: Instant) -> u32 {
    let rem = deadline.saturating_duration_since(Instant::now());
    let ms = rem.as_millis();
    if ms >= u128::from(u32::MAX - 1) {
        u32::MAX - 1
    } else {
        ms as u32
    }
}

fn terminate_and_cleanup(
    job: &OwnedHandle,
    child: &mut Child,
    sync: &PipeSync,
    out_handle: thread::JoinHandle<PipeResult>,
    err_handle: thread::JoinHandle<PipeResult>,
) {
    unsafe {
        TerminateJobObject(job.raw(), 1);
    }
    let _ = child.wait();
    // Wait briefly for pipes to observe EOF after the job dies; if a handle is
    // somehow still held outside the job, unblock the synchronous reads.
    let wait = unsafe { WaitForSingleObject(sync.done.raw(), 200) };
    if wait != WAIT_OBJECT_0 {
        unsafe {
            CancelSynchronousIo(out_handle.as_raw_handle());
            CancelSynchronousIo(err_handle.as_raw_handle());
        }
    }
    let _ = out_handle.join();
    let _ = err_handle.join();
}

/// Runs `program` inside a Job Object (`CREATE_SUSPENDED` -> assign ->
/// `NtResumeProcess`) with zero-polling `WaitForMultipleObjects` and bounded
/// post-exit pipe draining.
pub(super) fn run_process(
    program: &str,
    args: &[&str],
    cwd: &str,
    timeout: Duration,
) -> ProcessOutcome {
    // Reject Windows batch files so Command never invokes cmd.exe implicitly.
    if program
        .trim_end_matches([' ', '.'])
        .rsplit_once('.')
        .is_some_and(|(_, ext)| ext.eq_ignore_ascii_case("cmd") || ext.eq_ignore_ascii_case("bat"))
    {
        return ProcessOutcome::LaunchFailed;
    }
    let Some(resume_process) = resolve_nt_resume_process() else {
        return ProcessOutcome::LaunchFailed;
    };
    let Some(job) = create_kill_on_close_job() else {
        return ProcessOutcome::LaunchFailed;
    };
    let Ok(mut child) = Command::new(program)
        .args(args)
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .creation_flags(CREATE_SUSPENDED | CREATE_NO_WINDOW)
        .spawn()
    else {
        return ProcessOutcome::LaunchFailed;
    };
    let process_handle = child.as_raw_handle();
    if unsafe { AssignProcessToJobObject(job.raw(), process_handle) } == 0 {
        let _ = child.kill();
        let _ = child.wait();
        return ProcessOutcome::LaunchFailed;
    }
    if unsafe { resume_process(process_handle) } < 0 {
        unsafe {
            TerminateJobObject(job.raw(), 1);
        }
        let _ = child.wait();
        return ProcessOutcome::LaunchFailed;
    }

    let Some(overflow) = create_manual_event() else {
        unsafe {
            TerminateJobObject(job.raw(), 1);
        }
        let _ = child.wait();
        return ProcessOutcome::CaptureFailed;
    };
    let Some(done) = create_manual_event() else {
        unsafe {
            TerminateJobObject(job.raw(), 1);
        }
        let _ = child.wait();
        return ProcessOutcome::CaptureFailed;
    };
    let sync = Arc::new(PipeSync {
        overflow,
        done,
        remaining: AtomicU8::new(2),
        failed: AtomicBool::new(false),
    });

    let Some(stdout) = child.stdout.take() else {
        unsafe {
            TerminateJobObject(job.raw(), 1);
        }
        let _ = child.wait();
        return ProcessOutcome::CaptureFailed;
    };
    let Some(stderr) = child.stderr.take() else {
        unsafe {
            TerminateJobObject(job.raw(), 1);
        }
        let _ = child.wait();
        return ProcessOutcome::CaptureFailed;
    };

    let Ok(out_handle) = spawn_pipe_reader(stdout, Arc::clone(&sync)) else {
        unsafe {
            TerminateJobObject(job.raw(), 1);
        }
        let _ = child.wait();
        return ProcessOutcome::CaptureFailed;
    };
    let Ok(err_handle) = spawn_pipe_reader(stderr, Arc::clone(&sync)) else {
        unsafe {
            TerminateJobObject(job.raw(), 1);
        }
        let _ = child.wait();
        unsafe {
            CancelSynchronousIo(out_handle.as_raw_handle());
        }
        let _ = out_handle.join();
        return ProcessOutcome::CaptureFailed;
    };

    let deadline = Instant::now() + timeout;
    let wait_handles = [process_handle, sync.overflow.raw()];
    let wait =
        unsafe { WaitForMultipleObjects(2, wait_handles.as_ptr(), 0, remaining_ms(deadline)) };
    match wait {
        WAIT_OBJECT_0 => {
            // Direct child exited; allow a bounded grace period for pipe drain
            // (and kill the job if a grandchild still holds a pipe open).
            let grace_deadline = deadline.min(Instant::now() + POST_EXIT_GRACE);
            let drain_handles = [sync.done.raw(), sync.overflow.raw()];
            let drain = unsafe {
                WaitForMultipleObjects(2, drain_handles.as_ptr(), 0, remaining_ms(grace_deadline))
            };
            match drain {
                WAIT_OBJECT_0 => {
                    // Kill any straggling descendants that didn't hold pipes.
                    unsafe {
                        TerminateJobObject(job.raw(), 1);
                    }
                    let Ok(status) = child.wait() else {
                        let _ = out_handle.join();
                        let _ = err_handle.join();
                        return ProcessOutcome::CaptureFailed;
                    };
                    let Ok(PipeResult::Ok(out_bytes)) = out_handle.join() else {
                        let _ = err_handle.join();
                        return ProcessOutcome::CaptureFailed;
                    };
                    let Ok(PipeResult::Ok(err_bytes)) = err_handle.join() else {
                        return ProcessOutcome::CaptureFailed;
                    };
                    if sync.failed.load(Ordering::Acquire) {
                        return ProcessOutcome::CaptureFailed;
                    }
                    let Some(code) = status.code() else {
                        return ProcessOutcome::CaptureFailed;
                    };
                    let Ok(output) = String::from_utf8(out_bytes) else {
                        return ProcessOutcome::DecodeFailed;
                    };
                    let Ok(errors) = String::from_utf8(err_bytes) else {
                        return ProcessOutcome::DecodeFailed;
                    };
                    if holdable(0, &output).is_err() || holdable(0, &errors).is_err() {
                        return ProcessOutcome::DecodeFailed;
                    }
                    ProcessOutcome::Exited {
                        code: i64::from(code),
                        output,
                        errors,
                    }
                }
                x if x == WAIT_OBJECT_0 + 1 => {
                    terminate_and_cleanup(&job, &mut child, &sync, out_handle, err_handle);
                    ProcessOutcome::CaptureFailed
                }
                WAIT_TIMEOUT => {
                    terminate_and_cleanup(&job, &mut child, &sync, out_handle, err_handle);
                    ProcessOutcome::TimedOut
                }
                _ => {
                    terminate_and_cleanup(&job, &mut child, &sync, out_handle, err_handle);
                    ProcessOutcome::CaptureFailed
                }
            }
        }
        x if x == WAIT_OBJECT_0 + 1 => {
            terminate_and_cleanup(&job, &mut child, &sync, out_handle, err_handle);
            ProcessOutcome::CaptureFailed
        }
        WAIT_TIMEOUT => {
            terminate_and_cleanup(&job, &mut child, &sync, out_handle, err_handle);
            ProcessOutcome::TimedOut
        }
        _ => {
            terminate_and_cleanup(&job, &mut child, &sync, out_handle, err_handle);
            ProcessOutcome::CaptureFailed
        }
    }
}
