//! LSP's base protocol: JSON bodies behind `Content-Length` headers.

use std::io::{self, BufRead, Write};

/// Bodies bigger than this are refused (a broken server shouldn't take all memory).
pub const MAX_MESSAGE: usize = 64 * 1024 * 1024;

/// Reads one message's body; `None` at the end of the stream.
pub fn read_message(reader: &mut impl BufRead) -> io::Result<Option<Vec<u8>>> {
    let mut length = None;
    let mut line = String::new();
    loop {
        line.clear();
        if reader.read_line(&mut line)? == 0 {
            return Ok(None);
        }
        let header = line.trim_end_matches(['\r', '\n']);
        if header.is_empty() {
            if length.is_some() {
                break;
            }
            // Stray blank lines between messages.
            continue;
        }
        if let Some((name, value)) = header.split_once(':')
            && name.trim().eq_ignore_ascii_case("content-length")
        {
            let value: usize = value
                .trim()
                .parse()
                .map_err(|_| invalid(format!("bad Content-Length: {header}")))?;
            if value > MAX_MESSAGE {
                return Err(invalid(format!("message too big ({value} bytes)")));
            }
            length = Some(value);
        }
    }
    let mut body = vec![0; length.unwrap_or(0)];
    reader.read_exact(&mut body)?;
    Ok(Some(body))
}

/// Writes one message.
pub fn write_message(writer: &mut impl Write, body: &[u8]) -> io::Result<()> {
    write!(writer, "Content-Length: {}\r\n\r\n", body.len())?;
    writer.write_all(body)?;
    writer.flush()
}

fn invalid(message: String) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_messages() {
        let mut out = Vec::new();
        write_message(&mut out, br#"{"a":1}"#).unwrap();
        write_message(&mut out, "{\"ü\":2}".as_bytes()).unwrap();
        assert!(out.starts_with(b"Content-Length: 7\r\n\r\n{\"a\":1}"));

        // Other headers and stray blank lines are fine.
        let mut input = b"\r\nContent-Type: application/vscode-jsonrpc; charset=utf-8\r\n".to_vec();
        input.extend_from_slice(&out);
        let mut reader = std::io::BufReader::new(&input[..]);
        assert_eq!(read_message(&mut reader).unwrap().unwrap(), br#"{"a":1}"#);
        assert_eq!(
            read_message(&mut reader).unwrap().unwrap(),
            "{\"ü\":2}".as_bytes()
        );
        assert_eq!(read_message(&mut reader).unwrap(), None);

        let mut bad = std::io::BufReader::new(&b"Content-Length: nope\r\n\r\n"[..]);
        assert!(read_message(&mut bad).is_err());
        let mut short = std::io::BufReader::new(&b"Content-Length: 10\r\n\r\n{}"[..]);
        assert!(read_message(&mut short).is_err());
    }
}
