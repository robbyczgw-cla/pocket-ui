//! `pocket-kwin`: KWin Sway-IPC bridge serving pocket-ui's shared `$SWAYSOCK` contract.
//!
//! Supports dual backends behind `KwinBackend`:
//! - `wayland`: Authorized Plasma Wayland protocols (`org_kde_plasma_window_management`,
//!   `kde_output_device_v2`, `kde_output_management_v2`, `org_kde_kwin_dpms`).
//! - `script`: Unprivileged KDE Plasma 6 Desktop fallback (Session D-Bus KWin 6 JS script +
//!   `kscreen-doctor` + `org.kde.KWin.ScreenShot2`).
//! - `fake`: Deterministic in-memory backend for host contract tests (`--backend fake`).

mod backend;
mod dbus_shot;
mod fake;
mod kwin_script;
mod wayland;

use std::io::{self, ErrorKind};
use std::os::fd::{AsRawFd, RawFd};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};

use pocket_ui::sway_ipc_server::{
    listen_atomic, push_output_event_conns, serve_conn, ConnState, IpcConn,
};

use backend::{BridgeState, KwinBackend};
use fake::FakeBackend;
use kwin_script::KwinScriptBackend;
use wayland::WaylandBackend;

static STOP: AtomicBool = AtomicBool::new(false);
static SIG_PIPE_WR: AtomicI32 = AtomicI32::new(-1);

extern "C" fn handle_stop_signal(_sig: libc::c_int) {
    STOP.store(true, Ordering::SeqCst);
    let fd = SIG_PIPE_WR.load(Ordering::Relaxed);
    if fd >= 0 {
        let byte = [1u8];
        // SAFETY: `write` on a non-blocking self-pipe fd is async-signal-safe.
        let _ = unsafe { libc::write(fd, byte.as_ptr().cast(), 1) };
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BackendChoice {
    Auto,
    Wayland,
    Script,
    Fake,
}

struct CliArgs {
    socket: PathBuf,
    backend: BackendChoice,
    fake_ctl: Option<PathBuf>,
}

fn parse_args() -> Result<Option<CliArgs>, String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "--version") {
        println!("pocket-kwin {}", pocket_ui::update::app_version());
        return Ok(None);
    }
    if args.iter().any(|a| a == "-h" || a == "--help") {
        println!(
            "Usage: pocket-kwin [--socket PATH] [--backend auto|wayland|script|fake] [--fake-ctl PATH] [--version]"
        );
        return Ok(None);
    }

    let mut socket: Option<PathBuf> = None;
    let mut backend = BackendChoice::Auto;
    let mut fake_ctl: Option<PathBuf> = std::env::var("POCKET_KWIN_FAKE_CTL")
        .ok()
        .filter(|s| !s.is_empty())
        .map(PathBuf::from);

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--socket" => {
                i += 1;
                let val = args.get(i).ok_or("--socket requires a path")?;
                socket = Some(PathBuf::from(val));
            }
            "--backend" => {
                i += 1;
                let val = args.get(i).ok_or("--backend requires auto|wayland|script|fake")?;
                backend = match val.as_str() {
                    "auto" => BackendChoice::Auto,
                    "wayland" => BackendChoice::Wayland,
                    "script" => BackendChoice::Script,
                    "fake" => BackendChoice::Fake,
                    other => return Err(format!("unknown --backend '{other}'")),
                };
            }
            "--fake-ctl" => {
                i += 1;
                let val = args.get(i).ok_or("--fake-ctl requires a path")?;
                fake_ctl = Some(PathBuf::from(val));
            }
            other => return Err(format!("unknown argument '{other}'")),
        }
        i += 1;
    }

    let socket = socket
        .or_else(|| {
            std::env::var("SWAYSOCK")
                .ok()
                .filter(|s| !s.is_empty())
                .map(PathBuf::from)
        })
        .or_else(|| {
            std::env::var("XDG_RUNTIME_DIR")
                .ok()
                .filter(|s| !s.is_empty())
                .map(|d| PathBuf::from(d).join("pocket-kwin.sock"))
        })
        .ok_or("no --socket, SWAYSOCK, or XDG_RUNTIME_DIR set")?;

    Ok(Some(CliArgs {
        socket,
        backend,
        fake_ctl,
    }))
}

fn install_signals() -> io::Result<RawFd> {
    let mut fds = [0 as libc::c_int; 2];
    if unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC | libc::O_NONBLOCK) } != 0 {
        return Err(io::Error::last_os_error());
    }
    SIG_PIPE_WR.store(fds[1], Ordering::SeqCst);
    unsafe {
        libc::signal(libc::SIGPIPE, libc::SIG_IGN);
        libc::signal(libc::SIGTERM, handle_stop_signal as *const () as libc::sighandler_t);
        libc::signal(libc::SIGINT, handle_stop_signal as *const () as libc::sighandler_t);
    }
    Ok(fds[0])
}

fn run_loop<B: KwinBackend>(socket_path: &Path, backend: B, sig_fd: RawFd) -> io::Result<()> {
    let listener = listen_atomic(socket_path)?;
    let mut bridge = BridgeState::new(backend);
    let mut conns: Vec<IpcConn> = Vec::new();
    let mut fatal_err: Option<io::Error> = None;

    while !STOP.load(Ordering::SeqCst) {
        let mut pfds = Vec::with_capacity(3 + conns.len());
        pfds.push(libc::pollfd {
            fd: listener.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        });
        pfds.push(libc::pollfd {
            fd: sig_fd,
            events: libc::POLLIN,
            revents: 0,
        });
        let backend_idx = if let Some(bfd) = bridge.event_fd() {
            let idx = pfds.len();
            pfds.push(libc::pollfd {
                fd: bfd,
                events: libc::POLLIN,
                revents: 0,
            });
            Some(idx)
        } else {
            None
        };
        let conn_start = pfds.len();
        for c in &conns {
            pfds.push(libc::pollfd {
                fd: c.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            });
        }

        let rc = unsafe { libc::poll(pfds.as_mut_ptr(), pfds.len() as libc::nfds_t, 250) };
        if rc < 0 {
            let err = io::Error::last_os_error();
            if err.kind() == ErrorKind::Interrupted {
                continue;
            }
            fatal_err = Some(err);
            break;
        }
        if STOP.load(Ordering::SeqCst) {
            break;
        }

        // Accept all pending IPC clients.
        if (pfds[0].revents & libc::POLLIN) != 0 {
            loop {
                match listener.accept() {
                    Ok((stream, _)) => conns.push(IpcConn::new(stream)),
                    Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                    Err(e) => {
                        fatal_err = Some(e);
                        break;
                    }
                }
            }
            if fatal_err.is_some() {
                break;
            }
        }

        // Poll backend events (and push EVENT_OUTPUT to subscribers when outputs change).
        let backend_ready = backend_idx.is_none_or(|idx| pfds[idx].revents != 0);
        if backend_ready || rc == 0 {
            match bridge.poll_backend() {
                Ok(true) => push_output_event_conns(&mut conns),
                Ok(false) => {}
                Err(e) => {
                    fatal_err = Some(e);
                    break;
                }
            }
        }

        // Serve readable / closing IPC clients.
        let mut idx = 0;
        let mut pfd_pos = conn_start;
        while idx < conns.len() {
            let revents = pfds.get(pfd_pos).map_or(0, |p| p.revents);
            pfd_pos += 1;
            if revents != 0 {
                match serve_conn(&mut bridge, &mut conns[idx]) {
                    ConnState::Closed => {
                        conns.remove(idx);
                        continue;
                    }
                    ConnState::Open | ConnState::SubscribedOutput => {}
                }
            }
            idx += 1;
        }
    }

    bridge.shutdown();
    drop(listener);
    let _ = std::fs::remove_file(socket_path);

    if let Some(err) = fatal_err {
        Err(err)
    } else {
        Ok(())
    }
}

fn main() {
    let cli = match parse_args() {
        Ok(Some(c)) => c,
        Ok(None) => return,
        Err(msg) => {
            eprintln!("pocket-kwin: {msg}");
            std::process::exit(2);
        }
    };

    let sig_fd = match install_signals() {
        Ok(fd) => fd,
        Err(e) => {
            eprintln!("pocket-kwin: signal setup failed: {e}");
            std::process::exit(1);
        }
    };

    let result = match cli.backend {
        BackendChoice::Fake => match FakeBackend::new(cli.fake_ctl) {
            Ok(b) => run_loop(&cli.socket, b, sig_fd),
            Err(e) => Err(e),
        },
        BackendChoice::Wayland => match WaylandBackend::connect() {
            Ok(b) => run_loop(&cli.socket, b, sig_fd),
            Err(e) => Err(e),
        },
        BackendChoice::Script => match KwinScriptBackend::connect() {
            Ok(b) => run_loop(&cli.socket, b, sig_fd),
            Err(e) => Err(e),
        },
        BackendChoice::Auto => match WaylandBackend::connect() {
            Ok(b) => {
                eprintln!("pocket-kwin: using plasma wayland backend");
                run_loop(&cli.socket, b, sig_fd)
            }
            Err(wl_err) => {
                eprintln!(
                    "pocket-kwin: plasma wayland backend unavailable ({wl_err}), falling back to KWin 6 script backend"
                );
                match KwinScriptBackend::connect() {
                    Ok(b) => run_loop(&cli.socket, b, sig_fd),
                    Err(js_err) => Err(io::Error::other(format!(
                        "both backends failed (wayland: {wl_err}; script: {js_err})"
                    ))),
                }
            }
        },
    };

    if let Err(e) = result {
        eprintln!("pocket-kwin: {e}");
        std::process::exit(1);
    }
}
