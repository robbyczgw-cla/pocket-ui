//! pocket-fb on the host, with a plain file as the framebuffer: two windows and the pause menu's focus changes, spoken
//! over real sockets (docs/TRIMUI-BRICK.md). `cargo test --features brick --test brick_fb`.
#![cfg(all(feature = "brick", target_os = "linux"))]

#[path = "common/executable.rs"]
mod fixture_executable;
#[path = "brick_fb/dmabuf.rs"]
mod dmabuf;

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use pocket_ui::control::ipc;

const W: u32 = 64;
const H: u32 = 48;

struct Bridge {
    child: Child,
    dir: tempfile::TempDir,
}

impl Bridge {
    fn start(bits: u32) -> Bridge {
        Bridge::start_env(bits, &[])
    }

    fn start_env(bits: u32, env: &[(&str, &str)]) -> Bridge {
        Bridge::start_mode((W, H), bits, env)
    }

    fn start_mode((w, h): (u32, u32), bits: u32, env: &[(&str, &str)]) -> Bridge {
        let dir = tempfile::tempdir().unwrap();
        let bytes = if bits == 16 { 2 } else { 4 };
        let original = vec![0x5au8; (w * h) as usize * bytes];
        std::fs::write(dir.path().join("fb"), &original).unwrap();
        let child = Command::new(env!("CARGO_BIN_EXE_pocket-fb"))
            .args(["--wayland", dir.path().join("w").to_str().unwrap(), "--ipc", dir.path().join("i").to_str().unwrap()])
            .args(["--fb", dir.path().join("fb").to_str().unwrap(), "--mode", &format!("{w}x{h}x{bits}")])
            .envs(env.iter().copied())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let bridge = Bridge { child, dir };
        wait_for("the sockets", || bridge.path("w").exists() && bridge.path("i").exists());
        bridge
    }

    fn path(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    fn fb(&self) -> Vec<u8> {
        std::fs::read(self.path("fb")).unwrap()
    }

    fn pixel(&self) -> [u8; 4] {
        self.fb()[..4].try_into().unwrap()
    }

    fn sway(&self, kind: u32, payload: &str) -> String {
        String::from_utf8(ipc::request_at(&self.path("i"), kind, payload, Duration::from_secs(5)).unwrap()).unwrap()
    }

    fn command_ok(&self, line: &str) -> bool {
        ipc::all_succeeded(self.sway(ipc::RUN_COMMAND, line).as_bytes())
    }

    fn stop(&mut self) {
        // SAFETY: a signal to our own child.
        unsafe { libc::kill(self.child.id() as i32, libc::SIGTERM) };
        self.child.wait().unwrap();
    }
}

impl Drop for Bridge {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn wait_for(what: &str, mut ok: impl FnMut() -> bool) {
    let start = Instant::now();
    while !ok() {
        assert!(start.elapsed() < Duration::from_secs(10), "no {what} after 10 s");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn bridge_start_log_distinguishes_framebuffer_setup_from_socket_failure() {
    let dir = tempfile::tempdir().unwrap();
    let fb = dir.path().join("fb");
    let wayland = dir.path().join("wayland");
    let ipc = dir.path().join("ipc");
    std::fs::write(&fb, vec![0; (W * H * 4) as usize]).unwrap();
    std::fs::create_dir(&ipc).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_pocket-fb"))
        .args(["--fb", fb.to_str().unwrap(), "--mode", "64x48x32", "--take"])
        .args(["--wayland", wayland.to_str().unwrap(), "--ipc", ipc.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(!output.status.success());
    let log = String::from_utf8(output.stderr).unwrap();
    let mapped = log.find("framebuffer snapshot ready").expect(&log);
    let binding = log.find("binding Wayland socket").expect(&log);
    let ipc_binding = log.find("binding IPC socket").expect(&log);
    assert!(mapped < binding && binding < ipc_binding, "{log}");
    assert!(log.contains(&format!("pocket-fb: {}:", ipc.display())), "{log}");
}

#[test]
fn rk3326_draws_with_a_driver_whose_mapping_and_display_ioctls_would_block() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("fb.c");
    let driver = dir.path().join("fb.so");
    let blocked_called = dir.path().join("blocked-called");
    std::fs::write(&source, br#"
#define _LARGEFILE64_SOURCE
#include <dlfcn.h>
#include <linux/fb.h>
#include <stdarg.h>
#include <stdio.h>
#include <stdlib.h>
#include <sys/mman.h>
#include <unistd.h>

static int framebuffer = -2;
static void block_in_driver(void) {
    FILE *called = fopen(getenv("TEST_FB_BLOCKED_CALLED"), "w");
    fclose(called);
    sleep(60);
}

void *mmap(void *addr, size_t len, int prot, int flags, int fd, off_t offset) {
    if (fd == framebuffer) {
        block_in_driver();
    }
    void *(*real_mmap)(void *, size_t, int, int, int, off_t) = dlsym(RTLD_NEXT, "mmap");
    return real_mmap(addr, len, prot, flags, fd, offset);
}

void *mmap64(void *addr, size_t len, int prot, int flags, int fd, off64_t offset) {
    return mmap(addr, len, prot, flags, fd, offset);
}

int ioctl(int fd, unsigned long request, ...) {
    va_list arg;
    va_start(arg, request);
    if (request == FBIOGET_VSCREENINFO) {
        framebuffer = fd;
        struct fb_var_screeninfo *v = va_arg(arg, struct fb_var_screeninfo *);
        *v = (struct fb_var_screeninfo) {
            .xres = 64, .yres = 48, .xres_virtual = 64, .yres_virtual = 49, .yoffset = 1, .bits_per_pixel = 32,
            .red = {16, 8, 0}, .green = {8, 8, 0}, .blue = {0, 8, 0}
        };
    } else if (request == FBIOGET_FSCREENINFO) {
        struct fb_fix_screeninfo *f = va_arg(arg, struct fb_fix_screeninfo *);
        *f = (struct fb_fix_screeninfo) {.smem_len = 64 * 49 * 4, .line_length = 64 * 4};
    } else if (fd == framebuffer) {
        block_in_driver();
    } else {
        int (*real_ioctl)(int, unsigned long, ...) = dlsym(RTLD_NEXT, "ioctl");
        void *argument = va_arg(arg, void *);
        va_end(arg);
        return real_ioctl(fd, request, argument);
    }
    va_end(arg);
    return 0;
}
"#).unwrap();
    assert!(Command::new("cc").args(["-shared", "-fPIC", "-o"]).arg(&driver).arg(&source).arg("-ldl").status().unwrap().success());
    let fb = dir.path().join("fb");
    std::fs::write(&fb, vec![0; (W * (H + 1) * 4) as usize]).unwrap();
    let child = Command::new(env!("CARGO_BIN_EXE_pocket-fb"))
        .args(["--fb", fb.to_str().unwrap(), "--take"])
        .args(["--wayland", dir.path().join("w").to_str().unwrap(), "--ipc", dir.path().join("i").to_str().unwrap()])
        .env("LD_PRELOAD", &driver)
        .env("TEST_FB_BLOCKED_CALLED", &blocked_called)
        .env("POCKET_FB_POSITIONED_WRITE", "1")
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut bridge = Bridge { child, dir };
    wait_for("the sockets", || bridge.path("w").exists() && bridge.path("i").exists());
    assert!(bridge.command_ok("output * power off"));
    assert!(bridge.command_ok("output * power on"));
    let mut ui = Client::connect(&bridge.path("w"), "pocket-ui");
    ui.show(0, RED);
    let offset = (W * 4) as usize;
    wait_for("the frame at the reported pan offset", || bridge.fb()[offset..offset + 4] == [0, 0, 0xff, 0]);
    assert_eq!(&bridge.fb()[..offset], vec![0; offset]);
    bridge.stop();
    assert!(!blocked_called.exists());
}

/// Exercise the real EGL swap, DRM poll and IPC loop with a software-rendered window.
#[test]
fn kms_sleep_wake_and_shutdown_with_an_unconfirmed_flip() {
    let dir = tempfile::tempdir().unwrap();
    let fb = dir.path().join("fb");
    let card = dir.path().join("card");
    let events = dir.path().join("events");
    let stall = dir.path().join("stall");
    let driver = dir.path().join("display.so");
    let ioctls = dir.path().join("ioctls.so");
    for (out, flags) in [(&driver, "-lEGL"), (&ioctls, "-DFB_ONLY")] {
        assert!(Command::new("cc").args(["-shared", "-fPIC", "tests/fixtures/kms_sleep.c", flags, "-ldl", "-o"])
            .arg(out).status().unwrap().success());
    }
    std::fs::write(&fb, vec![0; (W * H * 4) as usize]).unwrap();
    assert!(Command::new("mkfifo").arg(&card).status().unwrap().success());
    let child = Command::new(env!("CARGO_BIN_EXE_pocket-fb"))
        .args(["--gl", "--gl-window", "gbm", "--gl-trust", "--fb"]).arg(&fb)
        .arg("--wayland").arg(dir.path().join("w")).arg("--ipc").arg(dir.path().join("i"))
        .env("EGL_PLATFORM", "surfaceless").env("LIBGL_ALWAYS_SOFTWARE", "1")
        .env("BRICK_EGL_LIB", &driver).env("BRICK_GBM_LIB", &driver).env("BRICK_DRM_LIB", &driver)
        .env("BRICK_DRM_CARD", &card).env("LD_PRELOAD", &ioctls)
        .env("TEST_SCANOUT", &events).env("TEST_STALL", &stall)
        .spawn().unwrap();
    let mut bridge = Bridge { child, dir };
    wait_for("the sockets", || bridge.path("w").exists() && bridge.path("i").exists());
    assert!(bridge.command_ok("pocket_gpu"));
    let trace = || std::fs::read_to_string(&events).unwrap();
    let mut ui = Client::connect(&bridge.path("w"), "pocket-ui");
    let cb = ui.show(0, RED);
    wait_for("the first picture", || ui.has_event(cb, 0));
    assert!(trace().ends_with("flip\n"));
    for unblank in [false, true] {
        let before = trace();
        assert!(bridge.command_ok("pocket_quiet on"));
        assert_eq!(trace(), before, "KMS already waited for the flip");
        if unblank {
            // The queued unblank draws before the final repaint. It must restore the mode itself.
            assert!(bridge.command_ok("output * power on"));
            assert_eq!(trace(), before);
        }
        assert!(bridge.command_ok("pocket_quiet off"));
        let expected = if unblank { "modeset\nflip\n" } else { "modeset\n" };
        assert_eq!(trace(), format!("{before}{expected}"));
    }

    std::fs::write(&stall, []).unwrap();
    ui.show(1, GREEN);
    wait_for("a flip without an event", || trace().ends_with("stalled\n"));
    // SAFETY: this is our own child, still waiting for its flip.
    assert_eq!(unsafe { libc::kill(bridge.child.id() as i32, libc::SIGTERM) }, 0);
    wait_for("clean shutdown", || bridge.child.try_wait().unwrap().is_some());
    assert!(bridge.child.wait().unwrap().success());
    assert!(trace().ends_with("stalled\ndestroy\n"), "no CPU repaint during shutdown: {}", trace());
    assert!(!bridge.path("w").exists() && !bridge.path("i").exists());
}

/// The display of `kms_sleep.c` as a handheld on a TV: a lit 640x480 panel and a dark TV that prefers 4K, each with its own CRTC.
/// Every modeset is recorded, and with every frame the size of the surface and the pixel in its bottom right corner.
const DOCKED: &str = r#"
#define drmModeGetResources one_resources
#define drmModeGetConnector one_connector
#define drmModeGetEncoder one_encoder
#define drmModeGetCrtc one_crtc
#define drmModeSetCrtc one_set_crtc
#define eglCreateWindowSurface small_window
#define gbm_surface_create small_surface
#define gbm_surface_lock_front_buffer lock_buffer
#include "kms_sleep.c"
#undef drmModeGetResources
#undef drmModeGetConnector
#undef drmModeGetEncoder
#undef drmModeGetCrtc
#undef drmModeSetCrtc
#undef eglCreateWindowSurface
#undef gbm_surface_create
#undef gbm_surface_lock_front_buffer

static unsigned crtcs[] = {49, 59}, connectors[] = {51, 61}, panel_encoder[] = {52, 0, 49, 1, 0}, tv_encoder[] = {62, 0, 0, 2, 0};
static struct {
    int nf; unsigned *f; int nc; unsigned *c; int no; unsigned *o;
    int ne; unsigned *e; unsigned bounds[4];
} both = {0, NULL, 2, crtcs, 2, connectors};
static struct mode panel_mode = {.h = {640}, .v = {480}, .hz = 60, .type = 8};
static struct mode tv_modes[] = {
    {.h = {3840}, .v = {2160}, .hz = 60, .type = 8}, {.h = {1920}, .v = {1080}, .hz = 60},
    {.h = {1280}, .v = {720}, .hz = 50}, {.h = {1280}, .v = {720}, .hz = 60}
};
static struct {
    unsigned id, encoder, type, index, connected, w, h, subpixel, count;
    struct mode *modes;
    int props; unsigned *keys; uint64_t *values; int n; unsigned *encoders;
} outputs[] = {
    {51, 52, 17, 1, 1, 0, 0, 0, 1, &panel_mode, 0, NULL, NULL, 1, panel_encoder},
    {61, 0, 11, 1, 1, 0, 0, 0, 4, tv_modes, 0, NULL, NULL, 1, tv_encoder}
};
static struct { unsigned id, buffer, x, y, w, h; int valid; struct mode mode; int gamma; } console;
static unsigned width, height;

void *drmModeGetResources(int fd) { return &both; }
void *drmModeGetConnector(int fd, unsigned id) { return &outputs[id == 61]; }
void *drmModeGetConnectorCurrent(int fd, unsigned id) { return &outputs[id == 61]; }
void *drmModeGetEncoder(int fd, unsigned id) { return id == 62 ? tv_encoder : panel_encoder; }
void *drmModeGetCrtc(int fd, unsigned id) {
    console.id = id;
    console.buffer = id == 49 ? 7 : 0;
    console.valid = id == 49;
    console.mode = panel_mode;
    return &console;
}
int drmModeSetCrtc(int fd, unsigned id, unsigned fb, unsigned x, unsigned y, unsigned *on, int count, struct mode *m) {
    char line[80];
    if (m) snprintf(line, sizeof line, "crtc %u on %u%s %ux%u@%u", id, *on, fb == 7 ? " console" : "", m->h[0], m->v[0], m->hz);
    else snprintf(line, sizeof line, "crtc %u off", id);
    record(line);
    return 0;
}
void *gbm_surface_create(void *device, unsigned w, unsigned h, unsigned fmt, unsigned flags) {
    width = w;
    height = h;
    return buffers;
}
EGLSurface eglCreateWindowSurface(EGLDisplay d, EGLConfig config, EGLNativeWindowType window, const EGLint *attrs) {
    return eglCreatePbufferSurface(d, config, (EGLint[]){EGL_WIDTH, width, EGL_HEIGHT, height, EGL_NONE});
}
void *gbm_surface_lock_front_buffer(void *s) {
    void (*read_pixels)(int, int, int, int, unsigned, unsigned, void *) = (void *)eglGetProcAddress("glReadPixels");
    unsigned char p[4];
    char line[80];
    read_pixels(width - 1, 0, 1, 1, 0x1908, 0x1401, p);
    snprintf(line, sizeof line, "%ux%u corner %02x%02x%02x", width, height, p[0], p[1], p[2]);
    record(line);
    return lock_buffer(s);
}
"#;

/// The bridge on the display of `DOCKED`, with a 640x480 framebuffer.
fn docked_bridge(args: &[&str]) -> Bridge {
    let dir = tempfile::tempdir().unwrap();
    let path = |name: &str| dir.path().join(name);
    std::fs::write(path("docked.c"), DOCKED).unwrap();
    assert!(Command::new("cc").args(["-shared", "-fPIC", "-I", "tests/fixtures"]).arg(path("docked.c")).args(["-lEGL", "-ldl", "-o"])
        .arg(path("display.so")).status().unwrap().success());
    std::fs::write(path("fb"), vec![0; 640 * 480 * 4]).unwrap();
    assert!(Command::new("mkfifo").arg(path("card")).status().unwrap().success());
    let child = Command::new(env!("CARGO_BIN_EXE_pocket-fb"))
        .args(["--gl", "--gl-window", "gbm", "--gl-trust", "--sockets-first", "--mode", "640x480x32", "--fb"]).arg(path("fb"))
        .arg("--wayland").arg(path("w")).arg("--ipc").arg(path("i")).args(args)
        .env("EGL_PLATFORM", "surfaceless").env("LIBGL_ALWAYS_SOFTWARE", "1").env_remove("POCKETUI_TV_OUTPUT")
        .env("BRICK_EGL_LIB", path("display.so")).env("BRICK_GBM_LIB", path("display.so")).env("BRICK_DRM_LIB", path("display.so"))
        .env("BRICK_DRM_CARD", path("card")).env("TEST_SCANOUT", path("events")).env("TEST_STALL", path("stall"))
        .spawn().unwrap();
    let bridge = Bridge { child, dir };
    wait_for("the sockets", || bridge.path("w").exists() && bridge.path("i").exists());
    assert!(bridge.command_ok("pocket_gpu"), "the display opened");
    bridge
}

/// The screen's name and size in every IPC answer that has them.
fn screen_named(bridge: &Bridge) -> (String, (u32, u32)) {
    let json = |kind| serde_json::from_str::<serde_json::Value>(&bridge.sway(kind, "")).unwrap();
    let (outputs, workspaces, tree) = (json(ipc::GET_OUTPUTS), json(1), json(ipc::GET_TREE));
    let output = &outputs[0];
    let name = output["name"].as_str().unwrap().to_string();
    assert_eq!(workspaces[0]["output"], name.as_str());
    let in_tree: Vec<&str> = tree["nodes"].as_array().unwrap().iter().filter_map(|n| n["name"].as_str()).collect();
    assert_eq!(in_tree, [name.as_str()], "with a window on it: {tree}");
    let size = |v: &serde_json::Value| (v["width"].as_u64().unwrap() as u32, v["height"].as_u64().unwrap() as u32);
    assert_eq!(size(&output["rect"]), size(&output["current_mode"]));
    (name, size(&output["rect"]))
}

#[test]
fn a_tv_shows_720p_to_its_last_corner_beside_a_640x480_framebuffer() {
    let mut bridge = docked_bridge(&["--output", "tv"]);
    let trace = |b: &Bridge| std::fs::read_to_string(b.path("events")).unwrap_or_default();
    let mut ui = Client::connect_pool(&bridge.path("w"), "pocket-ui", 1280 * 720 * 4);
    let (w, h) = ui.configured();
    assert_eq!((w, h), (1280, 720), "the window's size");
    ui.show_size(w, h, RED);
    wait_for("the UI in the corner", || trace(&bridge).contains("1280x720 corner ff0000"));
    let modesets = |b: &Bridge| trace(b).lines().filter(|l| l.starts_with("crtc")).map(String::from).collect::<Vec<_>>();
    assert_eq!(modesets(&bridge), ["crtc 59 on 61 1280x720@60", "crtc 49 off"]);

    let (name, size) = screen_named(&bridge);
    assert_eq!((name.as_str(), size), ("HDMI-A-1", (1280, 720)));
    assert!(pocket_ui::display_out::is_external(&name));

    // A game's small picture, drawn by the renderer over the whole screen.
    let mut game = Client::connect(&bridge.path("w"), "pocket-core");
    assert!(bridge.command_ok(&picture_command(&[("scaling", "fullscreen"), ("sharpness", "sharp"), ("effect", "none")])));
    game.show_size(4, 2, GREEN);
    wait_for("the game in the corner", || trace(&bridge).contains("1280x720 corner 00ff00"));

    bridge.stop();
    assert_eq!(modesets(&bridge)[2..], ["crtc 59 off", "crtc 49 on 51 console 640x480@60"], "the panel comes back");
}

#[test]
fn the_panel_has_its_own_name_only_when_it_is_asked_for() {
    for (args, name) in [(&[][..], "FB-0"), (&["--output", "panel"][..], "DPI-1")] {
        let mut bridge = docked_bridge(args);
        let mut ui = Client::connect_pool(&bridge.path("w"), "pocket-ui", 640 * 480 * 4);
        assert_eq!(ui.configured(), (640, 480));
        let cb = ui.show_size(640, 480, RED);
        wait_for("the first picture", || ui.has_event(cb, 0));
        assert_eq!(screen_named(&bridge), (name.to_string(), (640, 480)));
        bridge.stop();
        let trace = std::fs::read_to_string(bridge.path("events")).unwrap();
        let modesets: Vec<&str> = trace.lines().filter(|l| l.starts_with("crtc")).collect();
        assert_eq!(modesets, ["crtc 49 on 51 640x480@60", "crtc 49 on 51 console 640x480@60"], "{args:?}: the TV is left alone");
    }
}

/// A Wayland client written out by hand: enough to show one solid colour.
struct Client {
    s: UnixStream,
    next: u32,
    surface: u32,
    xdg: u32,
    top: u32,
    pool: u32,
    /// The window's memory, through a mapping of the pool's file.
    file: std::fs::File,
    events: Vec<u8>,
}

fn string(s: &str) -> Vec<u8> {
    let mut p = ((s.len() + 1) as u32).to_le_bytes().to_vec();
    p.extend_from_slice(s.as_bytes());
    p.push(0);
    p.resize(p.len().next_multiple_of(4), 0);
    p
}

impl Client {
    fn send(&mut self, obj: u32, op: u16, body: &[u8]) {
        let mut m = obj.to_le_bytes().to_vec();
        m.extend_from_slice(&op.to_le_bytes());
        m.extend_from_slice(&((8 + body.len()) as u16).to_le_bytes());
        m.extend_from_slice(body);
        self.s.write_all(&m).unwrap();
    }

    fn new_id(&mut self) -> u32 {
        self.next += 1;
        self.next
    }

    /// Reads what's there, then looks for an event: object and opcode.
    fn has_event(&mut self, obj: u32, op: u16) -> bool {
        self.s.set_nonblocking(true).unwrap();
        let mut buf = [0u8; 8192];
        while let Ok(n) = self.s.read(&mut buf) {
            if n == 0 {
                break;
            }
            self.events.extend_from_slice(&buf[..n]);
        }
        self.s.set_nonblocking(false).unwrap();
        let mut at = 0;
        while at + 8 <= self.events.len() {
            let id = u32::from_le_bytes(self.events[at..at + 4].try_into().unwrap());
            let opcode = u16::from_le_bytes(self.events[at + 4..at + 6].try_into().unwrap());
            let size = u16::from_le_bytes(self.events[at + 6..at + 8].try_into().unwrap()) as usize;
            if id == obj && opcode == op {
                return true;
            }
            at += size;
        }
        false
    }

    /// The size the bridge gave the window (`xdg_toplevel.configure`).
    fn configured(&self) -> (u32, u32) {
        let word = |at: usize| u32::from_le_bytes(self.events[at..at + 4].try_into().unwrap());
        let mut at = 0;
        while word(at) != self.top || word(at + 4) & 0xffff != 0 {
            at += (word(at + 4) >> 16) as usize;
        }
        (word(at + 8), word(at + 12))
    }

    fn connect(path: &Path, app_id: &str) -> Client {
        Client::connect_pool(path, app_id, W * H * 4 * 2)
    }

    /// As `connect`, with a pool of `bytes` (a picture larger than the 64 by 48 screen of the other tests).
    fn connect_pool(path: &Path, app_id: &str, bytes: u32) -> Client {
        let s = UnixStream::connect(path).unwrap();
        // SAFETY: memfd_create with a valid name; the descriptor is ours.
        let fd = unsafe { OwnedFd::from_raw_fd(libc::memfd_create(c"pool".as_ptr(), libc::MFD_CLOEXEC)) };
        let file = std::fs::File::from(fd);
        file.set_len(u64::from(bytes)).unwrap();
        let mut c = Client { s, next: 1, surface: 0, xdg: 0, top: 0, pool: 0, file, events: Vec::new() };
        let registry = c.new_id();
        c.send(1, 1, &registry.to_le_bytes());
        let bind = |c: &mut Client, name: u32, iface: &str, version: u32| {
            let id = c.new_id();
            let mut b = name.to_le_bytes().to_vec();
            b.extend_from_slice(&string(iface));
            b.extend_from_slice(&version.to_le_bytes());
            b.extend_from_slice(&id.to_le_bytes());
            c.send(registry, 0, &b);
            id
        };
        let compositor = bind(&mut c, 1, "wl_compositor", 4);
        let shm = bind(&mut c, 2, "wl_shm", 1);
        let wm = bind(&mut c, 3, "xdg_wm_base", 2);
        c.surface = c.new_id();
        c.send(compositor, 0, &c.surface.to_le_bytes());
        c.xdg = c.new_id();
        let mut b = c.xdg.to_le_bytes().to_vec();
        b.extend_from_slice(&c.surface.to_le_bytes());
        c.send(wm, 2, &b);
        c.top = c.new_id();
        c.send(c.xdg, 1, &c.top.to_le_bytes());
        c.send(c.top, 3, &string(app_id));
        c.send(c.surface, 6, &[]);
        // The pool: a request that carries a descriptor.
        c.pool = c.new_id();
        let mut body = c.pool.to_le_bytes().to_vec();
        body.extend_from_slice(&bytes.to_le_bytes());
        let mut m = shm.to_le_bytes().to_vec();
        m.extend_from_slice(&0u16.to_le_bytes());
        m.extend_from_slice(&((8 + body.len()) as u16).to_le_bytes());
        m.extend_from_slice(&body);
        send_with_fd(&c.s, &m, c.file.as_raw_fd());
        wait_for("configure", || c.has_event(c.xdg, 0));
        c
    }

    /// A picture of `w` by `h` in one colour, at the start of the pool; returns its frame callback.
    fn show_size(&mut self, w: u32, h: u32, rgb: u32) -> u32 {
        let pixels: Vec<u8> = rgb.to_le_bytes().iter().copied().cycle().take((w * h * 4) as usize).collect();
        self.show_pixels(w, h, &pixels)
    }

    /// A picture of `w` by `h` from XRGB8888 `pixels`, at the start of the pool (it must be big enough).
    fn show_pixels(&mut self, w: u32, h: u32, pixels: &[u8]) -> u32 {
        use std::os::unix::fs::FileExt;
        self.file.write_all_at(pixels, 0).unwrap();
        let buffer = self.new_id();
        let mut b = buffer.to_le_bytes().to_vec();
        for v in [0, w, h, w * 4, 1] {
            b.extend_from_slice(&v.to_le_bytes());
        }
        self.send(self.pool, 0, &b);
        let mut b = buffer.to_le_bytes().to_vec();
        b.extend_from_slice(&[0; 8]);
        self.send(self.surface, 1, &b);
        let cb = self.new_id();
        self.send(self.surface, 3, &cb.to_le_bytes());
        self.send(self.surface, 6, &[]);
        cb
    }

    /// One picture in one colour; returns its frame callback.
    fn show(&mut self, offset_page: u32, rgb: u32) -> u32 {
        self.show_saying(offset_page, rgb, &[])
    }

    /// As `show`, saying (`damage_buffer`) that only rows `rows` (start, end) changed; nothing said for none.
    fn show_saying(&mut self, offset_page: u32, rgb: u32, rows: &[(u32, u32)]) -> u32 {
        use std::os::unix::fs::FileExt;
        let offset = offset_page * W * H * 4;
        let pixels: Vec<u8> = rgb.to_le_bytes().iter().copied().cycle().take((W * H * 4) as usize).collect();
        self.file.write_all_at(&pixels, u64::from(offset)).unwrap();
        let buffer = self.new_id();
        let mut b = buffer.to_le_bytes().to_vec();
        for v in [offset, W, H, W * 4, 1] {
            b.extend_from_slice(&v.to_le_bytes());
        }
        self.send(self.pool, 0, &b);
        let mut b = buffer.to_le_bytes().to_vec();
        b.extend_from_slice(&[0; 8]);
        self.send(self.surface, 1, &b);
        for &(top, end) in rows {
            let mut b = Vec::new();
            for v in [0, top, W, end - top] {
                b.extend_from_slice(&v.to_le_bytes());
            }
            self.send(self.surface, 9, &b);
        }
        let cb = self.new_id();
        self.send(self.surface, 3, &cb.to_le_bytes());
        self.send(self.surface, 6, &[]);
        cb
    }
}

fn send_with_fd(s: &UnixStream, data: &[u8], fd: i32) {
    let mut control = [0u64; 4];
    let mut iov = libc::iovec { iov_base: data.as_ptr() as *mut _, iov_len: data.len() };
    // SAFETY: the control buffer is large enough for one descriptor, all pointers live across the call.
    unsafe {
        let mut msg: libc::msghdr = std::mem::zeroed();
        msg.msg_iov = &mut iov;
        msg.msg_iovlen = 1;
        msg.msg_control = control.as_mut_ptr().cast();
        msg.msg_controllen = libc::CMSG_SPACE(4) as _;
        let c = libc::CMSG_FIRSTHDR(&msg);
        (*c).cmsg_level = libc::SOL_SOCKET;
        (*c).cmsg_type = libc::SCM_RIGHTS;
        (*c).cmsg_len = libc::CMSG_LEN(4) as _;
        libc::CMSG_DATA(c).cast::<i32>().write_unaligned(fd);
        assert_eq!(libc::sendmsg(s.as_raw_fd(), &msg, 0), data.len() as isize);
    }
}

const RED: u32 = 0x00ff_0000;
const GREEN: u32 = 0x0000_ff00;
const BLUE: u32 = 0x0000_00ff;
const RED_ON_FB: [u8; 4] = [0, 0, 0xff, 0xff];
const GREEN_ON_FB: [u8; 4] = [0, 0xff, 0, 0xff];
const BLUE_ON_FB: [u8; 4] = [0xff, 0, 0, 0xff];

const GAMES: &str = r#"[app_id="^(?!pocket-ui$).*"]"#;
const UI: &str = r#"[app_id="pocket-ui"]"#;

/// softbuffer (pocket-ui's window) paints a frame only once the buffer it painted last time is released. pocket-fb sent that
/// release after putting the new picture on the screen, so on the Brick pocket-ui's paint (13.7 ms) and pocket-fb's upload and
/// swap (9.7 ms) ran one after the other, every frame: two or three refreshes, 25-27 fps in every animation (BRICK-60FPS.md).
/// The release must go out when the new picture comes, so the next paint runs while this picture goes to the screen.
#[test]
fn the_window_gets_its_last_buffer_back_before_the_new_picture_is_on_the_screen() {
    const SLOW: Duration = Duration::from_millis(800);
    let bridge = Bridge::start_env(32, &[("POCKET_FB_SLOW_PAINT_MS", "800")]);
    let mut c = Client::connect(&bridge.path("w"), "pocket-ui");
    // `show` makes the buffer, then the frame callback: the buffer is the id before.
    let first = c.show(0, RED);
    let first_buffer = first - 1;
    wait_for("the first picture", || c.has_event(first, 0));
    let at = Instant::now();
    let second = c.show(1, GREEN);
    wait_for("the release of the first buffer", || c.has_event(first_buffer, 0));
    let released = at.elapsed();
    let shown_yet = c.has_event(second, 0);
    wait_for("the second picture", || c.has_event(second, 0));
    let shown = at.elapsed();
    assert!(shown >= SLOW, "the screen took its {SLOW:?} ({shown:?})");
    assert!(released < SLOW / 2 && !shown_yet, "the first buffer came back after {released:?}, with the screen work of the second ({shown:?}): the client could not paint meanwhile");
    assert_eq!(bridge.pixel(), GREEN_ON_FB);
}

#[test]
fn a_native_port_keeps_the_screen_until_the_pause_menu_and_returns_after_quit() {
    let bridge = Bridge::start(32);
    let mut ui = Client::connect(&bridge.path("w"), "pocket-ui");
    ui.show(0, GREEN);
    wait_for("the shelf", || bridge.pixel() == GREEN_ON_FB);
    let pid = std::process::id();
    assert!(bridge.command_ok(&format!("pocket_port begin {pid}")));
    let tree: serde_json::Value = serde_json::from_str(&bridge.sway(ipc::GET_TREE, "")).unwrap();
    assert!(tree.to_string().contains("pocket-native-port"), "native ports must be visible to focus and Quit");
    std::fs::write(bridge.path("fb"), vec![0x42; (W * H * 4) as usize]).unwrap();
    ui.show(1, BLUE);
    assert!(bridge.command_ok(&format!("{GAMES} focus")));
    assert_eq!(bridge.pixel(), [0x42; 4], "background UI updates must not overwrite the port");
    assert!(bridge.command_ok(&format!("{UI} focus")));
    wait_for("the pause menu over the native port", || bridge.pixel() == BLUE_ON_FB);
    assert!(bridge.command_ok(&format!("{GAMES} focus")));
    std::fs::write(bridge.path("fb"), vec![0x43; (W * H * 4) as usize]).unwrap();
    // A stale launch cannot unregister the current port.
    assert!(!bridge.command_ok(&format!("pocket_port end {}", pid + 1)));
    assert!(bridge.command_ok(&format!("pocket_port end {pid}")));
    wait_for("the shelf after Quit", || bridge.pixel() == BLUE_ON_FB);
}

#[test]
fn the_pause_menu_goes_over_the_game_and_back() {
    let bridge = Bridge::start(32);
    let mut game = Client::connect(&bridge.path("w"), "pocket-core");
    let cb = game.show(0, RED);
    wait_for("the game on the screen", || bridge.pixel() == RED_ON_FB);
    wait_for("the game's frame callback", || game.has_event(cb, 0));

    // A new window takes the screen, as `for_window ... focus` has it under sway.
    let mut ui = Client::connect(&bridge.path("w"), "pocket-ui");
    let cb_ui = ui.show(0, GREEN);
    wait_for("the UI on the screen", || bridge.pixel() == GREEN_ON_FB);
    wait_for("the UI's frame callback", || ui.has_event(cb_ui, 0));

    // A picture from the window behind stays behind, and its callback waits.
    let cb_hidden = game.show(1, BLUE);
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(bridge.pixel(), GREEN_ON_FB);
    assert!(!game.has_event(cb_hidden, 0), "a window out of sight gets no frame callback");

    // `control::show_game`, word for word, and its newest picture comes back with it.
    assert!(bridge.command_ok(&format!(r#"{UI} fullscreen disable; {GAMES} focus; {GAMES} fullscreen enable"#)));
    wait_for("the game back", || bridge.pixel() == BLUE_ON_FB);
    wait_for("the callback it waited for", || game.has_event(cb_hidden, 0));

    // `control::focused_window` reads the game's id out of the tree, the con id it later uses.
    let tree: serde_json::Value = serde_json::from_str(&bridge.sway(ipc::GET_TREE, "")).unwrap();
    let windows = &tree["nodes"][0]["nodes"][0]["nodes"];
    let focused = windows.as_array().unwrap().iter().find(|w| w["focused"] == true).unwrap();
    assert_eq!(focused["app_id"], "pocket-core");
    assert_eq!(focused["type"], "con");
    let con = focused["id"].as_i64().unwrap();

    // `control::show_ui_over`, then `show_window` back by that id.
    assert!(bridge.command_ok(&format!(r#"[con_id={con}] fullscreen disable; {UI} focus; {UI} fullscreen enable"#)));
    wait_for("the UI over the game", || bridge.pixel() == GREEN_ON_FB);
    assert!(bridge.command_ok(&format!(r#"{UI} fullscreen disable; [con_id={con}] focus; [con_id={con}] fullscreen enable"#)));
    wait_for("the game by its id", || bridge.pixel() == BLUE_ON_FB);

    // `control::close_window`: the toplevel hears `close`.
    assert!(bridge.command_ok(&format!("[con_id={con}] focus; [con_id={con}] kill")));
    wait_for("the close request", || game.has_event(game.top, 1));
    assert!(!bridge.command_ok("[con_id=999] focus"), "no such window");
}

#[test]
fn the_screen_falls_back_when_the_window_on_it_goes() {
    let bridge = Bridge::start(32);
    let mut ui = Client::connect(&bridge.path("w"), "pocket-ui");
    ui.show(0, GREEN);
    wait_for("the UI", || bridge.pixel() == GREEN_ON_FB);
    let mut game = Client::connect(&bridge.path("w"), "pocket-core");
    game.show(0, RED);
    wait_for("the game", || bridge.pixel() == RED_ON_FB);
    drop(game);
    wait_for("the UI again after the game ended", || bridge.pixel() == GREEN_ON_FB);
}

#[test]
fn a_blank_screen_takes_no_pictures_until_it_is_back() {
    let bridge = Bridge::start(32);
    let mut ui = Client::connect(&bridge.path("w"), "pocket-ui");
    ui.show(0, GREEN);
    wait_for("the UI", || bridge.pixel() == GREEN_ON_FB);
    assert!(bridge.command_ok("output * power off"));
    ui.show(1, RED);
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(bridge.pixel(), GREEN_ON_FB);
    assert!(bridge.command_ok("output * power on"));
    wait_for("the newest picture", || bridge.pixel() == RED_ON_FB);
}

#[test]
fn a_16_bit_framebuffer_gets_rgb565() {
    let bridge = Bridge::start(16);
    let mut ui = Client::connect(&bridge.path("w"), "pocket-ui");
    ui.show(0, RED);
    wait_for("red in 565", || bridge.fb()[..2] == 0xf800u16.to_le_bytes());
}

#[test]
fn the_screen_is_put_back_on_exit() {
    let mut bridge = Bridge::start(32);
    let before = bridge.fb();
    let mut ui = Client::connect(&bridge.path("w"), "pocket-ui");
    ui.show(0, GREEN);
    wait_for("the UI", || bridge.pixel() == GREEN_ON_FB);
    bridge.stop();
    assert!(bridge.fb() == before, "the framebuffer holds what it held at the start");
}

#[test]
fn a_garbled_client_does_not_take_the_bridge_down() {
    let bridge = Bridge::start(32);
    let mut bad = UnixStream::connect(bridge.path("w")).unwrap();
    bad.write_all(&[0xff; 64]).unwrap();
    let mut ui = Client::connect(&bridge.path("w"), "pocket-ui");
    ui.show(0, GREEN);
    wait_for("the UI", || bridge.pixel() == GREEN_ON_FB);
}

/// The commands of the running pocket-ui `pid`, started without the test driver. Other real-UI checks can replace the shared
/// FIFO name: this UI's descriptor is opened through /proc, so a command always reaches our own process, including when its
/// FIFO has since been unlinked.
fn own_fifo(pid: u32) -> std::fs::File {
    use std::os::unix::fs::OpenOptionsExt;
    let mut fifo = None;
    wait_for("our UI's command reader", || {
        fifo = std::fs::read_dir(format!("/proc/{pid}/fd")).ok().into_iter().flatten().flatten()
            .find(|e| std::fs::read_link(e.path()).is_ok_and(|p| p.to_string_lossy().starts_with("/tmp/pocket-ui.in")))
            .map(|e| e.path());
        fifo.is_some()
    });
    std::fs::OpenOptions::new().write(true).custom_flags(libc::O_NONBLOCK).open(fifo.unwrap()).unwrap()
}

/// The real pocket-ui on the bridge, its usual winit and softbuffer: its first screen reaches the framebuffer.
#[test]
fn the_real_pocket_ui_reaches_the_framebuffer() {
    let dir = tempfile::tempdir().unwrap();
    let size = 1024 * 768 * 4;
    std::fs::write(dir.path().join("fb"), vec![0u8; size]).unwrap();
    let mut bridge = Command::new(env!("CARGO_BIN_EXE_pocket-fb"))
        .args(["--wayland", dir.path().join("w").to_str().unwrap(), "--ipc", dir.path().join("i").to_str().unwrap()])
        .args(["--fb", dir.path().join("fb").to_str().unwrap(), "--mode", "1024x768x32"])
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    wait_for("the sockets", || dir.path().join("w").exists() && dir.path().join("i").exists());
    // A stand-in pocket-core keeps loading after the launch fade, as a stalled card read does. It is one
    // process, bounded to 11 seconds, and pocket-ui's parent-death signal ends it if the UI exits early.
    let host = dir.path().join("host");
    fixture_executable::publish(&host, format!("#!/usr/bin/env python3\nimport time,pathlib\ntime.sleep(3)\npathlib.Path({:?}).write_text('loading')\ntime.sleep(8)\n", pocket_ui::startup::loading_path())).unwrap();
    std::fs::create_dir_all(dir.path().join("data")).unwrap();
    std::fs::write(dir.path().join("data/settings.json"), r#"{"onboarded":true,"seen_version":"9.9.9","theme":"shelf","motion":"off","art":"off"}"#).unwrap();
    std::fs::create_dir_all(dir.path().join(".pocket-ui-test")).unwrap();
    let rom = dir.path().join(".pocket-ui-test/Game.gb");
    std::fs::write(&rom, b"game").unwrap();
    std::fs::write(dir.path().join("systems.cfg"), format!("<systemList><system><name>gb</name><fullname>Game Boy</fullname><path>{}</path><extension>.gb</extension><command>true</command></system></systemList>", rom.parent().unwrap().display())).unwrap();
    let log = dir.path().join("ui.log");
    let visible = dir.path().join("visible.txt");
    let mut ui = Command::new(env!("CARGO_BIN_EXE_pocket-ui"))
        .env("POCKETUI_HOST_BIN", &host)
        .env("POCKETUI_ES_SYSTEMS", dir.path().join("systems.cfg"))
        .env("POCKETUI_VISIBLE_TEXT", &visible)
        .env("WAYLAND_DISPLAY", dir.path().join("w"))
        .env("SWAYSOCK", dir.path().join("i"))
        .env("XDG_RUNTIME_DIR", dir.path())
        .env("POCKETUI_MOCK", "1")
        .env("POCKETUI_LANG", "en")
        .env("POCKETUI_DATA", dir.path().join("data"))
        .stdout(std::fs::File::create(&log).unwrap())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let start = Instant::now();
    let painted = loop {
        let fb = std::fs::read(dir.path().join("fb")).unwrap();
        let lit = fb.chunks_exact(4).step_by(97).filter(|p| p[..3] != [0, 0, 0]).count();
        if lit > 200 {
            break true;
        }
        if start.elapsed() > Duration::from_secs(60) {
            break false;
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    let loading = if painted {
        let mut input = own_fifo(ui.id());
        writeln!(input, "play gb {}", rom.display()).unwrap();
        let until = Instant::now() + Duration::from_secs(7);
        let mut reached = false;
        while Instant::now() < until {
            if std::fs::read_to_string(&visible).unwrap_or_default().contains("Loading the game…") {
                let fb = std::fs::read(dir.path().join("fb")).unwrap();
                reached = fb.as_chunks::<4>().0.iter().filter(|p| p[..3] != [0, 0, 0]).count() > 200;
                if reached { break; }
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        reached
    } else { false };
    let _ = ui.kill();
    let _ = ui.wait();
    let _ = std::fs::remove_file(pocket_ui::startup::loading_path());
    let _ = bridge.kill();
    let _ = bridge.wait();
    assert!(painted, "pocket-ui's first screen never reached the framebuffer");
    assert!(loading, "the loading message never reached pocket-fb after the fade: {}", std::fs::read_to_string(log).unwrap_or_default());
}

/// Preparing shelf and launch pictures takes time on the UI thread. Its budget during a held direction is
/// zero, including after the idle timers expire. Count the preparations to avoid measuring host wall time.
#[test]
fn held_cabinet_navigation_spends_no_frame_time_on_shelf_preparation() {
    use std::os::unix::fs::OpenOptionsExt;

    struct Ui(Child);
    impl Drop for Ui {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    let bridge = Bridge::start_mode((1024, 768), 32, &[]);
    let roms = bridge.path("gb");
    std::fs::create_dir(&roms).unwrap();
    for i in 0..20 {
        std::fs::write(roms.join(format!("Game {i:02}.gb")), b"game").unwrap();
    }
    let systems = bridge.path("systems.cfg");
    std::fs::write(&systems, format!("<systemList><system><name>gb</name><fullname>Game Boy</fullname><path>{}</path><extension>.gb</extension><command>true</command></system></systemList>", roms.display())).unwrap();
    std::fs::create_dir(bridge.path("data")).unwrap();
    std::fs::write(bridge.path("data/settings.json"), r#"{"onboarded":true,"seen_version":"9.9.9","theme":"cabinet","motion":"full","animations":"cozy"}"#).unwrap();

    let trace = bridge.path("trace");
    let log = bridge.path("ui.log");
    let mut ui = Ui(Command::new(env!("CARGO_BIN_EXE_pocket-ui"))
        .arg("--test-driver").arg(bridge.dir.path())
        .env("POCKETUI_TEST_WINDOW", "1")
        .env("POCKETUI_MOCK", "1")
        .env("POCKETUI_DEVICE", "brick")
        .env("POCKETUI_LANG", "en")
        .env("POCKETUI_ROOM_TIME", "12:00")
        .env("POCKETUI_ES_SYSTEMS", systems)
        .env("POCKETUI_DATA", bridge.path("data"))
        .env("POCKETUI_TRACE", &trace)
        .env("WAYLAND_DISPLAY", bridge.path("w"))
        .env("SWAYSOCK", bridge.path("i"))
        .env("XDG_RUNTIME_DIR", bridge.dir.path())
        .stdout(std::fs::File::create(&log).unwrap())
        .stderr(Stdio::null())
        .spawn().unwrap());

    let read_trace = || std::fs::read_to_string(&trace).unwrap_or_default();
    wait_for("a 1024x768 software frame", || {
        assert!(ui.0.try_wait().unwrap().is_none(), "UI stopped: {}", std::fs::read_to_string(&log).unwrap_or_default());
        read_trace().lines().any(|l| l.contains(" paint ") && l.ends_with("1024x768"))
    });
    let mut fifo = None;
    wait_for("the UI's command FIFO", || {
        fifo = std::fs::OpenOptions::new().write(true).custom_flags(libc::O_NONBLOCK).open(bridge.path("ui.in")).ok();
        fifo.is_some()
    });
    let mut fifo = fifo.unwrap();
    let current_game = |name: &str| read_trace().lines().rev().find(|l| l.contains(" frame ")).is_some_and(|l| l.ends_with(name));
    if !current_game("Game 00.gb") {
        writeln!(fifo, "down").unwrap();
        wait_for("the first game", || current_game("Game 00.gb"));
    }
    writeln!(fifo, "tbtn 41 right down").unwrap();
    wait_for("the held direction to pass the idle delay and repeat across the shelf", || {
        read_trace().lines().filter_map(|l| l.split_once(" sel=game:gb/Game ")).any(|(_, game)| game >= "06.gb")
    });
    writeln!(fifo, "tbtn 41 right up").unwrap();

    wait_for("the release to reach the UI", || read_trace().contains(" Right up"));
    let events = read_trace();
    let (_, held) = events.split_once(" Right down").unwrap();
    let (held, _) = held.split_once(" Right up").unwrap();
    let preparation: Vec<_> = held.lines().filter(|line| line.contains(" shelf-warm ")).collect();
    assert!(preparation.is_empty(), "shelf preparation used the animation's frame budget: {preparation:?}");
    wait_for("launch warming to resume after release", || read_trace().split_once(" Right up").is_some_and(|(_, after)| after.contains(" shelf-warm insert")));
}

/// pocket-ui on the bridge with a card whose account, achievements and RomM list say something of the game "Quiet Harbor".
/// Ends with the test.
struct LateUi {
    ui: Child,
    bridge: Bridge,
}

impl Drop for LateUi {
    fn drop(&mut self) {
        let _ = self.ui.kill();
        let _ = self.ui.wait();
    }
}

impl LateUi {
    /// `later`: how the readers are held (`POCKETUI_TEST_LATER`; "until": each until its file is in `go/`). `driver`: under the
    /// test driver, else the real start. `twin`: a second file of the game, so RomM can't tell whose save is whose.
    fn start(later: &str, driver: bool, twin: bool) -> LateUi {
        let (bridge, mut cmd) = LateUi::prepared(Path::new(env!("CARGO_BIN_EXE_pocket-ui")), twin);
        if driver {
            cmd.arg("--test-driver").arg(bridge.dir.path()).env("POCKETUI_TEST_WINDOW", "1");
        }
        let how = if later == "until" { format!("until:{}", bridge.path("go").display()) } else { later.into() };
        LateUi { ui: cmd.env("POCKETUI_TEST_LATER", how).spawn().unwrap(), bridge }
    }

    /// The bridge, the card and the command that starts `program` on them.
    fn prepared(program: &Path, twin: bool) -> (Bridge, Command) {
        use pocket_ui::achievements::{account::Account, snapshot::Summary};
        let bridge = Bridge::start_mode((1024, 768), 32, &[]);
        let (roms, data, romm) = (bridge.path("gb"), bridge.path("data"), bridge.path("data/romm"));
        for dir in [&roms, &romm, &bridge.path("go"), &bridge.path("bin")] {
            std::fs::create_dir_all(dir).unwrap();
        }
        let rom = roms.join("Quiet Harbor (World).gb");
        std::fs::write(&rom, b"game").unwrap();
        if twin {
            std::fs::write(roms.join("Quiet Harbor (World).gbc"), b"game").unwrap();
        }
        std::fs::write(bridge.path("systems.cfg"), format!("<systemList><system><name>gb</name><fullname>Game Boy</fullname><path>{}</path><extension>.gb .gbc</extension><command>true</command></system></systemList>", roms.display())).unwrap();
        std::fs::write(data.join("settings.json"), r#"{"onboarded":true,"seen_version":"9.9.9","theme":"shelf","motion":"off","art":"off"}"#).unwrap();
        std::fs::write(data.join("curator.json"), r#"{"lens":false}"#).unwrap();
        std::fs::write(romm.join("account.json"), r#"{"server":"http://romm.test:8080","user":"sam","saves":true}"#).unwrap();
        std::fs::write(romm.join("token"), "example_token_0123456789abcdef").unwrap();
        std::fs::write(
            romm.join("catalog.json"),
            r#"{"server":"http://romm.test:8080","fetched":1,"games":[
                {"id":7,"system":"gb","file":"Quiet Harbor (World).gb","name":"Quiet Harbor","size":4,"summary":"A lighthouse keeper counts the boats."},
                {"id":8,"system":"gb","file":"Way Out.gb","name":"Way Out","size":9}]}"#,
        )
        .unwrap();
        Account { username: "sam".into(), token: "sample".into(), ..Account::default() }.save(&data).unwrap();
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
        Summary { game_id: 9, title: "Quiet Harbor".into(), hash: String::new(), total: 40, unlocked: 12, updated: now }.save_for(&data, Some("sam"), "gb", &rom);
        fixture_executable::publish(&bridge.path("bin/curl"), "#!/bin/sh\nexit 7\n").unwrap();
        let mut cmd = Command::new(program);
        cmd.env("PATH", format!("{}:{}", bridge.path("bin").display(), std::env::var("PATH").unwrap_or_default()))
            .env("POCKETUI_MOCK", "1")
            .env("POCKETUI_LANG", "en")
            .env("POCKETUI_TEXT_SIZE", "normal")
            .env("POCKETUI_ROOM_TIME", "12:00")
            .env("POCKETUI_NO_AUTOSUSPEND", "1")
            .env("POCKETUI_ES_SYSTEMS", bridge.path("systems.cfg"))
            .env("POCKETUI_DATA", &data)
            .env("POCKETUI_STATES", bridge.path("states"))
            .env("POCKET_CORE_SAVE_DIR", bridge.path("saves"))
            .env("POCKETUI_VISIBLE_TEXT", bridge.path("visible"))
            .env("POCKETUI_FRAME_FILE", bridge.path("frame-file"))
            .env("POCKETUI_TRACE", bridge.path("trace"))
            .env("WAYLAND_DISPLAY", bridge.path("w"))
            .env("SWAYSOCK", bridge.path("i"))
            .env("XDG_RUNTIME_DIR", bridge.dir.path())
            .stdout(std::fs::File::create(bridge.path("ui.log")).unwrap())
            .stderr(std::fs::File::create(bridge.path("ui.err")).unwrap());
        (bridge, cmd)
    }

    /// The look and motion of the settings, and Quiet Harbor as the game played last, so Home opens on it.
    fn look(bridge: &Bridge, settings: &str) -> PathBuf {
        let rom = bridge.path("gb/Quiet Harbor (World).gb");
        std::fs::write(bridge.path("data/settings.json"), format!(r#"{{"onboarded":true,"seen_version":"9.9.9",{settings}}}"#)).unwrap();
        let recent = serde_json::json!([{"system": "gb", "name": "Quiet Harbor (World)", "path": rom, "last_played": 1_700_000_000, "play_secs": 600}]);
        std::fs::write(bridge.path("data/recents.json"), recent.to_string()).unwrap();
        rom
    }

    /// Whether the trace has a line of `event`.
    fn traced(&self, event: &str) -> bool {
        self.place(event).is_some()
    }

    /// The place of the first line of `event` in the trace, and its microseconds.
    fn place(&self, event: &str) -> Option<(usize, u64)> {
        let trace = self.read("trace");
        let at = trace.lines().position(|l| format!("{l} ").contains(&format!(" {event} ")))?;
        let us = trace.lines().nth(at)?.split_whitespace().find_map(|w| w.parse().ok());
        Some((at, us.expect("a time on every line")))
    }

    fn until(&mut self, what: &str, ok: impl Fn(&LateUi) -> bool) {
        let until = Instant::now() + Duration::from_secs(30);
        while !ok(self) {
            let ended = self.ui.try_wait().unwrap();
            assert!(ended.is_none() && Instant::now() < until, "{what}: never came ({ended:?})\n{}\n--- log\n{}\n{}", self.read("trace"), self.read("ui.log"), self.read("ui.err"));
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn read(&self, name: &str) -> String {
        std::fs::read_to_string(self.bridge.path(name)).unwrap_or_default()
    }

    /// The words on the screen, once `ok` says so.
    fn sees(&mut self, what: &str, ok: impl Fn(&str) -> bool) -> String {
        let until = Instant::now() + Duration::from_secs(30);
        loop {
            let now = self.read("visible");
            if ok(&now) {
                return now;
            }
            let ended = self.ui.try_wait().unwrap();
            assert!(ended.is_none() && Instant::now() < until, "{what}: not on the screen ({ended:?})\n{now}\n--- log\n{}\n{}", self.read("ui.log"), self.read("ui.err"));
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn send(&mut self, commands: &str) {
        use std::os::unix::fs::OpenOptionsExt;
        let mut fifo = None;
        wait_for("the UI's command FIFO", || {
            fifo = std::fs::OpenOptions::new().write(true).custom_flags(libc::O_NONBLOCK).open(self.bridge.path("ui.in")).ok();
            fifo.is_some()
        });
        writeln!(fifo.unwrap(), "{commands}").unwrap();
    }

    /// The screen has been the same for a while: nothing is on its way that would paint it again by itself.
    fn still(&self) -> String {
        let (mut last, mut since) = (self.read("trace"), Instant::now());
        wait_for("a still screen", || {
            let now = self.read("trace");
            if now != last {
                (last, since) = (now, Instant::now());
            }
            since.elapsed() > Duration::from_millis(700)
        });
        self.read("visible")
    }

    /// Lets the reader `name` go on.
    fn let_go(&self, name: &str) {
        std::fs::write(self.bridge.path("go").join(name), "").unwrap();
    }
}

/// How many lines of the screen say exactly `word`.
fn lines(screen: &str, word: &str) -> usize {
    screen.lines().filter(|l| *l == word).count()
}

/// A real window whose readers are late (`startup::Later`): the page, the shelf, the card and the panel are there without
/// what they read, and show it once it comes, with no button in between. Red when the notice does not paint, does not make the
/// card's rows again, or the panel does not say that its rows changed.
#[test]
fn late_reads_show_up_without_a_button() {
    // Each view with the keys to it, what is on the screen before, the one reader that comes, and what it shows by itself.
    let harbor = "a";
    let views: [(&str, bool, &[(&str, &str)], &str, &[&str]); 7] = [
        ("the badge on the shelf", false, &[(harbor, "Quiet Harbor")], "achievements", &["12/40"]),
        ("the card's facts", false, &[(harbor, "Quiet Harbor"), ("x", "Game details"), ("down\na", "Full details")], "achievements", &["12 of 40 achievements"]),
        ("the card's saves", false, &[(harbor, "Quiet Harbor"), ("x", "Game details"), ("right\na", "Save states")], "romm", &["Sync saves"]),
        ("the card's full page", false, &[(harbor, "Quiet Harbor"), ("x", "Game details"), ("down\na", "Full details"), ("down\na", "Your game")], "achievements", &["12 of 40 achievements"]),
        ("the card's description", false, &[(harbor, "Quiet Harbor"), ("x", "Game details"), ("down\na", "Full details"), ("a", "No description yet.")], "romm", &["A lighthouse keeper counts the boats."]),
        ("the card's line about its save", true, &[(harbor, "Quiet Harbor"), ("x", "Game details"), ("down\na", "Full details"), ("down\na", "Your game")], "romm", &["Pocket Sync · Not"]),
        ("the quick settings", false, &[(harbor, "Quiet Harbor"), ("home", "Brightness"), ("up", "Power")], "romm", &["RomM games", "Download this shelf"]),
    ];
    let mut bad = Vec::new();
    for (name, twin, way, reader, comes) in views {
        let mut d = LateUi::start("until", true, twin);
        if name == "the quick settings" {
            // A pairing that only reads: no list of its saves follows, whose news would paint the panel anyway.
            std::fs::write(d.bridge.path("data/romm/account.json"), r#"{"server":"http://romm.test:8080","user":"sam"}"#).unwrap();
        }
        d.sees("Home", |s| s.contains("Game Boy"));
        for (keys, there) in way {
            d.send(keys);
            d.sees(&format!("{name}: {there} after {keys:?}"), |s| s.contains(there));
        }
        let before = d.still();
        for word in comes {
            assert!(!before.contains(word), "{name}: {word:?} is there before it was read\n{before}");
        }
        if name == "the quick settings" {
            // The open panel looks at the volume and the like every two seconds, and that answer waits for the next turn of
            // the loop, which paints it: another reader's notice takes it first, so only RomM's rows can ask for a picture
            // between RomM's notice and the one after it.
            d.let_go("tailscale");
            d.until("the notice before", |d| d.traced("later tailscale"));
            std::thread::sleep(Duration::from_millis(100));
        }
        d.let_go(reader);
        if name == "the quick settings" {
            d.until("RomM's notice", |d| d.traced("later romm"));
            d.let_go("bluetooth");
            d.until("the next notice", |d| d.traced("later bluetooth"));
            let trace = d.read("trace");
            let turn = trace.lines().skip_while(|l| !l.contains(" later romm")).take_while(|l| !l.contains(" later bluetooth"));
            if !turn.map(str::trim_end).any(|l| l.ends_with(" redraw")) {
                bad.push(format!("{name}: RomM's rows asked for no picture\n{trace}"));
            }
        }
        let until = Instant::now() + Duration::from_secs(10);
        while !comes.iter().all(|w| d.read("visible").contains(w)) && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(20));
        }
        let after = d.read("visible");
        let missing: Vec<_> = comes.iter().filter(|w| !after.contains(**w)).collect();
        if !missing.is_empty() {
            bad.push(format!("{name}: {missing:?} never came\n{after}\n{}", d.read("ui.err")));
        }
    }
    // Settings: a row says ">" alone until its page's state is read, then its value.
    let mut d = LateUi::start("until", true, false);
    d.sees("Home", |s| s.contains("Game Boy"));
    d.send("start\nl1");
    d.sees("Settings, Connections", |s| s.contains("Syncthing"));
    let before = lines(&d.still(), "Off");
    d.let_go("sync");
    let until = Instant::now() + Duration::from_secs(10);
    while lines(&d.read("visible"), "Off") <= before && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(20));
    }
    if lines(&d.read("visible"), "Off") != before + 1 {
        bad.push(format!("Syncthing's value never came ({before} rows were Off)\n{}", d.read("visible")));
    }
    assert!(bad.is_empty(), "{}", bad.join("\n\n"));
}

/// A real start whose late readers never end: its first picture comes, its start work is done and the launcher is told
/// (`POCKETUI_FRAME_FILE`), so the launcher's guard never takes a working pocket-ui for a black screen.
#[test]
fn a_start_whose_late_reads_never_end_still_tells_the_launcher() {
    let mut d = LateUi::start("stuck", false, false);
    d.sees("the first picture", |s| s.contains("Game Boy"));
    let until = Instant::now() + Duration::from_secs(30);
    while !(d.bridge.path("frame-file").exists() && d.read("trace").lines().any(|l| l.contains("start-work end"))) {
        let ended = d.ui.try_wait().unwrap();
        assert!(ended.is_none() && Instant::now() < until, "told the launcher: {}, ended: {ended:?}\n{}\n{}", d.bridge.path("frame-file").exists(), d.read("ui.log"), d.read("ui.err"));
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// The start's put-off work leaves the first picture alone: the loop turns, the picture stands for two frames, then the
/// work runs, then the launcher hears. No look makes anything ahead before that (its pauses count from the picture, not from
/// the start of the program).
#[test]
fn the_start_work_waits_for_the_first_picture() {
    for (theme, warmers) in [("cabinet", &["infos", "insert"][..]), ("shelf", &["infos", "insert", "box"])] {
        let (bridge, mut cmd) = LateUi::prepared(Path::new(env!("CARGO_BIN_EXE_pocket-ui")), false);
        LateUi::look(&bridge, &format!(r#""theme":"{theme}","motion":"full","lived_in":true"#));
        let mut d = LateUi { ui: cmd.env("POCKETUI_TRACE_PICTURES", "2").spawn().unwrap(), bridge };
        for warmer in warmers {
            d.until(&format!("{theme}: {warmer} made ahead"), |d| d.traced(&format!("shelf-warm {warmer}")));
        }
        d.until("the launcher's note", |d| d.bridge.path("frame-file").exists());
        let trace = d.read("trace");
        let order = ["picture 1", "turned", "start-work begin", "start-work end", "start-picture", "frame-noted"];
        let places: Vec<_> = order.iter().map(|e| d.place(e).unwrap_or_else(|| panic!("{theme}: no {e}\n{trace}"))).collect();
        assert!(places.is_sorted_by_key(|p| p.0), "{theme}: {order:?} at {places:?}\n{trace}");
        let alone = places[2].1 - places[0].1;
        assert!(alone >= 33_000, "{theme}: the first picture had {alone} us to itself\n{trace}");
        let early: Vec<_> = trace.lines().take(places[3].0).filter(|l| l.contains(" shelf-warm ")).collect();
        assert!(early.is_empty(), "{theme}: made ahead before the start's work was done: {early:?}");
    }
}

/// A release folder of its own with this pocket-ui and pocket-core, just installed: the launcher's `update-pending` names it.
/// The folder of the releases, and the pocket-ui in it.
fn just_installed(dir: &Path) -> (PathBuf, PathBuf) {
    let root = dir.join("app");
    let release = root.join("releases/new");
    std::fs::create_dir_all(&release).unwrap();
    // By a program of its own: no other test's child can hold these files open for writing as they are started.
    let copied = Command::new("cp").args([env!("CARGO_BIN_EXE_pocket-ui"), env!("CARGO_BIN_EXE_pocket-core")]).arg(&release).status().unwrap();
    assert!(copied.success());
    std::fs::write(root.join("update-pending"), pocket_ui::update::app_version()).unwrap();
    (root, release.join("pocket-ui"))
}

/// A compositor that refuses every picture: the start's work runs after a while, but nothing counts as shown, so neither
/// the launcher nor the update hears that this start works, and no look makes anything ahead. The first picture that is
/// taken brings all of it, once.
#[test]
fn a_refused_picture_confirms_nothing() {
    let tmp = tempfile::tempdir().unwrap();
    let (root, program) = just_installed(tmp.path());
    let (bridge, mut cmd) = LateUi::prepared(&program, false);
    let roms = bridge.path("gb");
    for i in 0..30 {
        std::fs::write(roms.join(format!("Still Water {i:02}.gb")), b"game").unwrap();
    }
    LateUi::look(&bridge, r#""theme":"shelf","motion":"off","lived_in":true"#);
    std::fs::remove_file(bridge.path("data/recents.json")).unwrap();
    let taken = bridge.path("taken");
    cmd.env("POCKETUI_ROOT", &root).env("POCKETUI_TEST_PRESENT", format!("until:{}", taken.display())).env("POCKETUI_TRACE_PICTURES", "3");
    let mut d = LateUi { ui: cmd.spawn().unwrap(), bridge };
    d.sees("a painted picture", |s| s.contains("Game Boy"));
    let mut fifo = own_fifo(d.ui.id());
    writeln!(fifo, "a").unwrap();
    d.sees("the games, painted", |s| s.contains("Not played yet"));
    d.until("the start's work", |d| d.traced("start-work end"));
    // The refused pictures come again and again: longer than any look's pause, and well inside the update's time.
    let painted = Instant::now();
    while painted.elapsed() < Duration::from_millis(2500) {
        for event in ["picture 1", "turned", "start-picture", "frame-noted", "shelf-warm"] {
            assert!(!d.traced(event), "{event} without a picture\n{}", d.read("trace"));
        }
        assert!(!d.bridge.path("frame-file").exists(), "the launcher was told of a picture nobody saw");
        assert!(root.join("update-pending").exists(), "an update that showed nothing was kept");
        std::thread::sleep(Duration::from_millis(50));
    }
    std::fs::write(&taken, "").unwrap();
    d.until("the update to be kept", |d| !root.join("update-pending").exists() && d.bridge.path("frame-file").exists());
    d.until("the leaning cases made ahead", |d| d.traced("shelf-warm lived"));
    let order = ["start-work end", "picture 1", "start-picture", "frame-noted"].map(|e| d.place(e).unwrap_or_else(|| panic!("no {e}")).0);
    assert!(order.is_sorted(), "{order:?}\n{}", d.read("trace"));
    let trace = d.read("trace");
    let once = |e: &str| trace.lines().filter(|l| format!("{l} ").contains(&format!(" {e} "))).count();
    assert_eq!(["start-work begin", "start-picture", "frame-noted"].map(once), [1, 1, 1], "{trace}");
}

/// A version whose start work hangs or dies after a good first picture is not kept: the launcher goes back.
#[test]
fn a_start_that_dies_in_its_work_is_not_kept() {
    let tmp = tempfile::tempdir().unwrap();
    let (root, program) = just_installed(tmp.path());
    let (bridge, mut cmd) = LateUi::prepared(&program, false);
    let never = bridge.path("never");
    cmd.env("POCKETUI_ROOT", &root).env("POCKETUI_TEST_START_WORK", format!("until:{}", never.display())).env("POCKETUI_TRACE_PICTURES", "1");
    let mut d = LateUi { ui: cmd.spawn().unwrap(), bridge };
    d.until("the first picture and the work after it", |d| d.traced("picture 1") && d.traced("start-work begin"));
    // Time for the watch over the update and the launcher's note, had they been told (each looks within 0.2 s).
    std::thread::sleep(Duration::from_millis(1000));
    d.ui.kill().unwrap();
    d.ui.wait().unwrap();
    assert!(!d.traced("start-work end") && !d.traced("frame-noted"), "{}", d.read("trace"));
    assert!(!d.bridge.path("frame-file").exists(), "the launcher takes it for a working start");
    assert!(root.join("update-pending").exists(), "the update was kept");
}

/// On start with a game: it usually begins before the threads that watch the saves and the library data are there. Whichever
/// comes first, both know that it runs, hear of its end, and RomM's state, read early for the game, is announced once.
#[test]
fn a_game_started_at_once_keeps_the_watchers_still() {
    let (bridge, mut cmd) = LateUi::prepared(Path::new(env!("CARGO_BIN_EXE_pocket-ui")), false);
    let rom = LateUi::look(&bridge, r#""theme":"shelf","motion":"off","on_start":"continue""#);
    let last = serde_json::json!({"path": rom, "ended": "ok", "app_version": pocket_ui::update::app_version()});
    std::fs::write(bridge.path("data/last-game.json"), last.to_string()).unwrap();
    // No save to fetch from RomM first: the game starts with the first picture.
    std::fs::write(bridge.path("data/romm/account.json"), r#"{"server":"http://romm.test:8080","user":"sam"}"#).unwrap();
    let (host, over) = (bridge.path("host"), bridge.path("over"));
    fixture_executable::publish(&host, format!("#!/bin/sh\ni=0\nwhile [ ! -e '{}' ] && [ $i -lt 600 ]; do sleep 0.1; i=$((i+1)); done\nexit 0\n", over.display())).unwrap();
    let mut d = LateUi { ui: cmd.env("POCKETUI_HOST_BIN", &host).spawn().unwrap(), bridge };
    d.until("both watchers", |d| d.traced("watch library") && d.traced("watch conflicts"));
    d.until("RomM's state", |d| d.traced("later romm"));
    assert!(d.read("ui.log").contains("on start: continuing"), "{}", d.read("ui.log"));
    let said = |d: &LateUi, who: &str| -> Vec<String> {
        d.read("trace").lines().filter_map(|l| Some(l.split_once(&format!(" watch {who} "))?.1.trim().to_string())).collect()
    };
    for who in ["library", "conflicts"] {
        d.until(&format!("{who} knows of the game"), |d| said(d, who).last().is_some_and(|s| s == "playing=1"));
    }
    std::fs::write(&over, "").unwrap();
    for who in ["library", "conflicts"] {
        d.until(&format!("{who} hears the end"), |d| said(d, who).last().is_some_and(|s| s == "playing=0"));
    }
    assert_eq!(d.read("trace").lines().filter(|l| format!("{l} ").contains(" later romm ")).count(), 1, "{}", d.read("trace"));
}

/// One shown picture in the trace (`POCKETUI_TRACE_PICTURES`).
#[derive(Clone, Debug, PartialEq)]
struct Shown {
    mean: f64,
    lit: f64,
    colours: usize,
    hash: String,
}

/// Every picture shown so far, in order.
fn pictures(trace: &str) -> Vec<Shown> {
    trace
        .lines()
        .filter_map(|l| l.split_once(" picture "))
        .map(|(_, l)| {
            let field = |name: &str| l.split_whitespace().find_map(|w| w.strip_prefix(name)?.strip_prefix('=')).unwrap_or_else(|| panic!("no {name}: {l}")).to_string();
            Shown { mean: field("mean").parse().unwrap(), lit: field("lit").parse().unwrap(), colours: field("colours").parse().unwrap(), hash: field("hash") }
        })
        .collect()
}

/// The first picture is the shelf as it stays, in every text size and style, with motion on too: nothing fades it in. What it
/// is compared with must be a shelf: its words are on it, it is lit and colourful, and it is the same picture again after
/// walking to the next case and back.
#[test]
fn the_first_picture_is_as_bright_as_the_shelf() {
    // Each style on a thread of its own, its starts one after another.
    std::thread::scope(|s| {
        for (font, letters) in [("barlow", "departure"), ("retro", "departure"), ("retro", "pixelify")] {
            s.spawn(move || first_pictures_in(font, letters));
        }
    });
}

fn first_pictures_in(font: &str, letters: &str) {
    for size in ["normal", "large"] {
        for motion in ["full", "off"] {
            let case = format!("{font} {letters}, {size}, motion {motion}");
            // The clock in the corner is the real one: a start over the end of a minute is made again.
            let minute = || std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() / 60;
            let (first, shelf) = loop {
                let began = minute();
                let seen = first_and_shelf(&case, font, letters, size, motion);
                if minute() == began {
                    break seen;
                }
            };
            println!("{case}: first {first:?}, stays {shelf:?}");
            if motion == "off" {
                assert_eq!(first.hash, shelf.hash, "{case}: the first picture is not the shelf: {first:?}, {shelf:?}");
            }
            // With motion on the case in front still turns into its place then, a little narrower than it stays.
            assert!(first.mean >= shelf.mean * 0.95 && first.lit >= shelf.lit * 0.98, "{case}: the first picture is darker than the shelf: {first:?}, {shelf:?}");
        }
    }
}

/// A start in this look: its first picture, and the shelf as it stays.
fn first_and_shelf(case: &str, font: &str, letters: &str, size: &str, motion: &str) -> (Shown, Shown) {
    let (bridge, mut cmd) = LateUi::prepared(Path::new(env!("CARGO_BIN_EXE_pocket-ui")), false);
    LateUi::look(&bridge, &format!(r#""theme":"shelf","motion":"{motion}","art":"off","font":"{font}","retro_letters":"{letters}""#));
    // Nothing to say of the game that is read after the first picture: what stays is the same picture then.
    let rom = bridge.path("gb/Quiet Harbor (World).gb");
    std::fs::remove_file(pocket_ui::achievements::snapshot::Summary::path_for(&bridge.path("data"), Some("sam"), "gb", &rom)).unwrap();
    cmd.arg("--test-driver").arg(bridge.dir.path()).env("POCKETUI_TEST_WINDOW", "1");
    cmd.env("POCKETUI_TEXT_SIZE", size).env("POCKETUI_MOCK_NOW", "1700000600").env("POCKETUI_TRACE_PICTURES", "100000");
    let mut d = LateUi { ui: cmd.spawn().unwrap(), bridge };
    d.sees(&format!("{case}: the shelf"), |s| s.contains("Game Boy") && s.contains("Quiet Harbor"));
    // The shelf as it stays: the same picture before and after a walk to the next case and back.
    let last = |d: &LateUi| {
        d.still();
        pictures(&d.read("trace")).last().cloned().expect("a shown picture")
    };
    let mut before = last(&d);
    let mut stays = None;
    for _ in 0..4 {
        d.send("right");
        let away = last(&d);
        assert_ne!(away.hash, before.hash, "{case}: the walk changed nothing");
        d.send("left");
        let back = last(&d);
        if back.hash == before.hash {
            stays = Some(back);
            break;
        }
        before = back;
    }
    let shelf = stays.unwrap_or_else(|| panic!("{case}: the shelf never stays the same\n{}", d.read("trace")));
    let words = d.read("visible");
    assert!(words.contains("Game Boy") && words.contains("Quiet Harbor"), "{case}: no shelf\n{words}");
    assert!(shelf.lit >= LIT_SHELF && shelf.colours >= SHELF_COLOURS, "{case}: no shelf to compare with: {shelf:?}");
    let first = pictures(&d.read("trace")).swap_remove(0);
    (first, shelf)
}

/// The least a picture of the shelf above has: per cent of its pixels at least a quarter bright, and colours.
const LIT_SHELF: f64 = 10.0;
const SHELF_COLOURS: usize = 2000;

/// The bridge with the GPU's way: Mesa's software GPU on a pbuffer when a computer has one, what was drawn read back into the file.
fn gl_bridge(lib: Option<&str>, window: &str, log: &Path, dir: tempfile::TempDir) -> Bridge {
    gl_bridge_sized((W, H), lib, window, log, dir)
}

fn gl_bridge_sized((w, h): (u32, u32), lib: Option<&str>, window: &str, log: &Path, dir: tempfile::TempDir) -> Bridge {
    std::fs::write(dir.path().join("fb"), vec![0x5au8; (w * h * 4) as usize]).unwrap();
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_pocket-fb"));
    cmd.args(["--wayland", dir.path().join("w").to_str().unwrap(), "--ipc", dir.path().join("i").to_str().unwrap()])
        .args(["--fb", dir.path().join("fb").to_str().unwrap(), "--mode", &format!("{w}x{h}x32"), "--gl", "--gl-window", window])
        .env("EGL_PLATFORM", "surfaceless")
        .env("LIBGL_ALWAYS_SOFTWARE", "1")
        .stderr(std::fs::File::create(log).unwrap());
    if let Some(l) = lib {
        cmd.env("BRICK_EGL_LIB", l);
    }
    let child = cmd.spawn().unwrap();
    let bridge = Bridge { child, dir };
    wait_for("the sockets", || bridge.path("w").exists() && bridge.path("i").exists());
    bridge
}

/// Row 0 of the file, as `Bridge::fb` reads it: the same bytes as the copy would have written, alpha aside.
fn rgb_of(bridge: &Bridge) -> [u8; 3] {
    bridge.fb()[..3].try_into().unwrap()
}

#[test]
fn the_gpus_way_shows_the_right_colours_and_follows_the_focus() {
    let dir = tempfile::tempdir().unwrap();
    let log = tempfile::NamedTempFile::new().unwrap();
    let bridge = gl_bridge(None, "pbuffer", log.path(), dir);
    let said = std::fs::read_to_string(log.path()).unwrap();
    if said.contains("GL failed") {
        eprintln!("no software GPU here, this test has nothing to check: {said}");
        return;
    }
    assert!(said.contains("GL on a pbuffer window"), "{said}");
    let mut game = Client::connect(&bridge.path("w"), "pocket-core");
    game.show(0, RED);
    wait_for("red through the GPU", || rgb_of(&bridge) == RED_ON_FB[..3]);
    let mut ui = Client::connect(&bridge.path("w"), "pocket-ui");
    let cb = ui.show(0, BLUE);
    wait_for("blue through the GPU", || rgb_of(&bridge) == BLUE_ON_FB[..3]);
    wait_for("the frame callback", || ui.has_event(cb, 0));
    assert!(bridge.command_ok(&format!(r#"{UI} fullscreen disable; {GAMES} focus"#)));
    wait_for("the game back", || rgb_of(&bridge) == RED_ON_FB[..3]);
}

/// pocket-core's direct way (and any native port) draws on the screen itself. When it ends, the bridge puts the window under it back
/// from what it already has: pocket-ui asleep sends no new picture, and the game's last one must not stay on the screen.
#[test]
fn the_gpus_way_draws_the_window_again_when_a_native_port_ends() {
    let dir = tempfile::tempdir().unwrap();
    let log = tempfile::NamedTempFile::new().unwrap();
    let bridge = gl_bridge(None, "pbuffer", log.path(), dir);
    let said = std::fs::read_to_string(log.path()).unwrap();
    if said.contains("GL failed") {
        eprintln!("no software GPU here, this test has nothing to check: {said}");
        return;
    }
    let mut ui = Client::connect(&bridge.path("w"), "pocket-ui");
    ui.show(0, RED);
    wait_for("the shelf through the GPU", || rgb_of(&bridge) == RED_ON_FB[..3]);
    let pid = std::process::id();
    assert!(bridge.command_ok(&format!("pocket_port begin {pid}")));
    // The port's own picture on the screen.
    std::fs::write(bridge.path("fb"), vec![0x42; (W * H * 4) as usize]).unwrap();
    assert!(bridge.command_ok(&format!("pocket_port end {pid}")));
    wait_for("the shelf again, without a new picture from it", || rgb_of(&bridge) == RED_ON_FB[..3]);
    // And once more over a focus of the window that has the screen already (pocket-ui's own `focus` after a game).
    std::fs::write(bridge.path("fb"), vec![0x43; (W * H * 4) as usize]).unwrap();
    assert!(bridge.command_ok(&format!("{UI} focus")));
    wait_for("the shelf again after its focus", || rgb_of(&bridge) == RED_ON_FB[..3]);
}

/// The pause menu over pocket-core's direct way (a native port on the screen): pocket-ui's window comes with a cut. A crossfade would
/// start from the bridge's texture, which still holds what was on show before the port took the screen (the game's first frames or the
/// shelf), not what the port showed: a flash of an old picture (red on main: `gpu window crossfade` after the focus).
#[test]
fn the_pause_menu_over_a_native_port_comes_without_a_crossfade_from_an_old_picture() {
    let dir = tempfile::tempdir().unwrap();
    let log = tempfile::NamedTempFile::new().unwrap();
    let mut bridge = gl_bridge(None, "pbuffer", log.path(), dir);
    if std::fs::read_to_string(log.path()).unwrap().contains("GL failed") {
        eprintln!("no software GPU here, this test has nothing to check");
        return;
    }
    let mut ui = Client::connect(&bridge.path("w"), "pocket-ui");
    ui.show(0, GREEN);
    wait_for("the shelf", || rgb_of(&bridge) == GREEN_ON_FB[..3]);
    let mut game = Client::connect(&bridge.path("w"), "pocket-core");
    game.show(0, RED);
    wait_for("the game's first frames", || rgb_of(&bridge) == RED_ON_FB[..3]);
    std::thread::sleep(Duration::from_millis(300));
    let fades = |log: &Path| std::fs::read_to_string(log).unwrap().matches("gpu window crossfade").count();
    let before = fades(log.path());
    let pid = std::process::id();
    assert!(bridge.command_ok(&format!("pocket_port begin {pid}")));
    std::fs::write(bridge.path("fb"), vec![0x42; (W * H * 4) as usize]).unwrap();
    // pocket-ui covers the game for its pause menu (`control::show_ui_over`).
    assert!(bridge.command_ok(&format!("{GAMES} fullscreen disable; {UI} focus; {UI} fullscreen enable")));
    wait_for("the menu", || rgb_of(&bridge) == GREEN_ON_FB[..3]);
    std::thread::sleep(Duration::from_millis(300));
    bridge.stop();
    assert_eq!(fades(log.path()), before, "no crossfade out of the native port: {}", std::fs::read_to_string(log.path()).unwrap());
}

/// A native port that ends while it has the screen (pocket-core's direct way at the end of a game) gives it to pocket-ui's window, the
/// shelf, never to a game window with its last picture from before the port took over (on main: whichever window came first in a hash
/// map, red there most runs with three games' windows).
#[test]
fn a_native_port_that_ends_gives_the_screen_to_pocket_ui() {
    let dir = tempfile::tempdir().unwrap();
    let log = tempfile::NamedTempFile::new().unwrap();
    let bridge = gl_bridge(None, "pbuffer", log.path(), dir);
    if std::fs::read_to_string(log.path()).unwrap().contains("GL failed") {
        eprintln!("no software GPU here, this test has nothing to check");
        return;
    }
    let mut ui = Client::connect(&bridge.path("w"), "pocket-ui");
    ui.show(0, GREEN);
    wait_for("the shelf", || rgb_of(&bridge) == GREEN_ON_FB[..3]);
    let mut games: Vec<Client> = (0..3).map(|_| Client::connect(&bridge.path("w"), "pocket-core")).collect();
    for g in &mut games {
        g.show(0, RED);
    }
    wait_for("a game", || rgb_of(&bridge) == RED_ON_FB[..3]);
    let pid = std::process::id();
    assert!(bridge.command_ok(&format!("pocket_port begin {pid}")));
    std::fs::write(bridge.path("fb"), vec![0x42; (W * H * 4) as usize]).unwrap();
    assert!(bridge.command_ok(&format!("pocket_port end {pid}")));
    wait_for("the shelf after the port", || rgb_of(&bridge) != [0x42; 3]);
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(rgb_of(&bridge), GREEN_ON_FB[..3], "pocket-ui's window, not a game's old picture");
}

/// Row `y` of the file, colours only.
fn rgb_at(bridge: &Bridge, y: u32) -> [u8; 3] {
    let at = (y * W * 4) as usize;
    bridge.fb()[at..at + 3].try_into().unwrap()
}

/// pocket-ui says which rows each picture changed (`damage`), and the GPU's texture takes only those: the whole 1024x768 upload
/// cost 6.8-7.9 ms of every Brick frame, memory-bound beside pocket-ui's paint (BRICK-60FPS.md). Rows not said keep the picture before;
/// rows said while the picture couldn't go in (dark screen, another window on show) go in with the next; a picture without a word, and
/// the first into a texture another window's picture is in, go in whole.
#[test]
fn the_gpu_takes_only_the_rows_a_picture_says_it_changed() {
    let dir = tempfile::tempdir().unwrap();
    let log = tempfile::NamedTempFile::new().unwrap();
    let mut bridge = gl_bridge(None, "pbuffer", log.path(), dir);
    if std::fs::read_to_string(log.path()).unwrap().contains("GL failed") {
        eprintln!("no software GPU here, this test has nothing to check");
        return;
    }
    let rows = |b: &Bridge| [0, 5, 22, 30, 40].map(|y| rgb_at(b, y));
    let rgb = |c: [u8; 4]| -> [u8; 3] { [c[0], c[1], c[2]] };
    let (r, g, b) = (rgb(RED_ON_FB), rgb(GREEN_ON_FB), rgb(BLUE_ON_FB));
    let mut ui = Client::connect(&bridge.path("w"), "pocket-ui");
    ui.show(0, BLUE);
    wait_for("the first picture", || rows(&bridge) == [b; 5]);
    // Red everywhere, said for rows 0 to 9: those rows red, the rest still the blue before.
    let cb = ui.show_saying(1, RED, &[(0, 10)]);
    wait_for("its frame callback", || ui.has_event(cb, 0));
    assert_eq!(rows(&bridge), [r, r, b, b, b], "rows not said changed are the picture before");
    // Said over two pictures on a dark screen: both go in when it is back.
    assert!(bridge.command_ok("output * power off"));
    ui.show_saying(0, GREEN, &[(20, 25)]);
    ui.show_saying(1, GREEN, &[(30, 31)]);
    std::thread::sleep(Duration::from_millis(100));
    assert!(bridge.command_ok("output * power on"));
    wait_for("both pictures' rows", || rows(&bridge) == [r, r, g, g, b]);
    // Without a word a picture is all new.
    ui.show(0, GREEN);
    wait_for("a whole picture", || rows(&bridge) == [g; 5]);
    // A game takes the screen (the other texture); the UI's rows said meanwhile go into the UI's texture when it is back.
    let mut game = Client::connect(&bridge.path("w"), "pocket-core");
    game.show(0, RED);
    wait_for("the game", || rows(&bridge) == [r; 5]);
    ui.show_saying(1, BLUE, &[(0, 1)]);
    assert!(bridge.command_ok(r#"[app_id="pocket-core"] fullscreen disable; [app_id="pocket-ui"] focus"#));
    wait_for("the UI back with its row", || rows(&bridge) == [b, g, g, g, g]);
    // Two other windows in turn fill both textures: the UI comes back whole.
    let mut other = Client::connect(&bridge.path("w"), "other");
    other.show(0, RED);
    wait_for("the other window", || rows(&bridge) == [r; 5]);
    assert!(bridge.command_ok(r#"[app_id="pocket-core"] focus"#));
    std::thread::sleep(Duration::from_millis(400));
    assert!(bridge.command_ok(r#"[app_id="pocket-ui"] focus"#));
    wait_for("the UI whole", || rows(&bridge) == [b; 5]);
    std::thread::sleep(Duration::from_millis(300));
    bridge.stop();
    let said = std::fs::read_to_string(log.path()).unwrap();
    assert!(said.contains("rows a picture into the texture"), "{said}");
}

/// The Soft look (colour temperature, night light, extra dim) multiplied in by pocket-fb for the window of the process that sent it:
/// pocket-ui's CPU pass over the whole frame cost 5 ms of every Brick frame (BRICK-60FPS.md). `pocket_tint` from another process
/// (the `--ipc-send` child) leaves this one's windows as they are.
fn the_soft_look_is_drawn_for_the_senders_window(bridge: &Bridge, exact: bool) {
    let mut ui = Client::connect(&bridge.path("w"), "pocket-ui");
    let grey = 0x00c8_c8c8;
    ui.show(0, grey);
    wait_for("the plain picture", || rgb_of(bridge) == [200, 200, 200]);
    // Red unchanged, green at 80 %, blue at half: as `Look::multipliers` says them.
    assert!(bridge.command_ok("pocket_tint 65536 52429 32768"));
    ui.show(1, grey);
    let near = |got: [u8; 3], want: [u8; 3]| got.iter().zip(want).all(|(g, w)| if exact { *g == w } else { (i32::from(*g) - i32::from(w)).abs() <= 1 });
    wait_for("the tinted picture", || near(rgb_of(bridge), [100, 160, 200]));
    let other = Command::new(env!("CARGO_BIN_EXE_pocket-fb")).args(["--ipc-send", bridge.path("i").to_str().unwrap(), "pocket_tint 65536 65536 0"]).output().unwrap();
    assert!(other.status.success(), "{other:?}");
    let cb = ui.show(0, grey);
    wait_for("the next picture", || ui.has_event(cb, 0));
    assert!(near(rgb_of(bridge), [100, 160, 200]), "its own look, whatever the other said: {:?}", rgb_of(bridge));
    assert!(bridge.command_ok("pocket_tint 65536 65536 65536"));
    ui.show(1, grey);
    wait_for("the plain picture again", || rgb_of(bridge) == [200, 200, 200]);
    assert!(!bridge.command_ok("pocket_tint 65536 65536"), "three channels");
    assert!(!bridge.command_ok("pocket_tint 65536 65536 70000"), "at most unchanged");
}

#[test]
fn the_soft_look_is_drawn_by_the_gpu_for_the_senders_window() {
    let dir = tempfile::tempdir().unwrap();
    let log = tempfile::NamedTempFile::new().unwrap();
    let bridge = gl_bridge(None, "pbuffer", log.path(), dir);
    let said = std::fs::read_to_string(log.path()).unwrap();
    if said.contains("GL failed") {
        eprintln!("no software GPU here, this test has nothing to check: {said}");
        return;
    }
    the_soft_look_is_drawn_for_the_senders_window(&bridge, false);
}

#[test]
fn the_soft_look_is_drawn_by_the_copy_without_a_gpu() {
    the_soft_look_is_drawn_for_the_senders_window(&Bridge::start(32), true);
}

/// What a row looks like in GL is the top of the screen here: a picture with a differently coloured first row, and a stride wider than it.
#[test]
fn the_gpus_way_keeps_the_picture_upright() {
    use pocket_ui::brick_gl::Presenter;
    std::env::set_var("EGL_PLATFORM", "surfaceless");
    let Ok(mut gl) = Presenter::new("pbuffer", (8, 4), &mut |_| {}) else {
        eprintln!("no software GPU here, this test has nothing to check");
        return;
    };
    // 8 by 4 at 12 pixels per row: the top row red, the others blue, what's beyond the width must not show.
    let mut pixels = Vec::new();
    for y in 0..4 {
        for x in 0..12 {
            let v: u32 = if x >= 8 { 0x00ff_ffff } else if y == 0 { RED } else { BLUE };
            pixels.extend_from_slice(&v.to_le_bytes());
        }
    }
    gl.show(&pixels, 8, 4, 12 * 4).unwrap();
    let drawn = gl.read_xrgb();
    let at = |x: usize, y: usize| u32::from_le_bytes(drawn[(y * 8 + x) * 4..(y * 8 + x) * 4 + 4].try_into().unwrap());
    // read_xrgb reads after the swap: a pbuffer keeps its picture.
    assert_eq!(at(0, 0) & 0xff_ffff, RED);
    assert_eq!(at(7, 0) & 0xff_ffff, RED);
    assert_eq!(at(0, 3) & 0xff_ffff, BLUE);
    assert_eq!(at(7, 3) & 0xff_ffff, BLUE);
    // A picture smaller than the screen: top left, black around it.
    let small: Vec<u8> = RED.to_le_bytes().iter().copied().cycle().take(2 * 2 * 4).collect();
    gl.show(&small, 2, 2, 2 * 4).unwrap();
    let drawn = gl.read_xrgb();
    let at = |x: usize, y: usize| u32::from_le_bytes(drawn[(y * 8 + x) * 4..(y * 8 + x) * 4 + 4].try_into().unwrap());
    assert_eq!((at(0, 0) & 0xff_ffff, at(1, 1) & 0xff_ffff, at(2, 0) & 0xff_ffff, at(0, 2) & 0xff_ffff), (RED, RED, 0, 0));
    // A short buffer is an error, not a read past its end.
    assert!(gl.show(&small, 8, 4, 8 * 4).is_err());
}

#[test]
fn without_the_gpu_library_the_copy_runs_and_the_log_says_so() {
    let dir = tempfile::tempdir().unwrap();
    let log = tempfile::NamedTempFile::new().unwrap();
    // One without EGL in it: a path that isn't there makes way for the system's own library, where there is one.
    let lib = dir.path().join("empty.so");
    assert!(Command::new("cc").args(["-shared", "-fPIC", "-x", "c", "/dev/null", "-o"]).arg(&lib).status().unwrap().success());
    let bridge = gl_bridge(Some(lib.to_str().unwrap()), "null", log.path(), dir);
    let mut ui = Client::connect(&bridge.path("w"), "pocket-ui");
    ui.show(0, GREEN);
    wait_for("the UI by the copy", || bridge.pixel() == GREEN_ON_FB);
    let said = std::fs::read_to_string(log.path()).unwrap();
    assert!(said.contains("empty.so") && said.contains("GL failed at egl") && said.contains("using the CPU copy"), "{said}");
}

/// A window kind the system refuses (Mesa has no Null WSI): the same.
#[test]
fn a_window_the_blob_refuses_leaves_the_copy() {
    let dir = tempfile::tempdir().unwrap();
    let log = tempfile::NamedTempFile::new().unwrap();
    let bridge = gl_bridge(None, "fbdev", log.path(), dir);
    let mut ui = Client::connect(&bridge.path("w"), "pocket-ui");
    ui.show(0, GREEN);
    wait_for("the UI", || bridge.pixel() == GREEN_ON_FB);
    let said = std::fs::read_to_string(log.path()).unwrap();
    assert!(said.contains("using the CPU copy"), "{said}");
}

/// pocket-ui's page transition and a change of window, drawn by the GPU: the bridge says yes to both, ends on the newest picture and
/// writes one line per animation. Without the GPU it says no, so pocket-ui keeps its own.
#[test]
fn the_gpu_draws_page_transitions_and_window_crossfades() {
    let dir = tempfile::tempdir().unwrap();
    let log = tempfile::NamedTempFile::new().unwrap();
    let mut bridge = gl_bridge(None, "pbuffer", log.path(), dir);
    if std::fs::read_to_string(log.path()).unwrap().contains("GL failed") {
        eprintln!("no software GPU here, this test has nothing to check");
        return;
    }
    assert!(bridge.command_ok("pocket_gpu"));
    let mut ui = Client::connect(&bridge.path("w"), "pocket-ui");
    ui.show(0, GREEN);
    wait_for("the first page", || rgb_of(&bridge) == GREEN_ON_FB[..3]);
    assert!(bridge.command_ok("pocket_transition push 0 112 102030 0 1"));
    ui.show(1, BLUE);
    wait_for("the new page at rest", || rgb_of(&bridge) == BLUE_ON_FB[..3]);
    assert!(!bridge.command_ok("pocket_transition sideways 0 112 102030 0 1"), "a transition that doesn't read is refused");
    let mut game = Client::connect(&bridge.path("w"), "pocket-core");
    game.show(0, RED);
    wait_for("the game after the crossfade", || rgb_of(&bridge) == RED_ON_FB[..3]);
    std::thread::sleep(Duration::from_millis(300));
    bridge.stop();
    let said = std::fs::read_to_string(log.path()).unwrap();
    assert!(said.contains("gpu page push:") && said.contains("gpu window crossfade:"), "{said}");
}

#[test]
fn without_the_gpu_transitions_stay_with_pocket_ui() {
    let bridge = Bridge::start(32);
    assert!(!bridge.command_ok("pocket_gpu"));
    assert!(!bridge.command_ok("pocket_transition push 0 112 102030 0 1"));
}

/// A window without a picture doesn't take the screen (pocket-core waits out the launch animation's hold before it draws): the UI
/// stays on it and keeps its frame callbacks, and the game comes with its first picture.
#[test]
fn a_window_takes_the_screen_with_its_first_picture() {
    let bridge = Bridge::start(32);
    let mut ui = Client::connect(&bridge.path("w"), "pocket-ui");
    ui.show(0, GREEN);
    wait_for("the UI", || bridge.pixel() == GREEN_ON_FB);
    let mut game = Client::connect(&bridge.path("w"), "pocket-core");
    let cb = ui.show(1, BLUE);
    wait_for("the UI's next picture, its window still on the screen", || bridge.pixel() == BLUE_ON_FB);
    wait_for("the UI's frame callback", || ui.has_event(cb, 0));
    game.show(0, RED);
    wait_for("the game with its first picture", || bridge.pixel() == RED_ON_FB);
}

/// `pocket_picture` as pocket-core sends it: a console, the core's aspect, no turn, a frames folder, and the Picture settings.
fn picture_command(pairs: &[(&str, &str)]) -> String {
    pocket_ui::brick_picture::Request {
        system: "gba".into(),
        aspect: 0.0,
        turns: 0,
        frames_dirs: vec![PathBuf::from("/nonexistent/frames")],
        values: pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
    }
    .command()
}

/// Shaders and frames for a game: it hands over its picture at its own size, the bridge's renderer scales and draws it by the settings,
/// and a change of settings redraws the picture at once. Mesa's software GPU on a pbuffer.
#[test]
fn a_game_with_picture_settings_is_drawn_by_the_renderer_at_the_screens_size() {
    let dir = tempfile::tempdir().unwrap();
    let log = tempfile::NamedTempFile::new().unwrap();
    let bridge = gl_bridge(None, "pbuffer", log.path(), dir);
    if std::fs::read_to_string(log.path()).unwrap().contains("GL failed") {
        eprintln!("no software GPU here, this test has nothing to check");
        return;
    }
    assert!(bridge.command_ok("pocket_shaders"), "the renderer compiled, so rows that need it may show");
    let mut game = Client::connect(&bridge.path("w"), "pocket-core");
    let px = |b: &Bridge, x: usize, y: usize| -> [u8; 3] { b.fb()[(y * W as usize + x) * 4..][..3].try_into().unwrap() };
    // Whole-number scale: a 4 by 2 picture at 16x is 64 by 32, centred: black above and below it.
    assert!(bridge.command_ok(&picture_command(&[("scaling", "native"), ("sharpness", "sharp"), ("effect", "none")])));
    game.show_size(4, 2, RED);
    wait_for("the picture at 16x", || px(&bridge, 32, 24) == RED_ON_FB[..3]);
    assert_eq!(px(&bridge, 32, 2), [0, 0, 0], "black above the picture");
    // Fullscreen fills the screen, and the change draws the picture on show again without a new one.
    assert!(bridge.command_ok(&picture_command(&[("scaling", "fullscreen")])));
    wait_for("the picture over the whole screen", || px(&bridge, 2, 2) == RED_ON_FB[..3] && px(&bridge, 61, 45) == RED_ON_FB[..3]);
    // A scanline effect keeps a flat picture's light (the maths of `picture_fx`): still red, not black stripes.
    assert!(bridge.command_ok(&picture_command(&[("scaling", "fullscreen"), ("effect", "scanlines")])));
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(px(&bridge, 32, 24)[2], 0xff, "red stays red under the scanlines");
    // The pause menu's window is not drawn by it, even in the same process; and the game comes back as it was.
    let mut ui = Client::connect(&bridge.path("w"), "pocket-ui");
    ui.show(0, GREEN);
    wait_for("the UI", || px(&bridge, 0, 0) == GREEN_ON_FB[..3] && px(&bridge, 63, 47) == GREEN_ON_FB[..3]);
    assert!(bridge.command_ok(&format!(r#"{UI} fullscreen disable; {GAMES} focus"#)));
    // Red again, not green; the scanlines still darken some rows (218 of 255 at the corner), so "red" is a strong red with no green.
    wait_for("the game again", || px(&bridge, 2, 2)[2] > 0xc0 && px(&bridge, 2, 2)[1] == 0);
    // Off: the window is the plain presenter's again (top left, as the CPU path's native picture would be).
    assert!(bridge.command_ok("pocket_picture off"));
    assert!(!bridge.command_ok("pocket_picture nonsense"), "settings that don't read are refused");
}

/// The pause menu's background on the Brick: with the menu on top, a Picture choice made in it is drawn into the menu shot by the same
/// renderer at once (`pocket_picture_shot`), as on ROCKNIX; native and fullscreen give different pictures.
#[test]
fn a_picture_choice_made_in_the_pause_menu_shows_in_its_background_at_once() {
    let dir = tempfile::tempdir().unwrap();
    let log = tempfile::NamedTempFile::new().unwrap();
    let shots = tempfile::tempdir().unwrap();
    let bridge = gl_bridge(None, "pbuffer", log.path(), dir);
    if std::fs::read_to_string(log.path()).unwrap().contains("GL failed") {
        eprintln!("no software GPU here, this test has nothing to check");
        return;
    }
    let mut game = Client::connect(&bridge.path("w"), "pocket-core");
    assert!(!bridge.command_ok("pocket_picture_shot 1 64 48 /nonexistent-dir/x"), "no settings yet: nothing to draw");
    assert!(bridge.command_ok(&picture_command(&[("scaling", "native"), ("sharpness", "sharp"), ("effect", "none")])));
    game.show_size(4, 2, RED);
    std::thread::sleep(Duration::from_millis(300));
    let mut ui = Client::connect(&bridge.path("w"), "pocket-ui");
    ui.show(0, GREEN);
    std::thread::sleep(Duration::from_millis(200));
    let native = shots.path().join("native.bin");
    assert!(bridge.command_ok(&format!("pocket_picture_shot 7 64 48 {}", native.display())));
    assert!(bridge.command_ok(&picture_command(&[("scaling", "fullscreen"), ("sharpness", "sharp"), ("effect", "none")])));
    let full = shots.path().join("full.bin");
    assert!(bridge.command_ok(&format!("pocket_picture_shot 8 64 48 {}", full.display())));
    let (a, b) = (std::fs::read(&native).unwrap(), std::fs::read(&full).unwrap());
    assert!(a.len() > 64 * 48 && b.len() == a.len(), "two menu shots of the same size");
    assert_ne!(a, b, "the choice made with the menu on top shows in the next menu shot");
    assert!(std::fs::read_to_string(log.path()).unwrap().contains("menu shot 8: 64x48 by the renderer"), "the log says so");
    // Zoom (0.2) crops to the game: the shot says where it is, the picture without its black bands; fullscreen is the whole screen.
    let shot = |file: &Path, seq| pocket_ui::preview::wait_for_shot(file, seq, Duration::ZERO).expect("a menu shot");
    let (n, f) = (shot(&native, 7), shot(&full, 8));
    assert_eq!((n.pixels.w, n.pixels.h, f.pixels.w, f.pixels.h), (64, 48, 64, 48), "the picture is the screen's size");
    let (_, _, nw, nh) = n.game.expect("native: the game's rectangle");
    assert!(nw == 64 && nh < 48, "native 4x2 at 16x: the full width, black above and below ({nw}x{nh})");
    assert_eq!(f.game, Some((0, 0, 64, 48)), "fullscreen: the game is the whole screen");
}

/// The owner on update 5 (03.11.): a Picture choice made in the pause menu did nothing, neither behind the menu nor back in the game (update 3,
/// without the menu shot, applied it on the way back). The device's order: the game at native size, the menu on top, a menu shot, a
/// change (settings, then a shot as pocket-core sends them), the Picture page's preview, the menu goes, the game's next picture: drawn the
/// new way.
#[test]
fn a_picture_choice_made_in_the_pause_menu_holds_when_the_game_comes_back() {
    let dir = tempfile::tempdir().unwrap();
    let log = tempfile::NamedTempFile::new().unwrap();
    let shots = tempfile::tempdir().unwrap();
    let bridge = gl_bridge(None, "pbuffer", log.path(), dir);
    if std::fs::read_to_string(log.path()).unwrap().contains("GL failed") {
        eprintln!("no software GPU here, this test has nothing to check");
        return;
    }
    let px = |b: &Bridge, x: usize, y: usize| -> [u8; 3] { b.fb()[(y * W as usize + x) * 4..][..3].try_into().unwrap() };
    let mut game = Client::connect(&bridge.path("w"), "pocket-core");
    assert!(bridge.command_ok(&picture_command(&[("scaling", "native"), ("sharpness", "sharp"), ("effect", "none")])));
    game.show_size(4, 2, RED);
    wait_for("the picture at 16x", || px(&bridge, 32, 24) == RED_ON_FB[..3]);
    assert_eq!(px(&bridge, 2, 2), [0, 0, 0], "native: black in the corner");
    let mut ui = Client::connect(&bridge.path("w"), "pocket-ui");
    ui.show(0, GREEN);
    wait_for("the menu", || px(&bridge, 0, 0) == GREEN_ON_FB[..3]);
    let before = shots.path().join("before.bin");
    assert!(bridge.command_ok(&format!("pocket_picture_shot 1 64 48 {}", before.display())));
    assert!(bridge.command_ok(&picture_command(&[("scaling", "fullscreen"), ("sharpness", "sharp"), ("effect", "none")])));
    let after = shots.path().join("after.bin");
    assert!(bridge.command_ok(&format!("pocket_picture_shot 2 64 48 {}", after.display())));
    assert_ne!(std::fs::read(&before).unwrap(), std::fs::read(&after).unwrap(), "the menu shot shows the choice");
    assert_eq!(px(&bridge, 0, 0), GREEN_ON_FB[..3], "the menu stays on the screen");
    // The Picture page's live preview (`pocket_picture_preview`): the centre at 1:1 and the whole screen, by the same renderer. Fullscreen
    // fills the overview's corner with the picture; native leaves it black.
    let corner = |file: &Path| -> u32 {
        let (_, images) = pocket_ui::preview::decode(&std::fs::read(file).unwrap()).expect("a preview file");
        assert_eq!(images.len(), 2, "the crop and the overview");
        images[1].px[0] & 0xff_ffff
    };
    let full_preview = shots.path().join("full-preview.bin");
    assert!(bridge.command_ok(&format!("pocket_picture_preview 3 64 48 32 24 {}", full_preview.display())));
    assert!(bridge.command_ok(&picture_command(&[("scaling", "native"), ("sharpness", "sharp"), ("effect", "none")])));
    let native_preview = shots.path().join("native-preview.bin");
    assert!(bridge.command_ok(&format!("pocket_picture_preview 4 64 48 32 24 {}", native_preview.display())));
    assert_ne!(corner(&full_preview), 0, "fullscreen: the picture in the corner");
    assert_eq!(corner(&native_preview), 0, "native: black in the corner");
    assert!(std::fs::read_to_string(log.path()).unwrap().contains("pocket-fb: preview 4: "), "the log says so");
    assert!(bridge.command_ok(&picture_command(&[("scaling", "fullscreen"), ("sharpness", "sharp"), ("effect", "none")])));
    assert!(bridge.command_ok(&format!(r#"{UI} fullscreen disable; {GAMES} focus"#)));
    game.show_size(4, 2, RED);
    wait_for("the game back, over the whole screen", || px(&bridge, 2, 2) == RED_ON_FB[..3] && px(&bridge, 61, 45) == RED_ON_FB[..3]);
}

/// Over the game on the Brick (update 5: the FPS line never showed): pocket-core's overlay texts go to the bridge
/// (`pocket_overlay`), which draws them over the game it draws with the renderer, and takes them away again.
#[test]
fn over_the_game_is_drawn_by_the_bridge_over_the_picture() {
    let dir = tempfile::tempdir().unwrap();
    let log = tempfile::NamedTempFile::new().unwrap();
    let bridge = gl_bridge_sized((320, 240), None, "pbuffer", log.path(), dir);
    if std::fs::read_to_string(log.path()).unwrap().contains("GL failed") {
        eprintln!("no software GPU here, this test has nothing to check");
        return;
    }
    // The top of the screen, where the FPS line goes (above a native picture, which leaves it black): its pill and its light text.
    let lit = |b: &Bridge| b.fb().chunks_exact(4).take(320 * 80).filter(|p| p[0] > 0x80 && p[1] > 0x80 && p[2] > 0x80).count();
    let mut game = Client::connect(&bridge.path("w"), "pocket-core");
    assert!(bridge.command_ok(&picture_command(&[("scaling", "native"), ("sharpness", "sharp"), ("effect", "none")])));
    game.show_size(4, 2, RED);
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(lit(&bridge), 0, "nothing over the game yet");
    let fps = ["60.0 FPS".to_string(), String::new(), String::new(), String::new()];
    assert!(bridge.command_ok(&pocket_ui::brick_picture::overlay_command(&fps)));
    game.show_size(4, 2, RED);
    wait_for("the FPS line over the game", || lit(&bridge) > 20);
    assert!(bridge.command_ok(&pocket_ui::brick_picture::overlay_command(&Default::default())));
    game.show_size(4, 2, RED);
    wait_for("the line gone", || lit(&bridge) == 0);
    assert!(!bridge.command_ok("pocket_overlay fps=zz"), "texts that don't read are refused");
}

#[test]
fn without_the_gpu_the_bridge_takes_no_picture_settings() {
    let bridge = Bridge::start(32);
    assert!(!bridge.command_ok("pocket_shaders"));
    assert!(!bridge.command_ok(&picture_command(&[("effect", "crt")])));
}

/// What the player sees of every Picture choice in the pause menu, on the Brick's screen (1024 by 768) with a GBA picture (240 by 160):
/// the game frame read back from the screen before and after each change must differ, and the geometry must be what the choice says.
/// Mesa's software GPU on a pbuffer; the same renderer the Brick's GPU runs, so what the device can add is only its speed and colours.
#[test]
fn every_picture_choice_changes_the_game_frame() {
    const SW: usize = 1024;
    const SH: usize = 768;
    let dir = tempfile::tempdir().unwrap();
    let log = tempfile::NamedTempFile::new().unwrap();
    let bridge = gl_bridge_sized((SW as u32, SH as u32), None, "pbuffer", log.path(), dir);
    if std::fs::read_to_string(log.path()).unwrap().contains("GL failed") {
        eprintln!("no software GPU here, this test has nothing to check");
        return;
    }
    assert!(bridge.command_ok("pocket_shaders"));
    let mut game = Client::connect_pool(&bridge.path("w"), "pocket-core", 240 * 160 * 4);
    // Checkers of 8 pixels in two colours with a ramp in green, no black in it: the bounding box of what is not black is the picture.
    let mut pixels = Vec::with_capacity(240 * 160 * 4);
    for y in 0..160u32 {
        for x in 0..240u32 {
            let checker = ((x / 8) + (y / 8)) % 2 == 0;
            let (r, b) = if checker { (210u8, 70u8) } else { (70, 210) };
            pixels.extend_from_slice(&[b, 40 + (x * 150 / 240) as u8, r, 0]);
        }
    }
    game.show_pixels(240, 160, &pixels);
    let base: Vec<(&str, &str)> = vec![("scaling", "native"), ("sharpness", "sharp"), ("effect", "none"), ("frame", "none"), ("orientation", "normal")];
    let frames = tempfile::tempdir().unwrap();
    let command = |changes: &[(&str, &str)], turns: u32| {
        let mut values: BTreeMap<String, String> = base.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        values.extend(changes.iter().map(|(k, v)| (k.to_string(), v.to_string())));
        pocket_ui::brick_picture::Request { system: "gba".into(), aspect: 1.5, turns, frames_dirs: vec![frames.path().to_path_buf()], values }.command()
    };
    // The screen once it stopped changing.
    let screen = |bridge: &Bridge| {
        let mut last = bridge.fb();
        for _ in 0..40 {
            std::thread::sleep(Duration::from_millis(25));
            let now = bridge.fb();
            if now == last {
                return now;
            }
            last = now;
        }
        last
    };
    let lit = |p: &[u8], x: usize, y: usize| p[(y * SW + x) * 4..][..3].iter().any(|&c| c != 0);
    // The box of everything that is not black: (x0, y0, width, height).
    let bbox = |p: &[u8]| {
        let (mut x0, mut y0, mut x1, mut y1) = (SW, SH, 0, 0);
        for y in 0..SH {
            for x in 0..SW {
                if lit(p, x, y) {
                    (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x), y1.max(y));
                }
            }
        }
        if x1 < x0 { (0, 0, 0, 0) } else { (x0, y0, x1 + 1 - x0, y1 + 1 - y0) }
    };
    let mut seen: Vec<String> = Vec::new();
    let mut unchanged: Vec<String> = Vec::new();
    // A change is applied to the picture on show at once (the pause menu's `set`), then the screen is read back and compared with the base.
    // A frame is prepared on a thread and drawn with the game's next picture, which a running game sends sixty times a second.
    // `base` is what the change is compared with: a frame that is slow to prepare (a loaded machine, four tests at once) gets up to five
    // seconds of pictures to land on the screen before the choice counts as one that left it as it was.
    let apply = |bridge: &Bridge, game: &mut Client, changes: &[(&str, &str)], turns: u32, base: &[u8]| -> Vec<u8> {
        assert!(bridge.command_ok(&command(changes, turns)), "{changes:?} was refused");
        let mut now = Vec::new();
        for round in 0..36 {
            std::thread::sleep(Duration::from_millis(150));
            game.show_pixels(240, 160, &pixels);
            if round >= 2 {
                now = screen(bridge);
                if now != base {
                    break;
                }
            }
        }
        now
    };
    assert!(bridge.command_ok(&command(&[], 0)));
    let before = screen(&bridge);
    assert_eq!(bbox(&before), (32, 64, 960, 640), "Integer: 4x, centred, black around");
    let check = |what: &str, after: &[u8], before: &[u8], seen: &mut Vec<String>, unchanged: &mut Vec<String>| {
        let differing = before.iter().zip(after).filter(|(a, b)| a != b).count();
        seen.push(format!("{what}: {differing} bytes differ, picture box {:?}", bbox(after)));
        if differing == 0 {
            unchanged.push(what.to_string());
        }
    };
    // Scaling: whole steps, aspect, fullscreen.
    for (value, want) in [("integer-smaller", (152, 144, 720, 480)), ("aspect", (0, 42, 1024, 683)), ("fullscreen", (0, 0, 1024, 768))] {
        let after = apply(&bridge, &mut game, &[("scaling", value)], 0, &before);
        check(&format!("scaling {value}"), &after, &before, &mut seen, &mut unchanged);
        // One step down from 4x is 3x (720 by 480), centred.
        assert_eq!(bbox(&after), want, "scaling {value}");
    }
    // Sharpness and effects at 4x, where a pixel is four screen pixels wide: the edges and the rows differ.
    // Smooth pixels leaves these checkers as they are (it only rounds one-texel stair-steps); tests/picture_shaders.rs shows it on the GPU.
    // Crisp is Sharp at a whole-number scale (it scales up sharply first, then smooths what is left over): it shows at Aspect.
    let aspect = apply(&bridge, &mut game, &[("scaling", "aspect")], 0, &before);
    let crisp = apply(&bridge, &mut game, &[("scaling", "aspect"), ("sharpness", "crisp")], 0, &aspect);
    check("sharpness crisp (Aspect)", &crisp, &aspect, &mut seen, &mut unchanged);
    for (key, value) in [("sharpness", "soft"), ("effect", "grid"), ("effect", "simpletex"), ("effect", "pixeltrans"), ("effect", "phosphor"), ("effect", "scanlines"), ("effect", "crt"), ("effect", "trinitron"), ("effect", "softglow")] {
        let after = apply(&bridge, &mut game, &[(key, value)], 0, &before);
        check(&format!("{key} {value}"), &after, &before, &mut seen, &mut unchanged);
    }
    let grid = apply(&bridge, &mut game, &[("effect", "grid")], 0, &before);
    let lcd = apply(&bridge, &mut game, &[("effect", "grid"), ("lcd_colour", "on")], 0, &grid);
    check("lcd_colour on (under the LCD grid)", &lcd, &grid, &mut seen, &mut unchanged);
    let simpletex = apply(&bridge, &mut game, &[("effect", "simpletex")], 0, &before);
    let simpletex_lcd = apply(&bridge, &mut game, &[("effect", "simpletex"), ("lcd_colour", "on")], 0, &simpletex);
    check("lcd_colour on (under SimpleTex)", &simpletex_lcd, &simpletex, &mut seen, &mut unchanged);
    let pt = apply(&bridge, &mut game, &[("effect", "pixeltrans")], 0, &before);
    let pt_lcd = apply(&bridge, &mut game, &[("effect", "pixeltrans"), ("lcd_colour", "on")], 0, &pt);
    check("lcd_colour on (under Pixel Transparency)", &pt_lcd, &pt, &mut seen, &mut unchanged);
    let pt_subtle = apply(&bridge, &mut game, &[("effect", "pixeltrans"), ("pt_strength", "subtle"), ("lcd_colour", "on")], 0, &pt_lcd);
    check("pt_strength subtle (under Pixel Transparency)", &pt_subtle, &pt_lcd, &mut seen, &mut unchanged);
    let pt_strong = apply(&bridge, &mut game, &[("effect", "pixeltrans"), ("pt_strength", "strong"), ("lcd_colour", "on")], 0, &pt_lcd);
    check("pt_strength strong (under Pixel Transparency)", &pt_strong, &pt_lcd, &mut seen, &mut unchanged);
    // Frames (the picture leaves room at 4x): each one against no frame.
    let frames = ["auto", "ambient", "shell", "brick", "pocket", "clamshell", "wide", "gloss", "crt", "studio", "portable-tv", "woodgrain", "arcade", "glow"];
    for frame in frames {
        let after = apply(&bridge, &mut game, &[("frame", frame)], 0, &before);
        check(&format!("frame {frame}"), &after, &before, &mut seen, &mut unchanged);
    }
    for (key, values) in [("frame_colour", &["indigo", "clear-purple", "atomic-purple", "black", "white", "glacier"][..]), ("frame_brick", &["clear", "red", "yellow", "green", "black"]), ("frame_pocket", &["clear"]), ("frame_clamshell", &["cobalt", "flame", "graphite"])] {
        let frame = match key { "frame_colour" => "shell", "frame_brick" => "brick", "frame_pocket" => "pocket", _ => "clamshell" };
        let reference = apply(&bridge, &mut game, &[("frame", frame)], 0, &before);
        for v in values {
            let after = apply(&bridge, &mut game, &[("frame", frame), (key, v)], 0, &reference);
            check(&format!("{frame} {key} {v}"), &after, &reference, &mut seen, &mut unchanged);
        }
    }
    let reference = apply(&bridge, &mut game, &[("frame", "crt")], 0, &before);
    let after = apply(&bridge, &mut game, &[("frame", "crt"), ("frame_tv", "wood")], 0, &reference);
    check("crt frame_tv wood", &after, &reference, &mut seen, &mut unchanged);
    // Orientation: the picture stands up (taller than wide); a core's own turn does the same.
    for value in ["left", "right"] {
        let after = apply(&bridge, &mut game, &[("orientation", value)], 0, &before);
        check(&format!("orientation {value}"), &after, &before, &mut seen, &mut unchanged);
        let (_, _, w, h) = bbox(&after);
        assert!(h > w, "orientation {value}: {w} by {h}");
    }
    let after = apply(&bridge, &mut game, &[], 1, &before);
    check("core rotation 1", &after, &before, &mut seen, &mut unchanged);
    for line in &seen {
        eprintln!("PROOF {line}");
    }
    assert!(unchanged.is_empty(), "choices that left the screen as it was: {unchanged:?}");
}

/// docs/TRIMUI-BRICK-MORE.md: the card's `grim` stand-in takes the window on show from pocket-fb as a PNG (what the screenshot key, the pause
/// menu behind a standalone emulator and the web companion's screen view call), on stdout or in a file; nothing to take is exit 1.
#[test]
fn the_grim_stand_in_hands_over_the_window_on_show_as_a_png() {
    let bridge = Bridge::start(32);
    let grim = |args: &[&str]| {
        Command::new("sh")
            .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/deploy/brick/hwroot/usr/bin/grim"))
            .args(args)
            .env("BRICK_FB", env!("CARGO_BIN_EXE_pocket-fb"))
            .env("SWAYSOCK", bridge.path("i"))
            .env("XDG_RUNTIME_DIR", bridge.dir.path())
            .stderr(Stdio::null())
            .output()
            .unwrap()
    };
    assert_eq!(grim(&["-t", "png", "-"]).status.code(), Some(1), "no window yet: nothing to take");
    let mut ui = Client::connect(&bridge.path("w"), "pocket-ui");
    ui.show(0, RED);
    wait_for("the window on the screen", || bridge.pixel() == RED_ON_FB);
    let out = grim(&["-t", "png", "-"]);
    assert!(out.status.success());
    let mut reader = png::Decoder::new(&out.stdout[..]).read_info().expect("a PNG on stdout");
    let mut rgb = vec![0; reader.output_buffer_size()];
    let info = reader.next_frame(&mut rgb).unwrap();
    assert_eq!((info.width, info.height), (W, H));
    assert_eq!(&rgb[..3], [0xff, 0, 0], "red stays red (the shm bytes are blue, green, red)");
    let file = bridge.path("shot.png");
    assert!(grim(&[file.to_str().unwrap()]).status.success());
    assert_eq!(std::fs::read(&file).unwrap(), out.stdout, "the same picture in a file");
    let left: Vec<_> = std::fs::read_dir(bridge.dir.path()).unwrap().filter_map(|e| e.ok()).filter(|e| e.file_name().to_string_lossy().starts_with("grim-")).collect();
    assert!(left.is_empty(), "no temporary file is left behind");
}
