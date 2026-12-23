//! Minimal zero-dependency Session D-Bus client + `org.kde.KWin.ScreenShot2` capture helper.
//!
//! Serves two roles inside `pocket-kwin` without pulling in a heavy D-Bus framework:
//! 1. Capturing screenshots via `org.kde.KWin.ScreenShot2` (`CaptureScreen` / `CaptureActiveWindow`)
//!    with explicit `QImage::Format` RGBA-vs-BGRA decoding and atomic PNG writes.
//! 2. Providing a lightweight D-Bus wire codec (`DbusConn`, `DbusMessage`) reused by the
//!    unprivileged KDE Plasma 6 Desktop KWin scripting backend (`kwin_script.rs`).

use std::collections::HashMap;
use std::fs::File;
use std::io::{self, ErrorKind, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

const DBUS_TIMEOUT: Duration = Duration::from_secs(3);
const MAX_DBUS_BODY: usize = 4 * 1024 * 1024;
const MAX_SHOT_BYTES: usize = 64 * 1024 * 1024;

// D-Bus message types.
pub const MSG_METHOD_CALL: u8 = 1;
pub const MSG_METHOD_RETURN: u8 = 2;
pub const MSG_ERROR: u8 = 3;
#[allow(dead_code)]
pub const MSG_SIGNAL: u8 = 4;

// D-Bus header field codes.
const FIELD_PATH: u8 = 1;
const FIELD_INTERFACE: u8 = 2;
const FIELD_MEMBER: u8 = 3;
const FIELD_ERROR_NAME: u8 = 4;
const FIELD_REPLY_SERIAL: u8 = 5;
const FIELD_DESTINATION: u8 = 6;
const FIELD_SENDER: u8 = 7;
const FIELD_SIGNATURE: u8 = 8;
const FIELD_UNIX_FDS: u8 = 9;

// Qt6 QImage::Format values used by KWin ScreenShot2.
pub const QIMAGE_FORMAT_RGB32: u32 = 4;
pub const QIMAGE_FORMAT_ARGB32: u32 = 5;
pub const QIMAGE_FORMAT_ARGB32_PREMULTIPLIED: u32 = 6;
pub const QIMAGE_FORMAT_RGB888: u32 = 13;
pub const QIMAGE_FORMAT_RGBX8888: u32 = 16;
pub const QIMAGE_FORMAT_RGBA8888: u32 = 17;
pub const QIMAGE_FORMAT_RGBA8888_PREMULTIPLIED: u32 = 18;
pub const QIMAGE_FORMAT_BGR888: u32 = 29;

static TMP_SEQ: AtomicU64 = AtomicU64::new(1);

/// Decoded D-Bus message header + raw body bytes.
#[derive(Clone, Debug)]
pub struct DbusMessage {
    pub little_endian: bool,
    pub msg_type: u8,
    pub serial: u32,
    pub reply_serial: Option<u32>,
    pub path: Option<String>,
    pub interface: Option<String>,
    pub member: Option<String>,
    pub sender: Option<String>,
    pub error_name: Option<String>,
    pub body: Vec<u8>,
}

/// Minimal session D-Bus connection supporting SASL EXTERNAL auth, Unix FD passing, and
/// non-blocking polling.
pub struct DbusConn {
    stream: UnixStream,
    next_serial: u32,
    unix_fd_enabled: bool,
}

impl DbusConn {
    /// Connects to the user's session D-Bus (`DBUS_SESSION_BUS_ADDRESS`, falling back to
    /// `$XDG_RUNTIME_DIR/bus` and `/var/run/0-runtime-dir/bus`).
    pub fn connect_session() -> io::Result<Self> {
        let addr = resolve_session_bus_address()?;
        let stream = connect_dbus_address(&addr)?;
        Self::from_stream(stream)
    }

    pub fn from_stream(mut stream: UnixStream) -> io::Result<Self> {
        stream.set_read_timeout(Some(DBUS_TIMEOUT))?;
        stream.set_write_timeout(Some(DBUS_TIMEOUT))?;

        // SASL EXTERNAL authentication.
        let uid = unsafe { libc::geteuid() };
        let uid_hex: String = uid
            .to_string()
            .bytes()
            .map(|b| format!("{b:02x}"))
            .collect();
        stream.write_all(format!("\0AUTH EXTERNAL {uid_hex}\r\n").as_bytes())?;
        let auth_reply = read_crlf_line(&mut stream)?;
        if !auth_reply.starts_with("OK ") {
            return Err(io::Error::new(
                ErrorKind::PermissionDenied,
                format!("D-Bus AUTH failed: {auth_reply}"),
            ));
        }

        stream.write_all(b"NEGOTIATE_UNIX_FD\r\n")?;
        let fd_reply = read_crlf_line(&mut stream)?;
        let unix_fd_enabled = fd_reply.starts_with("AGREE_UNIX_FD");

        stream.write_all(b"BEGIN\r\n")?;

        let mut conn = Self {
            stream,
            next_serial: 1,
            unix_fd_enabled,
        };
        // Mandatory org.freedesktop.DBus.Hello handshake.
        let _ = conn.call_method(
            "org.freedesktop.DBus",
            "/org/freedesktop/DBus",
            "org.freedesktop.DBus",
            "Hello",
            "",
            &[],
            None,
        )?;
        Ok(conn)
    }

    pub fn as_raw_fd(&self) -> RawFd {
        self.stream.as_raw_fd()
    }

    pub fn set_nonblocking(&self, nonblocking: bool) -> io::Result<()> {
        self.stream.set_nonblocking(nonblocking)
    }

    pub fn next_serial(&mut self) -> u32 {
        let s = self.next_serial;
        self.next_serial = self.next_serial.wrapping_add(1).max(1);
        s
    }

    /// Sends a D-Bus `METHOD_CALL` and waits for its matching `METHOD_RETURN` (or `ERROR`).
    /// Any unrelated incoming messages (e.g. signals) received while waiting are ignored here.
    #[allow(clippy::too_many_arguments)]
    pub fn call_method(
        &mut self,
        dest: &str,
        path: &str,
        iface: &str,
        member: &str,
        signature: &str,
        body: &[u8],
        fd: Option<RawFd>,
    ) -> io::Result<DbusMessage> {
        let serial = self.send_method_call(dest, path, iface, member, signature, body, fd)?;
        let deadline = Instant::now() + DBUS_TIMEOUT;
        loop {
            if Instant::now() >= deadline {
                return Err(io::Error::new(ErrorKind::TimedOut, "D-Bus reply timed out"));
            }
            let msg = self.read_message_blocking()?;
            if msg.reply_serial == Some(serial) {
                if msg.msg_type == MSG_ERROR {
                    let err_name = msg.error_name.as_deref().unwrap_or("org.freedesktop.DBus.Error");
                    return Err(io::Error::other(format!("D-Bus error: {err_name}")));
                }
                return Ok(msg);
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn send_method_call(
        &mut self,
        dest: &str,
        path: &str,
        iface: &str,
        member: &str,
        signature: &str,
        body: &[u8],
        fd: Option<RawFd>,
    ) -> io::Result<u32> {
        if fd.is_some() && !self.unix_fd_enabled {
            return Err(io::Error::new(
                ErrorKind::Unsupported,
                "D-Bus daemon did not agree to Unix FD passing",
            ));
        }
        let serial = self.next_serial();
        let frame = encode_dbus_message(
            MSG_METHOD_CALL,
            serial,
            &[
                (FIELD_PATH, HeaderVal::ObjectPath(path)),
                (FIELD_INTERFACE, HeaderVal::String(iface)),
                (FIELD_MEMBER, HeaderVal::String(member)),
                (FIELD_DESTINATION, HeaderVal::String(dest)),
            ],
            if signature.is_empty() { None } else { Some(signature) },
            fd.map(|_| 1u32),
            body,
        );
        if let Some(raw_fd) = fd {
            send_all_with_fd(self.stream.as_raw_fd(), &frame, raw_fd)?;
        } else {
            self.stream.write_all(&frame)?;
        }
        Ok(serial)
    }

    pub fn send_method_return(
        &mut self,
        dest: &str,
        reply_serial: u32,
        signature: &str,
        body: &[u8],
    ) -> io::Result<()> {
        let serial = self.next_serial();
        let frame = encode_dbus_message(
            MSG_METHOD_RETURN,
            serial,
            &[
                (FIELD_REPLY_SERIAL, HeaderVal::Uint32(reply_serial)),
                (FIELD_DESTINATION, HeaderVal::String(dest)),
            ],
            if signature.is_empty() { None } else { Some(signature) },
            None,
            body,
        );
        self.stream.write_all(&frame)
    }

    pub fn send_error(&mut self, dest: &str, reply_serial: u32, error_name: &str) -> io::Result<()> {
        let serial = self.next_serial();
        let frame = encode_dbus_message(
            MSG_ERROR,
            serial,
            &[
                (FIELD_ERROR_NAME, HeaderVal::String(error_name)),
                (FIELD_REPLY_SERIAL, HeaderVal::Uint32(reply_serial)),
                (FIELD_DESTINATION, HeaderVal::String(dest)),
            ],
            None,
            None,
            &[],
        );
        self.stream.write_all(&frame)
    }

    /// Reads one complete D-Bus message (blocking until complete or timeout).
    pub fn read_message_blocking(&mut self) -> io::Result<DbusMessage> {
        let _ = self.stream.set_nonblocking(false);
        let _ = self.stream.set_read_timeout(Some(DBUS_TIMEOUT));
        read_dbus_message(&mut self.stream)
    }

    /// Attempts to read one complete D-Bus message when the socket is non-blocking.
    /// Returns `Ok(None)` if no message has started arriving yet (`WouldBlock`).
    pub fn try_read_message(&mut self) -> io::Result<Option<DbusMessage>> {
        let mut first = [0u8; 16];
        match self.stream.read(&mut first[..1]) {
            Ok(0) => return Err(io::Error::new(ErrorKind::UnexpectedEof, "D-Bus closed")),
            Ok(1) => {}
            Ok(_) => unreachable!(),
            Err(e) if e.kind() == ErrorKind::WouldBlock => return Ok(None),
            Err(e) => return Err(e),
        }
        // Once the first byte of a message has arrived, finish reading the frame cleanly.
        let _ = self.stream.set_nonblocking(false);
        let _ = self.stream.set_read_timeout(Some(DBUS_TIMEOUT));
        let res = read_dbus_message_with_first_byte(&mut self.stream, first[0]);
        let _ = self.stream.set_nonblocking(true);
        res.map(Some)
    }

    /// Acquires a well-known name on the session bus via `org.freedesktop.DBus.RequestName`.
    pub fn request_name(&mut self, name: &str) -> io::Result<()> {
        let mut body = Vec::new();
        marshal_string(&mut body, name);
        marshal_u32(&mut body, 0x4); // DBUS_NAME_FLAG_DO_NOT_QUEUE
        let reply = self.call_method(
            "org.freedesktop.DBus",
            "/org/freedesktop/DBus",
            "org.freedesktop.DBus",
            "RequestName",
            "su",
            &body,
            None,
        )?;
        let mut cur = DbusReader::new(&reply.body, reply.little_endian);
        let code = cur.read_u32()?;
        if code == 1 || code == 4 {
            Ok(())
        } else {
            Err(io::Error::new(
                ErrorKind::AddrInUse,
                format!("RequestName({name}) returned {code}"),
            ))
        }
    }
}

/// Captures a screenshot via KWin's `org.kde.KWin.ScreenShot2` D-Bus interface and writes it
/// atomically as a PNG at `path`.
pub fn capture_via_dbus(output: Option<&str>, path: &Path) -> io::Result<()> {
    let mut conn = DbusConn::connect_session()?;
    let (rd_fd, wr_fd) = create_pipe()?;

    // Drain the image pipe concurrently on a worker thread so KWin can never block on a full
    // 64 KiB pipe buffer before sending the D-Bus reply.
    let reader = std::thread::spawn(move || -> io::Result<Vec<u8>> {
        let mut file = unsafe { File::from_raw_fd(rd_fd) };
        let mut buf = Vec::new();
        let mut chunk = [0u8; 65536];
        loop {
            let n = file.read(&mut chunk)?;
            if n == 0 {
                break;
            }
            if buf.len().saturating_add(n) > MAX_SHOT_BYTES {
                return Err(io::Error::new(
                    ErrorKind::InvalidData,
                    "screenshot pipe exceeded maximum size",
                ));
            }
            buf.extend_from_slice(&chunk[..n]);
        }
        Ok(buf)
    });

    let call_res = {
        let wr_owned = unsafe { OwnedFd::from_raw_fd(wr_fd) };
        let (member, sig, body) = match output {
            Some(out_name) => {
                let mut b = Vec::new();
                marshal_string(&mut b, out_name);
                // Empty a{sv} options dict (0-length array, 8-byte aligned after length).
                marshal_empty_dict(&mut b);
                // UNIX_FD index 0.
                marshal_u32(&mut b, 0);
                ("CaptureScreen", "sa{sv}h", b)
            }
            None => {
                let mut b = Vec::new();
                marshal_empty_dict(&mut b);
                marshal_u32(&mut b, 0);
                ("CaptureActiveWindow", "a{sv}h", b)
            }
        };
        let r = conn.call_method(
            "org.kde.KWin",
            "/org/kde/KWin/ScreenShot2",
            "org.kde.KWin.ScreenShot2",
            member,
            sig,
            &body,
            Some(wr_owned.as_raw_fd()),
        );
        // Drop `wr_owned` here so the reader thread sees EOF once KWin finishes writing.
        drop(wr_owned);
        r
    };

    let raw_pixels = reader
        .join()
        .map_err(|_| io::Error::other("screenshot reader thread panicked"))??;
    let reply = call_res?;
    let meta = parse_u32_dict(&reply.body, reply.little_endian)?;
    let width = *meta.get("width").ok_or_else(|| io::Error::new(ErrorKind::InvalidData, "missing width"))?;
    let height = *meta.get("height").ok_or_else(|| io::Error::new(ErrorKind::InvalidData, "missing height"))?;
    let stride = *meta.get("stride").ok_or_else(|| io::Error::new(ErrorKind::InvalidData, "missing stride"))?;
    let format = *meta.get("format").ok_or_else(|| io::Error::new(ErrorKind::InvalidData, "missing format"))?;

    let rgba = decode_qimage_to_rgba(&raw_pixels, width, height, stride, format)?;
    write_png_atomic(path, width, height, &rgba)
}

/// Converts raw KWin `ScreenShot2` pixels described by `(width, height, stride, QImage::Format)`
/// into tightly packed 8-bit-per-channel RGBA bytes.
pub fn decode_qimage_to_rgba(
    raw: &[u8],
    width: u32,
    height: u32,
    stride: u32,
    format: u32,
) -> io::Result<Vec<u8>> {
    if width == 0 || height == 0 || width > 16384 || height > 16384 {
        return Err(io::Error::new(ErrorKind::InvalidData, "invalid image dimensions"));
    }
    let w = width as usize;
    let h = height as usize;
    let bpp: usize = match format {
        QIMAGE_FORMAT_RGB888 | QIMAGE_FORMAT_BGR888 => 3,
        QIMAGE_FORMAT_RGB32
        | QIMAGE_FORMAT_ARGB32
        | QIMAGE_FORMAT_ARGB32_PREMULTIPLIED
        | QIMAGE_FORMAT_RGBX8888
        | QIMAGE_FORMAT_RGBA8888
        | QIMAGE_FORMAT_RGBA8888_PREMULTIPLIED => 4,
        other => {
            return Err(io::Error::new(
                ErrorKind::Unsupported,
                format!("unsupported QImage::Format {other}"),
            ));
        }
    };
    let row_bytes = w
        .checked_mul(bpp)
        .ok_or_else(|| io::Error::new(ErrorKind::InvalidData, "row size overflow"))?;
    let stride = stride as usize;
    if stride < row_bytes {
        return Err(io::Error::new(ErrorKind::InvalidData, "stride smaller than row width"));
    }
    let needed = stride
        .checked_mul(h)
        .ok_or_else(|| io::Error::new(ErrorKind::InvalidData, "buffer size overflow"))?;
    if raw.len() < needed {
        return Err(io::Error::new(
            ErrorKind::UnexpectedEof,
            format!("short screenshot buffer: got {} bytes, need {}", raw.len(), needed),
        ));
    }

    let mut out = vec![0u8; w * h * 4];
    for y in 0..h {
        let src_row = &raw[y * stride..y * stride + row_bytes];
        let dst_row = &mut out[y * w * 4..(y + 1) * w * 4];
        match format {
            QIMAGE_FORMAT_RGBX8888 => {
                for x in 0..w {
                    let s = &src_row[x * 4..x * 4 + 4];
                    let d = &mut dst_row[x * 4..x * 4 + 4];
                    d[0] = s[0];
                    d[1] = s[1];
                    d[2] = s[2];
                    d[3] = 255;
                }
            }
            QIMAGE_FORMAT_RGBA8888 => {
                dst_row.copy_from_slice(src_row);
            }
            QIMAGE_FORMAT_RGBA8888_PREMULTIPLIED => {
                for x in 0..w {
                    let s = &src_row[x * 4..x * 4 + 4];
                    let d = &mut dst_row[x * 4..x * 4 + 4];
                    let (r, g, b, a) = unpremultiply(s[0], s[1], s[2], s[3]);
                    d[0] = r;
                    d[1] = g;
                    d[2] = b;
                    d[3] = a;
                }
            }
            QIMAGE_FORMAT_RGB32 => {
                // Little-endian 0xFFRRGGBB -> bytes [B, G, R, X].
                for x in 0..w {
                    let s = &src_row[x * 4..x * 4 + 4];
                    let d = &mut dst_row[x * 4..x * 4 + 4];
                    d[0] = s[2];
                    d[1] = s[1];
                    d[2] = s[0];
                    d[3] = 255;
                }
            }
            QIMAGE_FORMAT_ARGB32 => {
                // Little-endian 0xAARRGGBB -> bytes [B, G, R, A].
                for x in 0..w {
                    let s = &src_row[x * 4..x * 4 + 4];
                    let d = &mut dst_row[x * 4..x * 4 + 4];
                    d[0] = s[2];
                    d[1] = s[1];
                    d[2] = s[0];
                    d[3] = s[3];
                }
            }
            QIMAGE_FORMAT_ARGB32_PREMULTIPLIED => {
                for x in 0..w {
                    let s = &src_row[x * 4..x * 4 + 4];
                    let d = &mut dst_row[x * 4..x * 4 + 4];
                    let (r, g, b, a) = unpremultiply(s[2], s[1], s[0], s[3]);
                    d[0] = r;
                    d[1] = g;
                    d[2] = b;
                    d[3] = a;
                }
            }
            QIMAGE_FORMAT_RGB888 => {
                for x in 0..w {
                    let s = &src_row[x * 3..x * 3 + 3];
                    let d = &mut dst_row[x * 4..x * 4 + 4];
                    d[0] = s[0];
                    d[1] = s[1];
                    d[2] = s[2];
                    d[3] = 255;
                }
            }
            QIMAGE_FORMAT_BGR888 => {
                for x in 0..w {
                    let s = &src_row[x * 3..x * 3 + 3];
                    let d = &mut dst_row[x * 4..x * 4 + 4];
                    d[0] = s[2];
                    d[1] = s[1];
                    d[2] = s[0];
                    d[3] = 255;
                }
            }
            _ => unreachable!(),
        }
    }
    Ok(out)
}

fn unpremultiply(r: u8, g: u8, b: u8, a: u8) -> (u8, u8, u8, u8) {
    match a {
        0 => (0, 0, 0, 0),
        255 => (r, g, b, 255),
        alpha => {
            let a_u = alpha as u32;
            let up = |c: u8| (((c as u32) * 255 + a_u / 2) / a_u).min(255) as u8;
            (up(r), up(g), up(b), alpha)
        }
    }
}

/// Writes an RGBA buffer as a PNG via a sibling temporary file + atomic rename so readers never
/// observe a half-written PNG.
pub fn write_png_atomic(path: &Path, width: u32, height: u32, rgba: &[u8]) -> io::Result<()> {
    let expected = (width as usize)
        .checked_mul(height as usize)
        .and_then(|n| n.checked_mul(4))
        .ok_or_else(|| io::Error::new(ErrorKind::InvalidInput, "image size overflow"))?;
    if width == 0 || height == 0 || rgba.len() != expected {
        return Err(io::Error::new(ErrorKind::InvalidInput, "RGBA buffer length mismatch"));
    }
    let parent = path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or_else(|| Path::new("."));
    let fname = path
        .file_name()
        .and_then(|f| f.to_str())
        .unwrap_or("shot.png");
    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp_path: PathBuf = parent.join(format!(".{fname}.tmp.{}.{seq}", std::process::id()));

    let write_res = (|| -> io::Result<()> {
        let file = File::create(&tmp_path)?;
        let mut encoder = png::Encoder::new(io::BufWriter::new(file), width, height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().map_err(io::Error::other)?;
        writer.write_image_data(rgba).map_err(io::Error::other)?;
        writer.finish().map_err(io::Error::other)?;
        Ok(())
    })();

    if let Err(e) = write_res {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(e);
    }
    if let Err(e) = std::fs::rename(&tmp_path, path) {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(e);
    }
    Ok(())
}

/// Resolves the session D-Bus address from environment or standard runtime fallbacks.
pub fn resolve_session_bus_address() -> io::Result<String> {
    if let Ok(addr) = std::env::var("DBUS_SESSION_BUS_ADDRESS") {
        if !addr.trim().is_empty() {
            return Ok(addr);
        }
    }
    if let Ok(xdg) = std::env::var("XDG_RUNTIME_DIR") {
        let candidate = Path::new(&xdg).join("bus");
        if candidate.exists() {
            return Ok(format!("unix:path={}", candidate.display()));
        }
    }
    let rocknix_bus = Path::new("/var/run/0-runtime-dir/bus");
    if rocknix_bus.exists() {
        return Ok(format!("unix:path={}", rocknix_bus.display()));
    }
    Err(io::Error::new(
        ErrorKind::NotFound,
        "no session D-Bus socket found (DBUS_SESSION_BUS_ADDRESS unset)",
    ))
}

fn connect_dbus_address(addr: &str) -> io::Result<UnixStream> {
    for part in addr.split(';') {
        let Some(rest) = part.strip_prefix("unix:") else {
            continue;
        };
        for kv in rest.split(',') {
            if let Some(raw_path) = kv.strip_prefix("path=") {
                let decoded = percent_decode(raw_path);
                if let Ok(stream) = UnixStream::connect(&decoded) {
                    return Ok(stream);
                }
            } else if let Some(raw_abs) = kv.strip_prefix("abstract=") {
                let decoded = percent_decode(raw_abs);
                if let Ok(stream) = connect_abstract_unix(&decoded) {
                    return Ok(stream);
                }
            }
        }
    }
    Err(io::Error::new(
        ErrorKind::ConnectionRefused,
        format!("unable to connect to session D-Bus address: {addr}"),
    ))
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(hex) = std::str::from_utf8(&bytes[i + 1..i + 3]) {
                if let Ok(val) = u8::from_str_radix(hex, 16) {
                    out.push(val);
                    i += 3;
                    continue;
                }
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn connect_abstract_unix(name: &str) -> io::Result<UnixStream> {
    let name_bytes = name.as_bytes();
    if name_bytes.len() + 1 >= 108 {
        return Err(io::Error::new(ErrorKind::InvalidInput, "abstract socket name too long"));
    }
    let fd = unsafe { libc::socket(libc::AF_UNIX, libc::SOCK_STREAM | libc::SOCK_CLOEXEC, 0) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    let mut addr: libc::sockaddr_un = unsafe { std::mem::zeroed() };
    addr.sun_family = libc::AF_UNIX as libc::sa_family_t;
    addr.sun_path[0] = 0;
    for (i, &b) in name_bytes.iter().enumerate() {
        addr.sun_path[i + 1] = b as libc::c_char;
    }
    let addr_len = (std::mem::offset_of!(libc::sockaddr_un, sun_path) + 1 + name_bytes.len())
        as libc::socklen_t;
    let rc = unsafe { libc::connect(fd, (&addr as *const libc::sockaddr_un).cast(), addr_len) };
    if rc != 0 {
        let err = io::Error::last_os_error();
        unsafe { libc::close(fd) };
        return Err(err);
    }
    Ok(unsafe { UnixStream::from_raw_fd(fd) })
}

fn create_pipe() -> io::Result<(RawFd, RawFd)> {
    let mut fds = [0 as libc::c_int; 2];
    let rc = unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) };
    if rc != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok((fds[0], fds[1]))
}

fn send_all_with_fd(sock_fd: RawFd, data: &[u8], pass_fd: RawFd) -> io::Result<()> {
    if data.is_empty() {
        return Ok(());
    }
    let mut cmsg_buf = [0u8; 64];
    let mut iov = libc::iovec {
        iov_base: data.as_ptr() as *mut libc::c_void,
        iov_len: data.len(),
    };
    let mut msg: libc::msghdr = unsafe { std::mem::zeroed() };
    msg.msg_iov = &mut iov;
    msg.msg_iovlen = 1;
    msg.msg_control = cmsg_buf.as_mut_ptr().cast();
    msg.msg_controllen = unsafe { libc::CMSG_SPACE(std::mem::size_of::<RawFd>() as u32) as _ };

    unsafe {
        let cmsg = libc::CMSG_FIRSTHDR(&msg);
        if cmsg.is_null() {
            return Err(io::Error::other("CMSG_FIRSTHDR returned null"));
        }
        (*cmsg).cmsg_level = libc::SOL_SOCKET;
        (*cmsg).cmsg_type = libc::SCM_RIGHTS;
        (*cmsg).cmsg_len = libc::CMSG_LEN(std::mem::size_of::<RawFd>() as u32) as _;
        std::ptr::copy_nonoverlapping(
            &pass_fd as *const RawFd as *const u8,
            libc::CMSG_DATA(cmsg),
            std::mem::size_of::<RawFd>(),
        );
    }

    let sent = loop {
        let n = unsafe { libc::sendmsg(sock_fd, &msg, libc::MSG_NOSIGNAL) };
        if n < 0 {
            let err = io::Error::last_os_error();
            if err.kind() == ErrorKind::Interrupted {
                continue;
            }
            return Err(err);
        }
        break n as usize;
    };

    let mut offset = sent;
    while offset < data.len() {
        let n = unsafe {
            libc::send(
                sock_fd,
                data[offset..].as_ptr().cast(),
                data.len() - offset,
                libc::MSG_NOSIGNAL,
            )
        };
        if n < 0 {
            let err = io::Error::last_os_error();
            if err.kind() == ErrorKind::Interrupted {
                continue;
            }
            return Err(err);
        }
        offset += n as usize;
    }
    Ok(())
}

fn read_crlf_line(stream: &mut UnixStream) -> io::Result<String> {
    let mut line = Vec::new();
    let mut b = [0u8; 1];
    while line.len() < 4096 {
        stream.read_exact(&mut b)?;
        line.push(b[0]);
        if line.ends_with(b"\r\n") {
            line.truncate(line.len() - 2);
            return String::from_utf8(line)
                .map_err(|_| io::Error::new(ErrorKind::InvalidData, "non-UTF-8 SASL line"));
        }
    }
    Err(io::Error::new(ErrorKind::InvalidData, "SASL line too long"))
}

// --- Minimal D-Bus binary marshaling helpers (native little-endian) ---

enum HeaderVal<'a> {
    ObjectPath(&'a str),
    String(&'a str),
    Uint32(u32),
}

pub fn align_to(buf: &mut Vec<u8>, align: usize) {
    let rem = buf.len() % align;
    if rem != 0 {
        buf.resize(buf.len() + (align - rem), 0);
    }
}

pub fn marshal_u32(buf: &mut Vec<u8>, v: u32) {
    align_to(buf, 4);
    buf.extend_from_slice(&v.to_le_bytes());
}

pub fn marshal_string(buf: &mut Vec<u8>, s: &str) {
    marshal_u32(buf, s.len() as u32);
    buf.extend_from_slice(s.as_bytes());
    buf.push(0);
}

pub fn marshal_signature(buf: &mut Vec<u8>, sig: &str) {
    buf.push(sig.len() as u8);
    buf.extend_from_slice(sig.as_bytes());
    buf.push(0);
}

fn marshal_empty_dict(buf: &mut Vec<u8>) {
    marshal_u32(buf, 0);
    align_to(buf, 8);
}

fn encode_dbus_message(
    msg_type: u8,
    serial: u32,
    fields: &[(u8, HeaderVal<'_>)],
    signature: Option<&str>,
    unix_fds: Option<u32>,
    body: &[u8],
) -> Vec<u8> {
    let mut field_bytes = Vec::new();
    for (code, val) in fields {
        align_to(&mut field_bytes, 8);
        field_bytes.push(*code);
        match val {
            HeaderVal::ObjectPath(p) => {
                marshal_signature(&mut field_bytes, "o");
                marshal_string(&mut field_bytes, p);
            }
            HeaderVal::String(s) => {
                marshal_signature(&mut field_bytes, "s");
                marshal_string(&mut field_bytes, s);
            }
            HeaderVal::Uint32(u) => {
                marshal_signature(&mut field_bytes, "u");
                marshal_u32(&mut field_bytes, *u);
            }
        }
    }
    if let Some(sig) = signature {
        align_to(&mut field_bytes, 8);
        field_bytes.push(FIELD_SIGNATURE);
        marshal_signature(&mut field_bytes, "g");
        marshal_signature(&mut field_bytes, sig);
    }
    if let Some(n_fds) = unix_fds {
        align_to(&mut field_bytes, 8);
        field_bytes.push(FIELD_UNIX_FDS);
        marshal_signature(&mut field_bytes, "u");
        marshal_u32(&mut field_bytes, n_fds);
    }

    let mut msg = Vec::with_capacity(16 + field_bytes.len() + 8 + body.len());
    msg.push(b'l'); // little-endian
    msg.push(msg_type);
    msg.push(0); // flags
    msg.push(1); // protocol version
    msg.extend_from_slice(&(body.len() as u32).to_le_bytes());
    msg.extend_from_slice(&serial.to_le_bytes());
    msg.extend_from_slice(&(field_bytes.len() as u32).to_le_bytes());
    msg.extend_from_slice(&field_bytes);
    align_to(&mut msg, 8);
    msg.extend_from_slice(body);
    msg
}

fn read_dbus_message(stream: &mut UnixStream) -> io::Result<DbusMessage> {
    let mut first = [0u8; 1];
    stream.read_exact(&mut first)?;
    read_dbus_message_with_first_byte(stream, first[0])
}

fn read_dbus_message_with_first_byte(stream: &mut UnixStream, first: u8) -> io::Result<DbusMessage> {
    let mut fixed = [0u8; 16];
    fixed[0] = first;
    stream.read_exact(&mut fixed[1..])?;
    let little_endian = match fixed[0] {
        b'l' => true,
        b'B' => false,
        _ => return Err(io::Error::new(ErrorKind::InvalidData, "invalid D-Bus endianness")),
    };
    let msg_type = fixed[1];
    let body_len = read_u32_slice(&fixed[4..8], little_endian) as usize;
    let serial = read_u32_slice(&fixed[8..12], little_endian);
    let fields_len = read_u32_slice(&fixed[12..16], little_endian) as usize;

    if body_len > MAX_DBUS_BODY || fields_len > 65536 {
        return Err(io::Error::new(ErrorKind::InvalidData, "D-Bus frame too large"));
    }

    let pad = (8 - ((16 + fields_len) % 8)) % 8;
    let mut fields_and_pad = vec![0u8; fields_len + pad];
    stream.read_exact(&mut fields_and_pad)?;
    let mut body = vec![0u8; body_len];
    if body_len > 0 {
        stream.read_exact(&mut body)?;
    }

    let mut path = None;
    let mut interface = None;
    let mut member = None;
    let mut sender = None;
    let mut error_name = None;
    let mut reply_serial = None;

    let mut reader = DbusReader::new(&fields_and_pad[..fields_len], little_endian);
    while !reader.is_empty() {
        reader.align(8)?;
        if reader.is_empty() {
            break;
        }
        let code = reader.read_u8()?;
        let val_sig = reader.read_signature()?;
        match (code, val_sig.as_str()) {
            (FIELD_PATH, "o") => path = Some(reader.read_string()?),
            (FIELD_INTERFACE, "s") => interface = Some(reader.read_string()?),
            (FIELD_MEMBER, "s") => member = Some(reader.read_string()?),
            (FIELD_ERROR_NAME, "s") => error_name = Some(reader.read_string()?),
            (FIELD_SENDER, "s") => sender = Some(reader.read_string()?),
            (FIELD_DESTINATION, "s") => {
                let _ = reader.read_string()?;
            }
            (FIELD_REPLY_SERIAL, "u") => reply_serial = Some(reader.read_u32()?),
            (FIELD_SIGNATURE, "g") => {
                let _ = reader.read_signature()?;
            }
            (FIELD_UNIX_FDS, "u") => {
                let _ = reader.read_u32()?;
            }
            (_, sig) => reader.skip_value(sig)?,
        }
    }

    Ok(DbusMessage {
        little_endian,
        msg_type,
        serial,
        reply_serial,
        path,
        interface,
        member,
        sender,
        error_name,
        body,
    })
}

fn read_u32_slice(bytes: &[u8], little_endian: bool) -> u32 {
    let arr: [u8; 4] = bytes.try_into().unwrap();
    if little_endian {
        u32::from_le_bytes(arr)
    } else {
        u32::from_be_bytes(arr)
    }
}

/// Cursor for decoding D-Bus wire payloads.
pub struct DbusReader<'a> {
    data: &'a [u8],
    pos: usize,
    little_endian: bool,
}

impl<'a> DbusReader<'a> {
    pub fn new(data: &'a [u8], little_endian: bool) -> Self {
        Self {
            data,
            pos: 0,
            little_endian,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.pos >= self.data.len()
    }

    pub fn align(&mut self, align: usize) -> io::Result<()> {
        let rem = self.pos % align;
        if rem != 0 {
            let skip = align - rem;
            if self.pos + skip > self.data.len() {
                return Err(io::Error::new(ErrorKind::UnexpectedEof, "D-Bus alignment EOF"));
            }
            self.pos += skip;
        }
        Ok(())
    }

    pub fn read_u8(&mut self) -> io::Result<u8> {
        if self.pos >= self.data.len() {
            return Err(io::Error::new(ErrorKind::UnexpectedEof, "D-Bus u8 EOF"));
        }
        let b = self.data[self.pos];
        self.pos += 1;
        Ok(b)
    }

    pub fn read_u32(&mut self) -> io::Result<u32> {
        self.align(4)?;
        if self.pos + 4 > self.data.len() {
            return Err(io::Error::new(ErrorKind::UnexpectedEof, "D-Bus u32 EOF"));
        }
        let v = read_u32_slice(&self.data[self.pos..self.pos + 4], self.little_endian);
        self.pos += 4;
        Ok(v)
    }

    pub fn read_i32(&mut self) -> io::Result<i32> {
        Ok(self.read_u32()? as i32)
    }

    pub fn read_u64(&mut self) -> io::Result<u64> {
        self.align(8)?;
        if self.pos + 8 > self.data.len() {
            return Err(io::Error::new(ErrorKind::UnexpectedEof, "D-Bus u64 EOF"));
        }
        let arr: [u8; 8] = self.data[self.pos..self.pos + 8].try_into().unwrap();
        self.pos += 8;
        Ok(if self.little_endian {
            u64::from_le_bytes(arr)
        } else {
            u64::from_be_bytes(arr)
        })
    }

    pub fn read_string(&mut self) -> io::Result<String> {
        let len = self.read_u32()? as usize;
        if self.pos + len + 1 > self.data.len() {
            return Err(io::Error::new(ErrorKind::UnexpectedEof, "D-Bus string EOF"));
        }
        let s = std::str::from_utf8(&self.data[self.pos..self.pos + len])
            .map_err(|_| io::Error::new(ErrorKind::InvalidData, "invalid UTF-8 in D-Bus string"))?
            .to_string();
        self.pos += len + 1;
        Ok(s)
    }

    pub fn read_signature(&mut self) -> io::Result<String> {
        let len = self.read_u8()? as usize;
        if self.pos + len + 1 > self.data.len() {
            return Err(io::Error::new(ErrorKind::UnexpectedEof, "D-Bus signature EOF"));
        }
        let s = std::str::from_utf8(&self.data[self.pos..self.pos + len])
            .map_err(|_| io::Error::new(ErrorKind::InvalidData, "invalid D-Bus signature"))?
            .to_string();
        self.pos += len + 1;
        Ok(s)
    }

    pub fn skip_value(&mut self, sig: &str) -> io::Result<()> {
        match sig {
            "y" => {
                let _ = self.read_u8()?;
            }
            "b" | "u" | "i" | "h" => {
                let _ = self.read_u32()?;
            }
            "n" | "q" => {
                self.align(2)?;
                if self.pos + 2 > self.data.len() {
                    return Err(io::Error::new(ErrorKind::UnexpectedEof, "D-Bus u16 EOF"));
                }
                self.pos += 2;
            }
            "x" | "t" | "d" => {
                let _ = self.read_u64()?;
            }
            "s" | "o" => {
                let _ = self.read_string()?;
            }
            "g" => {
                let _ = self.read_signature()?;
            }
            "v" => {
                let inner = self.read_signature()?;
                self.skip_value(&inner)?;
            }
            other if other.starts_with('a') => {
                let arr_len = self.read_u32()? as usize;
                let elem_align = match other.as_bytes().get(1).copied() {
                    Some(b'(' | b'{' | b'x' | b't' | b'd') => 8,
                    Some(b'u' | b'i' | b'b' | b's' | b'o' | b'a' | b'h') => 4,
                    Some(b'n' | b'q') => 2,
                    _ => 1,
                };
                self.align(elem_align)?;
                if self.pos + arr_len > self.data.len() {
                    return Err(io::Error::new(ErrorKind::UnexpectedEof, "D-Bus array EOF"));
                }
                self.pos += arr_len;
            }
            _ => {
                return Err(io::Error::new(
                    ErrorKind::Unsupported,
                    format!("unsupported D-Bus variant signature: {sig}"),
                ));
            }
        }
        Ok(())
    }
}

/// Extracts integer (`u`/`i`/`t`/`x`) entries from a D-Bus `a{sv}` dictionary reply (such as
/// `org.kde.KWin.ScreenShot2`'s `width`, `height`, `stride`, `format`).
pub fn parse_u32_dict(body: &[u8], little_endian: bool) -> io::Result<HashMap<String, u32>> {
    let mut r = DbusReader::new(body, little_endian);
    let dict_len = r.read_u32()? as usize;
    r.align(8)?;
    let end = r.pos.saturating_add(dict_len).min(body.len());
    let mut out = HashMap::new();
    while r.pos < end {
        r.align(8)?;
        if r.pos >= end {
            break;
        }
        let key = r.read_string()?;
        let sig = r.read_signature()?;
        match sig.as_str() {
            "u" => {
                out.insert(key, r.read_u32()?);
            }
            "i" => {
                let v = r.read_i32()?;
                if v >= 0 {
                    out.insert(key, v as u32);
                }
            }
            "t" => {
                let v = r.read_u64()?;
                if let Ok(v32) = u32::try_from(v) {
                    out.insert(key, v32);
                }
            }
            other => {
                r.skip_value(other)?;
            }
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn qimage_rgba_and_bgra_formats_decode_with_exact_channel_order() {
        // Pure red pixel (R=255, G=0, B=0, A=255) in Format_RGBA8888 (17) vs Format_ARGB32 (5).
        // With padding stride = 8 bytes for 1x1 image.
        let rgba_raw = [255u8, 0, 0, 255, 0, 0, 0, 0];
        let bgra_raw = [0u8, 0, 255, 255, 0, 0, 0, 0];

        let from_rgba = decode_qimage_to_rgba(&rgba_raw, 1, 1, 8, QIMAGE_FORMAT_RGBA8888).unwrap();
        let from_bgra = decode_qimage_to_rgba(&bgra_raw, 1, 1, 8, QIMAGE_FORMAT_ARGB32).unwrap();
        assert_eq!(from_rgba, vec![255, 0, 0, 255], "Format 17 must keep RGBA order");
        assert_eq!(from_bgra, vec![255, 0, 0, 255], "Format 5 must swap BGRA to RGBA");

        // Format_RGB32 (4) forces alpha = 255 even when input X byte is 0.
        let rgb32_raw = [10u8, 20, 30, 0];
        let from_rgb32 = decode_qimage_to_rgba(&rgb32_raw, 1, 1, 4, QIMAGE_FORMAT_RGB32).unwrap();
        assert_eq!(from_rgb32, vec![30, 20, 10, 255]);

        // Format_RGBX8888 (16) forces alpha = 255.
        let rgbx_raw = [30u8, 20, 10, 0];
        let from_rgbx = decode_qimage_to_rgba(&rgbx_raw, 1, 1, 4, QIMAGE_FORMAT_RGBX8888).unwrap();
        assert_eq!(from_rgbx, vec![30, 20, 10, 255]);

        // Format_RGBA8888_Premultiplied (18) unpremultiplies.
        let premul = [128u8, 0, 0, 128];
        let from_premul =
            decode_qimage_to_rgba(&premul, 1, 1, 4, QIMAGE_FORMAT_RGBA8888_PREMULTIPLIED).unwrap();
        assert_eq!(from_premul, vec![255, 0, 0, 128]);
    }

    #[test]
    fn write_png_atomic_produces_valid_png_and_cleans_up_temp_files() {
        let dir = tempdir().unwrap();
        let out = dir.path().join("grab.png");
        let rgba = [
            255u8, 0, 0, 255, // red
            0, 255, 0, 255,   // green
            0, 0, 255, 255,   // blue
            255, 255, 0, 255, // yellow
        ];
        write_png_atomic(&out, 2, 2, &rgba).unwrap();
        assert!(out.exists());

        // Verify no leftover temp file.
        let entries: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(entries, vec!["grab.png".to_string()]);

        // Decode back and verify exact pixels.
        let decoder = png::Decoder::new(File::open(&out).unwrap());
        let mut reader = decoder.read_info().unwrap();
        let mut buf = vec![0u8; reader.output_buffer_size()];
        let info = reader.next_frame(&mut buf).unwrap();
        assert_eq!((info.width, info.height), (2, 2));
        assert_eq!(&buf[..info.buffer_size()], &rgba);
    }

    #[test]
    fn dbus_message_roundtrip_and_dict_decode() {
        // Encode an a{sv} dict with width=1024, height=768, format=17.
        let mut entries = Vec::new();
        for (k, v) in [("width", 1024u32), ("height", 768u32), ("format", 17u32)] {
            align_to(&mut entries, 8);
            marshal_string(&mut entries, k);
            marshal_signature(&mut entries, "u");
            marshal_u32(&mut entries, v);
        }
        let mut body = Vec::new();
        marshal_u32(&mut body, entries.len() as u32);
        align_to(&mut body, 8);
        body.extend_from_slice(&entries);

        let dict = parse_u32_dict(&body, true).unwrap();
        assert_eq!(dict.get("width"), Some(&1024));
        assert_eq!(dict.get("height"), Some(&768));
        assert_eq!(dict.get("format"), Some(&17));
    }
}
