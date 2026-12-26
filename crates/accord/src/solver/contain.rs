//! Bounds a solver process from outside, where a solver that ignores its own
//! limits can't escape: its memory, where the system allows that, and its
//! life, which outlasts neither its [`Process`] nor this program.
//!
//! - Windows: a job object per process, which limits its memory and kills
//!   whatever it still holds once its only handle closes.
//! - Linux and macOS: a process group per process, killed as a whole, and one
//!   helper per pool that kills the groups left when this program dies.
//! - Linux: also a cgroup per process, where one was delegated to us.

use std::io;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::Arc;

/// The most memory a solver process may take, in bytes: about twice the most
/// seen in the conformance suite, 924 MiB of Z3's.
pub(super) const MEMORY: usize = 2 << 30;

/// Starts a pool's processes within their bounds.
#[derive(Debug, Default)]
pub(super) struct Keeper(platform::Keeper);

/// A running solver. Dropping it kills and reaps it, with whatever it started.
#[derive(Debug)]
pub(super) struct Process {
    child: Child,
    bounds: platform::Bounds,
    ended: bool,
}

/// How a process ended.
pub(super) struct End {
    /// Its exit code, unless a signal ended it.
    pub(super) code: Option<i32>,
    /// Whether the system killed it for taking more than its memory.
    pub(super) exceeded_memory: bool,
}

impl Keeper {
    /// Starts `command` with pipes to its input and from its output, allowed
    /// `memory` bytes.
    pub(super) fn spawn(
        self: &Arc<Self>,
        mut command: Command,
        memory: usize,
    ) -> io::Result<(Process, ChildStdin, ChildStdout)> {
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let mut process = platform::spawn(self, command, memory)?;
        let input = process.child.stdin.take().expect("stdin is piped");
        let output = process.child.stdout.take().expect("stdout is piped");
        Ok((process, input, output))
    }
}

impl Process {
    #[cfg(test)]
    pub(super) fn id(&self) -> u32 {
        self.child.id()
    }

    /// Kills and reaps it. One that was exiting already, as once its output
    /// has closed, keeps the code it exits with.
    pub(super) fn end(mut self) -> End {
        self.finish()
    }

    fn finish(&mut self) -> End {
        self.bounds.kill(&mut self.child);
        let status = self.child.wait();
        self.ended = true;
        let exceeded_memory = self.bounds.exceeded_memory();
        self.bounds.release();
        End {
            code: status.ok().and_then(|status| status.code()),
            exceeded_memory,
        }
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        if !self.ended {
            self.finish();
        }
    }
}

#[cfg(windows)]
mod platform {
    use super::{Arc, Child, Command, Process, io};
    use std::ffi::c_void;
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle, RawHandle};
    use std::os::windows::process::CommandExt;

    #[derive(Debug, Default)]
    pub(super) struct Keeper;

    /// The only handle to the process's job.
    #[derive(Debug)]
    pub(super) struct Bounds(OwnedHandle);

    /// `JOBOBJECT_BASIC_LIMIT_INFORMATION`.
    #[repr(C)]
    #[derive(Default)]
    struct BasicLimits {
        process_time: i64,
        job_time: i64,
        flags: u32,
        least_working_set: usize,
        most_working_set: usize,
        processes: u32,
        affinity: usize,
        priority: u32,
        scheduling: u32,
    }

    /// `JOBOBJECT_EXTENDED_LIMIT_INFORMATION`.
    #[repr(C)]
    #[derive(Default)]
    struct ExtendedLimits {
        basic: BasicLimits,
        io: [u64; 6],
        process_memory: usize,
        job_memory: usize,
        peak_process_memory: usize,
        peak_job_memory: usize,
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn CreateJobObjectW(security: *const c_void, name: *const u16) -> RawHandle;
        fn SetInformationJobObject(
            job: RawHandle,
            class: i32,
            limits: *const c_void,
            size: u32,
        ) -> i32;
        fn AssignProcessToJobObject(job: RawHandle, process: RawHandle) -> i32;
        fn TerminateJobObject(job: RawHandle, code: u32) -> i32;
    }

    // Undocumented, but what the documented ways cost is worse. The standard
    // library gives no stable access to the main thread it started suspended,
    // nor to the attribute that starts a process in its job
    // (rust-lang/rust#96723 and #114854). Without them, one must list every
    // thread of the system, about 200 ms per solver on a busy machine, or do
    // the library's quoting and pipes again around `CreateProcessW`.
    #[link(name = "ntdll")]
    unsafe extern "system" {
        fn NtResumeProcess(process: RawHandle) -> i32;
    }

    const EXTENDED_LIMIT_INFORMATION: i32 = 9;
    const LIMIT_PROCESS_MEMORY: u32 = 0x100;
    const LIMIT_KILL_ON_JOB_CLOSE: u32 = 0x2000;
    const CREATE_SUSPENDED: u32 = 0x4;

    /// Starts `command` suspended and lets it run only once it is in its job,
    /// so that nothing it starts can be outside.
    pub(super) fn spawn(
        _: &Arc<super::Keeper>,
        mut command: Command,
        memory: usize,
    ) -> io::Result<Process> {
        let job = job(memory)?;
        let child = command.creation_flags(CREATE_SUSPENDED).spawn()?;
        // Dropped on an error below, which kills the suspended child.
        let process = Process {
            child,
            bounds: Bounds(job),
            ended: false,
        };
        let (job, child) = (&process.bounds.0, &process.child);
        // SAFETY: both handles are owned by `process` and live.
        succeeded(unsafe { AssignProcessToJobObject(job.as_raw_handle(), child.as_raw_handle()) })?;
        // SAFETY: as above.
        let status = unsafe { NtResumeProcess(child.as_raw_handle()) };
        if status < 0 {
            return Err(io::Error::other(format!(
                "it stayed suspended (status {status:#x})"
            )));
        }
        Ok(process)
    }

    fn succeeded(result: i32) -> io::Result<()> {
        if result == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    fn job(memory: usize) -> io::Result<OwnedHandle> {
        // SAFETY: without security attributes the handle is not inheritable,
        // so no child keeps the job open once ours is closed.
        let job = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
        if job.is_null() {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: the call above returned this handle to us alone.
        let job = unsafe { OwnedHandle::from_raw_handle(job) };
        let limits = ExtendedLimits {
            basic: BasicLimits {
                flags: LIMIT_KILL_ON_JOB_CLOSE | LIMIT_PROCESS_MEMORY,
                ..BasicLimits::default()
            },
            process_memory: memory,
            ..ExtendedLimits::default()
        };
        // SAFETY: `limits` is the structure this class names, of this size.
        succeeded(unsafe {
            SetInformationJobObject(
                job.as_raw_handle(),
                EXTENDED_LIMIT_INFORMATION,
                (&raw const limits).cast(),
                size_of::<ExtendedLimits>() as u32,
            )
        })?;
        Ok(job)
    }

    impl Bounds {
        /// Never: past its limit an allocation fails, and the solver ends
        /// itself.
        pub(super) fn exceeded_memory(&self) -> bool {
            false
        }

        pub(super) fn kill(&self, child: &mut Child) {
            // SAFETY: the job's handle is live.
            unsafe { TerminateJobObject(self.0.as_raw_handle(), 1) };
            // One that never entered the job.
            let _ = child.kill();
        }

        pub(super) fn release(&self) {}
    }
}

#[cfg(unix)]
mod platform {
    use super::{Arc, Child, ChildStdin, Command, Process, Stdio, io};
    use std::io::Write;
    use std::os::unix::process::CommandExt;
    use std::path::Path;
    use std::sync::{Mutex, OnceLock};

    #[derive(Debug, Default)]
    pub(super) struct Keeper {
        reaper: OnceLock<Option<Reaper>>,
        #[cfg(target_os = "linux")]
        cgroups: OnceLock<Option<std::path::PathBuf>>,
    }

    #[derive(Debug)]
    pub(super) struct Bounds {
        keeper: Arc<super::Keeper>,
        #[cfg(target_os = "linux")]
        cgroup: Option<super::cgroup::Cgroup>,
    }

    unsafe extern "C" {
        fn kill(process: i32, signal: i32) -> i32;
    }

    const SIGKILL: i32 = 9;

    // `memory` bounds nothing on macOS, which has no limit on what a process
    // holds. An address-space limit isn't one: solvers reserve far more than
    // they use.
    #[cfg_attr(not(target_os = "linux"), allow(unused_variables))]
    pub(super) fn spawn(
        keeper: &Arc<super::Keeper>,
        mut command: Command,
        memory: usize,
    ) -> io::Result<Process> {
        #[cfg(target_os = "linux")]
        let cgroup = {
            let parent = keeper.0.cgroups.get_or_init(super::cgroup::delegated);
            let cgroup = parent
                .as_deref()
                .and_then(|parent| super::cgroup::Cgroup::create(parent, memory));
            command.env(
                super::CGROUP,
                cgroup.as_ref().map_or("".as_ref(), |c| c.0.as_os_str()),
            );
            cgroup
        };
        let bounds = Bounds {
            keeper: keeper.clone(),
            #[cfg(target_os = "linux")]
            cgroup,
        };
        let child = match command.process_group(0).spawn() {
            Ok(child) => child,
            Err(error) => {
                bounds.release();
                return Err(error);
            }
        };
        bounds.tell('+', child.id());
        Ok(Process {
            child,
            bounds,
            ended: false,
        })
    }

    impl Bounds {
        /// Tells the reaper of a group that started or ended, and of its
        /// cgroup if it has one.
        fn tell(&self, change: char, group: u32) {
            #[cfg(target_os = "linux")]
            let (parent, cgroup) = (
                self.keeper.0.cgroups.get().and_then(Option::as_deref),
                self.cgroup.as_ref().map_or("", |cgroup| cgroup.name()),
            );
            #[cfg(not(target_os = "linux"))]
            let (parent, cgroup) = (None, "");
            let reaper = self
                .keeper
                .0
                .reaper
                .get_or_init(|| Reaper::start(parent).ok());
            if let Some(reaper) = reaper {
                let mut groups = reaper.groups.lock().unwrap();
                if let Some(groups) = groups.as_mut() {
                    let _ = groups.write_all(format!("{change} {group}/{cgroup}\n").as_bytes());
                }
            }
        }

        pub(super) fn exceeded_memory(&self) -> bool {
            #[cfg(target_os = "linux")]
            return self.cgroup.as_ref().is_some_and(|c| c.exceeded_memory());
            #[cfg(not(target_os = "linux"))]
            false
        }

        pub(super) fn kill(&self, child: &mut Child) {
            #[cfg(target_os = "linux")]
            if let Some(cgroup) = &self.cgroup {
                cgroup.kill();
            }
            if let Ok(group) = i32::try_from(child.id()) {
                // SAFETY: this takes no pointers. The child leads the group
                // and isn't reaped yet, so its number is still its own.
                unsafe { kill(-group, SIGKILL) };
            }
            self.tell('-', child.id());
        }

        pub(super) fn release(&self) {
            #[cfg(target_os = "linux")]
            if let Some(cgroup) = &self.cgroup {
                cgroup.remove();
            }
        }
    }

    /// Kills the groups it was told of and that didn't end, and removes their
    /// cgroups, once this program dies however it does: its input then
    /// closes. A solver has its own group, so Ctrl-C at the terminal no
    /// longer reaches it.
    #[derive(Debug)]
    struct Reaper {
        process: Mutex<Child>,
        groups: Mutex<Option<ChildStdin>>,
    }

    /// Reads `+ group/cgroup` and `- group/cgroup`, where the cgroup can be
    /// empty, and is given the folder of the cgroups. A cgroup can be removed
    /// only once what was killed in it is gone.
    const REAP: &str = r#"live=' '
while read -r change group; do
  case $change in
    +) live="$live$group " ;;
    -) live="${live%% $group *} ${live#* $group }" ;;
  esac
done
for group in $live; do
  kill -s KILL -- "-${group%%/*}"
done
for group in $live; do
  cgroup=${group#*/}
  [ -n "$cgroup" ] || continue
  tries=0
  until rmdir "$0/$cgroup" || [ $tries -eq 50 ]; do
    tries=$((tries + 1))
    sleep 0.02
  done
done"#;

    impl Reaper {
        /// `cgroups` is where the solvers' cgroups are, if they have any.
        fn start(cgroups: Option<&Path>) -> io::Result<Self> {
            let mut process = Command::new("/bin/sh")
                .args(["-c", REAP])
                .arg(cgroups.unwrap_or(Path::new("/")))
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .process_group(0)
                .spawn()?;
            let groups = process.stdin.take();
            Ok(Self {
                process: Mutex::new(process),
                groups: Mutex::new(groups),
            })
        }
    }

    impl Drop for Reaper {
        fn drop(&mut self) {
            self.groups.get_mut().unwrap().take();
            let _ = self.process.get_mut().unwrap().wait();
        }
    }
}

/// Names the cgroup that the shell which becomes the solver first enters.
#[cfg(unix)]
pub(super) const CGROUP: &str = "ACCORD_SOLVER_CGROUP";

#[cfg(target_os = "linux")]
mod cgroup {
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::Duration;
    use std::{fs, io};

    /// More than any solver's own threads.
    const PROCESSES: &str = "64";

    /// Where cgroups for solvers may be created: beside this program's own,
    /// if whoever manages them gave us the one around it. A slice belongs to
    /// systemd and the root to the system even when we may write there. We
    /// never move this program, so one put directly in a delegated cgroup,
    /// which can then limit no child, gets no cgroups.
    pub(super) fn delegated() -> Option<PathBuf> {
        let own = fs::read_to_string("/proc/self/cgroup").ok()?;
        let own = own.lines().find_map(|line| line.strip_prefix("0::/"))?;
        let parent = Path::new("/sys/fs/cgroup").join(Path::new(own).parent()?);
        if parent.extension().is_some_and(|kind| kind == "slice")
            || !parent.join("cgroup.type").exists()
        {
            return None;
        }
        let control = parent.join("cgroup.subtree_control");
        for controller in ["memory", "pids"] {
            let enabled = fs::read_to_string(&control).ok()?;
            if !enabled.split_whitespace().any(|c| c == controller) {
                let _ = fs::write(&control, format!("+{controller}"));
            }
        }
        // Without a limit on memory a cgroup adds nothing to the group.
        Cgroup::create(&parent, super::MEMORY)?.remove();
        Some(parent)
    }

    /// The name every cgroup of process `id` starts with.
    pub(super) fn prefix(id: u32) -> String {
        format!("accord-solver-{id}-")
    }

    /// Creates a folder in `parent` named by this process and the next free
    /// number. A killed process with the same id can have left some behind.
    pub(super) fn new_folder(parent: &Path, next: &AtomicU64) -> io::Result<PathBuf> {
        loop {
            let number = next.fetch_add(1, Ordering::Relaxed);
            let path = parent.join(format!("{}{number}", prefix(std::process::id())));
            match fs::create_dir(&path) {
                Ok(()) => return Ok(path),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error),
            }
        }
    }

    #[derive(Debug)]
    pub(super) struct Cgroup(pub(super) PathBuf);

    impl Cgroup {
        /// Its name in the cgroup it was created in.
        pub(super) fn name(&self) -> &str {
            let name = self.0.file_name().and_then(|name| name.to_str());
            name.expect("`new_folder` names it")
        }
    }

    impl Cgroup {
        pub(super) fn create(parent: &Path, memory: usize) -> Option<Self> {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let cgroup = Self(new_folder(parent, &NEXT).ok()?);
            if fs::write(cgroup.0.join("memory.max"), memory.to_string()).is_err() {
                cgroup.remove();
                return None;
            }
            // Kernels without swap accounting or this controller lack these.
            let _ = fs::write(cgroup.0.join("memory.swap.max"), "0");
            let _ = fs::write(cgroup.0.join("pids.max"), PROCESSES);
            Some(cgroup)
        }

        pub(super) fn exceeded_memory(&self) -> bool {
            fs::read_to_string(self.0.join("memory.events")).is_ok_and(|events| {
                let kills = events
                    .lines()
                    .find_map(|line| line.strip_prefix("oom_kill "));
                kills.is_some_and(|n| n.trim() != "0")
            })
        }

        pub(super) fn kill(&self) {
            // Since Linux 5.14. The process group covers older kernels.
            let _ = fs::write(self.0.join("cgroup.kill"), "1");
        }

        /// Removes it once what was killed in it is gone.
        pub(super) fn remove(&self) {
            for _ in 0..100 {
                if fs::remove_dir(&self.0).is_ok() {
                    return;
                }
                std::thread::sleep(Duration::from_millis(1));
            }
        }
    }
}

/// Whether a process here has a cgroup to limit its memory.
#[cfg(all(test, target_os = "linux"))]
pub(super) fn limits_memory() -> bool {
    cgroup::delegated().is_some()
}

#[cfg(test)]
mod tests {
    use super::{Arc, Command, Keeper, MEMORY, Stdio};
    use crate::solver::cancellation::{runs, until};
    use std::io::{BufRead, BufReader, Read};
    use std::time::Duration;

    /// This test binary, running only the ignored test `name`.
    fn fixture(name: &str) -> Command {
        let mut command = Command::new(std::env::current_exe().unwrap());
        let name = format!("solver::contain::tests::{name}");
        command.args(["--ignored", "--exact", "--nocapture", &name]);
        command
    }

    /// The process a fixture says it started.
    fn started(output: impl Read) -> u32 {
        let lines = BufReader::new(output).lines().map(Result::unwrap);
        let mut ids = lines.filter_map(|line| {
            let (_, id) = line.split_once("started ")?;
            id.trim().parse().ok()
        });
        ids.next().expect("the fixture starts a process")
    }

    #[test]
    #[ignore = "started as a child process by the tests below"]
    fn hangs() {
        std::thread::sleep(Duration::from_secs(60));
    }

    #[test]
    #[ignore = "started by dropping_a_process_kills_what_it_started"]
    fn starts_another() {
        let mut child = fixture("hangs").stdout(Stdio::null()).spawn().unwrap();
        println!("\nstarted {}", child.id());
        child.wait().unwrap();
    }

    #[test]
    #[ignore = "started by killing_this_program_leaves_no_solver"]
    fn hosts_a_solver() {
        let keeper = Arc::new(Keeper::default());
        let (process, _input, _output) = keeper.spawn(fixture("hangs"), MEMORY).unwrap();
        println!("\nstarted {}", process.id());
        std::thread::sleep(Duration::from_secs(60));
    }

    #[test]
    fn dropping_a_process_kills_what_it_started() {
        let keeper = Arc::new(Keeper::default());
        let command = fixture("starts_another");
        let (process, _input, output) = keeper.spawn(command, MEMORY).unwrap();
        let (solver, other) = (process.id(), started(output));
        assert!(runs(solver) && runs(other));
        drop(process);
        assert!(!runs(solver));
        until("what the solver started ends", || !runs(other));
    }

    #[test]
    fn killing_this_program_leaves_no_solver() {
        let mut host = fixture("hosts_a_solver")
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        #[cfg(target_os = "linux")]
        let host_id = host.id();
        let solver = started(host.stdout.take().unwrap());
        assert!(runs(solver));
        #[cfg(target_os = "linux")]
        let cgroups = || {
            let parent = super::cgroup::delegated()?;
            let prefix = super::cgroup::prefix(host_id);
            let names = std::fs::read_dir(parent).unwrap();
            let names = names.map(|entry| entry.unwrap().file_name());
            Some(
                names
                    .filter(|n| n.to_string_lossy().starts_with(&prefix))
                    .count(),
            )
        };
        #[cfg(target_os = "linux")]
        assert!(cgroups().is_none_or(|n| n == 1), "{:?}", cgroups());
        host.kill().unwrap();
        host.wait().unwrap();
        until("the solver ends", || !runs(solver));
        #[cfg(target_os = "linux")]
        until("its cgroup is removed", || cgroups().is_none_or(|n| n == 0));
    }

    /// As when an earlier process with this one's id was killed.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_leftover_cgroup_does_not_cost_a_solver_its_own() {
        use std::sync::atomic::{AtomicU64, Ordering};
        let id = std::process::id();
        let parent = std::env::temp_dir().join(format!("accord-cgroups-{id}"));
        let _ = std::fs::remove_dir_all(&parent);
        let named = |n: u64| parent.join(format!("{}{n}", super::cgroup::prefix(id)));
        for n in [0, 1, 3] {
            std::fs::create_dir_all(named(n)).unwrap();
        }
        let next = AtomicU64::new(0);
        for n in [2, 4] {
            let made = super::cgroup::new_folder(&parent, &next).unwrap();
            assert_eq!(made, named(n));
            assert!(made.is_dir());
            assert_eq!(next.load(Ordering::Relaxed), n + 1);
        }
        std::fs::remove_dir_all(&parent).unwrap();
        // Any other failure is given up on, not tried forever.
        assert!(super::cgroup::new_folder(&parent, &next).is_err());
    }
}
