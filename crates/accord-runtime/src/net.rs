//! One HTTP request over loopback, for `accord serve` and for a native
//! executable built with `--entry handle`: both bind, parse, stream and
//! answer with the functions here, so they can't drift apart.
//!
//! [`accept_once`] binds `127.0.0.1` on a free port, writes the address to
//! standard output and takes one connection. It reads the request's head,
//! a strict subset of HTTP/1.1, and answers one it refuses itself. One it
//! admits is a [`Request`], whose body the program's `handle` reads as a
//! `Chunks`, and which [`Request::reply`] answers. One deadline covers the
//! whole request, from the connection to the last byte of the answer; a
//! connection that passes it is closed with no answer.

use std::ffi::{CStr, c_char};
use std::sync::{Mutex, PoisonError};

use crate::{
    Header, STOPPED, accord_free, balanced, begin, borrowed, decoded, halt, report, write_stderr,
};

/// The flags [`Limits::from_flags`] reads, as a usage line shows them.
pub const FLAGS: &str = "--once [--max-body <bytes>] [--deadline <ms>]";

/// What bounds a request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// The most bytes a request's body holds.
    pub max_body: u64,
    /// How long the whole request may take, in milliseconds.
    pub deadline_ms: u64,
}

impl Limits {
    /// The limits `flags` give, each flag at most once and in any order:
    /// `--once`, required while a server takes one connection, `--max-body`,
    /// in bytes, and `--deadline`, in milliseconds and at least 1. `None`
    /// when they don't parse. A number is written in decimal digits alone.
    pub fn from_flags(flags: &[String]) -> Option<Limits> {
        let (mut once, mut max_body, mut deadline_ms) = (false, None, None);
        let mut given = flags.iter();
        while let Some(flag) = given.next() {
            let slot = match flag.as_str() {
                "--once" if !once => {
                    once = true;
                    continue;
                }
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
        let limits = Limits {
            max_body: max_body.unwrap_or(16 * 1024 * 1024),
            deadline_ms: deadline_ms.unwrap_or(30_000),
        };
        (once && limits.deadline_ms > 0).then_some(limits)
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

#[cfg(not(target_arch = "wasm32"))]
pub use host::{Request, accept_once};

/// A request, which nothing makes where there is no network.
#[cfg(target_arch = "wasm32")]
pub struct Request(std::convert::Infallible);

#[cfg(target_arch = "wasm32")]
impl Request {
    /// The next chunk of the body.
    pub fn next_chunk(&mut self) -> Result<Option<Vec<u8>>, String> {
        match self.0 {}
    }

    /// Answers the request.
    pub fn reply(self, _reply: &Reply) {
        match self.0 {}
    }
}

/// Says that there is no network here.
#[cfg(target_arch = "wasm32")]
pub fn accept_once(_limits: &Limits) -> Result<Option<Request>, String> {
    Err("this system has no network".to_string())
}

/// The `Chunks` compiled code holds for the request's body: no file's,
/// which count from 1, nor standard input's, 0.
pub(crate) const REQUEST_CHUNKS: i64 = i64::MIN;

/// The request compiled code is handling. It isn't among the files, which
/// close at their end: its connection stays open for the answer.
static REQUEST: Mutex<Option<Request>> = Mutex::new(None);

/// The next chunk of the body of the request compiled code is handling.
pub(crate) fn request_chunk() -> Result<Option<Vec<u8>>, String> {
    let mut request = REQUEST.lock().unwrap_or_else(PoisonError::into_inner);
    match request.as_mut() {
        Some(request) => request.next_chunk(),
        None => halt("no request to read"),
    }
}

/// Closes the connection of the request compiled code is handling, if any,
/// with no answer: the run stops. Windows would reset one still open when the
/// process ends, where `accord serve` closes it. One being read stays open,
/// since a stop in the middle of a read holds it.
pub(crate) fn abandon() {
    if let Ok(mut request) = REQUEST.try_lock() {
        *request = None;
    }
}

/// The compiled `handle`: it takes the request's body, a `Chunks`, writes
/// the text of its `Reply`, whose reference it gives up, to `text`, and gives
/// the variant's place: 0 for `Answered` and 1 for `Refused`.
pub type Handle = extern "C" fn(body: i64, text: *mut *mut Header) -> i32;

/// Serves one request with `handle` and gives the process's exit code: 0
/// once a connection has been taken and closed, whatever the answer; 2 when
/// the arguments aren't [`FLAGS`]; and 4 when the runtime can't listen or
/// stops, saying why on standard error after `program`.
///
/// # Safety
///
/// `program` must point to a NUL-terminated string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn accord_serve_once(handle: Handle, program: *const c_char) -> i32 {
    // SAFETY: the caller passes a NUL-terminated string.
    let program = begin(unsafe { CStr::from_ptr(program) });
    let flags: Option<Vec<String>> = std::env::args_os()
        .skip(1)
        .enumerate()
        .map(|(index, given)| decoded(index, given).ok())
        .collect();
    let Some(limits) = flags.and_then(|flags| Limits::from_flags(&flags)) else {
        write_stderr(&format!("usage: {program} {FLAGS}\n"));
        return 2;
    };
    let request = match accept_once(&limits) {
        Ok(Some(request)) => request,
        Ok(None) => return 0,
        Err(reason) => {
            report(&program, &reason);
            return STOPPED;
        }
    };
    let slot = || REQUEST.lock().unwrap_or_else(PoisonError::into_inner);
    *slot() = Some(request);
    let mut text = std::ptr::null_mut();
    let place = handle(REQUEST_CHUNKS, &mut text);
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
    let request = slot().take();
    if let Some(request) = request {
        request.reply(&match place {
            0 => Reply::Answered(said),
            _ => Reply::Refused(said),
        });
    }
    if balanced(&program) { 0 } else { STOPPED }
}

#[cfg(not(target_arch = "wasm32"))]
mod host {
    use std::io::{ErrorKind, Read, Write};
    use std::net::{Shutdown, TcpListener, TcpStream};
    use std::time::{Duration, Instant};

    use super::{Limits, Reply};
    use crate::{CHUNK, failure, write_stdout};

    /// The most bytes a head holds, the empty line that ends it included.
    const MAX_HEADER_BYTES: usize = 8192;
    /// The most header lines a head holds.
    const MAX_HEADERS: usize = 32;
    /// The shortest wait the system is asked for: it takes 0 as no limit.
    const FLOOR: Duration = Duration::from_millis(1);
    /// How long, and how much of, what a client still sends is read once it
    /// is answered: closing with bytes unread resets the connection, which can
    /// take the answer from a client that hasn't read it yet.
    const LINGER: Duration = Duration::from_millis(500);
    const LINGER_BYTES: usize = 256 * 1024;

    /// Why the body can't be read on, as `Interrupted` says it.
    const TIMED_OUT: &str = "Timed out";
    const CLOSED_EARLY: &str = "Connection closed early";

    /// An answer's status code and reason phrase, which is also the body of
    /// an answer the runtime gives itself.
    type Status = (u16, &'static str);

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
    const NOT_IMPLEMENTED: Status = (501, "Not Implemented");
    const VERSION_NOT_SUPPORTED: Status = (505, "HTTP Version Not Supported");

    /// Listens on `127.0.0.1`, on a port the system picks, writes `listening
    /// on 127.0.0.1:<port>` to standard output and takes one connection: its
    /// request, `None` when the runtime has answered or closed it itself, or
    /// why it can't listen.
    pub fn accept_once(limits: &Limits) -> Result<Option<Request>, String> {
        let unheard = |error| format!("can't listen on 127.0.0.1: {}", failure(&error));
        let listener = TcpListener::bind("127.0.0.1:0").map_err(unheard)?;
        let port = listener.local_addr().map_err(unheard)?.port();
        if !write_stdout(&format!("listening on 127.0.0.1:{port}\n")) {
            return Err("can't write the address to standard output".to_string());
        }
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
        let deadline = Instant::now()
            .checked_add(Duration::from_millis(limits.deadline_ms))
            .ok_or("the deadline is later than the system's clock can tell")?;
        // It fails only on a connection the client has already reset, which
        // the first read finds.
        let _ = stream
            .set_nonblocking(false)
            .and_then(|()| stream.set_nodelay(true));
        Ok(admitted(stream, port, limits.max_body, deadline))
    }

    /// Reads a request's head from `stream`: the request, or `None` once one
    /// that isn't admitted is answered, or closed when it timed out.
    fn admitted(stream: TcpStream, port: u16, max_body: u64, deadline: Instant) -> Option<Request> {
        let mut read = Vec::new();
        let mut framing = Framing::default();
        let refused = loop {
            match framing.end(&read) {
                Ok(Some(end)) => match length(&read[..end], port, max_body) {
                    Ok(left) => {
                        return Some(Request {
                            stream: Some(stream),
                            deadline,
                            ahead: read.split_off(end),
                            left,
                            failed: None,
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
            match timed_read(&stream, deadline, &mut buffer[..room]) {
                // A client may close only its own side, so it still hears
                // that its head never ended.
                Ok(0) => break BAD_REQUEST,
                Ok(count) => read.extend_from_slice(&buffer[..count]),
                Err(_) => return None,
            }
        };
        answer(stream, deadline, refused, refused.1);
        None
    }

    /// A request whose head was admitted.
    pub struct Request {
        /// `None` once it timed out: a socket whose read timed out is in no
        /// state Windows defines, so it is closed there and then.
        stream: Option<TcpStream>,
        deadline: Instant,
        /// What was read after the head and not given yet.
        ahead: Vec<u8>,
        /// How many bytes of the body are still to give.
        left: u64,
        /// Why the body can't be read, once it can't.
        failed: Option<&'static str>,
    }

    impl Request {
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
                    Some(stream) => timed_read(stream, self.deadline, &mut chunk),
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
        pub fn reply(self, reply: &Reply) {
            let Some(stream) = self.stream else {
                return;
            };
            match reply {
                Reply::Answered(text) => answer(stream, self.deadline, OK, text),
                Reply::Refused(reason) => answer(stream, self.deadline, BAD_REQUEST, reason),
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
    /// `deadline`, again when a signal interrupts it.
    fn timed(
        deadline: Instant,
        arm: impl Fn(Duration) -> std::io::Result<()>,
        mut call: impl FnMut() -> std::io::Result<usize>,
    ) -> Result<usize, Broken> {
        loop {
            arm(left_until(deadline)?).map_err(|_| Broken::Closed)?;
            match call() {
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
        deadline: Instant,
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
        deadline: Instant,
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
    fn answer(stream: TcpStream, deadline: Instant, status: Status, body: &str) {
        let (code, reason) = status;
        let allow = if status == METHOD_NOT_ALLOWED {
            "Allow: POST\r\n"
        } else {
            ""
        };
        let answer = format!(
            "HTTP/1.1 {code} {reason}\r\nConnection: close\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: {}\r\n{allow}\r\n{body}",
            body.len()
        );
        if timed_write(&stream, deadline, answer.as_bytes()).is_err() {
            return;
        }
        match stream.shutdown(Shutdown::Write) {
            // macOS says so once the client has closed.
            Err(error) if error.kind() != ErrorKind::NotConnected => return,
            _ => {}
        }
        let until = Instant::now() + LINGER;
        let (mut buffer, mut drained) = ([0; 8192], 0);
        while drained < LINGER_BYTES {
            match timed_read(&stream, until, &mut buffer) {
                Ok(count) if count > 0 => drained += count,
                _ => return,
            }
        }
        // More is still coming, and closing now would reset the connection:
        // the client gets the rest of the time to read the answer.
        std::thread::sleep(until.saturating_duration_since(Instant::now()));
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
    struct Fields {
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

    /// How many bytes the body of the request whose whole head is `head`
    /// holds, or the status that refuses it: `port` is the one it must name,
    /// and `max_body` the most its body may hold.
    fn length(head: &[u8], port: u16, max_body: u64) -> Result<u64, Status> {
        // `Framing` admits CR and LF only together, at a line's end.
        let mut lines = head
            .split(|b| *b == b'\n')
            .map(|line| line.strip_suffix(b"\r").unwrap_or(line));
        request_line(lines.next().unwrap_or_default())?;
        let mut fields = Fields::default();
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
        Ok(length)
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
            _ => {}
        }
        Ok(())
    }

    #[cfg(test)]
    mod tests {
        use std::io::{Read, Write};
        use std::net::{Shutdown, TcpListener, TcpStream};
        use std::time::{Duration, Instant};

        use super::{
            Broken, CHUNK, FIELDS_TOO_LARGE, Framing, MAX_HEADER_BYTES, Reply, Request, Status,
            admitted, left_until, length,
        };

        const PORT: u16 = 4000;
        const HOST: &str = "Host: 127.0.0.1:4000";
        const TYPE: &str = "Content-Type: application/octet-stream";
        const FIVE: &str = "Content-Length: 5";

        /// What `head` gives when it comes whole, which a byte at a time
        /// must give too.
        fn parsed(head: &[u8]) -> Result<Option<u64>, u16> {
            let judge = |framed: Result<Option<usize>, Status>| match framed {
                Ok(Some(end)) => length(&head[..end], PORT, 100)
                    .map(Some)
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

        #[test]
        fn a_head_holds_32_headers() {
            let mut headers = vec![HOST, TYPE, FIVE];
            headers.resize(32, "X: y");
            assert_eq!(post(&headers), Ok(Some(5)));
            headers.push("X: y");
            assert_eq!(post(&headers), Err(431));
        }

        /// A connection's two ends, the client's first.
        fn connected() -> (TcpStream, TcpStream) {
            let listener = TcpListener::bind("127.0.0.1:0").expect("binds");
            let client = TcpStream::connect(listener.local_addr().expect("bound")).expect("joins");
            (client, listener.accept().expect("accepts").0)
        }

        fn soon(ms: u64) -> Instant {
            Instant::now() + Duration::from_millis(ms)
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
            let mut request = admitted(server, PORT, 200_000, soon(20_000)).expect("admitted");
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
            let mut request = admitted(server, PORT, 10, soon(20_000)).expect("admitted");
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
            let mut request = admitted(server, PORT, 10, soon(1000)).expect("admitted");
            for _ in 0..2 {
                assert_eq!(request.next_chunk(), Err("Timed out".to_string()));
            }
            // Closed there and then, before any reply.
            assert_eq!(heard(&mut client), "");
            request.reply(&Reply::Answered("late".to_string()));

            let (mut client, server) = connected();
            client.write_all(b"POST / HT").expect("part of a head");
            assert!(admitted(server, PORT, 10, soon(200)).is_none());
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
            assert!(admitted(server, PORT, 10, soon(300)).is_none());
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
                assert!(admitted(server, PORT, 10, soon(20_000)).is_none());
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
                assert!(admitted(server, PORT, 10, soon(20_000)).is_none());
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
                let request = admitted(server, PORT, 10, soon(20_000));
                assert_eq!(request.is_some(), admits);
                if !admits {
                    assert!(heard(&mut client).contains(FIELDS_TOO_LARGE.1));
                }
            }
        }

        #[test]
        fn less_than_a_millisecond_left_is_none() {
            assert_eq!(left_until(Instant::now()), Err(Broken::TimedOut));
            assert!(left_until(soon(10_000)).is_ok());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Limits;

    #[test]
    fn the_flags_come_in_any_order_each_once() {
        let read = |flags: &str| {
            let flags: Vec<String> = flags.split_whitespace().map(str::to_string).collect();
            Limits::from_flags(&flags).map(|l| (l.max_body, l.deadline_ms))
        };
        assert_eq!(read("--once"), Some((16_777_216, 30_000)));
        assert_eq!(read("--deadline 5 --once --max-body 0"), Some((0, 5)));
        for wrong in [
            "",
            "--max-body 5",
            "--once --once",
            "--once --max-body",
            "--once --max-body 5 --max-body 5",
            "--once --max-body +5",
            "--once --max-body -5",
            "--once --max-body 18446744073709551616",
            "--once --deadline 0",
            "--once --deadline 1.5",
            "--once --port 80",
            "--once extra",
        ] {
            assert_eq!(read(wrong), None, "{wrong}");
        }
    }
}
