//! Unix-specific OS runtime helpers: CSPRNG, atomic rename + directory fsync,
//! and single-threaded process-group execution via `pidfd_open`+`poll` (Linux)
//! or `kqueue` (macOS).

use std::ffi::c_void;
use std::fs::{self, File};
#[cfg(not(target_os = "macos"))]
use std::hash::{BuildHasher, RandomState};
use std::io;
#[cfg(not(target_os = "macos"))]
use std::io::Read;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Child, Command, Stdio};
#[cfg(not(target_os = "macos"))]
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use super::{POST_EXIT_GRACE, PROCESS_CAPTURE_LIMIT, ProcessOutcome};
use crate::holdable;

#[cfg(target_os = "macos")]
const F_SETFD: i32 = 2;
#[cfg(target_os = "macos")]
const FD_CLOEXEC: i32 = 1;
const F_GETFL: i32 = 3;
const F_SETFL: i32 = 4;
const SIGKILL: i32 = 9;
const EINTR: i32 = 4;
const POLLIN: i16 = 0x0001;

#[cfg(target_os = "macos")]
const O_NONBLOCK: i32 = 0x0004;
#[cfg(not(target_os = "macos"))]
const O_NONBLOCK: i32 = 0x0800;

#[cfg(target_os = "macos")]
const EAGAIN: i32 = 35;
#[cfg(not(target_os = "macos"))]
const EAGAIN: i32 = 11;

#[repr(C)]
#[derive(Copy, Clone)]
struct PollFd {
    fd: i32,
    events: i16,
    revents: i16,
}

unsafe extern "C" {
    fn fcntl(fd: i32, cmd: i32, ...) -> i32;
    fn read(fd: i32, buf: *mut c_void, count: usize) -> isize;
    fn kill(pid: i32, sig: i32) -> i32;
    fn poll(fds: *mut PollFd, nfds: usize, timeout: i32) -> i32;
}

#[cfg(target_os = "linux")]
unsafe extern "C" {
    fn getrandom(buf: *mut c_void, buflen: usize, flags: u32) -> isize;
    fn syscall(number: std::ffi::c_long, ...) -> std::ffi::c_long;
}

#[cfg(target_os = "macos")]
unsafe extern "C" {
    fn arc4random_buf(buf: *mut c_void, nbytes: usize);
    fn kqueue() -> i32;
    fn kevent(
        kq: i32,
        changelist: *const KEvent,
        nchanges: i32,
        eventlist: *mut KEvent,
        nevents: i32,
        timeout: *const Timespec,
    ) -> i32;
}

#[cfg(target_os = "macos")]
#[repr(C)]
#[derive(Copy, Clone)]
struct KEvent {
    ident: usize,
    filter: i16,
    flags: u16,
    fflags: u32,
    data: isize,
    udata: *mut c_void,
}

#[cfg(target_os = "macos")]
#[repr(C)]
#[derive(Copy, Clone)]
struct Timespec {
    tv_sec: i64,
    tv_nsec: i64,
}

#[cfg(target_os = "macos")]
const EVFILT_READ: i16 = -1;
#[cfg(target_os = "macos")]
const EVFILT_PROC: i16 = -5;
#[cfg(target_os = "macos")]
const EV_ADD: u16 = 0x0001;
#[cfg(target_os = "macos")]
const EV_ONESHOT: u16 = 0x0010;
#[cfg(target_os = "macos")]
const NOTE_EXIT: u32 = 0x8000_0000;
#[cfg(target_os = "macos")]
const ESRCH: i32 = 3;

#[cfg(not(target_os = "macos"))]
static FALLBACK_COUNTER: AtomicU64 = AtomicU64::new(1);

#[cfg(not(target_os = "macos"))]
fn fill_from_urandom(buf: &mut [u8; 16]) -> bool {
    let Ok(mut file) = File::open("/dev/urandom") else {
        return false;
    };
    file.read_exact(buf).is_ok()
}

/// Fills `buf` with 16 OS-random bytes.
pub(super) fn fill_random_bytes(buf: &mut [u8; 16]) {
    #[cfg(target_os = "macos")]
    {
        unsafe {
            arc4random_buf(buf.as_mut_ptr().cast::<c_void>(), buf.len());
        }
        return;
    }

    #[cfg(target_os = "linux")]
    {
        let mut offset = 0;
        let mut ok = true;
        while offset < buf.len() {
            let n = unsafe {
                getrandom(
                    buf.as_mut_ptr().add(offset).cast::<c_void>(),
                    buf.len() - offset,
                    0,
                )
            };
            if n > 0 {
                offset += n as usize;
            } else if n < 0 && io::Error::last_os_error().raw_os_error() == Some(EINTR) {
                continue;
            } else {
                ok = false;
                break;
            }
        }
        if ok {
            return;
        }
    }

    #[cfg(not(target_os = "macos"))]
    {
        if fill_from_urandom(buf) {
            return;
        }
        let seq = FALLBACK_COUNTER.fetch_add(1, Ordering::Relaxed);
        let pid = std::process::id();
        let a = RandomState::new().hash_one((pid, seq, 0u8));
        let b = RandomState::new().hash_one((pid, seq, 1u8));
        buf[..8].copy_from_slice(&a.to_le_bytes());
        buf[8..].copy_from_slice(&b.to_le_bytes());
    }
}

/// Atomically replaces `dst` with `src` and best-effort fsyncs `parent`.
pub(super) fn replace_file(src: &Path, dst: &Path) -> io::Result<()> {
    fs::rename(src, dst)?;
    if let Some(parent) = dst.parent() {
        let dir = if parent.as_os_str().is_empty() {
            Path::new(".")
        } else {
            parent
        };
        if let Ok(handle) = File::open(dir) {
            let _ = handle.sync_all();
        }
    }
    Ok(())
}

pub(super) fn remove_dir_all(path: &str) -> io::Result<()> {
    fs::remove_dir_all(path)
}

fn set_nonblocking(fd: RawFd) -> bool {
    let flags = unsafe { fcntl(fd, F_GETFL) };
    if flags < 0 {
        return false;
    }
    unsafe { fcntl(fd, F_SETFL, flags | O_NONBLOCK) >= 0 }
}

enum DrainStatus {
    More,
    Eof,
    OverflowOrError,
}

fn drain_nonblocking(fd: RawFd, buf: &mut Vec<u8>) -> DrainStatus {
    let mut chunk = [0u8; 8192];
    loop {
        let n = unsafe { read(fd, chunk.as_mut_ptr().cast::<c_void>(), chunk.len()) };
        if n > 0 {
            let n = n as usize;
            if (buf.len() as u64) + (n as u64) > PROCESS_CAPTURE_LIMIT {
                return DrainStatus::OverflowOrError;
            }
            buf.extend_from_slice(&chunk[..n]);
        } else if n == 0 {
            return DrainStatus::Eof;
        } else {
            match io::Error::last_os_error().raw_os_error() {
                Some(EINTR) => continue,
                Some(EAGAIN) => return DrainStatus::More,
                _ => return DrainStatus::OverflowOrError,
            }
        }
    }
}

fn kill_process_group(pid: u32) {
    if let Ok(pgid) = i32::try_from(pid)
        && pgid > 0
    {
        unsafe {
            kill(-pgid, SIGKILL);
        }
    }
}

fn remaining_ms(deadline: Instant) -> i32 {
    let rem = deadline.saturating_duration_since(Instant::now());
    let ms = rem.as_millis();
    if ms >= i32::MAX as u128 {
        i32::MAX
    } else {
        ms as i32
    }
}

enum LoopEnd {
    Done { reaped: bool },
    TimedOut { reaped: bool },
    CaptureFailed { reaped: bool },
}

#[cfg(target_os = "linux")]
fn open_pidfd(pid: u32) -> Option<OwnedFd> {
    // SYS_pidfd_open is 434 across Linux architectures (x86_64, aarch64, etc.).
    const SYS_PIDFD_OPEN: std::ffi::c_long = 434;
    let fd = unsafe {
        syscall(
            SYS_PIDFD_OPEN,
            pid as std::ffi::c_long,
            0 as std::ffi::c_long,
        )
    };
    if fd >= 0 {
        Some(unsafe { OwnedFd::from_raw_fd(fd as RawFd) })
    } else {
        None
    }
}

#[cfg(target_os = "macos")]
fn wait_loop(
    child: &mut Child,
    stdout_fd: &mut Option<OwnedFd>,
    stderr_fd: &mut Option<OwnedFd>,
    out_buf: &mut Vec<u8>,
    err_buf: &mut Vec<u8>,
    deadline: Instant,
) -> LoopEnd {
    let raw_kq = unsafe { kqueue() };
    if raw_kq < 0 {
        return poll_fallback_loop(child, stdout_fd, stderr_fd, out_buf, err_buf, deadline);
    }
    unsafe {
        fcntl(raw_kq, F_SETFD, FD_CLOEXEC);
    }
    let kq = unsafe { OwnedFd::from_raw_fd(raw_kq) };
    let pid = child.id() as usize;

    let mut changes = [KEvent {
        ident: 0,
        filter: 0,
        flags: 0,
        fflags: 0,
        data: 0,
        udata: std::ptr::null_mut(),
    }; 3];
    let mut nchanges = 0;
    if let Some(fd) = stdout_fd.as_ref() {
        changes[nchanges] = KEvent {
            ident: fd.as_raw_fd() as usize,
            filter: EVFILT_READ,
            flags: EV_ADD,
            fflags: 0,
            data: 0,
            udata: std::ptr::null_mut(),
        };
        nchanges += 1;
    }
    if let Some(fd) = stderr_fd.as_ref() {
        changes[nchanges] = KEvent {
            ident: fd.as_raw_fd() as usize,
            filter: EVFILT_READ,
            flags: EV_ADD,
            fflags: 0,
            data: 0,
            udata: std::ptr::null_mut(),
        };
        nchanges += 1;
    }
    let proc_idx = nchanges;
    changes[nchanges] = KEvent {
        ident: pid,
        filter: EVFILT_PROC,
        flags: EV_ADD | EV_ONESHOT,
        fflags: NOTE_EXIT,
        data: 0,
        udata: std::ptr::null_mut(),
    };
    nchanges += 1;

    let mut child_exited = false;
    let reg = unsafe {
        kevent(
            kq.as_raw_fd(),
            changes.as_ptr(),
            nchanges as i32,
            std::ptr::null_mut(),
            0,
            std::ptr::null(),
        )
    };
    if reg < 0 {
        if io::Error::last_os_error().raw_os_error() == Some(ESRCH) {
            // Direct child already exited before EVFILT_PROC registration;
            // register only the pipe read filters and mark exited.
            child_exited = true;
            if proc_idx > 0
                && unsafe {
                    kevent(
                        kq.as_raw_fd(),
                        changes.as_ptr(),
                        proc_idx as i32,
                        std::ptr::null_mut(),
                        0,
                        std::ptr::null(),
                    )
                } < 0
            {
                return LoopEnd::CaptureFailed { reaped: false };
            }
        } else {
            return poll_fallback_loop(child, stdout_fd, stderr_fd, out_buf, err_buf, deadline);
        }
    }

    let mut active_deadline = if child_exited {
        deadline.min(Instant::now() + POST_EXIT_GRACE)
    } else {
        deadline
    };

    let mut events = [KEvent {
        ident: 0,
        filter: 0,
        flags: 0,
        fflags: 0,
        data: 0,
        udata: std::ptr::null_mut(),
    }; 4];

    loop {
        if child_exited && stdout_fd.is_none() && stderr_fd.is_none() {
            return LoopEnd::Done { reaped: false };
        }
        let now = Instant::now();
        if now >= active_deadline {
            return LoopEnd::TimedOut { reaped: false };
        }
        let rem = active_deadline.saturating_duration_since(now);
        let ts = Timespec {
            tv_sec: rem.as_secs() as i64,
            tv_nsec: i64::from(rem.subsec_nanos()),
        };
        let n = unsafe {
            kevent(
                kq.as_raw_fd(),
                std::ptr::null(),
                0,
                events.as_mut_ptr(),
                events.len() as i32,
                &ts,
            )
        };
        if n < 0 {
            if io::Error::last_os_error().raw_os_error() == Some(EINTR) {
                continue;
            }
            return LoopEnd::CaptureFailed { reaped: false };
        }
        if n == 0 {
            return LoopEnd::TimedOut { reaped: false };
        }
        for ev in &events[..n as usize] {
            if ev.filter == EVFILT_PROC {
                if !child_exited {
                    child_exited = true;
                    active_deadline = deadline.min(Instant::now() + POST_EXIT_GRACE);
                }
            } else if ev.filter == EVFILT_READ {
                let ident = ev.ident as RawFd;
                if stdout_fd.as_ref().is_some_and(|f| f.as_raw_fd() == ident) {
                    match drain_nonblocking(ident, out_buf) {
                        DrainStatus::More => {}
                        DrainStatus::Eof => *stdout_fd = None,
                        DrainStatus::OverflowOrError => {
                            return LoopEnd::CaptureFailed { reaped: false };
                        }
                    }
                } else if stderr_fd.as_ref().is_some_and(|f| f.as_raw_fd() == ident) {
                    match drain_nonblocking(ident, err_buf) {
                        DrainStatus::More => {}
                        DrainStatus::Eof => *stderr_fd = None,
                        DrainStatus::OverflowOrError => {
                            return LoopEnd::CaptureFailed { reaped: false };
                        }
                    }
                }
            }
        }
    }
}

#[cfg(target_os = "linux")]
fn wait_loop(
    child: &mut Child,
    stdout_fd: &mut Option<OwnedFd>,
    stderr_fd: &mut Option<OwnedFd>,
    out_buf: &mut Vec<u8>,
    err_buf: &mut Vec<u8>,
    deadline: Instant,
) -> LoopEnd {
    let Some(pidfd) = open_pidfd(child.id()) else {
        return poll_fallback_loop(child, stdout_fd, stderr_fd, out_buf, err_buf, deadline);
    };
    let mut pidfd_opt = Some(pidfd);
    let mut child_exited = false;
    let mut active_deadline = deadline;

    loop {
        if child_exited && stdout_fd.is_none() && stderr_fd.is_none() {
            return LoopEnd::Done { reaped: false };
        }
        let timeout = remaining_ms(active_deadline);
        if timeout == 0 && Instant::now() >= active_deadline {
            return LoopEnd::TimedOut { reaped: false };
        }
        let mut fds = [PollFd {
            fd: -1,
            events: 0,
            revents: 0,
        }; 3];
        let mut tags = [0u8; 3];
        let mut nfds = 0;
        if let Some(f) = stdout_fd.as_ref() {
            fds[nfds] = PollFd {
                fd: f.as_raw_fd(),
                events: POLLIN,
                revents: 0,
            };
            tags[nfds] = 1;
            nfds += 1;
        }
        if let Some(f) = stderr_fd.as_ref() {
            fds[nfds] = PollFd {
                fd: f.as_raw_fd(),
                events: POLLIN,
                revents: 0,
            };
            tags[nfds] = 2;
            nfds += 1;
        }
        if let Some(f) = pidfd_opt.as_ref() {
            fds[nfds] = PollFd {
                fd: f.as_raw_fd(),
                events: POLLIN,
                revents: 0,
            };
            tags[nfds] = 3;
            nfds += 1;
        }

        let n = unsafe { poll(fds.as_mut_ptr(), nfds, timeout) };
        if n < 0 {
            if io::Error::last_os_error().raw_os_error() == Some(EINTR) {
                continue;
            }
            return LoopEnd::CaptureFailed { reaped: false };
        }
        if n == 0 {
            return LoopEnd::TimedOut { reaped: false };
        }
        for i in 0..nfds {
            if fds[i].revents == 0 {
                continue;
            }
            match tags[i] {
                1 => match drain_nonblocking(fds[i].fd, out_buf) {
                    DrainStatus::More => {}
                    DrainStatus::Eof => *stdout_fd = None,
                    DrainStatus::OverflowOrError => {
                        return LoopEnd::CaptureFailed { reaped: false };
                    }
                },
                2 => match drain_nonblocking(fds[i].fd, err_buf) {
                    DrainStatus::More => {}
                    DrainStatus::Eof => *stderr_fd = None,
                    DrainStatus::OverflowOrError => {
                        return LoopEnd::CaptureFailed { reaped: false };
                    }
                },
                3 => {
                    child_exited = true;
                    pidfd_opt = None;
                    active_deadline = deadline.min(Instant::now() + POST_EXIT_GRACE);
                }
                _ => {}
            }
        }
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn wait_loop(
    child: &mut Child,
    stdout_fd: &mut Option<OwnedFd>,
    stderr_fd: &mut Option<OwnedFd>,
    out_buf: &mut Vec<u8>,
    err_buf: &mut Vec<u8>,
    deadline: Instant,
) -> LoopEnd {
    poll_fallback_loop(child, stdout_fd, stderr_fd, out_buf, err_buf, deadline)
}

fn poll_fallback_loop(
    child: &mut Child,
    stdout_fd: &mut Option<OwnedFd>,
    stderr_fd: &mut Option<OwnedFd>,
    out_buf: &mut Vec<u8>,
    err_buf: &mut Vec<u8>,
    deadline: Instant,
) -> LoopEnd {
    let mut child_exited = false;
    let mut active_deadline = deadline;
    loop {
        let rem = remaining_ms(active_deadline);
        if rem == 0 && Instant::now() >= active_deadline {
            return LoopEnd::TimedOut {
                reaped: child_exited,
            };
        }
        let slice = rem.min(10);
        let mut fds = [PollFd {
            fd: -1,
            events: 0,
            revents: 0,
        }; 2];
        let mut tags = [0u8; 2];
        let mut nfds = 0;
        if let Some(f) = stdout_fd.as_ref() {
            fds[nfds] = PollFd {
                fd: f.as_raw_fd(),
                events: POLLIN,
                revents: 0,
            };
            tags[nfds] = 1;
            nfds += 1;
        }
        if let Some(f) = stderr_fd.as_ref() {
            fds[nfds] = PollFd {
                fd: f.as_raw_fd(),
                events: POLLIN,
                revents: 0,
            };
            tags[nfds] = 2;
            nfds += 1;
        }
        if nfds > 0 {
            let n = unsafe { poll(fds.as_mut_ptr(), nfds, slice) };
            if n < 0 {
                if io::Error::last_os_error().raw_os_error() == Some(EINTR) {
                    continue;
                }
                return LoopEnd::CaptureFailed {
                    reaped: child_exited,
                };
            }
            for i in 0..nfds {
                if fds[i].revents == 0 {
                    continue;
                }
                match tags[i] {
                    1 => match drain_nonblocking(fds[i].fd, out_buf) {
                        DrainStatus::More => {}
                        DrainStatus::Eof => *stdout_fd = None,
                        DrainStatus::OverflowOrError => {
                            return LoopEnd::CaptureFailed {
                                reaped: child_exited,
                            };
                        }
                    },
                    2 => match drain_nonblocking(fds[i].fd, err_buf) {
                        DrainStatus::More => {}
                        DrainStatus::Eof => *stderr_fd = None,
                        DrainStatus::OverflowOrError => {
                            return LoopEnd::CaptureFailed {
                                reaped: child_exited,
                            };
                        }
                    },
                    _ => {}
                }
            }
        } else {
            std::thread::sleep(Duration::from_millis(slice as u64));
        }
        if !child_exited {
            match child.try_wait() {
                Ok(Some(_)) => {
                    child_exited = true;
                    active_deadline = deadline.min(Instant::now() + POST_EXIT_GRACE);
                }
                Ok(None) => {}
                Err(_) => return LoopEnd::CaptureFailed { reaped: false },
            }
        }
        if child_exited && stdout_fd.is_none() && stderr_fd.is_none() {
            return LoopEnd::Done { reaped: true };
        }
    }
}

/// Runs `program` in its own process group (`process_group(0)`), multiplexing
/// non-blocking stdout/stderr and child exit in a single thread.
pub(super) fn run_process(
    program: &str,
    args: &[&str],
    cwd: &str,
    timeout: Duration,
) -> ProcessOutcome {
    let Ok(mut child) = Command::new(program)
        .args(args)
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0)
        .spawn()
    else {
        return ProcessOutcome::LaunchFailed;
    };
    let pid = child.id();
    let Some(stdout) = child.stdout.take() else {
        kill_process_group(pid);
        let _ = child.wait();
        return ProcessOutcome::CaptureFailed;
    };
    let Some(stderr) = child.stderr.take() else {
        kill_process_group(pid);
        let _ = child.wait();
        return ProcessOutcome::CaptureFailed;
    };
    let mut stdout_fd = Some(OwnedFd::from(stdout));
    let mut stderr_fd = Some(OwnedFd::from(stderr));
    if !set_nonblocking(stdout_fd.as_ref().unwrap().as_raw_fd())
        || !set_nonblocking(stderr_fd.as_ref().unwrap().as_raw_fd())
    {
        drop(stdout_fd);
        drop(stderr_fd);
        kill_process_group(pid);
        let _ = child.wait();
        return ProcessOutcome::CaptureFailed;
    }

    let mut out_buf = Vec::new();
    let mut err_buf = Vec::new();
    let deadline = Instant::now() + timeout;
    let outcome = wait_loop(
        &mut child,
        &mut stdout_fd,
        &mut stderr_fd,
        &mut out_buf,
        &mut err_buf,
        deadline,
    );

    // Drop pipe ends and kill any remaining members of the process group
    // BEFORE reaping the leader so the PID cannot be reused by another process.
    drop(stdout_fd);
    drop(stderr_fd);
    let already_reaped = matches!(
        outcome,
        LoopEnd::Done { reaped: true }
            | LoopEnd::TimedOut { reaped: true }
            | LoopEnd::CaptureFailed { reaped: true }
    );
    if !already_reaped {
        kill_process_group(pid);
    }

    let status = child.wait();
    match outcome {
        LoopEnd::TimedOut { .. } => ProcessOutcome::TimedOut,
        LoopEnd::CaptureFailed { .. } => ProcessOutcome::CaptureFailed,
        LoopEnd::Done { .. } => {
            let Ok(status) = status else {
                return ProcessOutcome::CaptureFailed;
            };
            let Some(code) = status.code() else {
                return ProcessOutcome::CaptureFailed;
            };
            let Ok(output) = String::from_utf8(out_buf) else {
                return ProcessOutcome::DecodeFailed;
            };
            let Ok(errors) = String::from_utf8(err_buf) else {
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
    }
}
