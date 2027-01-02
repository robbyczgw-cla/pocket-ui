//! A game's picture in the GPU's own memory (`pocket-fb --dmabuf`), over real sockets and real descriptors. `fixtures/dmabuf.c` stands
//! in for the GPU's driver, Mesa's software renderer draws; a machine without that fails here instead of passing with nothing checked.

use super::*;
use std::os::fd::RawFd;
use std::os::unix::fs::{FileExt, MetadataExt};

const DMABUF: &str = "zwp_linux_dmabuf_v1";
const XB24: u32 = u32::from_le_bytes(*b"XB24");
const AB24: u32 = u32::from_le_bytes(*b"AB24");
const PLAIN: [(&str, &str); 3] = [("scaling", "fullscreen"), ("sharpness", "sharp"), ("effect", "none")];

struct Rig {
    bridge: Bridge,
    /// The fixture's folder (`TEST_DMABUF`), with the library in it.
    gpu: tempfile::TempDir,
}

fn fixture(source: &str, out: &Path) {
    assert!(Command::new("cc").args(["-shared", "-fPIC", "-Wl,--no-as-needed", source, "-lEGL", "-ldl", "-o"]).arg(out).status().unwrap().success(), "{source}");
}

impl Rig {
    fn new(args: &[&str]) -> Rig {
        Rig::sized((W, H), args)
    }

    fn sized((w, h): (u32, u32), args: &[&str]) -> Rig {
        let (dir, gpu) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        fixture("tests/fixtures/dmabuf.c", &gpu.path().join("gpu.so"));
        std::fs::write(gpu.path().join("trace"), "").unwrap();
        std::fs::write(dir.path().join("fb"), vec![0x5au8; (w * h * 4) as usize]).unwrap();
        let child = Command::new(env!("CARGO_BIN_EXE_pocket-fb"))
            .arg("--wayland").arg(dir.path().join("w")).arg("--ipc").arg(dir.path().join("i"))
            .arg("--fb").arg(dir.path().join("fb")).args(["--mode", &format!("{w}x{h}x32"), "--gl", "--gl-window", "pbuffer"]).args(args)
            .env("EGL_PLATFORM", "surfaceless").env("LIBGL_ALWAYS_SOFTWARE", "1")
            .env("BRICK_EGL_LIB", gpu.path().join("gpu.so")).env("TEST_DMABUF", gpu.path())
            .stderr(std::fs::File::create(gpu.path().join("log")).unwrap())
            .spawn().unwrap();
        let rig = Rig { bridge: Bridge { child, dir }, gpu };
        wait_for("the sockets", || rig.bridge.path("w").exists() && rig.bridge.path("i").exists());
        // The sockets are there before the log is complete; an answer comes only after that.
        assert!(rig.bridge.command_ok("nop"));
        if !args.contains(&"--turn") {
            assert!(rig.log().contains("GL on a pbuffer window"), "this test needs Mesa's software GPU: {}", rig.log());
            assert_eq!(rig.log().contains("games may hand over GPU pictures"), args.contains(&"--dmabuf"), "{}", rig.log());
        }
        rig
    }

    fn log(&self) -> String {
        std::fs::read_to_string(self.gpu.path().join("log")).unwrap()
    }

    fn trace(&self) -> Vec<String> {
        std::fs::read_to_string(self.gpu.path().join("trace")).unwrap().lines().map(String::from).collect()
    }

    fn look(&self, pairs: &[(&str, &str)]) {
        assert!(self.bridge.command_ok(&picture_command(pairs)), "{pairs:?}");
    }

    /// A game's window that owns the picture and has the GPU buffers' interface.
    fn game(&self, pairs: &[(&str, &str)]) -> Game {
        let mut c = Client::connect_pool(&self.bridge.path("w"), "pocket-core", 320 * 240 * 4);
        self.look(pairs);
        let registry = c.registry();
        let dmabuf = c.new_id();
        let bind = [&4u32.to_le_bytes()[..], &string(DMABUF), &words(&[3, dmabuf])].concat();
        c.send(registry, 0, &bind);
        c.sync();
        Game { c, dmabuf }
    }

    /// A pixel of the screen as red, green, blue.
    fn at(&self, x: u32, y: u32) -> [u8; 3] {
        let at = ((y * W + x) * 4) as usize;
        let fb = self.bridge.fb();
        [fb[at + 2], fb[at + 1], fb[at]]
    }

    /// The game's picture as the pause menu gets it: its background, and the Picture page's two previews.
    fn views(&self) -> [Vec<u8>; 3] {
        let (menu, preview) = (self.gpu.path().join("menu.bin"), self.gpu.path().join("preview.bin"));
        assert!(self.bridge.command_ok(&format!("pocket_picture_shot 1 320 240 {}", menu.display())));
        assert!(self.bridge.command_ok(&format!("pocket_picture_preview 2 320 240 160 120 {}", preview.display())));
        let shot = pocket_ui::preview::wait_for_shot(&menu, 1, Duration::ZERO).unwrap().pixels;
        let (_, images) = pocket_ui::preview::decode(&std::fs::read(&preview).unwrap()).unwrap();
        [&shot, &images[0], &images[1]].map(|i| i.px.iter().flat_map(|p| p.to_le_bytes()).collect())
    }

    /// The bridge's descriptors for the memory called `name`.
    fn descriptors(&self, name: &str) -> usize {
        let all = std::fs::read_dir(format!("/proc/{}/fd", self.bridge.child.id())).unwrap();
        all.flatten().filter(|e| std::fs::read_link(e.path()).is_ok_and(|to| to.to_string_lossy().starts_with(&format!("/memfd:{name}")))).count()
    }
}

fn words(w: &[u32]) -> Vec<u8> {
    w.iter().flat_map(|v| v.to_le_bytes()).collect()
}

fn word(body: &[u8], i: usize) -> u32 {
    u32::from_le_bytes(body[i * 4..i * 4 + 4].try_into().unwrap())
}

fn message(obj: u32, op: u16, body: &[u8]) -> Vec<u8> {
    [&obj.to_le_bytes()[..], &op.to_le_bytes(), &((8 + body.len()) as u16).to_le_bytes(), body].concat()
}

fn send_fds(s: &UnixStream, data: &[u8], fds: &[RawFd]) {
    let mut control = [0u64; 32];
    let mut iov = libc::iovec { iov_base: data.as_ptr() as *mut _, iov_len: data.len() };
    let bytes = std::mem::size_of_val(fds) as u32;
    // SAFETY: the control buffer has room for up to 60 descriptors, all pointers live across the call.
    unsafe {
        let mut msg: libc::msghdr = std::mem::zeroed();
        msg.msg_iov = &mut iov;
        msg.msg_iovlen = 1;
        msg.msg_control = control.as_mut_ptr().cast();
        msg.msg_controllen = libc::CMSG_SPACE(bytes) as _;
        let c = libc::CMSG_FIRSTHDR(&msg);
        (*c).cmsg_level = libc::SOL_SOCKET;
        (*c).cmsg_type = libc::SCM_RIGHTS;
        (*c).cmsg_len = libc::CMSG_LEN(bytes) as _;
        std::ptr::copy_nonoverlapping(fds.as_ptr().cast::<u8>(), libc::CMSG_DATA(c), bytes as usize);
        assert_eq!(libc::sendmsg(s.as_raw_fd(), &msg, 0), data.len() as isize);
    }
}

impl Client {
    /// Everything the bridge said so far: object, opcode, body.
    fn heard(&mut self) -> Vec<(u32, u16, Vec<u8>)> {
        self.has_event(0, u16::MAX);
        let (mut at, mut all) = (0, Vec::new());
        while at + 8 <= self.events.len() {
            let head = word(&self.events[at..], 1);
            let size = (head >> 16) as usize;
            all.push((word(&self.events[at..], 0), head as u16, self.events[at + 8..at + size].to_vec()));
            at += size;
        }
        all
    }

    /// The bridge has done everything sent before this.
    fn sync(&mut self) {
        let cb = self.new_id();
        self.send(1, 0, &words(&[cb]));
        wait_for("the bridge's answer", || self.has_event(cb, 0));
    }

    /// A second look at the globals, as pocket-core takes it once the picture is its own.
    fn registry(&mut self) -> u32 {
        let id = self.new_id();
        self.send(1, 1, &words(&[id]));
        self.sync();
        id
    }

    /// Whether the bridge hung up.
    fn ended(&mut self) -> bool {
        let mut b = [0u8; 1];
        // SAFETY: one byte into a live buffer, left in the socket.
        let n = unsafe { libc::recv(self.s.as_raw_fd(), b.as_mut_ptr().cast(), 1, libc::MSG_PEEK | libc::MSG_DONTWAIT) };
        if n > 0 {
            self.has_event(0, u16::MAX);
        }
        n == 0 || (n < 0 && std::io::Error::last_os_error().kind() == std::io::ErrorKind::ConnectionReset)
    }
}

type Rgb = [u8; 3];

/// Red, green, blue and white quarters, each with a ramp so that no two rows or columns are alike.
fn quarters(w: u32, h: u32) -> Vec<Rgb> {
    (0..w * h).map(|i| {
        let (x, y) = (i % w, i / w);
        let ramp = (x * 40 / w + y * 40 / h) as u8;
        let on = 255 - ramp;
        match (x < w / 2, y < h / 2) {
            (true, true) => [on, ramp, 0],
            (false, true) => [0, on, ramp],
            (true, false) => [ramp, 0, on],
            (false, false) => [on, on, on],
        }
    }).collect()
}

fn flat(w: u32, h: u32, c: Rgb) -> Vec<Rgb> {
    vec![c; (w * h) as usize]
}

/// A picture's place in memory: rows of `stride` bytes from `offset`, the bottom one first when `flags` says so.
#[derive(Clone, Copy)]
struct Shape {
    w: u32,
    h: u32,
    stride: u32,
    offset: u32,
    format: u32,
    modifier: u64,
    flags: u32,
}

impl Shape {
    /// With room between the rows and before the first, as a GPU's memory has it.
    fn of(w: u32, h: u32) -> Shape {
        Shape { w, h, stride: w * 4 + 64, offset: 128, format: XB24, modifier: 0, flags: 0 }
    }

    fn bytes(&self, px: &[Rgb]) -> Vec<u8> {
        let mut out = vec![0x77u8; (self.offset + self.stride * self.h) as usize];
        for (i, [r, g, b]) in px.iter().enumerate() {
            let (x, y) = (i as u32 % self.w, i as u32 / self.w);
            let row = if self.flags == 1 { self.h - 1 - y } else { y };
            let at = (self.offset + row * self.stride + x * 4) as usize;
            out[at..at + 4].copy_from_slice(&[*r, *g, *b, 255]);
        }
        out
    }
}

fn memory(name: &str, bytes: &[u8]) -> std::fs::File {
    let name = std::ffi::CString::new(name).unwrap();
    // SAFETY: a valid name; the descriptor is ours.
    let file = std::fs::File::from(unsafe { OwnedFd::from_raw_fd(libc::memfd_create(name.as_ptr(), libc::MFD_CLOEXEC)) });
    file.write_all_at(bytes, 0).unwrap();
    file
}

struct Game {
    c: Client,
    dmabuf: u32,
}

impl Game {
    fn params(&mut self) -> u32 {
        let id = self.c.new_id();
        self.c.send(self.dmabuf, 1, &words(&[id]));
        id
    }

    fn add(&mut self, params: u32, plane: u32, fd: RawFd, s: &Shape) {
        let body = words(&[plane, s.offset, s.stride, (s.modifier >> 32) as u32, s.modifier as u32]);
        send_fds(&self.c.s, &message(params, 1, &body), &[fd]);
    }

    /// `create`'s answer: the new buffer, or None for `failed`.
    fn answer(&mut self, params: u32) -> Option<u32> {
        let mut said = None;
        wait_for("created or failed", || {
            said = self.c.heard().into_iter().find(|(o, _, _)| *o == params);
            said.is_some()
        });
        let (_, op, body) = said.unwrap();
        (op == 0).then(|| word(&body, 0))
    }

    fn create(&mut self, fd: RawFd, s: &Shape) -> Option<u32> {
        let params = self.params();
        self.add(params, 0, fd, s);
        self.c.send(params, 2, &words(&[s.w, s.h, s.format, s.flags]));
        let buffer = self.answer(params);
        self.c.send(params, 0, &[]);
        buffer
    }

    fn buffer(&mut self, s: Shape, px: &[Rgb]) -> u32 {
        self.create(memory("picture", &s.bytes(px)).as_raw_fd(), &s).expect("a buffer the bridge takes")
    }

    /// A buffer the GPU is still drawing.
    fn busy(&mut self, rig: &Rig, c: Rgb) -> Busy {
        let s = Shape::of(8, 6);
        let mut ends = [0; 2];
        // SAFETY: two new descriptors, owned from here on.
        let [read, write] = unsafe {
            assert_eq!(libc::pipe2(ends.as_mut_ptr(), libc::O_CLOEXEC), 0);
            ends.map(|fd| std::fs::File::from_raw_fd(fd))
        };
        std::fs::write(rig.gpu.path().join(read.metadata().unwrap().ino().to_string()), s.bytes(&flat(8, 6, c))).unwrap();
        Busy { id: self.create(read.as_raw_fd(), &s).unwrap(), write }
    }

    fn commit(&mut self, buffer: u32) {
        let surface = self.c.surface;
        self.c.send(surface, 1, &words(&[buffer, 0, 0]));
        self.c.send(surface, 9, &words(&[0, 0, 4096, 4096]));
        self.c.send(surface, 6, &[]);
    }

    /// `commit`, and the picture is on the screen when this returns.
    fn show(&mut self, buffer: u32) {
        let (surface, cb) = (self.c.surface, self.c.new_id());
        self.c.send(surface, 3, &words(&[cb]));
        self.commit(buffer);
        wait_for("the frame callback", || self.c.has_event(cb, 0));
    }

    /// The same picture the way games without this hand it over; returns its `wl_buffer`.
    fn show_shared(&mut self, w: u32, h: u32, px: &[Rgb]) -> u32 {
        let bytes: Vec<u8> = px.iter().flat_map(|[r, g, b]| [*b, *g, *r, 0]).collect();
        let cb = self.c.show_pixels(w, h, &bytes);
        wait_for("the frame callback", || self.c.has_event(cb, 0));
        cb - 1
    }

    /// The buffers that came back so far, in order.
    fn back(&mut self, of: &[u32]) -> Vec<u32> {
        self.c.sync();
        self.c.heard().into_iter().filter(|(o, op, _)| *op == 0 && of.contains(o)).map(|(o, _, _)| o).collect()
    }
}

/// A process beside this one with a window of its own: it made the connections (what the bridge goes by), this one speaks on them.
struct Neighbour {
    child: Child,
    c: Client,
    ipc: UnixStream,
}

impl Neighbour {
    fn new(bridge: &Bridge, app_id: &str) -> Neighbour {
        use std::os::unix::ffi::OsStrExt as _;
        use std::os::unix::process::CommandExt as _;
        let ends = ["w", "i"].map(|name| {
            // SAFETY: a new socket, owned from here on; a zeroed address is valid and longer than the path put into it.
            let (s, mut to) = unsafe {
                (UnixStream::from_raw_fd(libc::socket(libc::AF_UNIX, libc::SOCK_STREAM | libc::SOCK_CLOEXEC, 0)), std::mem::zeroed::<libc::sockaddr_un>())
            };
            let path = bridge.path(name);
            assert!(path.as_os_str().len() < to.sun_path.len());
            to.sun_family = libc::AF_UNIX as _;
            for (to, b) in to.sun_path.iter_mut().zip(path.as_os_str().as_bytes()) {
                *to = *b as _;
            }
            (s, to)
        });
        let connect = ends.each_ref().map(|(s, to)| (s.as_raw_fd(), *to));
        let mut sleep = Command::new("sleep");
        // SAFETY: only system calls on what was made before the fork.
        unsafe {
            sleep.arg("120").pre_exec(move || {
                for (fd, to) in &connect {
                    if libc::connect(*fd, std::ptr::from_ref(to).cast(), std::mem::size_of_val(to) as _) != 0 {
                        return Err(std::io::Error::last_os_error());
                    }
                }
                Ok(())
            });
        }
        let child = sleep.spawn().unwrap();
        let [(s, _), (ipc, _)] = ends;
        let bytes = W * H * 4 * 2;
        let file = memory("pool", &vec![0; bytes as usize]);
        // The ids: registry 2, the globals 3 to 5, then the window's own.
        let mut c = Client { s, next: 9, surface: 6, xdg: 7, top: 8, pool: 9, file, events: Vec::new() };
        c.send(1, 1, &words(&[2]));
        for (id, (name, iface, version)) in (3..).zip(ALWAYS) {
            c.send(2, 0, &[words(&[name]), string(iface), words(&[version, id])].concat());
        }
        c.send(3, 0, &words(&[c.surface]));
        c.send(5, 2, &words(&[c.xdg, c.surface]));
        c.send(c.xdg, 1, &words(&[c.top]));
        c.send(c.top, 3, &string(app_id));
        c.send(c.surface, 6, &[]);
        send_fds(&c.s, &message(4, 0, &words(&[c.pool, bytes])), &[c.file.as_raw_fd()]);
        wait_for("configure", || c.has_event(c.xdg, 0));
        Neighbour { child, c, ipc }
    }

    fn command_ok(&mut self, line: &str) -> bool {
        self.ipc.write_all(&[&b"i3-ipc"[..], &(line.len() as u32).to_ne_bytes(), &[0; 4], line.as_bytes()].concat()).unwrap();
        let mut head = [0u8; 14];
        self.ipc.read_exact(&mut head).unwrap();
        let mut said = vec![0; u32::from_ne_bytes(head[6..10].try_into().unwrap()) as usize];
        self.ipc.read_exact(&mut said).unwrap();
        ipc::all_succeeded(&said)
    }
}

impl Drop for Neighbour {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

struct Busy {
    id: u32,
    write: std::fs::File,
}

impl Busy {
    fn finish(&mut self) {
        self.write.write_all(b"f").unwrap();
    }
}

/// The largest difference of any channel.
fn apart(a: &[u8], b: &[u8]) -> u8 {
    assert_eq!(a.len(), b.len());
    a.chunks_exact(4).zip(b.chunks_exact(4)).flat_map(|(a, b)| (0..3).map(|i| a[i].abs_diff(b[i]))).max().unwrap()
}

fn close(got: Rgb, want: Rgb) -> bool {
    got.iter().zip(want).all(|(g, w)| g.abs_diff(w) <= 2)
}

const ALWAYS: [(u32, &str, u32); 3] = [(1, "wl_compositor", 4), (2, "wl_shm", 1), (3, "xdg_wm_base", 2)];

/// The bodies of a registry's `global` events.
fn globals(list: &[(u32, &str, u32)]) -> Vec<Vec<u8>> {
    list.iter().map(|(name, iface, version)| [words(&[*name]), string(iface), words(&[*version])].concat()).collect()
}

fn offered(c: &mut Client) -> Vec<Vec<u8>> {
    let registry = c.registry();
    c.heard().into_iter().filter(|(o, _, _)| *o == registry).map(|(_, op, body)| {
        assert_eq!(op, 0);
        body
    }).collect()
}

#[test]
fn without_the_flag_the_registry_is_as_before() {
    for args in [&[][..], &["--dmabuf", "--turn", "cw"]] {
        let rig = Rig::new(args);
        let mut c = Client::connect(&rig.bridge.path("w"), "pocket-core");
        let gpu = rig.bridge.command_ok(&picture_command(&PLAIN));
        assert_eq!(gpu, args.is_empty(), "a turned panel has no GPU path");
        assert_eq!(offered(&mut c), globals(&ALWAYS), "{args:?}: byte for byte");
        // And asking for it unoffered is what any unknown interface is.
        let (registry, id) = (c.registry(), c.new_id());
        c.send(registry, 0, &[words(&[4]), string(DMABUF), words(&[3, id])].concat());
        wait_for("the end of a client that binds what isn't there", || c.ended());
        assert!(rig.bridge.command_ok("nop"));
    }
}

#[test]
fn only_the_game_that_owns_the_picture_is_offered_gpu_buffers() {
    let rig = Rig::new(&["--dmabuf"]);
    let mut c = Client::connect(&rig.bridge.path("w"), "pocket-core");
    assert_eq!(offered(&mut c), globals(&ALWAYS), "nobody's picture yet");
    let other = Command::new(env!("CARGO_BIN_EXE_pocket-fb")).args(["--ipc-send", rig.bridge.path("i").to_str().unwrap(), &picture_command(&PLAIN)]).output().unwrap();
    assert!(other.status.success(), "{other:?}");
    assert_eq!(offered(&mut c), globals(&ALWAYS), "another process's picture");
    rig.look(&PLAIN);
    let mut with = ALWAYS.to_vec();
    with.push((4, DMABUF, 3));
    assert_eq!(offered(&mut c), globals(&with), "its own");

    let mut game = rig.game(&PLAIN);
    let dmabuf = game.dmabuf;
    let said: Vec<_> = game.c.heard().into_iter().filter(|(o, _, _)| *o == dmabuf).map(|(_, op, body)| (op, body)).collect();
    let linear = |f: u32| (1, words(&[f, 0, 0]));
    assert_eq!(said, [(0, words(&[XB24])), (0, words(&[AB24])), linear(XB24), linear(AB24)]);
}

#[test]
fn a_gpu_buffer_shows_its_colours_upright() {
    let rig = Rig::new(&["--dmabuf"]);
    let mut game = rig.game(&PLAIN);
    let px = quarters(8, 6);
    // One allocation for the largest picture, a smaller one in its first rows, either way up.
    let big = Shape { stride: 16 * 4 + 64, offset: 0, ..Shape::of(8, 6) };
    for (name, s) in [("top row first", big), ("bottom row first", Shape { flags: 1, ..big }), ("with an alpha channel", Shape { format: AB24, ..Shape::of(8, 6) })] {
        let black = game.buffer(Shape::of(8, 6), &flat(8, 6, [0, 0, 0]));
        game.show(black);
        assert_eq!(rig.at(20, 20), [0, 0, 0]);
        let mut bytes = s.bytes(&px);
        bytes.resize((s.offset + s.stride * 12) as usize, 0xee);
        let b = game.create(memory("larger", &bytes).as_raw_fd(), &s).unwrap();
        game.show(b);
        for (x, y) in [(0, 0), (7, 0), (0, 5), (7, 5), (3, 2), (4, 3)] {
            let (got, want) = (rig.at(x * 8 + 4, y * 8 + 4), px[(y * 8 + x) as usize]);
            assert!(close(got, want), "{name}: pixel ({x}, {y}) is {got:?}, wanted {want:?}");
        }
    }
    // A client that doesn't wait for the answer (`create_immed`) names the buffer itself.
    let s = Shape::of(8, 6);
    let (params, id) = (game.params(), game.c.new_id());
    game.add(params, 0, memory("at once", &s.bytes(&flat(8, 6, [10, 200, 90]))).as_raw_fd(), &s);
    game.c.send(params, 3, &words(&[id, s.w, s.h, s.format, s.flags]));
    game.show(id);
    assert!(close(rig.at(30, 30), [10, 200, 90]));
    let count = |what: &str| rig.trace().iter().filter(|l| l.split(' ').next() == Some(what)).count();
    assert!(count("image") >= 7);
    assert_eq!(count("image"), count("image-gone"), "the driver's images go as soon as the texture has the memory");
}

#[test]
fn every_look_draws_a_gpu_buffer_like_a_shared_one() {
    let rig = Rig::sized((320, 240), &["--dmabuf"]);
    let mut game = rig.game(&PLAIN);
    let (w, h) = (96, 64);
    let px = quarters(w, h);
    let other: Vec<Rgb> = px.iter().map(|[r, g, b]| [*b, *r, *g]).collect();
    let buffers = [0, 1].map(|flags| game.buffer(Shape { flags, ..Shape::of(w, h) }, &px));
    let mut looks: Vec<Vec<(&str, &str)>> = Vec::new();
    for sharpness in ["sharp", "crisp", "soft"] {
        looks.push(vec![("scaling", "aspect"), ("sharpness", sharpness)]);
    }
    for effect in ["grid", "simpletex", "pixeltrans", "phosphor", "scanlines", "crt", "trinitron", "softglow"] {
        looks.push(vec![("scaling", "native"), ("effect", effect)]);
    }
    for frame in ["shell", "brick", "crt", "arcade", "glow", "ambient"] {
        looks.push(vec![("scaling", "integer-smaller"), ("frame", frame)]);
    }
    looks.push(vec![("scaling", "native"), ("orientation", "left")]);
    looks.push(vec![("scaling", "integer-smaller"), ("frame", "ambient"), ("effect", "crt")]);
    for look in looks {
        rig.look(&[("scaling", look[0].1), ("effect", "none"), ("frame", "none")]);
        game.show_shared(w, h, &px);
        let plain = rig.bridge.fb();
        rig.look(&look);
        // A frame is prepared on a thread and the Ambient light settles over some pictures.
        let mut shared = Vec::new();
        for round in 0..200 {
            game.show_shared(w, h, &px);
            let was = std::mem::replace(&mut shared, rig.bridge.fb());
            if round > 8 && was == shared && (look[1].0 != "frame" || shared != plain) {
                break;
            }
            std::thread::sleep(Duration::from_millis(3));
        }
        assert!(look[1].0 != "frame" || shared != plain, "{look:?} draws no frame");
        for (flags, b) in buffers.iter().enumerate() {
            for _ in 0..3 {
                game.show_shared(w, h, &other);
            }
            assert!(apart(&rig.bridge.fb(), &shared) > 60, "{look:?}: another picture in between");
            let mut diff = 255;
            for _ in 0..100 {
                game.show(*b);
                diff = apart(&rig.bridge.fb(), &shared);
                if diff <= 3 {
                    break;
                }
            }
            assert!(diff <= 3, "{look:?}, flags {flags}: up to {diff} away from the shared picture");
        }
    }
}

/// The CRT look reads a copy of the picture, with mipmaps. The game's first picture may well be a GPU buffer: nothing in shared memory
/// made room for that copy before.
#[test]
fn the_first_picture_under_a_look_that_copies_it() {
    let rig = Rig::sized((320, 240), &["--dmabuf"]);
    let mut game = rig.game(&[("scaling", "native"), ("effect", "crt")]);
    let px = quarters(96, 64);
    let b = game.buffer(Shape::of(96, 64), &px);
    game.show(b);
    let first = rig.bridge.fb();
    game.show_shared(96, 64, &px);
    let shared = rig.bridge.fb();
    assert!(shared.chunks_exact(4).any(|p| p[..3] != [0; 3]), "a picture at all");
    let diff = apart(&first, &shared);
    assert!(diff <= 3, "up to {diff} away from the shared picture");
}

/// The pause menu's background and the Picture page's previews are drawn beside the screen. A look that copies the picture first must
/// come back to them from the copy.
#[test]
fn the_menus_views_of_a_gpu_buffer_are_those_of_a_shared_one() {
    let rig = Rig::sized((320, 240), &["--dmabuf"]);
    let mut game = rig.game(&PLAIN);
    let px = quarters(96, 64);
    let other: Vec<Rgb> = px.iter().map(|[r, g, b]| [*b, *r, *g]).collect();
    let buffer = game.buffer(Shape { flags: 1, ..Shape::of(96, 64) }, &px);
    for look in [[("scaling", "native"), ("effect", "crt")], [("scaling", "native"), ("effect", "softglow")], [("scaling", "integer-smaller"), ("frame", "ambient")]] {
        rig.look(&look);
        game.show_shared(96, 64, &px);
        let shared = rig.views();
        game.show_shared(96, 64, &other);
        assert!(apart(&rig.views()[0], &shared[0]) > 60, "{look:?}: another picture in between");
        game.show(buffer);
        for (what, (got, want)) in ["menu shot", "preview", "overview"].iter().zip(rig.views().iter().zip(&shared)) {
            let diff = apart(got, want);
            assert!(diff <= 3, "{look:?}, {what}: up to {diff} away from the shared picture");
        }
    }
}

/// pocket-ui and pocket-core each say their Soft look once, when it changes: neither may take the other's away, and the end of one
/// leaves the other's.
#[test]
fn each_process_keeps_its_own_soft_look() {
    const MENU: (&str, Rgb) = ("pocket_tint 65536 52429 32768", [200, 160, 100]);
    const CHANGED: (&str, Rgb) = ("pocket_tint 52429 32768 65536", [160, 100, 200]);
    const GAME: (&str, Rgb) = ("pocket_tint 32768 65536 52429", [100, 200, 160]);
    let rig = Rig::new(&["--dmabuf"]);
    let shows = |what: &str, want: Rgb| wait_for(what, || close(rig.at(30, 20), want));
    let mut menu = Neighbour::new(&rig.bridge, "pocket-ui");
    assert!(menu.command_ok(MENU.0));
    menu.c.show(0, 0xc8_c8c8);
    shows("the menu's look", MENU.1);
    let mut game = rig.game(&PLAIN);
    let grey = |game: &mut Game| game.buffer(Shape::of(8, 6), &flat(8, 6, [200; 3]));
    let picture = grey(&mut game);
    assert!(rig.bridge.command_ok(GAME.0));
    game.show(picture);
    shows("the game's look", GAME.1);
    assert!(rig.bridge.command_ok(&format!("{UI} focus")));
    shows("the menu's look after the game said its own", MENU.1);
    assert!(menu.command_ok(CHANGED.0));
    menu.c.show(1, 0xc8_c8c8);
    shows("the menu's new look", CHANGED.1);
    let file = rig.gpu.path().join("shot.bin");
    assert!(rig.bridge.command_ok(&format!("pocket_picture_shot 1 64 48 {}", file.display())));
    let shot = pocket_ui::preview::wait_for_shot(&file, 1, Duration::ZERO).unwrap().pixels;
    let [b, g, r, _] = shot.px[shot.px.len() / 2].to_le_bytes();
    assert!(close([r, g, b], GAME.1), "the game behind the menu: {:?}", [r, g, b]);
    assert!(rig.bridge.command_ok(&format!("{GAMES} focus")));
    shows("the game's look after the menu changed its own", GAME.1);
    drop(game);
    shows("the menu's look after the game's end", CHANGED.1);

    // The game's look went with its last window, not with one of two.
    let mut game = rig.game(&PLAIN);
    let picture = grey(&mut game);
    game.show(picture);
    shows("a game that has said nothing", [200; 3]);
    assert!(rig.bridge.command_ok(GAME.0));
    drop(Client::connect(&rig.bridge.path("w"), "pocket-core"));
    rig.look(&PLAIN);
    game.show(picture);
    shows("the game's look after its other window's end", GAME.1);
    drop(menu);
    assert!(rig.bridge.command_ok("nop"));
    game.show(picture);
    shows("the game's look after the menu's end", GAME.1);
}

/// `pocket_quiet`: the driver is not asked for anything until the wake. A game that wants a buffer meanwhile hears `created` then, not
/// `failed` now, which would send it back to shared memory for good.
#[test]
fn the_quiet_keeps_gpu_buffers_for_the_wake() {
    let rig = Rig::new(&["--dmabuf"]);
    let mut game = rig.game(&PLAIN);
    let [red, green] = [[255, 0, 0], [0, 255, 0]].map(|c| game.buffer(Shape::of(8, 6), &flat(8, 6, c)));
    game.show(red);
    game.show(green);
    assert!(rig.bridge.command_ok("pocket_quiet on"));
    let before = rig.trace();
    game.c.send(red, 0, &[]);
    let (s, params) = (Shape::of(8, 6), game.params());
    game.add(params, 0, memory("asleep", &s.bytes(&flat(8, 6, [0, 0, 255]))).as_raw_fd(), &s);
    game.c.send(params, 2, &words(&[s.w, s.h, s.format, 0]));
    for _ in 0..3 {
        assert!(rig.bridge.command_ok("nop"));
    }
    assert_eq!(rig.trace(), before, "no texture made or deleted in the quiet");
    assert!(!game.c.heard().iter().any(|(o, _, _)| *o == params), "no answer yet");
    assert!(rig.bridge.command_ok("pocket_quiet off"));
    let blue = game.answer(params).expect("a buffer after the wake");
    game.show(blue);
    assert_eq!(rig.at(30, 20), [0, 0, 255]);
    wait_for("the destroyed buffer's texture to go", || rig.trace().iter().any(|l| l.starts_with("texture-gone ")));
}

#[test]
fn the_soft_look_tints_a_gpu_buffer_once() {
    let rig = Rig::new(&["--dmabuf"]);
    let mut game = rig.game(&PLAIN);
    let grey = game.buffer(Shape::of(8, 6), &flat(8, 6, [200; 3]));
    game.show(grey);
    assert_eq!(rig.at(30, 20), [200; 3]);
    assert!(rig.bridge.command_ok("pocket_tint 65536 52429 32768"));
    // The menu's background follows before the next picture does.
    let file = rig.gpu.path().join("shot.bin");
    assert!(rig.bridge.command_ok(&format!("pocket_picture_shot 1 64 48 {}", file.display())));
    let shot = pocket_ui::preview::wait_for_shot(&file, 1, Duration::ZERO).unwrap().pixels;
    let [b, g, r, _] = shot.px[shot.px.len() / 2].to_le_bytes();
    assert!(close([r, g, b], [200, 160, 100]), "menu shot: {:?}", [r, g, b]);
    for _ in 0..2 {
        game.show(grey);
        assert!(close(rig.at(30, 20), [200, 160, 100]), "tinted once: {:?}", rig.at(30, 20));
        // pocket-core has the look in its shared pictures already: as they come.
        game.show_shared(8, 6, &flat(8, 6, [200, 160, 100]));
        assert!(close(rig.at(30, 20), [200, 160, 100]), "not a second time: {:?}", rig.at(30, 20));
    }
}

#[test]
fn an_unfinished_buffer_leaves_the_bridge_answering() {
    let rig = Rig::new(&["--dmabuf"]);
    let mut game = rig.game(&PLAIN);
    let red = game.buffer(Shape::of(8, 6), &flat(8, 6, [255, 0, 0]));
    game.show(red);
    let (mut green, mut blue) = (game.busy(&rig, [0, 255, 0]), game.busy(&rig, [0, 0, 255]));
    game.commit(green.id);
    game.commit(blue.id);
    // The later one is done first: it can't overtake, and the bridge sleeps meanwhile instead of asking again and again.
    blue.finish();
    let ids = [red, green.id, blue.id];
    assert_eq!(game.back(&ids), [0u32; 0], "nothing is given back for a picture that isn't there yet");
    let ticks = || {
        let stat = std::fs::read_to_string(format!("/proc/{}/stat", rig.bridge.child.id())).unwrap();
        let fields: Vec<&str> = stat[stat.rfind(')').unwrap() + 2..].split(' ').collect();
        fields[11].parse::<u64>().unwrap() + fields[12].parse::<u64>().unwrap()
    };
    let before = ticks();
    std::thread::sleep(Duration::from_millis(600));
    assert!(ticks() - before < 12, "the bridge spins while it waits");
    let t = Instant::now();
    assert!(rig.bridge.command_ok("pocket_gpu"));
    assert!(t.elapsed() < Duration::from_secs(2), "the IPC waited {:?}", t.elapsed());
    assert_eq!(rig.at(30, 20), [255, 0, 0], "the last finished picture stays");
    green.finish();
    wait_for("the newest picture", || rig.at(30, 20) == [0, 0, 255]);
    assert_eq!(game.back(&ids), [green.id, red], "the one left out goes back first, then the one shown before");
}

#[test]
fn every_buffer_comes_back_once() {
    let rig = Rig::new(&["--dmabuf"]);
    let mut ui = Client::connect(&rig.bridge.path("w"), "pocket-ui");
    let cb = ui.show(0, GREEN);
    wait_for("the UI", || ui.has_event(cb, 0));
    let mut game = rig.game(&PLAIN);
    let ids: Vec<u32> = (0..6u8).map(|i| game.buffer(Shape::of(8, 6), &flat(8, 6, [i * 40; 3]))).collect();
    let [a, b, c, d, e, f] = ids[..] else { unreachable!() };
    for id in [a, b, c] {
        game.show(id);
    }
    assert_eq!(game.back(&ids), [a, b]);
    assert!(rig.bridge.command_ok("output * power off"));
    game.commit(d);
    assert_eq!(game.back(&ids), [a, b, c], "on a dark screen too");
    game.commit(e);
    assert_eq!(game.back(&ids), [a, b, c, d]);
    assert!(rig.bridge.command_ok("output * power on"));
    assert!(rig.bridge.command_ok(&format!("{UI} focus")));
    game.commit(f);
    assert_eq!(game.back(&ids), [a, b, c, d, e], "and with another window on it");
    assert!(rig.bridge.command_ok(&format!("{GAMES} focus")));

    // More pictures than the bridge keeps waiting: the oldest go back unseen, the client goes on.
    let mut busy: Vec<Busy> = (0..5u8).map(|i| game.busy(&rig, [0, 0, 100 + i * 30])).collect();
    let q: Vec<u32> = busy.iter().map(|b| b.id).collect();
    for id in &q {
        game.commit(*id);
    }
    let all = [ids.clone(), q.clone()].concat();
    let at = game.back(&ids).len();
    assert_eq!(game.back(&all)[at..], [q[0], q[1]]);
    for b in busy.iter_mut().rev() {
        b.finish();
    }
    wait_for("the newest of them", || close(rig.at(30, 20), [0, 0, 220]));
    assert_eq!(game.back(&all)[at..], [q[0], q[1], q[2], q[3], f]);
    game.show(q[4]);
    assert_eq!(game.back(&all).len(), all.len() - 1, "the same picture again is no reason to give it back");

    // A shared picture lets go of all: the one on show and the one waiting.
    let mut late = game.busy(&rig, [9; 3]);
    game.commit(late.id);
    let shared = game.show_shared(8, 6, &flat(8, 6, [255; 3]));
    assert_eq!(rig.at(30, 20), [255; 3]);
    let all = [all, vec![late.id]].concat();
    assert_eq!(game.back(&all)[all.len() - 2..], [late.id, q[4]]);
    late.finish();
    game.show(a);
    assert_eq!(game.back(&[shared]), [shared], "and the shared one comes back for the next GPU picture");

    // An id the client uses for something else by now hears nothing about the buffer it had.
    let s = Shape::of(8, 6);
    let (params, id) = (game.params(), game.c.new_id());
    game.add(params, 0, memory("reused", &s.bytes(&flat(8, 6, [50; 3]))).as_raw_fd(), &s);
    game.c.send(params, 3, &words(&[id, s.w, s.h, s.format, 0]));
    game.show(id);
    game.c.send(id, 0, &[]);
    let (pool, cb) = (game.c.pool, game.c.new_id());
    game.c.send(pool, 0, &words(&[id, 0, 8, 6, 32, 1]));
    game.c.send(game.c.surface, 3, &words(&[cb]));
    assert_eq!(rig.at(30, 20), [50; 3], "destroyed, and still on the screen");
    game.show(b);
    assert_eq!(game.back(&[id]), [0u32; 0]);
    assert_eq!(game.back(&all).iter().filter(|i| **i == a).count(), 2, "shown twice, back twice");
}

#[test]
fn the_screenshot_of_a_gpu_picture() {
    let rig = Rig::new(&["--dmabuf"]);
    let mut game = rig.game(&PLAIN);
    let px = quarters(8, 6);
    let first = game.buffer(Shape::of(8, 6), &flat(8, 6, [255, 0, 0]));
    game.show(first);
    let png = rig.gpu.path().join("shot.png");
    let grab = |want: &[Rgb], what: &str| {
        assert!(rig.bridge.command_ok(&format!("pocket_grab {}", png.display())), "{what}");
        let mut reader = png::Decoder::new(std::fs::File::open(&png).unwrap()).read_info().unwrap();
        let mut rgb = vec![0; reader.output_buffer_size()];
        let info = reader.next_frame(&mut rgb).unwrap();
        assert_eq!((info.width, info.height), (8, 6), "{what}: the picture's own size");
        assert_eq!(rgb[..info.buffer_size()], want.concat(), "{what}");
    };
    grab(&flat(8, 6, [255, 0, 0]), "red");
    for flags in [0, 1] {
        let b = game.buffer(Shape { flags, ..Shape::of(8, 6) }, &px);
        game.show(b);
        grab(&px, "the quarters");
    }
    // The renderer has a copy of its own under this look; the screenshot is the game's picture all the same.
    rig.look(&[("scaling", "fullscreen"), ("effect", "crt")]);
    grab(&px, "under the CRT look");
    rig.look(&PLAIN);

    // The pause menu over it. The game's last picture came after that, and the buffer drawn last is gone.
    let old = game.buffer(Shape::of(8, 6), &flat(8, 6, [255, 0, 0]));
    game.show(old);
    let mut ui = Client::connect(&rig.bridge.path("w"), "pocket-ui");
    let cb = ui.show(0, GREEN);
    wait_for("the menu", || ui.has_event(cb, 0));
    let new = game.buffer(Shape { flags: 1, ..Shape::of(8, 6) }, &px);
    game.commit(new);
    assert_eq!(game.back(&[old]), [old]);
    game.c.send(old, 0, &[]);
    game.c.sync();
    let (menu, preview) = (rig.gpu.path().join("menu.bin"), rig.gpu.path().join("preview.bin"));
    assert!(rig.bridge.command_ok(&format!("pocket_picture_shot 1 64 48 {}", menu.display())));
    let shot = pocket_ui::preview::wait_for_shot(&menu, 1, Duration::ZERO).unwrap().pixels;
    assert!(rig.bridge.command_ok(&format!("pocket_picture_preview 2 64 48 64 48 {}", preview.display())));
    let (_, images) = pocket_ui::preview::decode(&std::fs::read(&preview).unwrap()).unwrap();
    for (what, image) in [("menu shot", &shot), ("preview", &images[0])] {
        assert_eq!((image.w, image.h), (64, 48));
        for (x, y) in [(0, 0), (7, 0), (0, 5), (7, 5)] {
            let [b, g, r, _] = image.px[((y * 8 + 4) * 64 + x * 8 + 4) as usize].to_le_bytes();
            assert!(close([r, g, b], px[(y * 8 + x) as usize]), "{what} ({x}, {y}): {:?}", [r, g, b]);
        }
    }
    assert_eq!(rig.at(30, 20), [0, 255, 0], "the menu stays on the screen");
}

#[test]
fn a_refused_import_says_failed() {
    let rig = Rig::new(&["--dmabuf"]);
    let mut game = rig.game(&PLAIN);
    let red = game.buffer(Shape::of(8, 6), &flat(8, 6, [255, 0, 0]));
    game.show(red);
    std::fs::write(rig.gpu.path().join("refuse"), "").unwrap();
    let s = Shape::of(8, 6);
    let bytes = s.bytes(&flat(8, 6, [0, 255, 0]));
    assert_eq!(game.create(memory("no", &bytes).as_raw_fd(), &s), None);
    // The client that didn't wait finds out by what it doesn't see: the last picture stays.
    let (params, id) = (game.params(), game.c.new_id());
    game.add(params, 0, memory("no", &bytes).as_raw_fd(), &s);
    game.c.send(params, 3, &words(&[id, s.w, s.h, s.format, 0]));
    for _ in 0..3 {
        game.show(id);
    }
    assert_eq!(rig.at(30, 20), [255, 0, 0]);
    assert!(!rig.bridge.command_ok(&format!("pocket_grab {}", rig.gpu.path().join("x.png").display())));
    assert_eq!(rig.log().matches("a GPU picture was refused").count(), 1, "said once: {}", rig.log());
    // It goes on the old way, and the GPU's way is open again when the driver is.
    game.show_shared(8, 6, &flat(8, 6, [0, 0, 255]));
    assert_eq!(rig.at(30, 20), [0, 0, 255]);
    std::fs::remove_file(rig.gpu.path().join("refuse")).unwrap();
    let green = game.create(memory("yes", &bytes).as_raw_fd(), &s).unwrap();
    game.show(green);
    assert_eq!(rig.at(30, 20), [0, 255, 0]);
    assert!(rig.bridge.command_ok("pocket_gpu"), "a refused picture is no reason to give the GPU up");
}

#[test]
fn a_dead_client_leaves_no_descriptors() {
    let rig = Rig::new(&["--dmabuf"]);
    let name = format!("ends-with-its-game-{}", std::process::id());
    let mut game = rig.game(&PLAIN);
    let s = Shape::of(8, 6);
    let make = |game: &mut Game| game.create(memory(&name, &s.bytes(&flat(8, 6, [1, 2, 3]))).as_raw_fd(), &s).unwrap();
    let ids: Vec<u32> = (0..4).map(|_| make(&mut game)).collect();
    game.show(ids[0]);
    game.show(ids[1]);
    // Described and never made into a buffer.
    let params = game.params();
    game.add(params, 0, memory(&name, &[0; 4096]).as_raw_fd(), &s);
    game.c.sync();
    assert_eq!(rig.descriptors(&name), 5);
    // The client's own way to give them up: one off the screen closes at once, the one on it with the next picture.
    for id in [ids[0], ids[1]] {
        game.c.send(id, 0, &[]);
    }
    game.c.sync();
    assert_eq!(rig.descriptors(&name), 4);
    game.show(ids[2]);
    wait_for("the descriptor of the picture before", || rig.descriptors(&name) == 3);
    // One waits for a GPU that never finishes.
    let busy = game.busy(&rig, [0; 3]);
    game.commit(busy.id);
    game.commit(ids[3]);
    game.c.sync();
    drop(game);
    wait_for("no descriptor of a game that is gone", || rig.descriptors(&name) == 0);
    wait_for("its textures to go", || {
        let t = rig.trace();
        t.iter().filter(|l| l.starts_with("texture ")).count() == t.iter().filter(|l| l.starts_with("texture-gone ")).count()
    });
}

#[test]
fn bad_buffer_requests_do_not_take_the_bridge_down() {
    let rig = Rig::new(&["--dmabuf"]);
    let name = format!("bad-{}", std::process::id());
    let s = Shape::of(8, 6);
    let file = memory(&name, &s.bytes(&flat(8, 6, [1, 2, 3])));
    let fd = file.as_raw_fd();
    let mut game = rig.game(&PLAIN);
    // What this bridge doesn't take is refused, and the client may try something else.
    for (what, bad) in [
        ("no width", Shape { w: 0, ..s }),
        ("wider than any screen", Shape { w: 5000, stride: 20000, ..s }),
        ("rows that overlap", Shape { stride: 8 * 4 - 4, ..s }),
        ("rows between pixels", Shape { stride: 8 * 4 + 2, ..s }),
        ("a height past the memory", Shape { h: 7, ..s }),
        ("an offset past the memory", Shape { offset: 132, ..s }),
        ("an end past every number", Shape { offset: u32::MAX, stride: u32::MAX - 3, h: 4096, ..s }),
        ("blue first", Shape { format: u32::from_le_bytes(*b"XR24"), ..s }),
        ("tiled", Shape { modifier: 1 << 56 | 1, ..s }),
        ("interlaced", Shape { flags: 2, ..s }),
    ] {
        assert_eq!(game.create(fd, &bad), None, "{what}");
    }
    let params = game.params();
    game.add(params, 0, fd, &s);
    game.add(params, 1, fd, &s);
    game.c.send(params, 2, &words(&[s.w, s.h, s.format, 0]));
    assert_eq!(game.answer(params), None, "two planes");
    assert_eq!(rig.descriptors(&name), 0, "nothing kept of what was refused");
    // At most sixteen at once, whatever the client does with them.
    let many: Vec<u32> = (0..16).map(|_| game.create(fd, &s).unwrap()).collect();
    assert_eq!(game.create(fd, &s), None, "one too many");
    game.c.send(many[0], 0, &[]);
    assert!(game.create(fd, &s).is_some(), "room again");
    drop(game);

    // What breaks the protocol ends that client, and only that one.
    let mut ui = Client::connect(&rig.bridge.path("w"), "pocket-ui");
    let cb = ui.show(0, GREEN);
    wait_for("the UI", || ui.has_event(cb, 0));
    type Bad = fn(&mut Game, RawFd, &Shape);
    let bad: [(&str, Bad); 8] = [
        ("the same plane twice", |g, fd, s| { let p = g.params(); g.add(p, 0, fd, s); g.add(p, 0, fd, s); }),
        ("a fifth plane", |g, fd, s| { let p = g.params(); g.add(p, 4, fd, s); }),
        ("no plane", |g, _, s| { let p = g.params(); g.c.send(p, 2, &words(&[s.w, s.h, s.format, 0])); }),
        ("a plane without its descriptor", |g, _, s| { let p = g.params(); g.c.send(p, 1, &words(&[0, s.offset, s.stride, 0, 0])); }),
        ("params used twice", |g, fd, s| { let p = g.params(); g.add(p, 0, fd, s); for _ in 0..2 { g.c.send(p, 2, &words(&[s.w, s.h, s.format, 0])); } }),
        ("half a request", |g, fd, _| { let p = g.params(); send_fds(&g.c.s, &message(p, 1, &[0; 8]), &[fd]); }),
        ("a request of version 4", |g, _, _| { let id = g.c.new_id(); g.c.send(g.dmabuf, 2, &words(&[id])); }),
        ("more descriptors than a message holds", |g, fd, _| { let cb = g.c.new_id(); send_fds(&g.c.s, &message(1, 0, &words(&[cb])), &[fd; 29]); }),
    ];
    for (what, send) in bad {
        let mut game = rig.game(&PLAIN);
        send(&mut game, fd, &s);
        wait_for(what, || game.c.ended());
        assert!(rig.bridge.command_ok("pocket_gpu"), "{what}");
    }
    wait_for("no descriptor of theirs", || rig.descriptors(&name) == 0);
    let cb = ui.show(1, BLUE);
    wait_for("the UI goes on", || ui.has_event(cb, 0));
}

/// The libraries put up to 28 descriptors into one message. The bridge had room for 20: the rest were dropped, and every request
/// after them took another one's. With or without `--dmabuf`.
#[test]
fn a_message_may_bring_28_descriptors() {
    let bridge = Bridge::start(32);
    let mut c = Client::connect(&bridge.path("w"), "pocket-ui");
    let registry = c.registry();
    let shm = c.new_id();
    c.send(registry, 0, &[words(&[2]), string("wl_shm"), words(&[1, shm])].concat());
    let bytes = W * H * 4;
    let picture = |rgb: u32| memory("pool", &rgb.to_le_bytes().repeat((W * H) as usize));
    let files: Vec<_> = (0..28).map(|i| picture(if i == 27 { BLUE } else { RED })).collect();
    let pools: Vec<u32> = files.iter().map(|_| c.new_id()).collect();
    let requests: Vec<u8> = pools.iter().flat_map(|p| message(shm, 0, &words(&[*p, bytes]))).collect();
    send_fds(&c.s, &requests, &files.iter().map(|f| f.as_raw_fd()).collect::<Vec<_>>());
    let buffer = c.new_id();
    c.send(pools[27], 0, &words(&[buffer, 0, W, H, W * 4, 1]));
    c.send(c.surface, 1, &words(&[buffer, 0, 0]));
    c.send(c.surface, 6, &[]);
    wait_for("the last pool's picture", || bridge.pixel() == BLUE_ON_FB);
}

/// Descriptors no request takes would pile up until this process has none left, and another client's get lost.
#[test]
fn a_client_that_piles_up_descriptors_is_ended() {
    let rig = Rig::new(&[]);
    let name = format!("piled-up-{}", std::process::id());
    let file = memory(&name, &[0; 64]);
    let mut c = Client::connect(&rig.bridge.path("w"), "pocket-core");
    for _ in 0..4 {
        let cb = c.new_id();
        send_fds(&c.s, &message(1, 0, &words(&[cb])), &[file.as_raw_fd(); 28]);
        wait_for("the bridge's answer", || c.has_event(cb, 0));
    }
    assert_eq!(rig.descriptors(&name), 112, "four messages' worth may wait");
    let cb = c.new_id();
    send_fds(&c.s, &message(1, 0, &words(&[cb])), &[file.as_raw_fd()]);
    wait_for("the end of that client", || c.ended());
    wait_for("its descriptors to go", || rig.descriptors(&name) == 0);
    assert!(rig.bridge.command_ok("nop"));
}

/// GL gives the name of a deleted texture to the next one, and the renderer remembers what filters it set by that name.
#[test]
fn a_reused_texture_name_gets_its_filters() {
    let rig = Rig::new(&["--dmabuf"]);
    let mut game = rig.game(&[("scaling", "fullscreen"), ("sharpness", "soft"), ("effect", "none")]);
    let px = quarters(8, 6);
    game.show_shared(8, 6, &px);
    let want = rig.bridge.fb();
    let name = |rig: &Rig| rig.trace().iter().rev().find_map(|l| l.strip_prefix("texture ").map(String::from)).unwrap();
    let first = game.buffer(Shape::of(8, 6), &flat(8, 6, [255, 0, 0]));
    let had = name(&rig);
    game.show(first);
    game.show_shared(8, 6, &flat(8, 6, [0; 3]));
    game.c.send(first, 0, &[]);
    wait_for("the first texture to go", || rig.trace().contains(&format!("texture-gone {had}")));
    let second = game.buffer(Shape::of(8, 6), &px);
    assert_eq!(name(&rig), had);
    game.show(second);
    let diff = apart(&rig.bridge.fb(), &want);
    assert!(diff <= 3, "drawn with the wrong filter: up to {diff} away");
}

/// A native port takes the GPU for itself: the global goes, the buffers stay, and with the GPU back the same buffer shows again.
#[test]
fn a_native_port_takes_the_gpu_and_the_picture_comes_back() {
    let rig = Rig::new(&["--dmabuf"]);
    let mut game = rig.game(&PLAIN);
    let blue = game.buffer(Shape::of(8, 6), &flat(8, 6, [0, 0, 255]));
    game.show(blue);
    let pid = std::process::id();
    assert!(rig.bridge.command_ok(&format!("pocket_port begin {pid}")));
    game.c.sync();
    let gone: Vec<_> = game.c.heard().into_iter().filter(|(_, op, body)| *op == 1 && *body == words(&[4])).collect();
    // `delete_id` looks alike on object 1.
    assert_eq!(gone.iter().filter(|(o, _, _)| *o != 1).count(), 1, "global_remove, on the registry that had it: {gone:?}");
    let s = Shape::of(8, 6);
    assert_eq!(game.create(memory("meanwhile", &s.bytes(&flat(8, 6, [9; 3]))).as_raw_fd(), &s), None);
    std::fs::write(rig.bridge.path("fb"), vec![0x42; (W * H * 4) as usize]).unwrap();
    assert!(rig.bridge.command_ok(&format!("pocket_port end {pid}")));
    rig.look(&PLAIN);
    wait_for("the game's picture again", || rig.at(30, 20) == [0, 0, 255]);
}

/// `brick-egl --dmabuf` proves on a device that a linear buffer can be drawn into, shared and read. A GBM library too old for that
/// loses only this: the device opens as before.
#[test]
fn the_round_trip_probe_reads_back_what_the_gpu_drew() {
    let dir = tempfile::tempdir().unwrap();
    let path = |name: &str| dir.path().join(name);
    fixture("tests/fixtures/dmabuf.c", &path("gpu.so"));
    fixture("tests/fixtures/kms_sleep.c", &path("old.so"));
    let run = |gbm: &str, args: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_brick-egl")).args(["--window", "gbm-pbuffer", "--size", "640x480"]).args(args)
            .env("EGL_PLATFORM", "surfaceless").env("LIBGL_ALWAYS_SOFTWARE", "1").env("TEST_DMABUF", dir.path())
            .env("BRICK_EGL_LIB", path("gpu.so")).env("BRICK_GBM_LIB", path(gbm)).env("BRICK_DRM_RENDER", "/dev/null")
            .output().unwrap();
        (out.status.code(), String::from_utf8(out.stdout).unwrap())
    };
    let (code, said) = run("gpu.so", &["--dmabuf"]);
    assert_eq!(code, Some(0), "{said}");
    for line in ["buffer: 640x480 AB24, stride 2624, offset 0, modifier 0x0 (linear)", "import: AB24 ok", "import: XB24 ok", "the corners are right"] {
        assert!(said.contains(line), "{line}: {said}");
    }
    let (code, said) = run("old.so", &["--dmabuf"]);
    assert_eq!(code, Some(50), "{said}");
    assert!(said.contains("GBM buffer: gbm_bo_create"), "names what is missing: {said}");
    let (code, said) = run("old.so", &["--seconds", "0"]);
    assert_eq!(code, Some(0), "the window itself needs none of it: {said}");
    std::fs::write(path("refuse"), "").unwrap();
    assert_eq!(run("gpu.so", &["--dmabuf"]).0, Some(52));
}
