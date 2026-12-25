//! HTTP requests over loopback, for `accord serve` and for a native
//! executable built with `--entry handle`: both bind, parse, stream and
//! answer with the functions here, so they can't drift apart.
//!
//! [`serve`] binds `127.0.0.1`, writes the address to standard output and
//! takes one connection, or one after another, several at a time, until it is
//! told to stop. It reads each request's head, a strict subset of HTTP/1.1,
//! and answers one it refuses itself. One it admits is a [`Request`], whose
//! body the program's `handle` reads as a `Chunks`, beside the headers it
//! asks for. One deadline covers the whole request, from the connection to
//! the last byte of the answer; a connection that passes it is closed with no
//! answer.
//!
//! A `handle` that takes a `Database` gets the one `--db` names. Each thread
//! that handles requests has a connection of its own to it ([`db::keep`]),
//! opened before the address is written and closed when the server ends.

use std::cell::RefCell;
use std::ffi::{CStr, c_char};

use crate::{
    Header, STOPPED, accord_free, balanced, begin, borrowed, db, decoded, halt, owned, report,
    request, write_stderr,
};

/// The flags [`Options::from_flags`] reads, as a usage line shows them:
/// those of a server that goes on, and those of one that takes a connection.
pub const FLAGS: [&str; 2] = [
    "[--port <port>] [--db <path>] [--max-active <n>] [--max-queue <n>] [--shutdown-grace <ms>] [--max-body <bytes>] [--deadline <ms>] [--shutdown-on-stdin-eof]",
    "--once [--port <port>] [--db <path>] [--max-body <bytes>] [--deadline <ms>]",
];

/// What bounds a request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// The most bytes a request's body holds.
    pub max_body: u64,
    /// How long the whole request may take, in milliseconds.
    pub deadline_ms: u64,
}

/// How a server that goes on after a request does so.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Service {
    /// How many connections are handled at once, at least 1.
    pub max_active: usize,
    /// How many more wait for their turn. Any other is answered with a 503.
    pub max_queue: usize,
    /// How long the requests begun may take once the server is told to stop,
    /// in milliseconds.
    pub grace_ms: u64,
    /// Whether the end of standard input tells it to.
    pub until_stdin_ends: bool,
}

/// What the flags of a server say.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Options {
    /// The port to listen on, 0 for one the system picks.
    pub port: u16,
    /// The file of the database `handle` is given.
    pub db: Option<String>,
    pub limits: Limits,
    /// `None` for a server that takes one connection.
    pub service: Option<Service>,
}

impl Options {
    /// What `flags` give, each flag at most once and in any order. A number
    /// is written in decimal digits alone; `--max-active` and each time are at
    /// least 1. `--once` goes with none of [`Service`]'s flags. `None` when
    /// they don't parse.
    pub fn from_flags(flags: &[String]) -> Option<Options> {
        fn once(seen: &mut bool) -> Option<()> {
            (!std::mem::replace(seen, true)).then_some(())
        }
        let (mut one, mut until_stdin_ends) = (false, false);
        let (mut port, mut db, mut max_active, mut max_queue) = (None, None, None, None);
        let (mut grace_ms, mut max_body, mut deadline_ms) = (None, None, None);
        let mut given = flags.iter();
        while let Some(flag) = given.next() {
            let slot = match flag.as_str() {
                "--once" => {
                    once(&mut one)?;
                    continue;
                }
                "--shutdown-on-stdin-eof" => {
                    once(&mut until_stdin_ends)?;
                    continue;
                }
                "--db" => {
                    if db.replace(given.next()?.clone()).is_some() {
                        return None;
                    }
                    continue;
                }
                "--port" => &mut port,
                "--max-active" => &mut max_active,
                "--max-queue" => &mut max_queue,
                "--shutdown-grace" => &mut grace_ms,
                "--max-body" => &mut max_body,
                "--deadline" => &mut deadline_ms,
                _ => return None,
            };
            let number = given
                .next()
                .filter(|n| n.bytes().all(|b| b.is_ascii_digit()))?
                .parse::<u64>()
                .ok()?;
            if slot.replace(number).is_some() {
                return None;
            }
        }
        let many = until_stdin_ends
            || [max_active, max_queue, grace_ms]
                .iter()
                .any(Option::is_some);
        if one && many || [max_active, grace_ms, deadline_ms].contains(&Some(0)) {
            return None;
        }
        let count = |n: Option<u64>, or| usize::try_from(n.unwrap_or(or)).ok();
        Some(Options {
            port: u16::try_from(port.unwrap_or(0)).ok()?,
            db,
            limits: Limits {
                max_body: max_body.unwrap_or(16 * 1024 * 1024),
                deadline_ms: deadline_ms.unwrap_or(30_000),
            },
            service: if one {
                None
            } else {
                Some(Service {
                    max_active: count(max_active, 4)?,
                    max_queue: count(max_queue, 16)?,
                    grace_ms: grace_ms.unwrap_or(5000),
                    until_stdin_ends,
                })
            },
        })
    }

    /// Why these flags can't serve a `handle` that takes a `Database`, or one
    /// that doesn't: a usage error.
    pub fn misfit(&self, takes_database: bool) -> Option<&'static str> {
        match (takes_database, &self.db) {
            (true, None) => Some("`handle` takes a `Database`: name its file with `--db <path>`"),
            (false, Some(_)) => Some("`handle` takes no `Database`, so there is no use for `--db`"),
            _ => None,
        }
    }
}

/// What `handle` gives: the program's `enum Reply { Answered(text: Text),
/// Refused(reason: Text) }`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Reply {
    /// `200 OK` with this body.
    Answered(String),
    /// `400 Bad Request` with this body.
    Refused(String),
}

/// A request that was handled, with its answer or why handling it stopped.
pub type Handled = (Request, Result<Reply, String>);

#[cfg(not(target_arch = "wasm32"))]
pub use host::Request;

/// Serves requests with `handler` as `options` say: one connection, or many
/// until it is told to stop ([`Service`]). `headers` are the names, in lower
/// case, of those each request must have, whose values
/// [`Request::take_headers`] gives. `Err` says why it couldn't serve on.
///
/// `handler` gives the request back with its answer, or with why it stopped.
/// A server that takes one connection then closes it with no answer and gives
/// that reason; one that goes on answers with a 500 and writes the reason to
/// standard error after `program`. A panic of its ends the process.
#[cfg(not(target_arch = "wasm32"))]
pub fn serve<H>(
    options: &Options,
    headers: &[String],
    program: &str,
    handler: H,
) -> Result<(), String>
where
    H: Fn(Request) -> Handled + Send + Sync + 'static,
{
    match &options.service {
        Some(service) => service::serve(options, service, headers, program, handler),
        None => host::serve_once(options, headers, handler),
    }
}

/// A request, which nothing makes where there is no network.
#[cfg(target_arch = "wasm32")]
pub struct Request(std::convert::Infallible);

#[cfg(target_arch = "wasm32")]
impl Request {
    /// The next chunk of the body.
    pub fn next_chunk(&mut self) -> Result<Option<Vec<u8>>, String> {
        match self.0 {}
    }

    /// The values of the headers `handle` takes.
    pub fn take_headers(&mut self) -> Vec<String> {
        match self.0 {}
    }
}

/// Says that there is no network here.
#[cfg(target_arch = "wasm32")]
pub fn serve<H>(
    _options: &Options,
    _headers: &[String],
    _program: &str,
    _handler: H,
) -> Result<(), String>
where
    H: Fn(Request) -> Handled + Send + Sync + 'static,
{
    Err("this system has no network".to_string())
}

/// The `Chunks` compiled code holds for the request's body: no file's,
/// which count from 1, nor standard input's, 0.
pub(crate) const REQUEST_CHUNKS: i64 = i64::MIN;

thread_local! {
    /// The request compiled code is handling on this thread. It isn't among
    /// the files, which close at their end: its connection stays open for the
    /// answer.
    static REQUEST: RefCell<Option<Request>> = const { RefCell::new(None) };
}

/// The next chunk of the body of the request compiled code is handling.
pub(crate) fn request_chunk() -> Result<Option<Vec<u8>>, String> {
    REQUEST.with_borrow_mut(|request| match request {
        Some(request) => request.next_chunk(),
        None => halt("no request to read"),
    })
}

/// Closes the connection of the request compiled code is handling on this
/// thread, if any, with no answer: the run stops. Windows would reset one
/// still open when the process ends, where `accord serve` closes it. One being
/// read stays open, since a stop in the middle of a read holds it.
pub(crate) fn abandon() {
    let _ = REQUEST.try_with(|request| {
        if let Ok(mut request) = request.try_borrow_mut() {
            *request = None;
        }
    });
}

/// The compiled `handle`: it takes the values of the headers it asked
/// [`accord_serve`] for, each a `Text` whose reference it is given; the
/// request's body, a `Chunks`; and the server's `Database`, which means
/// nothing to one that takes none. It writes the text of its `Reply`, whose
/// reference it gives up, to `text`, and gives the variant's place: 0 for
/// `Answered` and 1 for `Refused`. It may unwind, as
/// [`accord_stop`](crate::accord_stop) says.
pub type Handle = extern "C-unwind" fn(
    headers: *const *mut Header,
    body: i64,
    db: i64,
    text: *mut *mut Header,
) -> i32;

/// What `handle` gives of the request in [`REQUEST`], with these `headers`.
fn replied(handle: Handle, headers: &[String]) -> Reply {
    let headers: Vec<*mut Header> = headers.iter().map(|value| owned(value)).collect();
    let mut text = std::ptr::null_mut();
    let place = handle(
        headers.as_ptr(),
        REQUEST_CHUNKS,
        db::KEPT_DATABASE,
        &mut text,
    );
    // SAFETY: `handle` wrote a `Text` and gave its reference up.
    let said = unsafe {
        let said = borrowed(text);
        match (*text).count {
            0 => {}
            1 => accord_free(text),
            count => (*text).count = count - 1,
        }
        said
    };
    match place {
        0 => Reply::Answered(said),
        _ => Reply::Refused(said),
    }
}

/// `handle` as [`serve`] takes it: a request that stops gives why, holding
/// nothing any more.
fn handled(handle: Handle) -> impl Fn(Request) -> Handled + Send + Sync + 'static {
    move |mut given| {
        let headers = given.take_headers();
        REQUEST.set(Some(given));
        let reply = request::handled(|| replied(handle, &headers));
        match REQUEST.take() {
            Some(given) => (given, reply),
            None => halt("the request was lost"),
        }
    }
}

/// Serves requests with `handle` as the arguments say ([`FLAGS`]) and gives
/// the process's exit code: 0 once a server that takes one connection has
/// closed it, whatever the answer, or one that goes on was told to stop and
/// did; 2 when the arguments aren't those flags, or name a database when
/// `has_db` is 0 or none when it isn't; and 4 when the runtime can't open the
/// database, can't listen or stops, or a request never ends, saying why on
/// standard error after `program`. `headers` are the names, in lower case, of
/// the `header_count` headers whose values `handle` takes.
///
/// # Safety
///
/// `program` must point to a NUL-terminated string, and `headers` to
/// `header_count` pointers to one each.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn accord_serve(
    handle: Handle,
    headers: *const *const c_char,
    header_count: i64,
    has_db: i32,
    program: *const c_char,
) -> i32 {
    // SAFETY: the caller passes a NUL-terminated string.
    let program = begin(unsafe { CStr::from_ptr(program) });
    let headers: Vec<String> = (0..usize::try_from(header_count).unwrap_or(0))
        .map(|at| {
            // SAFETY: the caller passes `header_count` pointers, each to a
            // NUL-terminated string.
            let name = unsafe { CStr::from_ptr(*headers.add(at)) };
            name.to_string_lossy().into_owned()
        })
        .collect();
    let flags: Option<Vec<String>> = std::env::args_os()
        .skip(1)
        .enumerate()
        .map(|(index, given)| decoded(index, given).ok())
        .collect();
    let [many, one] = FLAGS;
    let usage = format!("usage: {program} {many}\n       {program} {one}\n");
    let Some(options) = flags.and_then(|flags| Options::from_flags(&flags)) else {
        write_stderr(&usage);
        return 2;
    };
    if let Some(misfit) = options.misfit(has_db != 0) {
        write_stderr(&format!("{program}: {misfit}\n{usage}"));
        return 2;
    }
    match serve(&options, &headers, &program, handled(handle)) {
        Ok(()) if balanced(&program) => 0,
        Ok(()) => STOPPED,
        Err(reason) => {
            report(&program, &reason);
            STOPPED
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
mod host {
    use std::io::{ErrorKind, Read, Write};
    use std::net::{Shutdown, TcpListener, TcpStream};
    use std::sync::{Arc, OnceLock};
    use std::time::{Duration, Instant};

    use super::{Handled, Options, Reply};
    use crate::db::{self, Database};
    use crate::{CHUNK, failure, holdable, write_stdout};

    /// The most bytes a head holds, the empty line that ends it included.
    const MAX_HEADER_BYTES: usize = 8192;
    /// The most header lines a head holds.
    const MAX_HEADERS: usize = 32;
    /// The shortest wait the system is asked for: it takes 0 as no limit.
    const FLOOR: Duration = Duration::from_millis(1);
    /// How long, and how much of, what a client still sends is read once it
    /// is answered: closing with bytes unread resets the connection, which can
    /// take the answer from a client that hasn't read it yet.
    pub(super) const LINGER: Duration = Duration::from_millis(500);
    pub(super) const LINGER_BYTES: usize = 256 * 1024;

    /// Why the body can't be read on, as `Interrupted` says it.
    const TIMED_OUT: &str = "Timed out";
    const CLOSED_EARLY: &str = "Connection closed early";

    /// An answer's status code and reason phrase, which is also the body of
    /// an answer the runtime gives itself.
    pub(super) type Status = (u16, &'static str);

    const OK: Status = (200, "OK");
    const BAD_REQUEST: Status = (400, "Bad Request");
    const FORBIDDEN: Status = (403, "Forbidden");
    const NOT_FOUND: Status = (404, "Not Found");
    const METHOD_NOT_ALLOWED: Status = (405, "Method Not Allowed");
    const LENGTH_REQUIRED: Status = (411, "Length Required");
    const CONTENT_TOO_LARGE: Status = (413, "Content Too Large");
    const UNSUPPORTED_MEDIA_TYPE: Status = (415, "Unsupported Media Type");
    const EXPECTATION_FAILED: Status = (417, "Expectation Failed");
    const FIELDS_TOO_LARGE: Status = (431, "Request Header Fields Too Large");
    const INTERNAL_SERVER_ERROR: Status = (500, "Internal Server Error");
    const NOT_IMPLEMENTED: Status = (501, "Not Implemented");
    const VERSION_NOT_SUPPORTED: Status = (505, "HTTP Version Not Supported");

    /// Why the runtime can't listen, as the words it writes say it.
    fn unheard(error: &std::io::Error) -> String {
        format!("can't listen on 127.0.0.1: {}", failure(error))
    }

    /// Listens on `port` of `127.0.0.1`, or on one the system picks when it is
    /// 0, and gives which.
    pub(super) fn listen(port: u16) -> Result<(TcpListener, u16), String> {
        let listener = TcpListener::bind(("127.0.0.1", port)).map_err(|e| unheard(&e))?;
        let port = listener.local_addr().map_err(|e| unheard(&e))?.port();
        Ok((listener, port))
    }

    /// Writes `listening on 127.0.0.1:<port>` to standard output.
    pub(super) fn announce(port: u16) -> Result<(), String> {
        if write_stdout(&format!("listening on 127.0.0.1:{port}\n")) {
            Ok(())
        } else {
            Err("can't write the address to standard output".to_string())
        }
    }

    /// When a request must end: at a time of its own or, once a service is
    /// told to stop, at the end of its grace when that comes first.
    #[derive(Clone)]
    pub(super) struct Deadline {
        own: Instant,
        cutoff: Arc<OnceLock<Instant>>,
    }

    impl Deadline {
        /// `ms` milliseconds after `start`, or at `cutoff`.
        pub(super) fn after(
            start: Instant,
            ms: u64,
            cutoff: &Arc<OnceLock<Instant>>,
        ) -> Result<Deadline, String> {
            let own = start
                .checked_add(Duration::from_millis(ms))
                .ok_or("the deadline is later than the system's clock can tell")?;
            Ok(Deadline {
                own,
                cutoff: Arc::clone(cutoff),
            })
        }

        fn at(&self) -> Instant {
            self.cutoff.get().map_or(self.own, |end| self.own.min(*end))
        }

        pub(super) fn passed(&self) -> bool {
            left_until(self.at()).is_err()
        }

        /// Whether a service's grace is over, when it closes the connections
        /// still open.
        fn cut(&self) -> bool {
            self.cutoff.get().is_some_and(|end| *end <= Instant::now())
        }
    }

    /// Runs `handler` on `request`, during which the database this thread
    /// keeps waits for a lock no longer than the request may take.
    pub(super) fn handled(request: Request, handler: impl Fn(Request) -> Handled) -> Handled {
        let deadline = request.deadline.clone();
        db::bound_kept(Some(Box::new(move || deadline.at())));
        let ended = handler(request);
        db::bound_kept(None);
        ended
    }

    /// `count` connections to the database `options` name, none when they
    /// name none.
    pub(super) fn databases(options: &Options, count: usize) -> Result<Vec<Database>, String> {
        let Some(path) = &options.db else {
            return Ok(Vec::new());
        };
        (0..count)
            .map(|_| {
                Database::open(path)
                    .map_err(|error| format!("can't open the database `{path}`: {}", error.name()))
            })
            .collect()
    }

    /// Listens on the port `options` name, or on one the system picks when it
    /// is 0, and serves one connection: [`super::serve`] without a
    /// [`super::Service`].
    pub(super) fn serve_once(
        options: &Options,
        headers: &[String],
        handler: impl Fn(Request) -> Handled,
    ) -> Result<(), String> {
        let (listener, port) = listen(options.port)?;
        for database in databases(options, 1)? {
            db::keep(database);
        }
        announce(port)?;
        let stream = loop {
            match listener.accept() {
                Ok((stream, _)) => break stream,
                // A client that gave up before it was taken isn't the one.
                Err(error)
                    if matches!(
                        error.kind(),
                        ErrorKind::ConnectionAborted | ErrorKind::ConnectionReset
                    ) => {}
                Err(error) => {
                    return Err(format!("can't take a connection: {}", failure(&error)));
                }
            }
        };
        // Any later client is refused rather than left waiting.
        drop(listener);
        let limits = &options.limits;
        let deadline = Deadline::after(Instant::now(), limits.deadline_ms, &Arc::default())?;
        let stream = Arc::new(stream);
        let ended = match admitted(stream, port, limits.max_body, headers, deadline) {
            Some(request) => {
                let (request, reply) = handled(request, handler);
                reply.map(|reply| request.reply(&reply))
            }
            None => Ok(()),
        };
        db::close_kept();
        ended
    }

    /// Reads a request's head from `stream`: the request, or `None` once one
    /// that isn't admitted is answered, or closed when it timed out. It must
    /// have each of `headers`.
    pub(super) fn admitted(
        stream: Arc<TcpStream>,
        port: u16,
        max_body: u64,
        headers: &[String],
        deadline: Deadline,
    ) -> Option<Request> {
        // It fails only on a connection the client has already reset, which
        // the first read finds.
        let _ = stream
            .set_nonblocking(false)
            .and_then(|()| stream.set_nodelay(true));
        let mut read = Vec::new();
        let mut framing = Framing::default();
        let refused = loop {
            match framing.end(&read) {
                Ok(Some(end)) => match judged(&read[..end], port, max_body, headers) {
                    Ok(Head { length, headers }) => {
                        return Some(Request {
                            stream: Some(stream),
                            deadline,
                            ahead: read.split_off(end),
                            left: length,
                            failed: None,
                            headers,
                        });
                    }
                    Err(status) => break status,
                },
                Ok(None) if read.len() == MAX_HEADER_BYTES => break FIELDS_TOO_LARGE,
                Ok(None) => {}
                Err(status) => break status,
            }
            let mut buffer = [0; 2048];
            let room = buffer.len().min(MAX_HEADER_BYTES - read.len());
            match timed_read(&stream, &deadline, &mut buffer[..room]) {
                // A client may close only its own side, so it still hears
                // that its head never ended.
                Ok(0) => break BAD_REQUEST,
                Ok(count) => read.extend_from_slice(&buffer[..count]),
                Err(_) => return None,
            }
        };
        answer(&stream, &deadline, refused, refused.1);
        None
    }

    /// A request whose head was admitted.
    pub struct Request {
        /// `None` once it timed out: a socket whose read timed out is in no
        /// state Windows defines, so it is closed there and then.
        stream: Option<Arc<TcpStream>>,
        deadline: Deadline,
        /// What was read after the head and not given yet.
        ahead: Vec<u8>,
        /// How many bytes of the body are still to give.
        left: u64,
        /// Why the body can't be read, once it can't.
        failed: Option<&'static str>,
        /// The values of the headers `handle` takes, in its order.
        headers: Vec<String>,
    }

    impl Request {
        /// The values of the headers [`super::serve`] was given the names
        /// of, in that order. A later call gives none.
        pub fn take_headers(&mut self) -> Vec<String> {
            std::mem::take(&mut self.headers)
        }

        /// The next chunk of the body, of at most [`CHUNK`] bytes, `None`
        /// once every byte `Content-Length` counts is given, or why it can't
        /// be read, which each later call says too. The connection stays
        /// open at the body's end, for the answer.
        pub fn next_chunk(&mut self) -> Result<Option<Vec<u8>>, String> {
            if let Some(reason) = self.failed {
                return Err(reason.to_string());
            }
            if self.left == 0 {
                return Ok(None);
            }
            let room = usize::try_from(self.left).unwrap_or(CHUNK).min(CHUNK);
            let mut chunk = std::mem::take(&mut self.ahead);
            // The body's end is `Content-Length`'s: bytes after it are no
            // part of the request, and nothing reads them.
            chunk.truncate(room);
            if chunk.is_empty() {
                chunk = vec![0; room];
                let read = match &self.stream {
                    Some(stream) => timed_read(stream, &self.deadline, &mut chunk),
                    None => Err(Broken::TimedOut),
                };
                match read {
                    Ok(count) if count > 0 => chunk.truncate(count),
                    Ok(_) | Err(Broken::Closed) => return self.fail(CLOSED_EARLY),
                    Err(Broken::TimedOut) => {
                        self.stream = None;
                        return self.fail(TIMED_OUT);
                    }
                }
            }
            self.left -= chunk.len() as u64;
            Ok(Some(chunk))
        }

        fn fail(&mut self, reason: &'static str) -> Result<Option<Vec<u8>>, String> {
            self.failed = Some(reason);
            Err(reason.to_string())
        }

        /// Answers the request and closes its connection, which is already
        /// closed when the request timed out.
        pub(super) fn reply(self, reply: &Reply) {
            match reply {
                Reply::Answered(text) => self.answer(OK, text),
                Reply::Refused(reason) => self.answer(BAD_REQUEST, reason),
            }
        }

        /// Answers the request with a 500, as [`Self::reply`] does.
        pub(super) fn reply_stopped(self) {
            self.answer(INTERNAL_SERVER_ERROR, INTERNAL_SERVER_ERROR.1);
        }

        fn answer(self, status: Status, body: &str) {
            if let Some(stream) = self.stream {
                answer(&stream, &self.deadline, status, body);
            }
        }
    }

    /// Why a connection can't be read or written.
    #[derive(Debug, PartialEq)]
    enum Broken {
        TimedOut,
        Closed,
    }

    /// How long is left until `deadline`, or that it passed, which less than
    /// [`FLOOR`] counts as.
    fn left_until(deadline: Instant) -> Result<Duration, Broken> {
        deadline
            .checked_duration_since(Instant::now())
            .filter(|left| *left >= FLOOR)
            .ok_or(Broken::TimedOut)
    }

    /// Runs `call`, one read or write that `arm` gives the time left until
    /// `deadline`, again when a signal interrupts it. One that a service cut
    /// short, by closing the connection under it, timed out.
    fn timed(
        deadline: &Deadline,
        arm: impl Fn(Duration) -> std::io::Result<()>,
        mut call: impl FnMut() -> std::io::Result<usize>,
    ) -> Result<usize, Broken> {
        loop {
            arm(left_until(deadline.at())?).map_err(|_| Broken::Closed)?;
            match call() {
                Ok(count) if count > 0 => return Ok(count),
                _ if deadline.cut() => return Err(Broken::TimedOut),
                Ok(count) => return Ok(count),
                Err(error) => match error.kind() {
                    ErrorKind::Interrupted => {}
                    // The system says either for a wait that ran out.
                    ErrorKind::WouldBlock | ErrorKind::TimedOut => return Err(Broken::TimedOut),
                    _ => return Err(Broken::Closed),
                },
            }
        }
    }

    /// One read into `buffer` by `deadline`: how many bytes, 0 at the end.
    fn timed_read(
        mut stream: &TcpStream,
        deadline: &Deadline,
        buffer: &mut [u8],
    ) -> Result<usize, Broken> {
        let socket = stream;
        timed(
            deadline,
            |left| socket.set_read_timeout(Some(left)),
            || stream.read(buffer),
        )
    }

    /// Writes all of `bytes` by `deadline`.
    fn timed_write(
        mut stream: &TcpStream,
        deadline: &Deadline,
        mut bytes: &[u8],
    ) -> Result<(), Broken> {
        let socket = stream;
        while !bytes.is_empty() {
            let count = timed(
                deadline,
                |left| socket.set_write_timeout(Some(left)),
                || stream.write(bytes),
            )?;
            if count == 0 {
                return Err(Broken::Closed);
            }
            bytes = &bytes[count..];
        }
        Ok(())
    }

    /// Answers with `status` and `body` by `deadline`, then closes: it ends
    /// its own side first and reads on for a while, within [`LINGER`] and
    /// [`LINGER_BYTES`], so the client can read the answer. A connection
    /// that can't take the answer is closed at once: nobody is left to tell.
    fn answer(stream: &TcpStream, deadline: &Deadline, status: Status, body: &str) {
        if timed_write(stream, deadline, rendered(status, body).as_bytes()).is_err() {
            return;
        }
        match stream.shutdown(Shutdown::Write) {
            // macOS says so once the client has closed.
            Err(error) if error.kind() != ErrorKind::NotConnected => return,
            _ => {}
        }
        let until = Deadline {
            own: Instant::now() + LINGER,
            cutoff: Arc::clone(&deadline.cutoff),
        };
        let (mut buffer, mut drained) = ([0; 8192], 0);
        while drained < LINGER_BYTES {
            match timed_read(stream, &until, &mut buffer) {
                Ok(count) if count > 0 => drained += count,
                _ => return,
            }
        }
        // More is still coming, and closing now would reset the connection:
        // the client gets the rest of the time to read the answer.
        while !until.passed() {
            let left = until.at().saturating_duration_since(Instant::now());
            std::thread::sleep(left.min(Duration::from_millis(10)));
        }
    }

    /// The answer's bytes: its head, then `body`.
    pub(super) fn rendered(status: Status, body: &str) -> String {
        let (code, reason) = status;
        let allow = if status == METHOD_NOT_ALLOWED {
            "Allow: POST\r\n"
        } else {
            ""
        };
        format!(
            "HTTP/1.1 {code} {reason}\r\nConnection: close\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: {}\r\n{allow}\r\n{body}",
            body.len()
        )
    }

    /// Finds a head's end in bytes that arrive a few at a time, looking at
    /// each once, so what it says never depends on how they arrive.
    #[derive(Default)]
    struct Framing {
        /// How many bytes were looked at.
        at: usize,
        /// Where the line being read starts.
        line: usize,
        /// The lines ended so far, the request line included.
        lines: usize,
    }

    impl Framing {
        /// Where the head at the start of `read` ends, after its empty line;
        /// `None` when it doesn't yet. Lines end in CRLF: either byte alone,
        /// a blank before the request line or a header too many refuses it.
        fn end(&mut self, read: &[u8]) -> Result<Option<usize>, Status> {
            while let Some(&byte) = read.get(self.at) {
                if self.at == 0 && matches!(byte, b' ' | b'\t' | b'\r') {
                    return Err(BAD_REQUEST);
                }
                match byte {
                    b'\n' => return Err(BAD_REQUEST),
                    b'\r' => match read.get(self.at + 1) {
                        None => return Ok(None),
                        Some(b'\n') if self.at == self.line => return Ok(Some(self.at + 2)),
                        Some(b'\n') => {
                            self.lines += 1;
                            if self.lines > 1 + MAX_HEADERS {
                                return Err(FIELDS_TOO_LARGE);
                            }
                            self.at += 2;
                            self.line = self.at;
                        }
                        Some(_) => return Err(BAD_REQUEST),
                    },
                    _ => self.at += 1,
                }
            }
            Ok(None)
        }
    }

    /// What a head's fields say, in whatever order they come.
    #[derive(Default)]
    struct Fields<'a> {
        /// The names of the headers `handle` takes, in lower case.
        wanted: &'a [String],
        /// The value of each of `wanted` found, and whether one came twice.
        given: Vec<Option<Vec<u8>>>,
        repeated: bool,
        transfer_encoding: bool,
        expect: bool,
        /// `Origin` or any `Sec-Fetch-*`, which only a browser sends.
        browser: bool,
        lengths: usize,
        length: Vec<u8>,
        hosts: usize,
        host: Vec<u8>,
        types: usize,
        content_type: Vec<u8>,
    }

    /// What an admitted head says.
    struct Head {
        /// How many bytes the body holds.
        length: u64,
        /// The values of the headers `handle` takes, in its order.
        headers: Vec<String>,
    }

    /// What `head`, a request's whole head, says, or the status that refuses
    /// it: `port` is the one it must name, `max_body` the most its body may
    /// hold, and `wanted` the headers it must have, once each.
    fn judged(head: &[u8], port: u16, max_body: u64, wanted: &[String]) -> Result<Head, Status> {
        // `Framing` admits CR and LF only together, at a line's end.
        let mut lines = head
            .split(|b| *b == b'\n')
            .map(|line| line.strip_suffix(b"\r").unwrap_or(line));
        request_line(lines.next().unwrap_or_default())?;
        let mut fields = Fields {
            wanted,
            given: vec![None; wanted.len()],
            ..Fields::default()
        };
        for line in lines.take_while(|line| !line.is_empty()) {
            field(line, &mut fields)?;
        }
        if fields.transfer_encoding {
            return Err(if fields.lengths > 0 {
                BAD_REQUEST
            } else {
                NOT_IMPLEMENTED
            });
        }
        if fields.expect {
            return Err(EXPECTATION_FAILED);
        }
        match fields.lengths {
            0 => return Err(LENGTH_REQUIRED),
            1 => {}
            _ => return Err(BAD_REQUEST),
        }
        let length = match fields.length.as_slice() {
            b"0" => 0,
            [b'1'..=b'9', rest @ ..] if rest.iter().all(u8::is_ascii_digit) => {
                // Only digits: the one failure left is a number too large.
                std::str::from_utf8(&fields.length)
                    .ok()
                    .and_then(|digits| digits.parse::<u64>().ok())
                    .filter(|length| *length <= max_body)
                    .ok_or(CONTENT_TOO_LARGE)?
            }
            _ => return Err(BAD_REQUEST),
        };
        let impossible = |b: &u8| b.is_ascii_control() || matches!(b, b'@' | b' ' | b'/');
        if fields.hosts != 1 || fields.host.is_empty() || fields.host.iter().any(impossible) {
            return Err(BAD_REQUEST);
        }
        // A web page can reach this address, but only under another name or
        // with the browser's own headers.
        if fields.host != format!("127.0.0.1:{port}").as_bytes() || fields.browser {
            return Err(FORBIDDEN);
        }
        if fields.types != 1
            || !fields
                .content_type
                .eq_ignore_ascii_case(b"application/octet-stream")
        {
            return Err(UNSUPPORTED_MEDIA_TYPE);
        }
        if fields.repeated {
            return Err(BAD_REQUEST);
        }
        let headers = fields
            .given
            .iter()
            .map(|value| value.as_deref().and_then(unescaped).ok_or(BAD_REQUEST))
            .collect::<Result<_, _>>()?;
        Ok(Head { length, headers })
    }

    /// The text a header's value percent-encodes in UTF-8, or `None` when it
    /// is no `Text` a program is given: a `%` without two hexadecimal digits
    /// after it, bytes that aren't UTF-8, a NUL, or a character beyond
    /// U+2FFFF. Every other character stands for itself, `+` included.
    fn unescaped(value: &[u8]) -> Option<String> {
        let digit = |b: &u8| char::from(*b).to_digit(16);
        let mut bytes = Vec::with_capacity(value.len());
        let mut rest = value;
        while let Some((&first, after)) = rest.split_first() {
            rest = after;
            if first == b'%' {
                let [high, low, after @ ..] = rest else {
                    return None;
                };
                bytes.push((digit(high)? * 16 + digit(low)?) as u8);
                rest = after;
            } else {
                bytes.push(first);
            }
        }
        let text = String::from_utf8(bytes).ok()?;
        (!text.contains('\0') && holdable(0, &text).is_ok()).then_some(text)
    }

    /// Admits `POST / HTTP/1.1` alone.
    fn request_line(line: &[u8]) -> Result<(), Status> {
        let parts: Vec<&[u8]> = line.split(|b| *b == b' ').collect();
        let [method, target, version] = parts.as_slice() else {
            return Err(BAD_REQUEST);
        };
        if parts.iter().any(|part| part.is_empty()) || line.contains(&b'\t') {
            return Err(BAD_REQUEST);
        }
        if *version != b"HTTP/1.1" {
            return Err(if version.starts_with(b"HTTP/") {
                VERSION_NOT_SUPPORTED
            } else {
                BAD_REQUEST
            });
        }
        if *method != b"POST" {
            return Err(METHOD_NOT_ALLOWED);
        }
        if *target != b"/" {
            return Err(NOT_FOUND);
        }
        Ok(())
    }

    /// Whether a header's name may hold `b`, RFC 9110's `tchar`.
    fn tchar(b: &u8) -> bool {
        b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(b)
    }

    /// Records what the header `line` says in `fields`. A line that starts
    /// with a blank, which once continued the one before, has no name.
    fn field(line: &[u8], fields: &mut Fields) -> Result<(), Status> {
        let colon = line.iter().position(|b| *b == b':').ok_or(BAD_REQUEST)?;
        let (name, value) = (&line[..colon], &line[colon + 1..]);
        if name.is_empty() || !name.iter().all(tchar) {
            return Err(BAD_REQUEST);
        }
        if value
            .iter()
            .any(|b| !b.is_ascii() || (b.is_ascii_control() && *b != b'\t'))
        {
            return Err(BAD_REQUEST);
        }
        // What is left holds no other ASCII whitespace than spaces and tabs.
        let value = value.trim_ascii().to_vec();
        match name.to_ascii_lowercase().as_slice() {
            b"transfer-encoding" => fields.transfer_encoding = true,
            b"expect" => fields.expect = true,
            b"origin" => fields.browser = true,
            name if name.starts_with(b"sec-fetch-") => fields.browser = true,
            b"content-length" => {
                fields.lengths += 1;
                fields.length = value;
            }
            b"host" => {
                fields.hosts += 1;
                fields.host = value;
            }
            b"content-type" => {
                fields.types += 1;
                fields.content_type = value;
            }
            name => {
                if let Some(at) = fields.wanted.iter().position(|w| w.as_bytes() == name) {
                    fields.repeated |= fields.given[at].replace(value).is_some();
                }
            }
        }
        Ok(())
    }

    #[cfg(test)]
    mod tests {
        use std::io::{Read, Write};
        use std::net::{Shutdown, TcpListener, TcpStream};
        use std::sync::Arc;
        use std::time::{Duration, Instant};

        use super::{
            Broken, CHUNK, Deadline, FIELDS_TOO_LARGE, Framing, MAX_HEADER_BYTES, Reply, Request,
            Status, admitted, judged, left_until, unescaped,
        };

        const PORT: u16 = 4000;
        const HOST: &str = "Host: 127.0.0.1:4000";
        const TYPE: &str = "Content-Type: application/octet-stream";
        const FIVE: &str = "Content-Length: 5";

        /// What `head` gives when it comes whole, which a byte at a time
        /// must give too.
        fn parsed(head: &[u8]) -> Result<Option<u64>, u16> {
            let judge = |framed: Result<Option<usize>, Status>| match framed {
                Ok(Some(end)) => judged(&head[..end], PORT, 100, &[])
                    .map(|head| Some(head.length))
                    .map_err(|status| status.0),
                Ok(None) => Ok(None),
                Err(status) => Err(status.0),
            };
            let whole = judge(Framing::default().end(head));
            let mut framing = Framing::default();
            let split = (0..=head.len())
                .map(|k| framing.end(&head[..k]))
                .find(|framed| *framed != Ok(None))
                .unwrap_or(Ok(None));
            assert_eq!(judge(split), whole, "{}", String::from_utf8_lossy(head));
            whole
        }

        /// A `POST /` with `headers` and nothing else.
        fn post(headers: &[&str]) -> Result<Option<u64>, u16> {
            let lines: String = headers.iter().map(|h| format!("{h}\r\n")).collect();
            parsed(format!("POST / HTTP/1.1\r\n{lines}\r\n").as_bytes())
        }

        #[test]
        fn a_whole_head_gives_the_body_s_length() {
            assert_eq!(post(&[HOST, TYPE, FIVE]), Ok(Some(5)));
            assert_eq!(
                post(&[
                    "cONTENT-lENGTH:\t100 ",
                    "content-type:APPLICATION/octet-stream",
                    "X-Other: a\tb",
                    "HOST:127.0.0.1:4000",
                ]),
                Ok(Some(100))
            );
            assert_eq!(post(&[HOST, TYPE, "Content-Length: 0"]), Ok(Some(0)));
            assert_eq!(parsed(b"POST / HTTP/1.1\r\nHost: x\r\n"), Ok(None));
        }

        #[test]
        fn the_request_line_admits_one_form() {
            for (line, status) in [
                ("GET / HTTP/1.1", 405),
                ("post / HTTP/1.1", 405),
                ("POST /x HTTP/1.1", 404),
                ("POST http://127.0.0.1:4000/ HTTP/1.1", 404),
                ("POST / HTTP/1.0", 505),
                ("GET /x HTTP/2", 505),
                ("POST / http/1.1", 400),
                ("POST /", 400),
                ("POST  / HTTP/1.1", 400),
                ("POST / HTTP/1.1 ", 400),
                ("POST\t/ HTTP/1.1", 400),
                ("POST /\t HTTP/1.1", 400),
                (" POST / HTTP/1.1", 400),
                ("\tPOST / HTTP/1.1", 400),
                ("\r\nPOST / HTTP/1.1", 400),
                ("", 400),
            ] {
                let head = format!("{line}\r\n{HOST}\r\n{TYPE}\r\n{FIVE}\r\n\r\n");
                assert_eq!(parsed(head.as_bytes()), Err(status), "{line:?}");
            }
        }

        #[test]
        fn a_line_ends_in_both_bytes() {
            for head in [
                "POST / HTTP/1.1\nHost: x\n\n",
                "POST / HTTP/1.1\r\nHost: x\n",
                "POST / HTTP/1.1\r\nHost: x\ry\r\n\r\n",
                "POST / HTTP/1.1\r\nHost: x\r\n\r\r\n",
                "POST / HTTP/1.1\r\r\n",
            ] {
                assert_eq!(parsed(head.as_bytes()), Err(400), "{head:?}");
            }
        }

        #[test]
        fn a_malformed_header_is_refused() {
            for header in [
                " folded: x",
                "\tfolded",
                ": no name",
                "no colon",
                "Name : x",
                "Na me: x",
                "Náme: x",
                "Name: \u{1}",
                "Name: \u{7f}",
                "Name: é",
                "Na(me: x",
            ] {
                assert_eq!(post(&[HOST, TYPE, FIVE, header]), Err(400), "{header:?}");
            }
        }

        #[test]
        fn each_check_comes_in_its_order() {
            let chunked = "Transfer-Encoding: chunked";
            let expect = "Expect: 100-continue";
            for (headers, status) in [
                (vec![FIVE, chunked, expect], 400),
                (vec![chunked, FIVE], 400),
                (vec![expect, chunked], 501),
                (vec![expect], 417),
                (vec![HOST, TYPE], 411),
                (vec![FIVE, FIVE], 400),
                (vec!["Content-Length: 101"], 413),
                (vec!["Content-Length: 18446744073709551616"], 413),
                (vec![FIVE, TYPE], 400),
                (vec![FIVE, HOST, HOST], 400),
                (vec![FIVE, "Host:"], 400),
                (vec![FIVE, "Host: a@127.0.0.1:4000"], 400),
                (vec![FIVE, "Host: 127.0.0.1:4000/"], 400),
                (vec![FIVE, "Host: 127.0.0.1:4000 x"], 400),
                (vec![FIVE, "Host: 127.0.0.1"], 403),
                (vec![FIVE, "Host: localhost:4000"], 403),
                (vec![FIVE, "Host: 127.0.0.1:4001"], 403),
                (vec![FIVE, HOST, "Origin: null"], 403),
                (vec![FIVE, HOST, TYPE, "Sec-Fetch-Site: none"], 403),
                (vec![FIVE, HOST], 415),
                (vec![FIVE, HOST, TYPE, TYPE], 415),
                (vec![FIVE, HOST, "Content-Type: text/plain"], 415),
            ] {
                assert_eq!(post(&headers), Err(status), "{headers:?}");
            }
            for length in ["", "+5", "-5", "05", "00", "5,5", "5 5", "0x5", "5a"] {
                let length = format!("Content-Length: {length}");
                assert_eq!(post(&[HOST, TYPE, &length]), Err(400), "{length}");
            }
        }

        /// What `handle` is given of a request with `headers`.
        fn taken(headers: &[&str]) -> Result<Vec<String>, u16> {
            let wanted = ["x-accord-job-key", "x-accord-name"].map(str::to_string);
            let lines: String = headers.iter().map(|h| format!("{h}\r\n")).collect();
            let head = format!("POST / HTTP/1.1\r\n{HOST}\r\n{TYPE}\r\n{FIVE}\r\n{lines}\r\n");
            judged(head.as_bytes(), PORT, 100, &wanted)
                .map(|head| head.headers)
                .map_err(|status| status.0)
        }

        #[test]
        fn each_header_handle_takes_comes_once() {
            let (key, name) = ("X-Accord-Job-Key: a%20b", "x-ACCORD-name:\t%c3%B1+ c ");
            let want = Ok(vec!["a b".to_string(), "ñ+ c".to_string()]);
            assert_eq!(taken(&[key, name]), want);
            assert_eq!(taken(&[name, "X-Accord-Other: %", key]), want);
            for wrong in [
                vec![],
                vec![key],
                vec![name],
                vec![key, name, name],
                vec![key, name, "X-Accord-Name: other"],
                vec![key, "X-Accord-Name: %"],
                vec![key, "X_Accord_Name: a"],
            ] {
                assert_eq!(taken(&wrong), Err(400), "{wrong:?}");
            }
            let empty = taken(&[key, "X-Accord-Name:"]);
            assert_eq!(empty, Ok(vec!["a b".to_string(), String::new()]));
        }

        #[test]
        fn a_header_s_value_is_percent_encoded_utf_8() {
            for (value, text) in [
                ("", Some("")),
                ("a%41%2f%2F", Some("aA//")),
                ("%25%0A", Some("%\n")),
                ("%F0%AF%BF%BF", Some("\u{2FFFF}")),
                ("%F0%B0%80%80", None),
                ("%00", None),
                ("%", None),
                ("%4", None),
                ("%4g", None),
                ("%+4", None),
                ("%C3", None),
                ("%C0%80", None),
                ("%ED%A0%80", None),
            ] {
                assert_eq!(unescaped(value.as_bytes()).as_deref(), text, "{value}");
            }
        }

        #[test]
        fn a_head_holds_32_headers() {
            let mut headers = vec![HOST, TYPE, FIVE];
            headers.resize(32, "X: y");
            assert_eq!(post(&headers), Ok(Some(5)));
            headers.push("X: y");
            assert_eq!(post(&headers), Err(431));
        }

        /// A connection's two ends, the client's first.
        fn connected() -> (TcpStream, Arc<TcpStream>) {
            let listener = TcpListener::bind("127.0.0.1:0").expect("binds");
            let client = TcpStream::connect(listener.local_addr().expect("bound")).expect("joins");
            (client, Arc::new(listener.accept().expect("accepts").0))
        }

        fn soon(ms: u64) -> Deadline {
            Deadline::after(Instant::now(), ms, &Arc::default()).expect("a time")
        }

        fn head(length: usize) -> String {
            format!("POST / HTTP/1.1\r\n{HOST}\r\n{TYPE}\r\nContent-Length: {length}\r\n\r\n")
        }

        fn heard(client: &mut TcpStream) -> String {
            let mut answer = String::new();
            client.read_to_string(&mut answer).expect("an answer");
            answer
        }

        fn body(request: &mut Request) -> Result<Vec<u8>, String> {
            let mut all = Vec::new();
            while let Some(chunk) = request.next_chunk()? {
                assert!(!chunk.is_empty() && chunk.len() <= CHUNK);
                all.extend(chunk);
            }
            Ok(all)
        }

        #[test]
        fn a_body_ends_at_its_length_and_is_answered_after_a_half_close() {
            let sent: Vec<u8> = (0..200_000).map(|k| k as u8).collect();
            let (mut client, server) = connected();
            let writer = {
                let (mut client, sent) = (client.try_clone().expect("clones"), sent.clone());
                std::thread::spawn(move || {
                    client.write_all(head(sent.len()).as_bytes()).expect("head");
                    client.write_all(&sent).expect("body");
                    client.write_all(b"beyond").expect("more");
                    client.shutdown(Shutdown::Write).expect("half-closes");
                })
            };
            let mut request = admitted(server, PORT, 200_000, &[], soon(20_000)).expect("admitted");
            assert_eq!(body(&mut request), Ok(sent));
            assert_eq!(request.next_chunk(), Ok(None));
            writer.join().expect("writes");
            request.reply(&Reply::Answered("sí\n".to_string()));
            assert_eq!(
                heard(&mut client),
                "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: 4\r\n\r\nsí\n"
            );
        }

        #[test]
        fn a_body_cut_short_is_interrupted_and_still_answered() {
            let (mut client, server) = connected();
            client.write_all(head(10).as_bytes()).expect("head");
            client.write_all(b"abc").expect("part");
            client.shutdown(Shutdown::Write).expect("half-closes");
            let mut request = admitted(server, PORT, 10, &[], soon(20_000)).expect("admitted");
            assert_eq!(request.next_chunk(), Ok(Some(b"abc".to_vec())));
            for _ in 0..2 {
                let early = Err("Connection closed early".to_string());
                assert_eq!(request.next_chunk(), early);
            }
            request.reply(&Reply::Refused("short".to_string()));
            let answer = heard(&mut client);
            assert!(answer.starts_with("HTTP/1.1 400 Bad Request\r\n"));
            assert!(answer.ends_with("\r\n\r\nshort"));
        }

        #[test]
        fn a_request_that_times_out_is_closed_unanswered() {
            let (mut client, server) = connected();
            client.write_all(head(10).as_bytes()).expect("head");
            let mut request = admitted(server, PORT, 10, &[], soon(1000)).expect("admitted");
            for _ in 0..2 {
                assert_eq!(request.next_chunk(), Err("Timed out".to_string()));
            }
            // Closed there and then, before any reply.
            assert_eq!(heard(&mut client), "");
            request.reply(&Reply::Answered("late".to_string()));

            let (mut client, server) = connected();
            client.write_all(b"POST / HT").expect("part of a head");
            assert!(admitted(server, PORT, 10, &[], soon(200)).is_none());
            assert_eq!(heard(&mut client), "");
        }

        /// The deadline is the whole request's: bytes that keep coming
        /// don't extend it.
        #[test]
        fn a_slow_head_doesn_t_extend_the_deadline() {
            let (mut client, server) = connected();
            let writer = std::thread::spawn(move || {
                while client.write_all(b"P").is_ok() {
                    std::thread::sleep(Duration::from_millis(20));
                }
            });
            let started = Instant::now();
            assert!(admitted(server, PORT, 10, &[], soon(300)).is_none());
            assert!(started.elapsed() < Duration::from_secs(10));
            writer.join().expect("is cut off");
        }

        #[test]
        fn a_refused_head_is_answered() {
            let long = format!("POST / HTTP/1.1\r\nX: {}", "x".repeat(MAX_HEADER_BYTES));
            for (sent, first, allow) in [
                ("GET / HTTP/1.1\r\n\r\n", "405 Method Not Allowed", true),
                ("POST / HTTP/1.1\r\n", "400 Bad Request", false),
                (&long, "431 Request Header Fields Too Large", false),
            ] {
                let (mut client, server) = connected();
                client.write_all(sent.as_bytes()).expect("sends");
                client.shutdown(Shutdown::Write).expect("half-closes");
                assert!(admitted(server, PORT, 10, &[], soon(20_000)).is_none());
                let answer = heard(&mut client);
                assert!(answer.starts_with(&format!("HTTP/1.1 {first}\r\n")));
                assert!(answer.ends_with(&format!("\r\n\r\n{}", &first[4..])));
                assert_eq!(answer.contains("\r\nAllow: POST\r\n"), allow);
            }
        }

        /// Far more than is read after an answer is still coming when it is
        /// given, and the client reads the answer all the same.
        #[test]
        fn an_upload_refused_early_still_reads_why() {
            let (mut client, server) = connected();
            let mut upload = client.try_clone().expect("clones");
            let writer = std::thread::spawn(move || {
                // The server stops reading before it has all of it.
                let _ = upload.write_all(head(8 << 20).as_bytes());
                let _ = upload.write_all(&vec![b'x'; 8 << 20]);
            });
            let refused = std::thread::spawn(move || {
                assert!(admitted(server, PORT, 10, &[], soon(20_000)).is_none());
            });
            std::thread::sleep(Duration::from_millis(100));
            assert!(heard(&mut client).starts_with("HTTP/1.1 413 Content Too Large\r\n"));
            refused.join().expect("answers");
            writer.join().expect("the upload ends");
        }

        #[test]
        fn a_head_holds_8192_bytes() {
            for (over, admits) in [(0, true), (1, false)] {
                let bare = head(5).len() + "X: \r\n".len();
                let pad = "x".repeat(MAX_HEADER_BYTES - bare + over);
                let sent = head(5).replacen(HOST, &format!("X: {pad}\r\n{HOST}"), 1);
                assert_eq!(sent.len(), MAX_HEADER_BYTES + over);
                let (mut client, server) = connected();
                client.write_all(sent.as_bytes()).expect("sends");
                client.shutdown(Shutdown::Write).expect("half-closes");
                let request = admitted(server, PORT, 10, &[], soon(20_000));
                assert_eq!(request.is_some(), admits);
                if !admits {
                    assert!(heard(&mut client).contains(FIELDS_TOO_LARGE.1));
                }
            }
        }

        #[test]
        fn less_than_a_millisecond_left_is_none() {
            assert_eq!(left_until(Instant::now()), Err(Broken::TimedOut));
            assert!(left_until(soon(10_000).at()).is_ok());
        }
    }
}

/// Serving many requests: a fixed number of workers, a bounded queue before
/// them, and an orderly end.
///
/// The calling thread accepts. Under one lock it hands each connection to the
/// workers or, when as many as may be are active and waiting, to the
/// [`Closer`], which alone waits for the clients refused; so a flood of them
/// never keeps the next client from being taken.
#[cfg(not(target_arch = "wasm32"))]
mod service {
    use std::collections::VecDeque;
    use std::io::{ErrorKind, Read, Write};
    use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream};
    use std::panic::{AssertUnwindSafe, catch_unwind};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, PoisonError, Weak};
    use std::thread::JoinHandle;
    use std::time::{Duration, Instant};

    use super::host::{
        Deadline, LINGER, LINGER_BYTES, Request, Status, admitted, announce, databases, handled,
        listen, rendered,
    };
    use super::{Handled, Limits, Options, Service};
    use crate::db::{self, Database};
    use crate::{exit_stopped, failure, report};

    const UNAVAILABLE: Status = (503, "Service Unavailable");

    /// Each worker's stack: room for the calls a program may nest, as much as
    /// `accord` gives its own threads (`accord::STACK`).
    const STACK: usize = 64 << 20;
    /// How many clients are refused at once with an answer. Beyond them a
    /// connection is closed with none.
    const REFUSED: usize = 64;
    /// How often what can't be waited for is looked at again.
    const TICK: Duration = Duration::from_millis(10);
    /// How long a request has to end once its connection is closed under it.
    const MARGIN: Duration = Duration::from_millis(500);

    fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
        mutex.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// `condition` waited for with `guard`, for at most `time`.
    fn waited<'a, T>(
        condition: &Condvar,
        guard: MutexGuard<'a, T>,
        time: Duration,
    ) -> MutexGuard<'a, T> {
        condition
            .wait_timeout(guard, time)
            .unwrap_or_else(PoisonError::into_inner)
            .0
    }

    /// [`super::serve`] with a [`Service`]: serves until it is told to stop,
    /// by SIGINT or SIGTERM, by Windows' console events, or by the end of
    /// standard input when `service` says so. Then it takes no more, gives
    /// those begun the time `service` allows, and returns; `Err` also says
    /// that a request never ended, whose thread runs still.
    pub(super) fn serve<H>(
        options: &Options,
        service: &Service,
        headers: &[String],
        program: &str,
        handler: H,
    ) -> Result<(), String>
    where
        H: Fn(Request) -> Handled + Send + Sync + 'static,
    {
        let (listener, port) = listen(options.port)?;
        let databases = databases(options, service.max_active)?;
        let host = Host::new(port, options.limits, *service, headers, program)?;
        let staff = host.staff(databases, handler)?;
        signals::watch(&host)?;
        announce(port)?;
        if service.until_stdin_ends {
            let host = Arc::clone(&host);
            thread(0)
                .spawn(move || {
                    let mut buffer = [0; 1024];
                    loop {
                        match std::io::stdin().lock().read(&mut buffer) {
                            Err(error) if error.kind() == ErrorKind::Interrupted => {}
                            // Whoever held its other side is gone.
                            Ok(0) | Err(_) => break,
                            Ok(_) => {}
                        }
                    }
                    host.shut_down(None);
                })
                .map_err(unstarted)?;
        }
        let ended = host.run(listener, staff);
        signals::ended();
        ended
    }

    /// A thread to start, with a stack of `stack` bytes, or the usual for 0.
    fn thread(stack: usize) -> std::thread::Builder {
        let builder = std::thread::Builder::new();
        if stack == 0 {
            builder
        } else {
            builder.stack_size(stack)
        }
    }

    fn unstarted(error: std::io::Error) -> String {
        format!("can't start a thread: {}", failure(&error))
    }

    /// A connection waiting for a worker, and when its request must end.
    struct Waiting {
        stream: TcpStream,
        deadline: Deadline,
    }

    #[derive(Default)]
    struct State {
        queue: VecDeque<Waiting>,
        /// How many workers are handling a connection.
        active: usize,
        /// The connection each worker is handling, so that it can be closed
        /// under it. The worker alone keeps it open.
        handling: Vec<Weak<TcpStream>>,
        /// Whether no worker takes another connection, once the queue is
        /// empty.
        closing: bool,
    }

    impl State {
        /// Whether a request is under way, or about to be.
        fn busy(&self) -> bool {
            self.active > 0 || !self.queue.is_empty()
        }
    }

    /// The threads a service runs.
    pub(super) struct Staff {
        workers: Vec<JoinHandle<()>>,
        closer: JoinHandle<()>,
    }

    pub(super) struct Host {
        program: String,
        port: u16,
        limits: Limits,
        service: Service,
        /// The names of the headers each request must have.
        headers: Vec<String>,
        state: Mutex<State>,
        /// `queue`, `active` or `closing` changed.
        changed: Condvar,
        /// When every request must have ended, set as the shutdown starts.
        cutoff: Arc<OnceLock<Instant>>,
        /// Whether the thread that accepts knows of the shutdown.
        heard: AtomicBool,
        closer: Closer,
    }

    impl Host {
        pub(super) fn new(
            port: u16,
            limits: Limits,
            service: Service,
            headers: &[String],
            program: &str,
        ) -> Result<Arc<Host>, String> {
            for ms in [limits.deadline_ms, service.grace_ms] {
                Deadline::after(Instant::now(), ms, &Arc::default())?;
            }
            Ok(Arc::new(Host {
                program: program.to_string(),
                port,
                limits,
                service,
                headers: headers.to_vec(),
                state: Mutex::default(),
                changed: Condvar::new(),
                cutoff: Arc::default(),
                heard: AtomicBool::new(false),
                closer: Closer::default(),
            }))
        }

        /// Starts the workers, which handle connections with `handler`, and
        /// the closer. Each worker keeps one of `databases`, if there are
        /// any, until it ends.
        pub(super) fn staff<H>(
            self: &Arc<Self>,
            databases: Vec<Database>,
            handler: H,
        ) -> Result<Staff, String>
        where
            H: Fn(Request) -> Handled + Send + Sync + 'static,
        {
            let handler = Arc::new(handler);
            let mut databases = databases.into_iter();
            let mut workers = Vec::new();
            for place in 0..self.service.max_active {
                let (host, handler) = (Arc::clone(self), Arc::clone(&handler));
                let database = databases.next();
                let work = move || {
                    let worked = catch_unwind(AssertUnwindSafe(|| {
                        if let Some(database) = database {
                            db::keep(database);
                        }
                        host.work(place, &*handler);
                        db::close_kept();
                    }));
                    if worked.is_err() {
                        report(&host.program, "the runtime stopped: a worker panicked");
                        exit_stopped();
                    }
                };
                locked(&self.state).handling.push(Weak::new());
                workers.push(thread(STACK).spawn(work).map_err(unstarted)?);
            }
            let host = Arc::clone(self);
            let closer = thread(0)
                .spawn(move || host.closer.work())
                .map_err(unstarted)?;
            Ok(Staff { workers, closer })
        }

        /// Accepts connections until the shutdown, then ends as [`serve`]
        /// says.
        pub(super) fn run(&self, listener: TcpListener, staff: Staff) -> Result<(), String> {
            let accepted = self.accept(&listener);
            self.heard.store(true, Ordering::SeqCst);
            self.begin_shutdown(None);
            // A new server can have the port from here on.
            drop(listener);
            self.drain(staff)?;
            accepted
        }

        fn accept(&self, listener: &TcpListener) -> Result<(), String> {
            loop {
                let accepted = listener.accept();
                let at = Instant::now();
                if self.cutoff.get().is_some() {
                    // It may be the connection that wakes this thread, which
                    // reads nothing, or a client's.
                    if let Ok((stream, _)) = accepted {
                        self.closer.refuse(stream, true);
                    }
                    return Ok(());
                }
                match accepted {
                    Ok((stream, _)) => self.admit(stream, at)?,
                    Err(error) if short_of(&error) => std::thread::sleep(TICK),
                    // A client that gave up before it was taken.
                    Err(error)
                        if matches!(
                            error.kind(),
                            ErrorKind::ConnectionAborted
                                | ErrorKind::ConnectionReset
                                | ErrorKind::Interrupted
                        ) => {}
                    Err(error) => {
                        return Err(format!("can't take a connection: {}", failure(&error)));
                    }
                }
            }
        }

        /// Queues a connection accepted at `at`, unless as many as may be
        /// are active and waiting.
        fn admit(&self, stream: TcpStream, at: Instant) -> Result<(), String> {
            let deadline = Deadline::after(at, self.limits.deadline_ms, &self.cutoff)?;
            let room = self
                .service
                .max_active
                .saturating_add(self.service.max_queue);
            let mut state = locked(&self.state);
            // One whose time ran out in the queue is closed unanswered.
            state.queue.retain(|waiting| !waiting.deadline.passed());
            // A worker takes from the queue a moment after it is told to, so
            // a queue longer than `max_queue` is no sign that all are busy.
            if state.active + state.queue.len() < room {
                state.queue.push_back(Waiting { stream, deadline });
                drop(state);
                self.changed.notify_all();
            } else {
                drop(state);
                self.closer.refuse(stream, false);
            }
            Ok(())
        }

        /// Handles connections one after another until the shutdown, as the
        /// worker at `place`.
        fn work<H>(&self, place: usize, handler: &H)
        where
            H: Fn(Request) -> Handled,
        {
            while let Some((stream, deadline)) = self.next(place) {
                self.handle(stream, deadline, handler);
                let mut state = locked(&self.state);
                state.active -= 1;
                state.handling[place] = Weak::new();
                drop(state);
                self.changed.notify_all();
            }
        }

        fn next(&self, place: usize) -> Option<(Arc<TcpStream>, Deadline)> {
            let mut state = locked(&self.state);
            loop {
                if let Some(Waiting { stream, deadline }) = state.queue.pop_front() {
                    let stream = Arc::new(stream);
                    state.active += 1;
                    state.handling[place] = Arc::downgrade(&stream);
                    return Some((stream, deadline));
                }
                if state.closing {
                    return None;
                }
                state = self
                    .changed
                    .wait(state)
                    .unwrap_or_else(PoisonError::into_inner);
            }
        }

        fn handle<H>(&self, stream: Arc<TcpStream>, deadline: Deadline, handler: &H)
        where
            H: Fn(Request) -> Handled,
        {
            // One whose time ran out in the queue is closed unanswered, as
            // `admitted` closes one whose time runs out here.
            if deadline.passed() {
                return;
            }
            let max_body = self.limits.max_body;
            let Some(request) = admitted(stream, self.port, max_body, &self.headers, deadline)
            else {
                return;
            };
            let (request, reply) = handled(request, handler);
            match reply {
                Ok(reply) => request.reply(&reply),
                Err(reason) => {
                    report(&self.program, &reason);
                    request.reply_stopped();
                }
            }
        }

        /// Starts the shutdown, unless it has started: every request must end
        /// within the grace, and within `limit` when there is one. Whether
        /// this started it.
        fn begin_shutdown(&self, limit: Option<Duration>) -> bool {
            let grace = Duration::from_millis(self.service.grace_ms);
            let grace = limit.map_or(grace, |limit| grace.min(limit));
            let now = Instant::now();
            self.cutoff
                .set(now.checked_add(grace).unwrap_or(now))
                .is_ok()
        }

        /// [`Self::begin_shutdown`] from another thread, which wakes the one
        /// that accepts by connecting to it, until it has heard.
        pub(super) fn shut_down(&self, limit: Option<Duration>) {
            if !self.begin_shutdown(limit) {
                return;
            }
            let address = SocketAddr::from(([127, 0, 0, 1], self.port));
            while !self.heard.load(Ordering::SeqCst) {
                let _ = TcpStream::connect_timeout(&address, Duration::from_millis(100));
                std::thread::sleep(Duration::from_millis(1));
            }
        }

        /// Refuses the connections still waiting and lets those being handled
        /// end by the cutoff, when each still open is closed under its
        /// worker. `Err` when one goes on past [`MARGIN`] after that.
        fn drain(&self, staff: Staff) -> Result<(), String> {
            let cutoff = *self.cutoff.get().expect("the shutdown started");
            let mut state = locked(&self.state);
            state.closing = true;
            // Those a free worker is about to wake for aren't waiting: their
            // turn has come.
            let free = self.service.max_active - state.active;
            let taken = free.min(state.queue.len());
            let waiting = state.queue.split_off(taken);
            self.changed.notify_all();
            for Waiting { stream, .. } in waiting {
                self.closer.refuse(stream, true);
            }
            while state.busy() {
                let left = cutoff.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    break;
                }
                state = waited(&self.changed, state, left);
            }
            let last = Instant::now() + MARGIN;
            while state.busy() {
                if Instant::now() >= last {
                    return Err("`handle` still runs after the shutdown's grace".to_string());
                }
                // Again and again: a worker may have been about to read.
                for stream in state.handling.iter().filter_map(Weak::upgrade) {
                    close_under(&stream);
                }
                state = waited(&self.changed, state, TICK);
            }
            drop(state);
            self.closer.end();
            for ended in staff.workers.into_iter().chain([staff.closer]) {
                ended.join().map_err(|_| "a thread panicked".to_string())?;
            }
            Ok(())
        }
    }

    /// Whether the system had no room for one more connection for now.
    fn short_of(error: &std::io::Error) -> bool {
        #[cfg(windows)]
        // `WSAEMFILE` and `WSAENOBUFS`.
        const SHORT: [i32; 2] = [10024, 10055];
        #[cfg(not(windows))]
        // `ENFILE`, `EMFILE`, `ENOMEM` and `ENOBUFS`, Linux's and the BSDs'.
        const SHORT: [i32; 5] = [23, 24, 12, 105, 55];
        error
            .raw_os_error()
            .is_some_and(|code| SHORT.contains(&code))
    }

    /// Closes `stream` both ways while another thread may be reading or
    /// writing it, which ends that read or write.
    pub(super) fn close_under(stream: &TcpStream) {
        let _ = stream.shutdown(Shutdown::Both);
        // Windows leaves a read already waiting to wait.
        #[cfg(windows)]
        {
            use std::ffi::c_void;
            use std::os::windows::io::AsRawSocket;
            #[link(name = "kernel32")]
            unsafe extern "system" {
                fn CancelIoEx(file: *mut c_void, overlapped: *mut c_void) -> i32;
            }
            let socket = std::ptr::with_exposed_provenance_mut(stream.as_raw_socket() as usize);
            // SAFETY: `stream` keeps the socket open, and null names every
            // operation on it.
            unsafe { CancelIoEx(socket, std::ptr::null_mut()) };
        }
    }

    /// The thread that tells clients there is no room. It waits for all of
    /// them at once, so none waits for another to hear its answer.
    #[derive(Default)]
    struct Closer {
        desk: Mutex<Desk>,
        /// `arrived` or `ending` changed.
        changed: Condvar,
    }

    #[derive(Default)]
    struct Desk {
        arrived: Vec<TcpStream>,
        /// How many the thread holds.
        held: usize,
        /// Whether no more will come.
        ending: bool,
    }

    impl Closer {
        /// Hands `stream` over without waiting. With [`REFUSED`] in hand it
        /// is closed unanswered instead, unless it `waited` its turn.
        fn refuse(&self, stream: TcpStream, waited: bool) {
            let mut desk = locked(&self.desk);
            if waited || desk.arrived.len() + desk.held < REFUSED {
                desk.arrived.push(stream);
                drop(desk);
                self.changed.notify_all();
            }
        }

        fn end(&self) {
            locked(&self.desk).ending = true;
            self.changed.notify_all();
        }

        fn work(&self) {
            let mut held: Vec<Refused> = Vec::new();
            loop {
                let mut desk = locked(&self.desk);
                desk.held = held.len();
                while desk.arrived.is_empty() && held.is_empty() {
                    if desk.ending {
                        return;
                    }
                    desk = self
                        .changed
                        .wait(desk)
                        .unwrap_or_else(PoisonError::into_inner);
                }
                if desk.arrived.is_empty() {
                    desk = waited(&self.changed, desk, TICK);
                }
                let arrived = std::mem::take(&mut desk.arrived);
                desk.held += arrived.len();
                drop(desk);
                held.extend(arrived.into_iter().filter_map(Refused::answered));
                held.retain_mut(Refused::goes_on);
            }
        }
    }

    /// A client told there is no room, whose connection stays open for a
    /// while so that it can read so: [`LINGER`] and [`LINGER_BYTES`] bound it.
    struct Refused {
        stream: TcpStream,
        until: Instant,
        drained: usize,
    }

    impl Refused {
        /// Writes the answer; `None`, which closes the connection, when it
        /// doesn't take it whole at once, as a new one does.
        fn answered(mut stream: TcpStream) -> Option<Refused> {
            let answer = rendered(UNAVAILABLE, UNAVAILABLE.1);
            stream.set_nonblocking(true).ok()?;
            let written = stream.write(answer.as_bytes()).ok()?;
            stream.shutdown(Shutdown::Write).ok()?;
            (written == answer.len()).then(|| Refused {
                stream,
                until: Instant::now() + LINGER,
                drained: 0,
            })
        }

        /// Drops what the client sent since, and whether to keep its
        /// connection open still.
        fn goes_on(&mut self) -> bool {
            if Instant::now() >= self.until {
                return false;
            }
            let mut buffer = [0; 8192];
            // Closing with more still to come would reset the connection.
            while self.drained < LINGER_BYTES {
                match self.stream.read(&mut buffer) {
                    Ok(0) => return false,
                    Ok(count) => self.drained += count,
                    Err(error) if error.kind() == ErrorKind::WouldBlock => break,
                    Err(error) if error.kind() == ErrorKind::Interrupted => {}
                    Err(_) => return false,
                }
            }
            true
        }
    }

    /// The signals that shut a service down. A second one ends the process
    /// at once, with the code a shell gives one the signal killed.
    #[cfg(unix)]
    mod signals {
        use std::ffi::c_void;
        use std::io::Read;
        use std::os::fd::IntoRawFd;
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};

        use super::{Host, failure, thread, unstarted};

        const SIGINT: i32 = 2;
        const SIGTERM: i32 = 15;
        const SIG_ERR: usize = usize::MAX;

        unsafe extern "C" {
            fn signal(signum: i32, handler: usize) -> usize;
            fn write(fd: i32, buffer: *const c_void, count: usize) -> isize;
            fn _exit(code: i32) -> !;
        }

        static SIGNALLED: AtomicBool = AtomicBool::new(false);
        /// Where the handler writes a byte that wakes the thread waiting.
        static PIPE: AtomicI32 = AtomicI32::new(-1);

        /// Calls only what a handler may.
        extern "C" fn received(signal: i32) {
            if SIGNALLED.swap(true, Ordering::SeqCst) {
                // SAFETY: it ends the process, running nothing first.
                unsafe { _exit(128 + signal) };
            }
            // SAFETY: the descriptor is a pipe's, never closed. One byte fits
            // in it, so this neither blocks nor fails, and `errno` stays.
            unsafe { write(PIPE.load(Ordering::SeqCst), b"!".as_ptr().cast(), 1) };
        }

        pub(super) fn watch(host: &Arc<Host>) -> Result<(), String> {
            let refused = |error| format!("can't wait for signals: {}", failure(&error));
            let (mut reader, writer) = std::io::pipe().map_err(refused)?;
            PIPE.store(writer.into_raw_fd(), Ordering::SeqCst);
            let host = Arc::clone(host);
            thread(0)
                .spawn(move || {
                    if reader.read_exact(&mut [0]).is_ok() {
                        host.shut_down(None);
                    }
                })
                .map_err(unstarted)?;
            let handler: extern "C" fn(i32) = received;
            for number in [SIGINT, SIGTERM] {
                // SAFETY: `received` calls only `write` and `_exit`, which a
                // handler may.
                if unsafe { signal(number, handler as usize) } == SIG_ERR {
                    return Err(refused(std::io::Error::last_os_error()));
                }
            }
            Ok(())
        }

        pub(super) fn ended() {}
    }

    /// The console events that shut a service down. A second one ends the
    /// process at once, with the code Node gives it.
    #[cfg(windows)]
    mod signals {
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::sync::{Arc, Condvar, Mutex, OnceLock};
        use std::time::{Duration, Instant};

        use super::{Host, failure, locked, waited};

        const CTRL_C_EVENT: u32 = 0;
        const CTRL_BREAK_EVENT: u32 = 1;
        const CTRL_CLOSE_EVENT: u32 = 2;
        const CTRL_SHUTDOWN_EVENT: u32 = 6;

        type Handler = extern "system" fn(u32) -> i32;

        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn SetConsoleCtrlHandler(handler: Option<Handler>, add: i32) -> i32;
        }

        /// Windows ends the process 5 seconds after the console closes, or
        /// as soon as the handler returns: requests get this long, and the
        /// rest is for [`super::MARGIN`] and for the process to exit itself.
        const CLOSING: Duration = Duration::from_millis(4000);

        static SIGNALLED: AtomicBool = AtomicBool::new(false);
        static HOST: OnceLock<Arc<Host>> = OnceLock::new();
        static ENDED: (Mutex<bool>, Condvar) = (Mutex::new(false), Condvar::new());

        /// Runs on a thread of its own.
        extern "system" fn received(event: u32) -> i32 {
            let closing = match event {
                CTRL_C_EVENT | CTRL_BREAK_EVENT => false,
                CTRL_CLOSE_EVENT | CTRL_SHUTDOWN_EVENT => true,
                _ => return 0,
            };
            if SIGNALLED.swap(true, Ordering::SeqCst) {
                std::process::exit(if event == CTRL_C_EVENT { 130 } else { 143 });
            }
            if let Some(host) = HOST.get() {
                host.shut_down(closing.then_some(CLOSING));
            }
            if closing {
                let until = Instant::now() + CLOSING + super::MARGIN + Duration::from_millis(200);
                let mut ended = locked(&ENDED.0);
                while !*ended && Instant::now() < until {
                    ended = waited(&ENDED.1, ended, Duration::from_millis(50));
                }
                drop(ended);
                // The process is about to exit with its own code.
                std::thread::sleep(Duration::from_millis(200));
            }
            1
        }

        pub(super) fn watch(host: &Arc<Host>) -> Result<(), String> {
            let _ = HOST.set(Arc::clone(host));
            // SAFETY: with no handler, 0 has the process heed Ctrl+C again,
            // which one started in a new group ignores.
            unsafe { SetConsoleCtrlHandler(None, 0) };
            // SAFETY: `received` lives as long as the process.
            if unsafe { SetConsoleCtrlHandler(Some(received), 1) } == 0 {
                let error = std::io::Error::last_os_error();
                return Err(format!("can't wait for signals: {}", failure(&error)));
            }
            Ok(())
        }

        /// Lets a handler that waits for the service's end return.
        pub(super) fn ended() {
            *locked(&ENDED.0) = true;
            ENDED.1.notify_all();
        }
    }

    /// No signals: a service ends with its process.
    #[cfg(not(any(unix, windows)))]
    mod signals {
        use std::sync::Arc;

        use super::Host;

        pub(super) fn watch(_host: &Arc<Host>) -> Result<(), String> {
            Ok(())
        }

        pub(super) fn ended() {}
    }

    #[cfg(test)]
    mod tests {
        use std::io::{ErrorKind, Read, Write};
        use std::net::{Shutdown, TcpListener, TcpStream};
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::mpsc::{Receiver, Sender, channel};
        use std::sync::{Arc, Mutex};
        use std::time::{Duration, Instant};

        use super::{Handled, Host, REFUSED, Request, close_under};
        use crate::db::{self, Database, DatabaseError, Statement};
        use crate::net::host::listen;
        use crate::net::{Limits, Reply, Service};

        const SLOW: Duration = Duration::from_secs(20);
        const BUSY: &str = "HTTP/1.1 503 Service Unavailable\r\nConnection: close\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: 19\r\n\r\nService Unavailable";

        /// A service running on a thread of its own.
        struct Running {
            host: Arc<Host>,
            ended: Mutex<Receiver<Result<(), String>>>,
        }

        fn start<H>(limits: Limits, service: Service, handler: H) -> Running
        where
            H: Fn(Request) -> Handled + Send + Sync + 'static,
        {
            start_with(Vec::new(), limits, service, handler)
        }

        /// [`start`], each worker keeping one of `databases`.
        fn start_with<H>(
            databases: Vec<Database>,
            limits: Limits,
            service: Service,
            handler: H,
        ) -> Running
        where
            H: Fn(Request) -> Handled + Send + Sync + 'static,
        {
            let (listener, port) = listen(0).expect("listens");
            let host = Host::new(port, limits, service, &[], "test").expect("a host");
            let staff = host.staff(databases, handler).expect("threads");
            let (tell, ended) = channel();
            let running = Arc::clone(&host);
            std::thread::spawn(move || tell.send(running.run(listener, staff)));
            Running {
                host,
                ended: Mutex::new(ended),
            }
        }

        impl Running {
            /// Joins and sends a request with `body`, of `length` bytes.
            fn ask(&self, length: usize, body: &[u8]) -> TcpStream {
                let mut client = self.join();
                let head = format!(
                    "POST / HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nContent-Type: application/octet-stream\r\nContent-Length: {length}\r\n\r\n",
                    self.host.port
                );
                client.write_all(head.as_bytes()).expect("sends");
                client.write_all(body).expect("sends");
                client
            }

            fn join(&self) -> TcpStream {
                let client = TcpStream::connect(("127.0.0.1", self.host.port)).expect("joins");
                client.set_read_timeout(Some(SLOW)).expect("set");
                client
            }

            fn waits_for(&self, active: usize, waiting: usize) {
                let until = Instant::now() + SLOW;
                loop {
                    let state = super::locked(&self.host.state);
                    if (state.active, state.queue.len()) == (active, waiting) {
                        return;
                    }
                    drop(state);
                    assert!(Instant::now() < until, "never {active} and {waiting}");
                    std::thread::sleep(Duration::from_millis(1));
                }
            }

            fn ends(&self) -> Result<(), String> {
                super::locked(&self.ended).recv_timeout(SLOW).expect("ends")
            }
        }

        fn heard(mut client: TcpStream) -> String {
            let mut answer = String::new();
            client.read_to_string(&mut answer).expect("an answer");
            answer
        }

        /// Whether the connection ends with no answer: closed, or reset when
        /// it was closed with what the client sent unread.
        fn unanswered(mut client: TcpStream) -> bool {
            match client.read(&mut [0]) {
                Ok(count) => count == 0,
                Err(error) => error.kind() == ErrorKind::ConnectionReset,
            }
        }

        fn limits(deadline_ms: u64) -> Limits {
            Limits {
                max_body: 1000,
                deadline_ms,
            }
        }

        fn service(max_active: usize, max_queue: usize, grace_ms: u64) -> Service {
            Service {
                max_active,
                max_queue,
                grace_ms,
                until_stdin_ends: false,
            }
        }

        /// Reads the body and gives its length.
        fn count(mut request: Request) -> Handled {
            let mut bytes = 0;
            let reply = loop {
                match request.next_chunk() {
                    Ok(Some(chunk)) => bytes += chunk.len(),
                    Ok(None) => break Reply::Answered(bytes.to_string()),
                    Err(reason) => break Reply::Refused(reason),
                }
            };
            (request, Ok(reply))
        }

        /// A handler that answers each request once told to, by a message or
        /// by the sender's end.
        fn held() -> (
            Sender<()>,
            impl Fn(Request) -> Handled + Send + Sync + 'static,
        ) {
            let (go, wait) = channel();
            let wait = Mutex::new(wait);
            let handler = move |request| {
                let _ = super::locked(&wait).recv();
                count(request)
            };
            (go, handler)
        }

        #[test]
        fn requests_are_served_at_once_and_after_one_that_stops() {
            let served = Arc::new(AtomicUsize::new(0));
            let counted = Arc::clone(&served);
            let running = start(limits(20_000), service(4, 100, 5000), move |request| {
                if counted.fetch_add(1, Ordering::SeqCst).is_multiple_of(5) {
                    (request, Err("planted".to_string()))
                } else {
                    count(request)
                }
            });
            let answers: Vec<String> = std::thread::scope(|scope| {
                let asked: Vec<_> = (0..40)
                    .map(|_| scope.spawn(|| heard(running.ask(3, b"abc"))))
                    .collect();
                asked.into_iter().map(|a| a.join().expect("asks")).collect()
            });
            let failed = "HTTP/1.1 500 Internal Server Error\r\nConnection: close\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: 21\r\n\r\nInternal Server Error";
            assert_eq!(answers.iter().filter(|a| *a == failed).count(), 8);
            let fine = |a: &&String| a.starts_with("HTTP/1.1 200 OK\r\n") && a.ends_with("\r\n3");
            assert_eq!(answers.iter().filter(fine).count(), 32);
            running.host.shut_down(None);
            assert_eq!(running.ends(), Ok(()));
        }

        #[test]
        fn one_beyond_the_queue_hears_there_is_no_room() {
            let (go, handler) = held();
            let running = start(limits(20_000), service(2, 1, 5000), handler);
            // Three at once are taken, however slowly the workers wake.
            let taken: Vec<_> = (0..3).map(|_| running.ask(1, b"x")).collect();
            running.waits_for(2, 1);
            // Many refused at once each hear so, none after another's wait.
            let started = Instant::now();
            let mut refused: Vec<_> = (0..20).map(|_| running.ask(1000, b"part")).collect();
            for client in &mut refused {
                let mut answer = vec![0; BUSY.len()];
                client.read_exact(&mut answer).expect("an answer");
                assert_eq!(String::from_utf8_lossy(&answer), BUSY);
            }
            assert!(started.elapsed() < Duration::from_secs(5));
            drop(go);
            for client in taken {
                assert!(heard(client).ends_with("\r\n1"));
            }
            running.waits_for(0, 0);
            assert!(heard(running.ask(1, b"x")).ends_with("\r\n1"), "room again");
            running.host.shut_down(None);
            assert_eq!(running.ends(), Ok(()));
        }

        #[test]
        fn a_flood_beyond_those_told_is_closed_and_the_host_goes_on() {
            let (go, handler) = held();
            let running = start(limits(20_000), service(1, 0, 5000), handler);
            let taken = running.ask(0, b"");
            running.waits_for(1, 0);
            let flood: Vec<_> = (0..REFUSED * 2).map(|_| running.join()).collect();
            let told = flood
                .into_iter()
                .filter(|client| {
                    let mut first = [0];
                    matches!((&mut &*client).read(&mut first), Ok(1))
                })
                .count();
            assert!(told >= REFUSED, "{told}");
            drop(go);
            assert!(heard(taken).ends_with("\r\n0"));
            running.host.shut_down(None);
            assert_eq!(running.ends(), Ok(()));
        }

        #[test]
        fn time_in_the_queue_counts_toward_the_deadline() {
            let (go, handler) = held();
            let calls = Arc::new(AtomicUsize::new(0));
            let called = Arc::clone(&calls);
            let running = start(limits(300), service(1, 4, 5000), move |request| {
                called.fetch_add(1, Ordering::SeqCst);
                handler(request)
            });
            let first = running.ask(0, b"");
            running.waits_for(1, 0);
            let second = running.ask(0, b"");
            running.waits_for(1, 1);
            std::thread::sleep(Duration::from_millis(400));
            drop(go);
            assert!(unanswered(first));
            assert!(unanswered(second));
            running.waits_for(0, 0);
            assert_eq!(calls.load(Ordering::SeqCst), 1);
            running.host.shut_down(None);
            assert_eq!(running.ends(), Ok(()));
        }

        #[test]
        fn an_idle_host_wakes_to_shut_down_and_frees_its_port() {
            let running = start(limits(20_000), service(4, 16, 60_000), count);
            let started = Instant::now();
            running.host.shut_down(None);
            assert_eq!(running.ends(), Ok(()));
            assert!(started.elapsed() < Duration::from_secs(5));
            TcpListener::bind(("127.0.0.1", running.host.port)).expect("free");
        }

        #[test]
        fn a_shutdown_lets_the_active_end_and_refuses_the_waiting() {
            let (go, handler) = held();
            let running = start(limits(20_000), service(1, 4, 10_000), handler);
            let active = running.ask(1, b"x");
            running.waits_for(1, 0);
            let waiting = running.ask(1, b"x");
            running.waits_for(1, 1);
            running.host.shut_down(None);
            assert_eq!(heard(waiting), BUSY);
            assert!(
                super::locked(&running.ended).try_recv().is_err(),
                "one is active still"
            );
            drop(go);
            assert!(heard(active).ends_with("\r\n1"));
            assert_eq!(running.ends(), Ok(()));
        }

        /// One connection's turn has come though the worker hasn't woken for
        /// it, since none has started.
        #[test]
        fn a_shutdown_refuses_none_that_a_free_worker_is_to_take() {
            let (listener, port) = listen(0).expect("listens");
            let host = Host::new(port, limits(20_000), service(1, 1, 10_000), &[], "test")
                .expect("a host");
            let (_tell, ended) = channel();
            let running = Running {
                host: Arc::clone(&host),
                ended: Mutex::new(ended),
            };
            let clients = [(); 2].map(|()| {
                let client = running.ask(1, b"x");
                let taken = listener.accept().expect("accepts").0;
                host.admit(taken, Instant::now()).expect("admitted");
                client
            });
            assert!(host.begin_shutdown(None));
            let staff = host.staff(Vec::new(), count).expect("threads");
            assert_eq!(host.drain(staff), Ok(()));
            let [first, second] = clients.map(heard);
            assert!(first.ends_with("\r\n1"), "{first}");
            assert_eq!(second, BUSY);
        }

        #[test]
        fn a_read_that_waits_is_cut_at_the_end_of_the_grace() {
            let (tell, told) = channel();
            let running = start(limits(600_000), service(2, 0, 300), move |mut request| {
                let read = loop {
                    match request.next_chunk() {
                        Ok(Some(_)) => {}
                        end => break end,
                    }
                };
                tell.send(read).expect("told");
                (request, Ok(Reply::Answered("late".to_string())))
            });
            // One waits for its body, the other for its head.
            let (body, mut head) = (running.ask(10, b"abc"), running.join());
            head.write_all(b"POST").expect("sends");
            running.waits_for(2, 0);
            // Both are blocked in a read by now, or are cut as they start it.
            std::thread::sleep(Duration::from_millis(50));
            let started = Instant::now();
            running.host.shut_down(None);
            assert_eq!(running.ends(), Ok(()));
            let took = started.elapsed();
            assert!(took >= Duration::from_millis(300), "{took:?}");
            assert!(took < Duration::from_millis(790), "{took:?}");
            assert_eq!(told.recv_timeout(SLOW), Ok(Err("Timed out".to_string())));
            assert!(unanswered(body) && unanswered(head));
        }

        #[test]
        fn a_handler_that_never_ends_fails_the_shutdown() {
            let (_go, handler) = held();
            let running = start(limits(20_000), service(1, 0, 100), handler);
            let _client = running.ask(0, b"");
            running.waits_for(1, 0);
            running.host.shut_down(None);
            let said = "`handle` still runs after the shutdown's grace".to_string();
            assert_eq!(running.ends(), Err(said));
        }

        #[test]
        fn a_blocked_read_ends_when_its_connection_is_closed_under_it() {
            let listener = TcpListener::bind("127.0.0.1:0").expect("binds");
            let _client = TcpStream::connect(listener.local_addr().expect("bound")).expect("joins");
            let server = Arc::new(listener.accept().expect("accepts").0);
            server.set_read_timeout(Some(SLOW)).expect("set");
            let read = {
                let server = Arc::clone(&server);
                std::thread::spawn(move || {
                    let read = (&*server).read(&mut [0; 8]);
                    (Instant::now(), read.unwrap_or(0))
                })
            };
            std::thread::sleep(Duration::from_millis(200));
            assert!(!read.is_finished());
            let closed = Instant::now();
            close_under(&server);
            let (ended, bytes) = read.join().expect("reads");
            assert_eq!(bytes, 0);
            assert!(ended - closed < Duration::from_millis(250));
        }

        /// Compiled code stops one request while others hold values of their
        /// own on other workers.
        #[test]
        fn a_stop_in_compiled_code_ends_its_request_alone() {
            use crate::{Header, accord_alloc, accord_chunk, accord_free, accord_stop, owned};

            extern "C-unwind" fn handle(
                _headers: *const *mut Header,
                body: i64,
                _db: i64,
                text: *mut *mut Header,
            ) -> i32 {
                let kept = accord_alloc(100, 8);
                let mut message = std::ptr::null_mut();
                // SAFETY: each value is the runtime's own, and freed once.
                unsafe {
                    let chunk = accord_chunk(body, &mut message);
                    if (*chunk).length == 2 {
                        let why = "overflows";
                        accord_stop(why.as_ptr(), why.len());
                    }
                    accord_free(chunk);
                    accord_free(kept);
                    text.write(owned("fine"));
                }
                0
            }

            let running = start(
                limits(20_000),
                service(4, 100, 5000),
                super::super::handled(handle),
            );
            std::thread::scope(|scope| {
                for round in 0..60 {
                    let running = &running;
                    scope.spawn(move || {
                        let stops = round % 3 == 0;
                        let body: &[u8] = if stops { b"no" } else { b"yes" };
                        let answer = heard(running.ask(body.len(), body));
                        let want = if stops {
                            "\r\nInternal Server Error"
                        } else {
                            "\r\nfine"
                        };
                        assert!(answer.ends_with(want), "{answer}");
                    });
                }
            });
            running.host.shut_down(None);
            assert_eq!(running.ends(), Ok(()));
        }

        fn change(db: &Database, sql: &str) -> Result<i64, DatabaseError> {
            db.apply(&[Statement {
                sql: sql.to_string(),
                params: Vec::new(),
            }])
        }

        /// Changes the worker's database once, on another thread as `accord
        /// serve` may, and says what that gave.
        fn store(request: Request) -> Handled {
            let lent = db::lend().expect("a database");
            let (lent, stored) = std::thread::spawn(|| {
                let stored = change(&lent, "INSERT INTO t VALUES (1)");
                (lent, stored)
            })
            .join()
            .expect("stores");
            db::keep(lent);
            (request, Ok(Reply::Answered(format!("{stored:?}"))))
        }

        /// Each worker keeps its connection from one request to the next, and
        /// closes it as the service ends, the last removing the log.
        #[test]
        fn each_worker_keeps_its_database_until_the_service_ends() {
            for round in 0..10 {
                let folder =
                    std::env::temp_dir().join(format!("accord-net-{}-{round}", std::process::id()));
                std::fs::create_dir(&folder).expect("a new folder");
                let path = folder.join("a.db");
                let path = path.to_str().expect("Unicode");
                let open = || Database::open(path).expect("opens");
                change(&open(), "CREATE TABLE t (a)").expect("made");
                let databases = (0..8).map(|_| open()).collect();
                let running = start_with(databases, limits(20_000), service(8, 100, 5000), store);
                std::thread::scope(|scope| {
                    for _ in 0..24 {
                        scope.spawn(|| {
                            let answer = heard(running.ask(0, b""));
                            assert!(answer.ends_with("\r\nOk(1)"), "{answer}");
                        });
                    }
                });
                running.host.shut_down(None);
                assert_eq!(running.ends(), Ok(()));
                let left = std::fs::read_dir(&folder).expect("reads");
                let left: Vec<_> = left.map(|file| file.expect("one").file_name()).collect();
                assert_eq!(left, ["a.db"], "round {round}");
                std::fs::remove_dir_all(&folder).expect("no handle holds it");
            }
        }

        #[test]
        fn a_wait_for_a_locked_database_ends_with_the_grace() {
            let path = std::env::temp_dir().join(format!("accord-net-held-{}", std::process::id()));
            let open = || Database::open(path.to_str().expect("Unicode")).expect("opens");
            let holder = open();
            change(&holder, "CREATE TABLE t (a)").expect("made");
            holder.hold();
            let (tell, told) = channel();
            let handler = move |request| {
                let (request, reply) = store(request);
                tell.send(reply.clone()).expect("told");
                (request, reply)
            };
            let running = start_with(vec![open()], limits(20_000), service(1, 0, 200), handler);
            let client = running.ask(0, b"");
            running.waits_for(1, 0);
            std::thread::sleep(Duration::from_millis(100));
            let started = Instant::now();
            running.host.shut_down(None);
            assert_eq!(running.ends(), Ok(()));
            let took = started.elapsed();
            assert!(took < Duration::from_millis(690), "{took:?}");
            let busy = Ok(Reply::Answered("Err(Busy)".to_string()));
            assert_eq!(told.recv_timeout(SLOW), Ok(busy));
            assert!(unanswered(client));
            drop(holder);
            std::fs::remove_file(&path).expect("no handle holds it");
        }

        #[test]
        fn a_client_that_ends_its_side_hears_there_is_no_room() {
            let (go, handler) = held();
            let running = start(limits(20_000), service(1, 0, 5000), handler);
            let _taken = running.ask(0, b"");
            running.waits_for(1, 0);
            let refused = running.ask(1, b"x");
            refused.shutdown(Shutdown::Write).expect("ends its side");
            assert_eq!(heard(refused), BUSY);
            drop(go);
            running.host.shut_down(None);
            assert_eq!(running.ends(), Ok(()));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Limits, Options, Service};

    #[test]
    fn the_flags_come_in_any_order_each_once() {
        let read = |flags: &str| {
            let flags: Vec<String> = flags.split_whitespace().map(str::to_string).collect();
            Options::from_flags(&flags)
        };
        let options = |port, (max_body, deadline_ms), service| {
            Some(Options {
                port,
                db: None,
                limits: Limits {
                    max_body,
                    deadline_ms,
                },
                service,
            })
        };
        let usual = (16_777_216, 30_000);
        assert_eq!(read("--once"), options(0, usual, None));
        assert_eq!(
            read("--deadline 5 --port 80 --once --max-body 0"),
            options(80, (0, 5), None)
        );
        let service = Service {
            max_active: 4,
            max_queue: 16,
            grace_ms: 5000,
            until_stdin_ends: false,
        };
        assert_eq!(read(""), options(0, usual, Some(service)));
        assert_eq!(read("--max-body 5"), options(0, (5, 30_000), Some(service)));
        let service = Service {
            max_active: 1,
            max_queue: 0,
            grace_ms: 2,
            until_stdin_ends: true,
        };
        assert_eq!(
            read(
                "--shutdown-on-stdin-eof --max-queue 0 --port 65535 --shutdown-grace 2 --max-active 1"
            ),
            options(65535, usual, Some(service))
        );
        for flags in ["--db a.db", "--once --db a.db", "--db --once --max-body 1"] {
            let db = flags.split_whitespace().skip_while(|f| *f != "--db").nth(1);
            let read = read(flags).expect(flags);
            assert_eq!(read.db.as_deref(), db);
            assert_eq!(read.misfit(true), None);
            assert!(read.misfit(false).is_some());
        }
        let none = read("").expect("no flags");
        assert_eq!(none.misfit(false), None);
        assert!(none.misfit(true).is_some());
        for wrong in [
            "--db",
            "--db a --db a",
            "--once --once",
            "--once --max-body",
            "--once --max-body 5 --max-body 5",
            "--once --max-body +5",
            "--once --max-body -5",
            "--once --max-body 18446744073709551616",
            "--once --deadline 0",
            "--once --deadline 1.5",
            "--once extra",
            "--once --max-active 4",
            "--once --max-queue 16",
            "--once --shutdown-grace 5000",
            "--once --shutdown-on-stdin-eof",
            "--port 65536",
            "--port -1",
            "--port",
            "--max-active 0",
            "--deadline 0",
            "--shutdown-grace 0",
            "--shutdown-on-stdin-eof --shutdown-on-stdin-eof",
            "--shutdown-on-stdin-eof 1",
            "--port 1 --port 1",
        ] {
            assert_eq!(read(wrong), None, "{wrong}");
        }
    }
}
