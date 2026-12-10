//! `Content-Length` framed messages over a byte stream.
//!
//! The Language Server Protocol and the Debug Adapter Protocol share this
//! base protocol: a header block, a blank line, then a JSON body of exactly
//! the given length.

use std::io::{self, BufRead, Write};

/// The largest body accepted. A peer that sends a bigger `Content-Length` is
/// broken or hostile; refusing it keeps a bad header from exhausting memory.
pub const MAX_MESSAGE_BYTES: usize = 256 * 1024 * 1024;

/// Read one message body. Returns `None` at a clean end of stream.
pub fn read_message(reader: &mut impl BufRead) -> io::Result<Option<Vec<u8>>> {
    let mut length = None;
    let mut line = String::new();
    loop {
        line.clear();
        if reader.read_line(&mut line)? == 0 {
            return if length.is_none() {
                Ok(None)
            } else {
                Err(io::ErrorKind::UnexpectedEof.into())
            };
        }
        let header = line.trim_end_matches(['\r', '\n']);
        if header.is_empty() {
            if length.is_some() {
                break;
            }
            // Tolerate stray blank lines between messages.
            continue;
        }
        if let Some((name, value)) = header.split_once(':')
            && name.trim().eq_ignore_ascii_case("content-length")
        {
            let value = value.trim().parse::<usize>().map_err(|_| {
                io::Error::new(io::ErrorKind::InvalidData, format!("bad header: {header}"))
            })?;
            length = Some(value);
        }
    }
    let length = length.unwrap_or_default();
    if length > MAX_MESSAGE_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("message of {length} bytes is over the {MAX_MESSAGE_BYTES} byte limit"),
        ));
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body)?;
    Ok(Some(body))
}

/// Write one message body with its header.
pub fn write_message(writer: &mut impl Write, body: &[u8]) -> io::Result<()> {
    write!(writer, "Content-Length: {}\r\n\r\n", body.len())?;
    writer.write_all(body)?;
    writer.flush()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::BufReader;

    #[test]
    fn round_trip() {
        let mut out = Vec::new();
        write_message(&mut out, br#"{"a":1}"#).expect("write");
        write_message(&mut out, "{\"é\":2}".as_bytes()).expect("write");
        let mut reader = BufReader::new(out.as_slice());
        assert_eq!(
            read_message(&mut reader).expect("read").as_deref(),
            Some(&br#"{"a":1}"#[..])
        );
        assert_eq!(
            read_message(&mut reader).expect("read").as_deref(),
            Some("{\"é\":2}".as_bytes())
        );
        assert_eq!(read_message(&mut reader).expect("read"), None);
    }

    #[test]
    fn accepts_extra_headers_and_any_case() {
        let raw = b"content-length: 2\r\nContent-Type: application/vscode-jsonrpc; charset=utf-8\r\n\r\n{}";
        let mut reader = BufReader::new(&raw[..]);
        assert_eq!(
            read_message(&mut reader).expect("read").as_deref(),
            Some(&b"{}"[..])
        );
    }

    #[test]
    fn an_oversized_length_is_refused_before_reading() {
        let raw = b"Content-Length: 99999999999\r\n\r\n{}";
        let mut reader = BufReader::new(&raw[..]);
        let error = read_message(&mut reader).expect_err("refused");
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    }

    #[test]
    fn truncated_body_is_an_error() {
        let raw = b"Content-Length: 10\r\n\r\n{}";
        let mut reader = BufReader::new(&raw[..]);
        assert!(read_message(&mut reader).is_err());
    }
}
