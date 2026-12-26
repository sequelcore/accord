//! JSON-RPC 2.0 messages in the frames LSP puts around them.
//!
//! [`read_message`] fails in two ways. When a frame can't be delimited, the
//! next one can't be found either and the connection is over. When only a
//! frame's content is wrong, the reader is already past it: [`rejection`]
//! gives the error to answer with and reading can continue.

use std::fmt;
use std::io::{self, BufRead, Read, Write};

use serde_json::{Map, Value};

/// The content isn't JSON.
pub(crate) const PARSE_ERROR: i64 = -32700;
/// The content is JSON but not a JSON-RPC message.
pub(crate) const INVALID_REQUEST: i64 = -32600;
pub(crate) const METHOD_NOT_FOUND: i64 = -32601;
pub(crate) const INVALID_PARAMS: i64 = -32602;
pub(crate) const INTERNAL_ERROR: i64 = -32603;
/// A request came before `initialize`.
pub(crate) const SERVER_NOT_INITIALIZED: i64 = -32002;
/// The client cancelled the request.
pub(crate) const REQUEST_CANCELLED: i64 = -32800;

/// The largest content a frame may announce, in bytes.
const MAX_CONTENT: usize = 64 * 1024 * 1024;
/// The most bytes a frame's headers may take, so that input without line
/// ends can't fill memory.
const MAX_HEADERS: u64 = 8 * 1024;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum RequestId {
    Int(i64),
    Str(String),
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ResponseError {
    pub(crate) code: i64,
    pub(crate) message: String,
    pub(crate) data: Option<Value>,
}

impl ResponseError {
    pub(crate) fn new(code: i64, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            data: None,
        }
    }
}

impl fmt::Display for ResponseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} ({})", self.message, self.code)
    }
}

impl std::error::Error for ResponseError {}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Message {
    Request {
        id: RequestId,
        method: String,
        /// None when absent or `null`. Any other value is the method's to
        /// judge, so that it can refuse one with the request's `id`.
        params: Option<Value>,
    },
    Notification {
        method: String,
        params: Option<Value>,
    },
    Response {
        /// None, written `null`, answers a message whose id couldn't be read.
        id: Option<RequestId>,
        /// Written `null` when this and `error` are both None.
        result: Option<Value>,
        /// Takes the place of `result` when it is present.
        error: Option<ResponseError>,
    },
}

/// Reads one message. None means the input ended between messages; input that
/// ends inside one is an `UnexpectedEof` error, and a malformed frame or
/// message is an `InvalidData` error.
pub(crate) fn read_message(reader: &mut impl BufRead) -> io::Result<Option<Message>> {
    let Some(length) = read_headers(reader)? else {
        return Ok(None);
    };
    // The buffer grows with what arrives, not with what the header announces.
    let mut content = Vec::new();
    reader
        .by_ref()
        .take(length as u64)
        .read_to_end(&mut content)?;
    if content.len() < length {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    parse(&content)
        .map(Some)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
}

/// The error to answer with, under a `null` id, when [`read_message`] read a
/// whole frame whose content isn't a message. None for any other failure,
/// after which the reader can't be used.
pub(crate) fn rejection(error: &io::Error) -> Option<&ResponseError> {
    error.get_ref()?.downcast_ref()
}

/// Writes one message and flushes, since the client waits for it.
pub(crate) fn write_message(writer: &mut impl Write, msg: &Message) -> io::Result<()> {
    let content = to_json(msg).to_string();
    write!(writer, "Content-Length: {}\r\n\r\n{content}", content.len())?;
    writer.flush()
}

/// The length a frame's headers announce, or None at the end of the input.
fn read_headers(reader: &mut impl BufRead) -> io::Result<Option<usize>> {
    let mut headers = reader.by_ref().take(MAX_HEADERS);
    let mut length = None;
    let mut line = Vec::new();
    let mut first = true;
    loop {
        line.clear();
        headers.read_until(b'\n', &mut line)?;
        if line.is_empty() && first {
            return Ok(None);
        }
        first = false;
        let Some(header) = line.strip_suffix(b"\n") else {
            return Err(if headers.limit() == 0 {
                malformed("the headers are too long")
            } else {
                io::ErrorKind::UnexpectedEof.into()
            });
        };
        let header = header.strip_suffix(b"\r").unwrap_or(header);
        if header.is_empty() {
            return match length {
                Some(_) => Ok(length),
                None => Err(malformed("a message has no Content-Length")),
            };
        }
        let Some(colon) = header.iter().position(|byte| *byte == b':') else {
            return Err(malformed("a header has no `:`"));
        };
        if header[..colon].eq_ignore_ascii_case(b"Content-Length") {
            if length.is_some() {
                return Err(malformed("a message has two Content-Lengths"));
            }
            length = Some(content_length(&header[colon + 1..])?);
        }
    }
}

fn content_length(value: &[u8]) -> io::Result<usize> {
    let digits = value.trim_ascii();
    // `parse` alone would accept a sign.
    let length = std::str::from_utf8(digits)
        .ok()
        .filter(|_| digits.iter().all(u8::is_ascii_digit))
        .and_then(|digits| digits.parse::<usize>().ok())
        .ok_or_else(|| malformed("a Content-Length isn't a valid number"))?;
    if length > MAX_CONTENT {
        return Err(malformed("a message is larger than 64 MiB"));
    }
    Ok(length)
}

fn malformed(why: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, why)
}

fn parse(content: &[u8]) -> Result<Message, ResponseError> {
    let value = serde_json::from_slice(content)
        .map_err(|error| ResponseError::new(PARSE_ERROR, error.to_string()))?;
    message(value).map_err(|why| ResponseError::new(INVALID_REQUEST, why))
}

fn message(value: Value) -> Result<Message, &'static str> {
    let Value::Object(mut fields) = value else {
        return Err("a message must be an object");
    };
    if fields.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
        return Err("`jsonrpc` must be \"2.0\"");
    }
    let id = fields.remove("id");
    if let Some(method) = fields.remove("method") {
        let Value::String(method) = method else {
            return Err("`method` must be a string");
        };
        let params = present(&mut fields, "params");
        return Ok(match id {
            Some(id) => Message::Request {
                id: request_id(id)?,
                method,
                params,
            },
            None => Message::Notification { method, params },
        });
    }
    let id = match id {
        None => return Err("a message needs a `method` or an `id`"),
        Some(Value::Null) => None,
        Some(id) => Some(request_id(id)?),
    };
    // Some peers write both fields and leave the unused one `null`.
    let error = present(&mut fields, "error");
    match (fields.remove("result"), error) {
        (None | Some(Value::Null), Some(error)) => Ok(Message::Response {
            id,
            result: None,
            error: Some(response_error(error)?),
        }),
        (Some(result), None) => Ok(Message::Response {
            id,
            result: Some(result),
            error: None,
        }),
        _ => Err("a response needs either a `result` or an `error`"),
    }
}

/// Takes a field out, reading `null` as absent.
fn present(fields: &mut Map<String, Value>, name: &str) -> Option<Value> {
    fields.remove(name).filter(|value| !value.is_null())
}

fn request_id(value: Value) -> Result<RequestId, &'static str> {
    match value {
        Value::String(id) => Ok(RequestId::Str(id)),
        id => id
            .as_i64()
            .map(RequestId::Int)
            .ok_or("`id` must be an integer or a string"),
    }
}

fn response_error(mut value: Value) -> Result<ResponseError, &'static str> {
    let code = value.get("code").and_then(Value::as_i64);
    let message = value.get("message").and_then(Value::as_str);
    let (Some(code), Some(message)) = (code, message) else {
        return Err("an `error` needs an integer `code` and a string `message`");
    };
    let mut error = ResponseError::new(code, message);
    error.data = value.get_mut("data").map(Value::take);
    Ok(error)
}

fn to_json(message: &Message) -> Value {
    let mut fields = Map::new();
    let mut set = |name: &str, value: Value| {
        fields.insert(name.to_string(), value);
    };
    set("jsonrpc", "2.0".into());
    match message {
        Message::Request { id, method, params } => {
            set("id", id_json(id));
            set("method", method.as_str().into());
            if let Some(params) = params {
                set("params", params.clone());
            }
        }
        Message::Notification { method, params } => {
            set("method", method.as_str().into());
            if let Some(params) = params {
                set("params", params.clone());
            }
        }
        Message::Response { id, result, error } => {
            set("id", id.as_ref().map_or(Value::Null, id_json));
            match error {
                Some(error) => set("error", error_json(error)),
                None => set("result", result.clone().unwrap_or(Value::Null)),
            }
        }
    }
    Value::Object(fields)
}

fn id_json(id: &RequestId) -> Value {
    match id {
        RequestId::Int(id) => (*id).into(),
        RequestId::Str(id) => id.as_str().into(),
    }
}

fn error_json(error: &ResponseError) -> Value {
    let mut fields = Map::new();
    fields.insert("code".to_string(), error.code.into());
    fields.insert("message".to_string(), error.message.as_str().into());
    if let Some(data) = &error.data {
        fields.insert("data".to_string(), data.clone());
    }
    Value::Object(fields)
}

#[cfg(test)]
mod tests {
    use std::io::{BufReader, BufWriter, ErrorKind};

    use serde_json::json;

    use super::*;

    const EXIT: &str = r#"{"jsonrpc":"2.0","method":"exit"}"#;

    fn exit() -> Message {
        Message::Notification {
            method: "exit".to_string(),
            params: None,
        }
    }

    fn frame(content: &str) -> String {
        format!("Content-Length: {}\r\n\r\n{content}", content.len())
    }

    fn read(input: impl AsRef<[u8]>) -> io::Result<Option<Message>> {
        read_message(&mut input.as_ref())
    }

    /// Gives one byte per read, as a slow pipe might.
    struct Drip<'a>(&'a [u8]);

    impl Read for Drip<'_> {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            let count = buffer.len().min(1);
            self.0.read(&mut buffer[..count])
        }
    }

    #[test]
    fn messages_round_trip_through_split_reads() {
        let error = ResponseError {
            code: METHOD_NOT_FOUND,
            message: "no 😀".to_string(),
            data: Some(json!({"method": "año"})),
        };
        let messages = [
            Message::Request {
                id: RequestId::Int(-1),
                method: "initialize".to_string(),
                params: Some(json!({"name": "año𝑥 😀\r\n"})),
            },
            Message::Request {
                id: RequestId::Str("ñ".to_string()),
                method: "shutdown".to_string(),
                params: None,
            },
            exit(),
            Message::Response {
                id: Some(RequestId::Int(i64::MAX)),
                result: Some(Value::Null),
                error: None,
            },
            Message::Response {
                id: Some(RequestId::Int(1)),
                result: Some(json!([1, "😀"])),
                error: None,
            },
            Message::Response {
                id: None,
                result: None,
                error: Some(error),
            },
        ];
        let mut bytes = Vec::new();
        for message in &messages {
            write_message(&mut bytes, message).unwrap();
        }
        let mut reader = BufReader::with_capacity(3, Drip(&bytes));
        for message in messages {
            assert_eq!(read_message(&mut reader).unwrap(), Some(message));
        }
        assert_eq!(read_message(&mut reader).unwrap(), None);
    }

    #[test]
    fn the_length_counts_bytes_and_the_frame_is_flushed() {
        let message = Message::Notification {
            method: "ñ😀".to_string(),
            params: None,
        };
        // The writer holds the frame back unless it is flushed.
        let mut writer = BufWriter::with_capacity(4096, Vec::new());
        write_message(&mut writer, &message).unwrap();
        let written = std::str::from_utf8(writer.get_ref()).unwrap();
        let (header, content) = written.split_once("\r\n\r\n").unwrap();
        assert_eq!(header, format!("Content-Length: {}", content.len()));
        assert!(content.len() > content.chars().count());
        assert_eq!(read(written).unwrap(), Some(message));
    }

    #[test]
    fn a_response_without_a_result_says_null() {
        let response = Message::Response {
            id: Some(RequestId::Int(1)),
            result: None,
            error: None,
        };
        assert_eq!(
            to_json(&response),
            json!({"jsonrpc": "2.0", "id": 1, "result": null})
        );
    }

    #[test]
    fn header_spellings_are_accepted() {
        let length = EXIT.len();
        for headers in [
            format!("content-length:{length}\r\n\r\n"),
            format!("CONTENT-LENGTH: \t{length} \r\n\r\n"),
            format!("Content-Length: {length}\n\n"),
            format!("Content-Type: a; charset=utf-8\r\nContent-Length: {length}\r\n\r\n"),
            format!("Content-Length: {length}\r\nContent-Type: a\n\r\n"),
        ] {
            let message = read(headers.clone() + EXIT).unwrap();
            assert_eq!(message, Some(exit()), "{headers:?}");
        }
    }

    #[test]
    fn malformed_headers_end_the_connection() {
        for headers in [
            "\r\n".to_string(),
            "Content-Type: a\r\n\r\n".to_string(),
            "Content-Length\r\n\r\n".to_string(),
            "Content-Length:\r\n\r\n".to_string(),
            "Content-Length: -1\r\n\r\n".to_string(),
            "Content-Length: +1\r\n\r\n".to_string(),
            "Content-Length: 1 1\r\n\r\n".to_string(),
            "Content-Length: ñ\r\n\r\n".to_string(),
            "Content-Length: 99999999999999999999999\r\n\r\n".to_string(),
            format!("Content-Length: {}\r\n\r\n", MAX_CONTENT + 1),
            "Content-Length: 1\r\nContent-Length: 1\r\n\r\n".to_string(),
            "x".repeat(9000),
            "X: y\r\n".repeat(2000),
        ] {
            let error = read(headers.clone() + EXIT).unwrap_err();
            assert_eq!(error.kind(), ErrorKind::InvalidData, "{headers:?}");
            assert_eq!(rejection(&error), None, "{headers:?}");
        }
    }

    #[test]
    fn only_an_end_between_messages_is_clean() {
        let whole = frame(EXIT);
        assert_eq!(read("").unwrap(), None);
        for cut in 1..whole.len() {
            let error = read(&whole[..cut]).unwrap_err();
            assert_eq!(error.kind(), ErrorKind::UnexpectedEof, "cut at {cut}");
        }
        // The largest length is itself accepted.
        let error = read(format!("Content-Length: {MAX_CONTENT}\r\n\r\n")).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::UnexpectedEof);
    }

    #[test]
    fn a_rejected_message_leaves_the_reader_at_the_next_one() {
        for (content, code) in [
            ("", PARSE_ERROR),
            ("{", PARSE_ERROR),
            ("{} {}", PARSE_ERROR),
            ("1", INVALID_REQUEST),
            ("[]", INVALID_REQUEST),
            (r#"{"method":"a"}"#, INVALID_REQUEST),
            (r#"{"jsonrpc":"1.0","method":"a"}"#, INVALID_REQUEST),
            (r#"{"jsonrpc":"2.0"}"#, INVALID_REQUEST),
            (r#"{"jsonrpc":"2.0","method":1}"#, INVALID_REQUEST),
            (
                r#"{"jsonrpc":"2.0","id":null,"method":"a"}"#,
                INVALID_REQUEST,
            ),
            (
                r#"{"jsonrpc":"2.0","id":1.5,"method":"a"}"#,
                INVALID_REQUEST,
            ),
            (r#"{"jsonrpc":"2.0","id":1}"#, INVALID_REQUEST),
            (r#"{"jsonrpc":"2.0","id":1,"error":{}}"#, INVALID_REQUEST),
            (
                r#"{"jsonrpc":"2.0","id":1,"result":1,"error":{"code":1,"message":""}}"#,
                INVALID_REQUEST,
            ),
        ] {
            let input = frame(content) + &frame(EXIT);
            let mut reader = input.as_bytes();
            let error = read_message(&mut reader).unwrap_err();
            assert_eq!(error.kind(), ErrorKind::InvalidData, "{content}");
            assert_eq!(rejection(&error).map(|e| e.code), Some(code), "{content}");
            assert_eq!(read_message(&mut reader).unwrap(), Some(exit()));
        }
        let error = read(b"Content-Length: 3\r\n\r\n\"\xFF\"").unwrap_err();
        assert_eq!(rejection(&error).map(|e| e.code), Some(PARSE_ERROR));
    }

    #[test]
    fn null_fields_read_as_absent_ones() {
        let request = r#"{"jsonrpc":"2.0","id":1,"method":"shutdown","params":null}"#;
        assert_eq!(
            read(frame(request)).unwrap(),
            Some(Message::Request {
                id: RequestId::Int(1),
                method: "shutdown".to_string(),
                params: None,
            })
        );
        let response = r#"{"jsonrpc":"2.0","id":1,"result":2,"error":null}"#;
        assert_eq!(
            read(frame(response)).unwrap(),
            Some(Message::Response {
                id: Some(RequestId::Int(1)),
                result: Some(json!(2)),
                error: None,
            })
        );
    }
}
