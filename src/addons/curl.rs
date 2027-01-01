//! The requests of `transport`, through the system's curl.
//!
//! curl gets one checked address and follows nothing itself. Its answer comes through a pipe, so the bytes are counted
//! before they reach the card, and a stop ends it at once.

use super::transport::{Address, Body, Failure, Head, Wire};
use std::io::{Read, Write};
use std::os::fd::AsRawFd;
use std::process::{Child, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};

/// More than any server's headers.
const MAX_HEAD: usize = 32 << 10;

pub struct Curl {
    curl: std::path::PathBuf,
}

impl Default for Curl {
    fn default() -> Curl {
        Curl { curl: "curl".into() }
    }
}

impl Wire for Curl {
    fn ask<'a>(&'a self, address: &Address, from: u64, stop: &'a AtomicBool) -> Result<(Head, Box<dyn Body + 'a>), Failure> {
        let mut cmd = Command::new(&self.curl);
        // -q first, or the home folder's `.curlrc` could switch the certificate check off. 30 seconds without a byte or
        // an hour in all end it.
        cmd.args(["-q", "-sS", "-g", "--include", "--no-location", "--proto", "=https", "--suppress-connect-headers"])
            .args(["--connect-timeout", "15", "--speed-limit", "1", "--speed-time", "30", "--max-time", "3600"]);
        if from > 0 {
            cmd.arg("--range").arg(format!("{from}-"));
        }
        // The address goes in through stdin: GitHub's carry a signature, and the process list is open to everyone.
        cmd.args(["-K", "-"]).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
        crate::proc::refuse_in_mock(&cmd).map_err(|_| Failure::Unreachable)?;
        let mut child = cmd.spawn().map_err(|_| Failure::Unreachable)?;
        let (stdin, stdout) = (child.stdin.take(), child.stdout.take());
        let mut answer = Answer { child, stdout: stdout.ok_or(Failure::Broke)?, stop, early: Vec::new() };
        // `Address` lets no quote, backslash or line break through. A curl that is gone already says why below.
        let _ = stdin.ok_or(Failure::Broke)?.write_all(format!("url = \"{}\"\n", address.as_str()).as_bytes());
        let head = answer.head()?;
        Ok((head, Box::new(answer)))
    }
}

struct Answer<'a> {
    child: Child,
    stdout: ChildStdout,
    stop: &'a AtomicBool,
    /// The first bytes of the file, read along with the headers.
    early: Vec<u8>,
}

impl Answer<'_> {
    /// What curl writes next; 0 at its end. Looks at `stop` ten times a second.
    fn next(&mut self, buf: &mut [u8]) -> Result<usize, Failure> {
        loop {
            if self.stop.load(Ordering::Relaxed) {
                return Err(Failure::Stopped);
            }
            let mut fd = libc::pollfd { fd: self.stdout.as_raw_fd(), events: libc::POLLIN, revents: 0 };
            // SAFETY: one valid pollfd that lives through the call.
            if unsafe { libc::poll(&mut fd, 1, 100) } <= 0 {
                continue;
            }
            match self.stdout.read(buf) {
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                read => return read.map_err(|_| Failure::Broke),
            }
        }
    }

    /// The headers of the answer itself, without the interim ones (1xx) before it.
    fn head(&mut self) -> Result<Head, Failure> {
        let (mut got, mut buf) = (Vec::new(), [0u8; 4 << 10]);
        loop {
            while let Some(end) = got.windows(4).position(|w| w == b"\r\n\r\n") {
                let head = parse_head(&got[..end]).ok_or(Failure::Answer)?;
                got.drain(..end + 4);
                if head.status >= 200 {
                    self.early = got;
                    return Ok(head);
                }
            }
            if got.len() > MAX_HEAD {
                return Err(Failure::Answer);
            }
            match self.next(&mut buf)? {
                0 => return Err(self.ended().err().unwrap_or(Failure::Broke)),
                n => got.extend_from_slice(&buf[..n]),
            }
        }
    }

    /// How curl ended, once it has closed its output.
    fn ended(&mut self) -> Result<(), Failure> {
        let status = self.child.wait().map_err(|_| Failure::Broke)?;
        match status.code() {
            Some(0) => Ok(()),
            Some(5..=7) => Err(Failure::Unreachable),
            Some(35 | 60) => Err(Failure::Certificate),
            Some(1) => Err(Failure::NotAllowed),
            _ => Err(Failure::Broke),
        }
    }
}

impl Body for Answer<'_> {
    fn read(&mut self, buf: &mut [u8]) -> Result<usize, Failure> {
        if !self.early.is_empty() {
            let n = self.early.len().min(buf.len());
            buf[..n].copy_from_slice(&self.early[..n]);
            self.early.drain(..n);
            return Ok(n);
        }
        let n = self.next(buf)?;
        if n == 0 {
            self.ended()?;
        }
        Ok(n)
    }
}

impl Drop for Answer<'_> {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn parse_head(raw: &[u8]) -> Option<Head> {
    let text = String::from_utf8_lossy(raw);
    let mut lines = text.split("\r\n");
    let status = lines.next()?.strip_prefix("HTTP/")?.split(' ').nth(1)?.parse().ok()?;
    let mut head = Head { status, ..Head::default() };
    for line in lines {
        let Some((name, value)) = line.split_once(':') else { continue };
        let value = value.trim();
        match name.to_ascii_lowercase().as_str() {
            "location" => head.location = Some(value.to_string()),
            "content-length" => head.length = Some(value.parse().ok()?),
            "content-range" => head.range = Some(value.to_string()),
            _ => {}
        }
    }
    Some(head)
}

#[cfg(test)]
#[path = "curl_tests.rs"]
mod tests;
