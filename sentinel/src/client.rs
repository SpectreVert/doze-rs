use std::io::{self, BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::Duration;

use crate::protocol::{Request, Response};

/// Sends one Request over a fresh connection and waits for a Response.
pub fn request_blocking(socket_path: &Path, req: &Request) -> io::Result<Response> {
    let mut stream = UnixStream::connect(socket_path)?;
    stream.set_read_timeout(Some(Duration::from_secs(2)))?;

    let mut line = serde_json::to_string(req).map_err(io::Error::other)?;
    line.push('\n');
    stream.write_all(line.as_bytes())?;

    let mut buf = String::new();
    BufReader::new(stream).read_line(&mut buf)?;
    serde_json::from_str(&buf).map_err(io::Error::other)
}
