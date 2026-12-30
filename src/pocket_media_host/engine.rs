//! The engine in its jailed process, as the film's session wants it: [`MediaDecoder`] over [`MediaWorker`].
//!
//! The subtitles of an `.srt` beside the film come from here as well, as the first text track, so that the session knows only one kind.

use super::session::{Cue, Info, MediaDecoder, Picture, Sound, Step};
use super::wire::Why;
use crate::pocket_media::identity::Media;
use crate::pocket_media::srt::Srt;
use crate::pocket_media_worker::ipc::{Frame, Pcm};
use crate::pocket_media_worker::worker::{self, Error, MediaWorker};
use std::sync::{Arc, Mutex};

/// An entry of the file beside the film is given out this long before the film gets there: more than subtitles can be moved.
const AHEAD_US: i64 = 12_000_000;

/// The workers that run, for whoever has to end one that hangs while the film's thread waits for it.
#[derive(Clone, Default)]
pub struct Live(Arc<Mutex<Vec<i32>>>);

impl Live {
    pub fn began(&self, pid: i32) {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).push(pid);
    }

    /// Before it is collected.
    pub fn ends(&self, pid: i32) {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).retain(|p| *p != pid);
    }

    pub fn none(&self) -> bool {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).is_empty()
    }

    /// Ends them all. The film's thread gets an error from the call it waits in, and collects the process.
    pub fn kill(&self) {
        for pid in self.0.lock().unwrap_or_else(|e| e.into_inner()).iter() {
            // SAFETY: it is taken off this list before it is collected, so the number still belongs to its group.
            unsafe { libc::kill(-pid, libc::SIGKILL) };
        }
    }
}

pub struct Engine {
    /// None once it is being ended.
    worker: Option<MediaWorker>,
    live: Live,
    /// Whose place is saved.
    pub media: Media,
    /// The pictures that are in the slots.
    frames: Vec<Option<Frame>>,
    pcm: Pcm,
    srt: Option<Srt>,
    /// The next entry of it, whether it is chosen, and how far the film was read.
    next_cue: usize,
    srt_on: bool,
    read_us: i64,
}

impl Engine {
    pub fn new(worker: MediaWorker, media: Media, srt: Option<Srt>, live: Live) -> Engine {
        live.began(worker.pid());
        let frames = vec![None; worker.pictures().slots() as usize];
        Engine { worker: Some(worker), live, media, frames, pcm: Pcm::default(), srt, next_cue: 0, srt_on: false, read_us: 0 }
    }

    /// Whether the first text track is the file beside the film.
    pub fn has_srt(&self) -> bool {
        self.srt.is_some()
    }

    /// The picture's pixels without gaps between the lines, and how it lies in memory.
    pub fn copy(&self, picture: &Picture, out: &mut Vec<u8>) -> bool {
        let frame = self.frames.get(picture.slot as usize).copied().flatten();
        frame.zip(self.worker.as_ref()).is_some_and(|(frame, w)| w.pictures().copy(&frame, out))
    }

    fn worker(&mut self) -> Result<&mut MediaWorker, Error> {
        self.worker.as_mut().ok_or(Error::Gone)
    }

    fn end(&mut self) {
        if let Some(worker) = self.worker.take() {
            self.live.ends(worker.pid());
            // It only reads: there is nothing it would have to finish.
            drop(worker);
        }
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        self.end();
    }
}

fn step<T, U>(from: worker::Step<T>, got: impl FnOnce(T) -> U) -> Step<U> {
    match from {
        worker::Step::Got(t) => Step::Got(got(t)),
        worker::Step::Full => Step::Full,
        worker::Step::Again => Step::Again,
        worker::Step::End => Step::End,
    }
}

impl MediaDecoder for Engine {
    type Error = Error;

    fn open(&mut self, out_rate: u32, threads: u32) -> Result<(), Error> {
        self.worker()?.open(out_rate, threads)
    }

    fn info(&mut self) -> Result<Info, Error> {
        let i = self.worker()?.info()?;
        let text_tracks = i.text_tracks + u32::from(self.srt.is_some());
        Ok(Info { dur_us: i.dur_us, audio_tracks: i.audio_tracks, text_tracks, chapters: i.chapters, video: i.picture.is_some() })
    }

    fn chapter(&mut self, i: u32) -> Result<Cue, Error> {
        self.worker()?.chapter(i).map(|c| Cue { from_us: c.from_us, to_us: c.to_us, text: c.text })
    }

    fn pump(&mut self) -> Result<Step<()>, Error> {
        self.worker()?.pump().map(|s| step(s, |()| ()))
    }

    fn video(&mut self, slot: u32, max_w: u32) -> Result<Step<Picture>, Error> {
        let got = self.worker()?.video(slot, max_w)?;
        if let worker::Step::Got(frame) = got {
            self.read_us = self.read_us.max(frame.pts_us);
            if let Some(place) = self.frames.get_mut(slot as usize) {
                *place = Some(frame);
            }
        }
        Ok(step(got, |f| Picture { slot, pts_us: f.pts_us, dur_us: f.dur_us, w: f.w, h: f.h, pitch: f.pitch, sar: f.sar }))
    }

    fn audio(&mut self, max_frames: u32, out: &mut Sound) -> Result<Step<()>, Error> {
        let mut pcm = std::mem::take(&mut self.pcm);
        // The film's own buffer is filled, and the one it had is used for the next.
        std::mem::swap(&mut pcm.samples, &mut out.samples);
        let got = self.worker.as_mut().ok_or(Error::Gone).and_then(|w| w.audio(max_frames, &mut pcm));
        std::mem::swap(&mut pcm.samples, &mut out.samples);
        out.pts_us = Some(pcm.pts_us);
        if let Ok(worker::Step::Got(())) = got {
            self.read_us = self.read_us.max(pcm.pts_us);
        } else {
            out.samples.clear();
        }
        self.pcm = pcm;
        Ok(step(got?, |()| ()))
    }

    fn text(&mut self) -> Result<Step<Cue>, Error> {
        if !self.srt_on {
            return self.worker()?.text().map(|s| step(s, |c| Cue { from_us: c.from_us, to_us: c.to_us, text: c.text }));
        }
        let Some(cue) = self.srt.as_ref().and_then(|s| s.cues().get(self.next_cue)) else { return Ok(Step::End) };
        let us = |ms: u64| i64::try_from(ms).unwrap_or(i64::MAX / 1000).saturating_mul(1000);
        if us(cue.from_ms) > self.read_us.saturating_add(AHEAD_US) {
            return Ok(Step::Again);
        }
        self.next_cue += 1;
        Ok(Step::Got(Cue { from_us: us(cue.from_ms), to_us: us(cue.to_ms), text: cue.text.clone() }))
    }

    fn seek(&mut self, to_us: i64) -> Result<(), Error> {
        self.worker()?.seek(to_us)?;
        self.frames.fill(None);
        self.read_us = to_us;
        // Those already over stay out, but for the time subtitles can be moved by.
        let from_ms = u64::try_from((to_us - AHEAD_US) / 1000).unwrap_or(0);
        self.next_cue = self.srt.as_ref().map_or(0, |s| s.cues().iter().position(|c| c.to_ms > from_ms).unwrap_or(s.cues().len()));
        Ok(())
    }

    fn select(&mut self, audio: Option<u32>, text: Option<u32>) -> Result<(), Error> {
        let own = u32::from(self.srt.is_some());
        let theirs = text.and_then(|t| t.checked_sub(own));
        self.worker()?.select(audio, theirs)?;
        self.srt_on = own == 1 && text == Some(0);
        Ok(())
    }

    fn load(&mut self, level: u32) -> Result<(), Error> {
        self.worker()?.load(level)
    }

    fn close(mut self) -> Result<(), Error> {
        self.end();
        Ok(())
    }

    fn refused(error: &Error) -> bool {
        matches!(error, Error::Refused(_))
    }

    fn cause(error: &Error) -> Why {
        cause(error)
    }
}

pub fn cause(error: &Error) -> Why {
    match error {
        Error::Refused(_) => Why::File,
        Error::Timeout => Why::TimedOut,
        _ => Why::Engine,
    }
}
