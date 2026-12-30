//! Shaders, screen frames and picture effects for games on the Brick (docs/TRIMUI-BRICK.md, "Shaders and frames"). pocket-core there
//! draws no GL of its own (the Null WSI has one screen, and `pocket-fb` holds it): it puts the core's picture in its window at the
//! core's own size and tells `pocket-fb` how to show it (`pocket_picture`, over the sway IPC, the way pocket-ui asks for transitions).
//! `pocket-fb --gl` then runs the very renderer pocket-core has on ROCKNIX devices (`video::Renderer`: scaling, sharpness, grid,
//! scanlines, CRT, the screen frames, Ambient, orientation) on that picture, in its own context, straight onto the page that flips.
//!
//! Without the GPU (`pocket-fb` without `--gl`, or one that lost it) the bridge answers no, pocket-core keeps the CPU copy, and
//! pocket-ui leaves the rows out that would do nothing (`shaders_available`). Only behind the `brick` feature.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::control::ipc;
use crate::libretro::Frame;
use crate::pocket_media_host::overlay as media;
use crate::video::{Renderer, VideoSettings};

const ASK: Duration = Duration::from_millis(300);
/// Texts without an answer are sent again after this long.
const TEXTS_AGAIN: Duration = Duration::from_millis(50);
/// For the questions the bridge compiles shaders for before it answers (`pocket_shaders`, `pocket_picture`): with an empty shader cache
/// the Mali driver takes far longer than [`ASK`] over them, once.
const COMPILE_ASK: Duration = Duration::from_secs(5);
/// How long a bridge that gave no usable answer is left alone before the next, short question.
pub const ASK_AGAIN: Duration = Duration::from_secs(2);

/// The bridge's answer to a question it may compile shaders for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Answer {
    Yes,
    /// It said no, or this process has no bridge to ask.
    No,
    /// No word about the GPU yet: nothing in time (it may still be compiling), a connection that was refused or closed before the
    /// answer, an answer that doesn't read, or a refusal for the moment ([`ipc::NOT_NOW`]).
    Late,
}

fn ask(command: &str, timeout: Duration) -> Answer {
    let Some(socket) = ipc::socket() else { return Answer::No };
    match ipc::request_at(&socket, ipc::RUN_COMMAND, command, timeout) {
        Ok(reply) => said(&reply),
        Err(_) => Answer::Late,
    }
}

/// The bridge's reply read: only one that says no itself is a no.
fn said(reply: &[u8]) -> Answer {
    if ipc::all_succeeded(reply) {
        return Answer::Yes;
    }
    let results = serde_json::from_slice::<Vec<serde_json::Value>>(reply).unwrap_or_default();
    let refused = |r: &serde_json::Value| r["success"].as_bool() == Some(false) && r["error"].as_str() != Some(ipc::NOT_NOW);
    if results.iter().any(refused) { Answer::No } else { Answer::Late }
}

/// A question to the bridge that is asked again when its answer was [`Answer::Late`]: the first time with [`COMPILE_ASK`], then every [`ASK_AGAIN`]
/// with [`ASK`], so a bridge that hangs costs a short wait now and then and one that has compiled meanwhile is found.
#[derive(Default)]
pub struct Patience {
    late: Option<Instant>,
}

impl Patience {
    /// The time the next question may take; None while a late bridge is left alone.
    pub fn next(&self, now: Instant) -> Option<Duration> {
        match self.late {
            None => Some(COMPILE_ASK),
            Some(at) => (now.saturating_duration_since(at) >= ASK_AGAIN).then_some(ASK),
        }
    }

    /// What came back, `now` being when.
    pub fn heard(&mut self, answer: Answer, now: Instant) {
        self.late = (answer == Answer::Late).then_some(now);
    }
}

/// The settings of the Picture group, which `pocket-fb` acts on (the frame colours and finishes are in it).
pub fn keys() -> Vec<&'static str> {
    crate::options::GROUPS.iter().filter(|g| g.name == "Picture").flat_map(|g| g.settings.iter().map(|s| s.key)).collect()
}

/// The Picture settings in force for this console and game, as the menu keeps them; Kids Mode's picture over them.
pub fn values(data_dir: &Path, system: &str, rom: &Path, kids: bool) -> BTreeMap<String, String> {
    let keys = keys();
    let mut v: BTreeMap<String, String> = crate::options::GameSettings::load(data_dir, system, rom).effective().into_iter().filter(|(k, _)| keys.contains(&k.as_str())).collect();
    if kids {
        v.insert("scaling".into(), "aspect".into());
        v.insert("frame".into(), "none".into());
    }
    v
}

/// Whether the screen's bridge draws pictures with shaders and frames. Rows that need it (Settings > Screen frames, the pause menu's
/// Picture rows) show only when this is true. False too while the bridge has not answered ([`shaders_answer`]).
pub fn shaders_available() -> bool {
    shaders_answer() == Some(true)
}

/// The bridge's answer to `pocket_shaders`: asked until it says yes or no, which is kept and said once in the log. None while it has
/// not said either; the next call after [`ASK_AGAIN`] asks again.
pub fn shaders_answer() -> Option<bool> {
    static ASKED: Mutex<Shaders> = Mutex::new(Shaders { known: None, patience: Patience { late: None } });
    ASKED.lock().unwrap_or_else(|e| e.into_inner()).answer(|timeout| ask("pocket_shaders", timeout))
}

struct Shaders {
    known: Option<bool>,
    patience: Patience,
}

impl Shaders {
    fn answer(&mut self, ask: impl FnOnce(Duration) -> Answer) -> Option<bool> {
        if self.known.is_some() {
            return self.known;
        }
        let answer = ask(self.patience.next(Instant::now())?);
        self.patience.heard(answer, Instant::now());
        if answer == Answer::Late {
            println!("brick: the bridge has not said yet whether it draws shaders; asked again later");
            return None;
        }
        let on = answer == Answer::Yes;
        println!("brick: shaders and screen frames {}", if on { "on the GPU (pocket-fb --gl)" } else { "off (no GPU path)" });
        self.known = Some(on);
        self.known
    }
}

/// What pocket-core tells the bridge about the picture it hands over.
#[derive(Clone, Debug, PartialEq)]
pub struct Request {
    pub system: String,
    /// The core's display aspect (0: the picture's own).
    pub aspect: f32,
    /// SET_ROTATION's quarter turns.
    pub turns: u32,
    /// Where frame packs are read from, in order (`bezel::frame_dirs`).
    pub frames_dirs: Vec<PathBuf>,
    /// The Picture settings by key (`options::GROUPS`), as `VideoSettings::from_values` reads them.
    pub values: BTreeMap<String, String>,
}

pub fn hex(s: &str) -> String {
    s.bytes().map(|b| format!("{b:02x}")).collect()
}

pub fn unhex(s: &str) -> Option<String> {
    let bytes = (0..s.len()).step_by(2).map(|i| u8::from_str_radix(s.get(i..i + 2)?, 16).ok()).collect::<Option<Vec<u8>>>()?;
    String::from_utf8(bytes).ok()
}

/// Beside the Picture settings in `Request::values`: the lines of the scanline effects. A bridge that doesn't know it draws the console's.
const LINES: &str = "lines";

impl Request {
    /// With this many lines for the scanline effects instead of the console's (`Renderer::set_lines`, for films: `video::film_lines`).
    pub fn with_lines(mut self, lines: Option<u32>) -> Request {
        match lines {
            Some(n) => self.values.insert(LINES.into(), n.to_string()),
            None => self.values.remove(LINES),
        };
        self
    }

    pub fn lines(&self) -> Option<u32> {
        self.values.get(LINES)?.parse().ok().filter(|n| *n > 0)
    }

    /// `pocket_picture <system> <aspect> <turns> <frames folders, one per line, hex> key=value ...`; a value has no spaces (the test
    /// below checks every choice). A film has no system and no folders: `-`.
    pub fn command(&self) -> String {
        let dirs: Vec<String> = self.frames_dirs.iter().map(|d| d.to_string_lossy().into_owned()).collect();
        let word = |s: &str| if s.is_empty() { "-".to_string() } else { hex(s) };
        let mut c = format!("pocket_picture {} {:.5} {} {}", word(&self.system), self.aspect, self.turns, word(&dirs.join("\n")));
        for (k, v) in &self.values {
            c.push_str(&format!(" {k}={v}"));
        }
        c
    }

    /// `command` read back (the words after `pocket_picture`); None when it doesn't read.
    pub fn read(words: &str) -> Option<Request> {
        let mut w = words.split_whitespace();
        let word = |w: &str| if w == "-" { Some(String::new()) } else { unhex(w) };
        let system = word(w.next()?)?;
        let aspect: f32 = w.next()?.parse().ok()?;
        let turns: u32 = w.next()?.parse().ok()?;
        let frames_dirs = word(w.next()?)?.split('\n').filter(|d| !d.is_empty()).map(PathBuf::from).collect();
        let values = w.map(|kv| kv.split_once('=').map(|(k, v)| (k.to_string(), v.to_string()))).collect::<Option<BTreeMap<_, _>>>()?;
        Some(Request { system, aspect: if aspect.is_finite() { aspect.max(0.0) } else { 0.0 }, turns: turns & 3, frames_dirs, values })
    }

    pub fn settings(&self) -> VideoSettings {
        VideoSettings::from_values(&self.values)
    }
}

/// Tells the bridge how to show the picture, waiting for its answer at most `timeout` ([`Patience::next`]). `No`: it won't (no GPU
/// there), the CPU copy stays.
pub fn send(request: &Request, timeout: Duration) -> Answer {
    ask(&request.command(), timeout)
}

/// The pause menu's picture through the bridge's GPU (the shaders and the frame as the game shows them now): the bridge renders its last
/// picture of this game at `w` by `h` and writes it as `preview::SHOT_FILE` with `seq`. False: nothing was written (no GPU path, no picture).
pub fn send_shot(seq: u32, w: u32, h: u32) -> bool {
    ipc::request(ipc::RUN_COMMAND, &format!("pocket_picture_shot {seq} {w} {h}"), ASK).is_ok_and(|r| ipc::all_succeeded(&r))
}

/// The Picture page's live preview through the bridge's GPU (`pocket-fb`'s `pocket_picture_preview`): the last picture drawn at the
/// screen's `sw` by `sh` with the settings sent, cut to the page's `w` by `h` and the overview, written as `preview::FILE` with `seq`.
pub fn send_preview(seq: u32, (sw, sh): (u32, u32), (w, h): (u32, u32)) -> bool {
    ipc::request(ipc::RUN_COMMAND, &format!("pocket_picture_preview {seq} {sw} {sh} {w} {h}"), ASK).is_ok_and(|r| ipc::all_succeeded(&r))
}

/// What pocket-core lays over the game, as one scene for the bridge (`pocket-fb`'s `pocket_overlay`): on ROCKNIX pocket-core draws its
/// overlay stage itself; on the Brick it has no GL, so everything over the picture takes this one way. `key=hex` words; a reader skips keys
/// it does not know, so later parts (achievement cards, Pixel Path's strip, the start veil) come the same way.
pub const OVERLAY_KEYS: [&str; 4] = ["fps", "badge", "toast", "osd"];

/// `pocket_overlay` with the overlay's texts (`Hud::texts`: the FPS line, the badge, the toast or save warning, the volume or brightness bar).
pub fn overlay_command(texts: &[String; 4]) -> String {
    let mut c = String::from("pocket_overlay");
    for (k, t) in OVERLAY_KEYS.iter().zip(texts) {
        if !t.is_empty() {
            c.push_str(&format!(" {k}={}", hex(t)));
        }
    }
    c
}

/// The bridge's side of `overlay_command`: the texts by key, missing ones empty; None when a word does not read.
pub fn read_overlay(words: &str) -> Option<[String; 4]> {
    let mut texts: [String; 4] = Default::default();
    for w in words.split_whitespace() {
        let (k, v) = w.split_once('=')?;
        let v = unhex(v)?;
        if let Some(i) = OVERLAY_KEYS.iter().position(|o| *o == k) {
            texts[i] = v;
        }
    }
    Some(texts)
}

/// The same scene's words for a film: its subtitle and the bar with the time, the volume and short messages, each at most
/// `media::MAX_TEXT` bytes, and "large" for both in that text size.
pub const MEDIA_KEYS: [&str; 3] = ["sub", "seek", "size"];
const LARGE: &str = "large";

/// Asks whether the bridge draws [`MEDIA_KEYS`]. One from before them skips a key it doesn't know and still says yes, but refuses a word
/// that doesn't read, as these are to it.
fn media_question() -> String {
    let asked = MEDIA_KEYS.map(|k| format!(" ?{k}"));
    format!("pocket_overlay{}", asked.concat())
}

/// The bridge's side of [`media_question`]: `words` is a question, and whether every key asked for is drawn here.
pub fn answer_overlay(words: &str) -> Option<bool> {
    let asked = words.split_whitespace().map(|w| w.strip_prefix('?')).collect::<Option<Vec<_>>>().filter(|a| !a.is_empty())?;
    Some(asked.iter().all(|k| OVERLAY_KEYS.contains(k) || MEDIA_KEYS.contains(k)))
}

/// `pocket_overlay` with a film's texts.
pub fn media_command(texts: &media::Texts) -> String {
    let mut c = String::from("pocket_overlay");
    for (k, t) in MEDIA_KEYS.iter().zip([texts.sub.as_str(), &texts.seek, if texts.large { LARGE } else { "" }]) {
        if !t.is_empty() {
            c.push_str(&format!(" {k}={}", hex(media::cut(t))));
        }
    }
    c
}

/// The bridge's side of `media_command`, missing texts empty; None when a word does not read or a text is too long.
pub fn read_media(words: &str) -> Option<media::Texts> {
    let mut texts = media::Texts::default();
    for w in words.split_whitespace() {
        let (k, v) = w.split_once('=')?;
        let text = match k {
            "sub" => &mut texts.sub,
            "seek" => &mut texts.seek,
            "size" => {
                texts.large = unhex(v)? == LARGE;
                continue;
            }
            _ => continue,
        };
        *text = unhex(v).filter(|t| t.len() <= media::MAX_TEXT)?;
    }
    Some(texts)
}

/// A film's texts on their way to the bridge, once it has said that it draws them.
#[derive(Default)]
struct MediaLink {
    draws: Option<bool>,
}

impl MediaLink {
    fn send_by(&mut self, texts: &media::Texts, ask: impl Fn(&str) -> Answer) -> Answer {
        if self.draws.is_none() {
            match ask(&media_question()) {
                Answer::Late => return Answer::Late,
                answer => self.draws = Some(answer == Answer::Yes),
            }
        }
        if self.draws == Some(true) { ask(&media_command(texts)) } else { Answer::No }
    }
}

/// How far the bridge is with what [`MediaSender`] gave its thread.
#[derive(Default)]
struct Told {
    /// The bridge has confirmed the texts with this number: they are the last ones it got.
    drawn: u64,
    refused: bool,
}

/// Sends a film's texts on a thread of its own: the film never waits for the bridge, and of texts that wait only the newest are sent.
pub struct MediaSender {
    tx: std::sync::mpsc::Sender<(u64, media::Texts)>,
    told: Arc<Mutex<Told>>,
    asked: (u64, media::Texts),
}

impl MediaSender {
    pub fn new() -> MediaSender {
        MediaSender::with(|command| ask(command, ASK))
    }

    fn with(ask: impl Fn(&str) -> Answer + Send + 'static) -> MediaSender {
        let (tx, rx) = std::sync::mpsc::channel::<(u64, media::Texts)>();
        let told = Arc::<Mutex<Told>>::default();
        let theirs = told.clone();
        let _ = std::thread::Builder::new().name("brick-texts".into()).spawn(move || {
            let mut link = MediaLink::default();
            let mut next = rx.recv().ok();
            while let Some(mut job) = next {
                while let Ok(newer) = rx.try_recv() {
                    job = newer;
                }
                let answer = link.send_by(&job.1, &ask);
                let mut told = theirs.lock().unwrap_or_else(|e| e.into_inner());
                match answer {
                    Answer::Yes => told.drawn = job.0,
                    Answer::No => told.refused = true,
                    Answer::Late => {}
                }
                drop(told);
                next = if answer == Answer::Late {
                    // Nobody knows whether they arrived: the same once more, or what is newer by then.
                    match rx.recv_timeout(TEXTS_AGAIN) {
                        Ok(newer) => Some(newer),
                        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => Some(job),
                        Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => None,
                    }
                } else {
                    rx.recv().ok()
                };
            }
        });
        MediaSender { tx, told, asked: Default::default() }
    }

    /// Never waits. `Yes`: the bridge has confirmed exactly these texts, and nothing was sent after them. `Late`: they are on their way;
    /// the same call again says more. `No`: this bridge doesn't draw them (or has no GPU), so they have to be said another way.
    pub fn send(&mut self, texts: &media::Texts) -> Answer {
        if self.asked.0 == 0 || self.asked.1 != *texts {
            self.asked = (self.asked.0 + 1, texts.clone());
            if self.tx.send(self.asked.clone()).is_err() {
                return Answer::No;
            }
        }
        let told = self.told.lock().unwrap_or_else(|e| e.into_inner());
        match (told.refused, told.drawn == self.asked.0) {
            (true, _) => Answer::No,
            (_, true) => Answer::Yes,
            _ => Answer::Late,
        }
    }
}

impl Default for MediaSender {
    fn default() -> MediaSender {
        MediaSender::new()
    }
}

/// Sends `pocket_overlay` lines on a thread of its own (the game's thread never waits for the bridge): the newest one wins.
pub struct HudSender {
    tx: std::sync::mpsc::Sender<String>,
}

impl HudSender {
    pub fn new() -> HudSender {
        let (tx, rx) = std::sync::mpsc::channel::<String>();
        let _ = std::thread::Builder::new().name("brick-overlay".into()).spawn(move || {
            while let Ok(mut line) = rx.recv() {
                while let Ok(newer) = rx.try_recv() {
                    line = newer;
                }
                if !ipc::request(ipc::RUN_COMMAND, &line, ASK).is_ok_and(|r| ipc::all_succeeded(&r)) {
                    println!("brick picture: the bridge took nothing over the game");
                }
            }
        });
        HudSender { tx }
    }

    pub fn send(&self, texts: &[String; 4]) {
        let _ = self.tx.send(overlay_command(texts));
    }
}

/// The CPU copy is back on (the game ended, or the bridge lost its GPU): nothing to draw from here on.
pub fn send_off() {
    let _ = ipc::request(ipc::RUN_COMMAND, "pocket_picture off", ASK);
}

/// The core's picture as `pocket-fb` receives it in the window's buffer: XRGB8888 at its own size.
pub fn to_xrgb(frame: &Frame, out: &mut Vec<u8>) -> (u32, u32) {
    use crate::libretro::{PIXEL_RGB565, PIXEL_XRGB8888};
    let (w, h) = (frame.width as usize, frame.height as usize);
    out.clear();
    out.resize(w * h * 4, 0);
    let expand = |v: u32, bits: u32| (v << (8 - bits)) | (v >> (2 * bits - 8));
    for y in 0..h {
        let Some(row) = frame.data.get(y * frame.pitch..) else { break };
        let dst = &mut out[y * w * 4..(y + 1) * w * 4];
        match frame.format {
            PIXEL_XRGB8888 if row.len() >= w * 4 => dst.copy_from_slice(&row[..w * 4]),
            PIXEL_XRGB8888 => {}
            f => {
                if row.len() < w * 2 {
                    break;
                }
                for (x, d) in dst.chunks_exact_mut(4).enumerate() {
                    let v = u32::from(u16::from_le_bytes([row[x * 2], row[x * 2 + 1]]));
                    let (r, g, b) = if f == PIXEL_RGB565 { (expand(v >> 11, 5), expand((v >> 5) & 0x3f, 6), expand(v & 0x1f, 5)) } else { (expand((v >> 10) & 0x1f, 5), expand((v >> 5) & 0x1f, 5), expand(v & 0x1f, 5)) };
                    d.copy_from_slice(&[b as u8, g as u8, r as u8, 0]);
                }
            }
        }
    }
    (frame.width, frame.height)
}

/// The renderer inside `pocket-fb`: pocket-core's `video::Renderer` on the picture a game window holds.
pub struct Layer {
    renderer: Renderer,
    request: Option<Request>,
    settings: VideoSettings,
}

impl Layer {
    /// On the context that is current (`Egl::another_gl`). Compiles the plain variant; an error carries the shader log.
    pub fn new(gl: glow::Context) -> Result<Layer, String> {
        let mut renderer = Renderer::new(gl)?;
        renderer.set_frame_async(true);
        Ok(Layer { renderer, request: None, settings: VideoSettings::default() })
    }

    /// A new `pocket_picture`: from the next picture on, it is drawn this way. The shader variant it needs is compiled now, not in the
    /// middle of a frame.
    pub fn set(&mut self, request: Request) {
        let settings = request.settings();
        if self.request.as_ref().is_none_or(|r| r.system != request.system || r.frames_dirs != request.frames_dirs) {
            self.renderer.set_frame_source(&request.system, &request.frames_dirs);
        }
        self.renderer.set_rotation(request.turns);
        self.renderer.set_lines(request.lines());
        self.renderer.warm(&settings);
        self.settings = settings;
        self.request = Some(request);
    }

    pub fn clear(&mut self) {
        self.request = None;
    }

    pub fn active(&self) -> bool {
        self.request.is_some()
    }

    /// Sets the Soft look / Night Light RGB multiplier (`[1.0; 3]` neutral) applied directly inside the shaders.
    pub fn set_tint(&mut self, tint: [f32; 3]) {
        self.renderer.set_tint(tint);
    }

    /// The picture is drawn onto the screen (`screen`), no swap. Err when GL says so.
    pub fn draw(&mut self, pixels: &[u8], width: u32, height: u32, stride: usize, screen: (u32, u32)) -> Result<(), String> {
        let Some(request) = &self.request else { return Err("no picture settings".into()) };
        if width == 0 || height == 0 || stride < width as usize * 4 || pixels.len() < stride * (height as usize - 1) + width as usize * 4 {
            return Err(format!("a picture of {width}x{height}, {stride} bytes per row, {} bytes", pixels.len()));
        }
        self.renderer.upload_pixels(width, height, stride, crate::libretro::PIXEL_XRGB8888, pixels);
        self.renderer.draw(screen.0, screen.1, request.aspect, &self.settings);
        Ok(())
    }

    /// Its renderer's context (the overlay beside it on the direct way).
    pub fn gl(&self) -> &glow::Context {
        self.renderer.gl()
    }

    /// The settings it draws with now (`set`).
    pub fn request(&self) -> Option<&Request> {
        self.request.as_ref()
    }

    /// pocket-core's direct way on the Brick (`brick_gles`): binds the core's FBO texture `src` (`w`×`h` inside a
    /// `tex_size` texture, bottom row first when `bottom_left`) for zero-blit sampling in `draw_on`.
    pub fn bind_texture(&mut self, src: glow::Texture, w: u32, h: u32, tex_size: (u32, u32), bottom_left: bool) {
        self.renderer.bind_hw_texture(src, w, h, tex_size, bottom_left);
    }

    /// Materializes a directly bound core FBO texture into the layer's own upright texture (used on pause handover).
    pub fn materialize(&mut self) {
        self.renderer.materialize_hw_texture();
    }

    /// pocket-core's direct way on the Brick (`brick_gles`): copies a 3D core's frame from its framebuffer's texture `src`
    /// (`w`×`h` in its corner, bottom row first when `bottom_left`) into the renderer's own texture on the GPU.
    pub fn take_texture(&mut self, src: glow::Texture, w: u32, h: u32, bottom_left: bool) {
        self.renderer.copy_texture(src, w, h, bottom_left);
    }

    /// Whether the current Picture settings allow zero-blit direct sampling (no CRT/SoftGlow mipmaps or Ambient frame).
    pub fn can_sample_direct(&self) -> bool {
        crate::video::can_sample_direct_hw(&self.settings)
    }

    /// Whether the current Picture settings draw a screen frame (bezel or Ambient) around the picture.
    pub fn shows_frame(&self) -> bool {
        self.settings.shows_frame()
    }

    /// The picture taken last (`take_texture`) drawn onto the screen (`screen`) with the settings, as `draw` does. No swap.
    pub fn draw_on(&mut self, screen: (u32, u32)) -> Result<(), String> {
        let Some(request) = &self.request else { return Err("no picture settings".into()) };
        if !self.renderer.has_frame() {
            return Err("no picture yet".into());
        }
        self.renderer.draw(screen.0, screen.1, request.aspect, &self.settings);
        Ok(())
    }

    /// The picture taken last (`take_texture` or `bind_texture`) as its texture and size, for a copy on the GPU.
    pub fn picture(&self) -> Option<(glow::Texture, u32, u32)> {
        self.renderer.hw_texture()
    }

    /// Like `picture`, also returning whether row 0 is the bottom row (`bottom_left_origin`).
    pub fn picture_with_origin(&self) -> Option<(glow::Texture, u32, u32, bool)> {
        self.renderer.hw_texture_with_origin()
    }

    /// The picture taken last, read back (XRGB8888, upright): a photo, a screenshot, a save state's picture, the window's picture
    /// for the pause menu.
    pub fn read_picture(&self) -> Option<Frame> {
        self.renderer.read_frame()
    }

    /// Whether the picture taken last draws on a `screen` without anything still missing (the frame around it prepared on its
    /// thread): drawn offscreen, nothing on the screen. The direct way takes the screen only then.
    pub fn ready(&mut self, screen: (u32, u32)) -> bool {
        let Some(aspect) = self.request.as_ref().map(|r| r.aspect) else { return false };
        self.renderer.has_frame() && self.renderer.ready_offscreen(screen.0, screen.1, aspect, &self.settings)
    }

    /// The last picture with the current settings at `w` by `h`, as the screen would show it (RGBA, top row first), for the pause menu's
    /// background. None without settings.
    pub fn shot(&mut self, w: u32, h: u32) -> Option<Vec<u8>> {
        let aspect = self.request.as_ref()?.aspect;
        Some(self.renderer.render_offscreen(w, h, aspect, &self.settings))
    }

    /// Where the game sits in a `shot` of `w` by `h` (without borders or the screen frame), as pocket-core writes it before its own
    /// menu shot, so Zoom crops to the game (`preview::game_rect_image`). None without settings or a picture.
    pub fn game_rect(&self, w: u32, h: u32) -> Option<crate::preview::GameRect> {
        let aspect = self.request.as_ref()?.aspect;
        self.renderer.picture(w, h, aspect, &self.settings).map(|p| (p.x as u32, p.y as u32, p.w as u32, p.h as u32))
    }

    /// The frame around the picture is still being prepared on a thread: the next picture draws it.
    pub fn frame_pending(&self) -> bool {
        self.renderer.frame_pending()
    }

    /// The last picture as it was drawn, for the pause menu's preview and tests (RGBA, top row first).
    pub fn renderer(&mut self) -> &mut Renderer {
        &mut self.renderer
    }
}

#[cfg(test)]
mod tests {

    #[test]
    fn the_overlay_scene_reads_back_and_skips_keys_it_does_not_know() {
        let texts = ["59.9 FPS · 41 °C".to_string(), ">> 2x".to_string(), String::new(), "vol 40".to_string()];
        let c = overlay_command(&texts);
        assert!(c.starts_with("pocket_overlay fps=") && !c.contains("toast="), "{c}");
        assert_eq!(read_overlay(c.trim_start_matches("pocket_overlay").trim()), Some(texts.clone()));
        assert_eq!(read_overlay(&format!("{} card=00", c.trim_start_matches("pocket_overlay").trim())), Some(texts), "a later part is skipped");
        assert_eq!(read_overlay(""), Some(Default::default()), "nothing over the game");
        assert_eq!(read_overlay("fps=zz"), None);
    }
    use super::*;
    use crate::libretro::{PIXEL_0RGB1555, PIXEL_RGB565, PIXEL_XRGB8888};

    fn request() -> Request {
        let values = [("effect", "crt"), ("sharpness", "crisp"), ("frame", "brick"), ("frame_brick", "clear"), ("scaling", "aspect")].map(|(k, v)| (k.to_string(), v.to_string())).into();
        Request { system: "gba".into(), aspect: 1.5, turns: 1, frames_dirs: vec![PathBuf::from("/mnt/SD CARD/.pocket-ui/frames"), PathBuf::from("/mnt/SD CARD/Roms/frames")], values }
    }

    #[test]
    fn the_command_reads_back_with_a_path_that_has_a_space() {
        let r = request();
        let c = r.command();
        assert!(c.starts_with("pocket_picture "));
        assert_eq!(Request::read(c.trim_start_matches("pocket_picture")), Some(r));
    }

    #[test]
    fn a_films_lines_travel_with_the_settings_and_a_game_has_none() {
        let game = request();
        assert_eq!(game.lines(), None);
        assert!(!game.command().contains("lines="), "{}", game.command());
        let film = Request { system: String::new(), frames_dirs: Vec::new(), ..request() }.with_lines(Some(200));
        let read = Request::read(film.command().trim_start_matches("pocket_picture")).unwrap();
        assert_eq!(read, film);
        assert_eq!((read.lines(), read.settings()), (Some(200), game.settings()), "the settings stay what they were");
        assert_eq!(film.with_lines(None).values, game.values);
        assert!(!keys().contains(&LINES), "no Picture setting has this name");
    }

    fn media_texts() -> media::Texts {
        media::Texts { sub: "Où est-il ?\n– Là-bas.".into(), seek: "75;4980;play;;".into(), large: true }
    }

    #[test]
    fn a_films_texts_read_back_and_a_games_scene_has_none() {
        let words = media_command(&media_texts());
        let words = words.strip_prefix("pocket_overlay ").unwrap();
        assert_eq!(read_media(words), Some(media_texts()));
        assert_eq!(read_overlay(words), Some(Default::default()), "nothing for the game's overlay");
        assert_eq!(read_media("fps=3630"), Some(Default::default()));
        assert_eq!(read_media("sub=zz"), None);
        let long = media::Texts { sub: "ä".repeat(1000), ..Default::default() };
        let cut = read_media(media_command(&long).strip_prefix("pocket_overlay ").unwrap()).unwrap();
        assert_eq!(cut.sub, "ä".repeat(300), "600 bytes");
        assert_eq!(read_media(&format!("sub={}", hex(&"a".repeat(601)))), None, "the bridge takes no longer one");
    }

    #[test]
    fn a_bridge_that_does_not_draw_a_films_texts_is_noticed() {
        use std::cell::RefCell;
        let yes = |ok: bool| if ok { Answer::Yes } else { Answer::No };
        let bridge = |knows_media: bool, heard: &RefCell<Vec<String>>, command: &str| {
            heard.borrow_mut().push(command.to_string());
            let words = command.strip_prefix("pocket_overlay").unwrap().trim();
            match answer_overlay(words) {
                Some(draws) if knows_media => yes(draws),
                _ => yes(read_overlay(words).is_some()),
            }
        };
        let heard = RefCell::default();
        let mut to_old = MediaLink::default();
        for _ in 0..2 {
            assert_eq!(to_old.send_by(&media_texts(), |c| bridge(false, &heard, c)), Answer::No);
        }
        assert_eq!(media_question(), "pocket_overlay ?sub ?seek ?size");
        assert_eq!(heard.take(), [media_question()], "asked once, and no text is lost there");
        assert_eq!(bridge(false, &heard, &media_command(&media_texts())), Answer::Yes, "without the question it would have said yes");
        heard.take();

        let mut to_new = MediaLink::default();
        assert_eq!(to_new.send_by(&media_texts(), |_| Answer::Late), Answer::Late);
        for _ in 0..2 {
            assert_eq!(to_new.send_by(&media_texts(), |c| bridge(true, &heard, c)), Answer::Yes);
        }
        assert_eq!(heard.take(), [media_question(), media_command(&media_texts()), media_command(&media_texts())]);
        assert_eq!(answer_overlay("?sub ?hologram"), Some(false));
        assert_eq!((answer_overlay(""), answer_overlay("fps=3630")), (None, None), "no question");
    }

    #[test]
    fn a_films_texts_never_wait_for_the_bridge_and_count_only_once_it_has_confirmed_them() {
        // What the bridge draws now. It answers only while this lock is free, and every other answer is lost.
        let screen = Arc::new(Mutex::new((String::new(), Vec::new(), 0)));
        let bridge = screen.clone();
        let mut sender = MediaSender::with(move |command| {
            let mut on = bridge.lock().unwrap();
            let words = command.strip_prefix("pocket_overlay").unwrap().trim();
            if answer_overlay(words) == Some(true) {
                return Answer::Yes;
            }
            on.0 = read_media(words).unwrap().sub;
            let sub = on.0.clone();
            on.1.push(sub);
            on.2 += 1;
            if on.2 % 2 == 1 { Answer::Late } else { Answer::Yes }
        });
        let texts = |sub: &str| media::Texts { sub: sub.into(), ..Default::default() };
        let busy = screen.lock().unwrap();
        let began = Instant::now();
        for sub in ["one", "two", "three", ""] {
            assert_eq!(sender.send(&texts(sub)), Answer::Late);
        }
        assert!(began.elapsed() < Duration::from_millis(250), "it didn't wait for the bridge");
        drop(busy);
        for sub in ["", "four", ""] {
            let until = Instant::now() + Duration::from_secs(10);
            while sender.send(&texts(sub)) != Answer::Yes {
                assert!(Instant::now() < until, "never confirmed: {sub:?}");
                std::thread::sleep(Duration::from_millis(1));
            }
            assert_eq!(screen.lock().unwrap().0, sub, "a yes means that it is on the screen");
        }
        let sent = screen.lock().unwrap().1.clone();
        assert!(!sent.contains(&"two".to_string()) && !sent.contains(&"three".to_string()), "only the newest: {sent:?}");

        let mut old = MediaSender::with(|_| Answer::No);
        let until = Instant::now() + Duration::from_secs(10);
        while old.send(&texts("one")) != Answer::No {
            assert!(Instant::now() < until, "a bridge that doesn't draw them is never noticed");
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    #[test]
    fn a_late_answer_about_the_shaders_is_asked_for_again_and_a_no_is_not() {
        let mut s = Shaders { known: None, patience: Patience::default() };
        assert_eq!(s.answer(|t| { assert!(t >= Duration::from_secs(4), "{t:?}: a cold compile"); Answer::Late }), None);
        assert_eq!(s.answer(|_| panic!("asked again at once")), None, "a late bridge is left alone for a moment");
        s.patience.late = Instant::now().checked_sub(ASK_AGAIN);
        assert_eq!(s.answer(|t| { assert_eq!(t, ASK, "never the long wait twice"); Answer::Yes }), Some(true));
        assert_eq!(s.answer(|_| panic!("asked after a yes")), Some(true));
        let mut s = Shaders { known: None, patience: Patience::default() };
        assert_eq!(s.answer(|_| Answer::No), Some(false));
        assert_eq!(s.answer(|_| panic!("asked after a no")), Some(false));
    }

    #[test]
    fn what_does_not_read_is_none() {
        assert_eq!(Request::read(""), None);
        assert_eq!(Request::read("6762 x 0 00"), None);
        assert_eq!(Request::read("6762 1.5 0 00 effect"), None);
        let r = Request::read("6762 nan 9 00").unwrap();
        assert_eq!((r.aspect, r.turns), (0.0, 1));
    }

    #[test]
    fn the_settings_arrive_as_the_menu_wrote_them() {
        use crate::video::{Effect, FrameMode, Scaling, Sharpness};
        let s = request().settings();
        assert_eq!((s.effect, s.sharpness, s.frame, s.scaling), (Effect::Crt, Sharpness::Crisp, FrameMode::Brick, Scaling::Aspect));
    }

    #[test]
    fn no_choice_of_the_picture_group_has_a_space_in_it() {
        for g in crate::options::GROUPS.iter().filter(|g| g.name == "Picture") {
            for s in g.settings {
                assert!(!s.key.contains(char::is_whitespace) && !s.key.contains('='), "{}", s.key);
                for c in s.choices {
                    assert!(!c.value.contains(char::is_whitespace), "{}={}", s.key, c.value);
                }
            }
        }
        assert!(keys().contains(&"effect") && keys().contains(&"frame"));
    }

    #[test]
    fn a_565_picture_reaches_the_bridge_as_xrgb_at_its_own_size() {
        let mut data = 0xffffu16.to_le_bytes().to_vec();
        data.extend_from_slice(&0xf800u16.to_le_bytes());
        let f = Frame { width: 2, height: 1, pitch: 4, format: PIXEL_RGB565, data };
        let mut out = Vec::new();
        assert_eq!(to_xrgb(&f, &mut out), (2, 1));
        assert_eq!(out, vec![255, 255, 255, 0, 0, 0, 255, 0]);
        let g = Frame { width: 1, height: 1, pitch: 2, format: PIXEL_0RGB1555, data: 0x001fu16.to_le_bytes().to_vec() };
        to_xrgb(&g, &mut out);
        assert_eq!(out, vec![255, 0, 0, 0]);
    }

    #[test]
    fn an_xrgb_picture_with_padding_loses_it_and_a_short_one_does_not_panic() {
        let f = Frame { width: 1, height: 2, pitch: 8, format: PIXEL_XRGB8888, data: vec![1, 2, 3, 0, 9, 9, 9, 9, 4, 5, 6, 0, 9, 9, 9, 9] };
        let mut out = Vec::new();
        to_xrgb(&f, &mut out);
        assert_eq!(out, vec![1, 2, 3, 0, 4, 5, 6, 0]);
        let short = Frame { width: 4, height: 4, pitch: 16, format: PIXEL_XRGB8888, data: vec![1; 20] };
        assert_eq!(to_xrgb(&short, &mut out), (4, 4));
    }
}
