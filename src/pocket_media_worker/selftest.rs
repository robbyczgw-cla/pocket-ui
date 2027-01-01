//! Plays an add-on's own test clip through the whole chain: sealed engine, jail, channel, picture memory. Only what comes out
//! counts, an exit code alone proves nothing.

use super::ipc::Pcm;
use super::worker::{Error, MediaWorker, Start, Step};
use std::time::{Duration, Instant};

const OUT_RATE: u32 = 48_000;

/// What has to come out of the clip.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Expected {
    /// The engine's name for the picture's codec.
    pub video_codec: &'static str,
    /// Pictures, at least. Each has to show something.
    pub pictures: u32,
    /// Sound at 48 kHz, in stereo frames, at least. Silence doesn't count.
    pub sound: u64,
    /// Subtitles, exactly. None may be empty.
    pub texts: u32,
}

impl Expected {
    /// 48 pictures of H.264, sound and three subtitles.
    pub const H264_CLIP: Expected = Expected { video_codec: "h264", pictures: 48, sound: 48_000, texts: 3 };
    /// The clip in version 1.0.0 of the add-on: two seconds of MPEG-4 at 25 pictures a second, a tone and one subtitle.
    pub const ADDON_1_0_CLIP: Expected = Expected { video_codec: "mpeg4", pictures: 48, sound: 95_000, texts: 1 };
}

/// What came out.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Report {
    pub video_codec: String,
    pub pictures: u32,
    pub sound: u64,
    pub loudest: u16,
    pub texts: u32,
    pub took: Duration,
}

/// The first thing that differs from what the clip contains.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wrong {
    EmptyPicture,
    PictureOrder,
    EmptyText,
    /// The engine wants something taken out, but has nothing to give.
    NoProgress,
    /// The end isn't reported everywhere.
    NoEnd,
    Codec,
    TooFewPictures,
    TooLittleSound,
    Silence,
    Texts,
}

#[derive(Debug)]
pub enum Failed {
    Worker(Error),
    /// Everything ran, but this is not what the clip contains.
    Result(Wrong, Report),
}

impl From<Error> for Failed {
    fn from(e: Error) -> Failed {
        Failed::Worker(e)
    }
}

/// `start` is a worker for the clip in the role `SelfTest`, which ends it after ten seconds at the latest.
pub fn run_selftest(start: &Start, expected: &Expected) -> Result<Report, Failed> {
    play(Instant::now(), MediaWorker::start(start)?, expected)
}

/// The same with [`MediaWorker::start_unprivileged_for_test`].
#[doc(hidden)]
pub fn run_selftest_unprivileged_for_test(start: &Start, expected: &Expected) -> Result<Report, Failed> {
    play(Instant::now(), MediaWorker::start_unprivileged_for_test(start)?, expected)
}

fn play(began: Instant, mut worker: MediaWorker, expected: &Expected) -> Result<Report, Failed> {
    worker.open(OUT_RATE, 0)?;
    let mut report = Report { video_codec: worker.info()?.video_codec, ..Report::default() };
    let (mut pcm, mut pixels, mut last_us) = (Pcm::default(), Vec::new(), -1);
    let mut wrong = None;
    let mut ended = false;
    loop {
        let mut moved = false;
        while let Step::Got(frame) = worker.video(0, 0)? {
            moved = true;
            report.pictures += 1;
            if !worker.pictures().copy(&frame, &mut pixels) || !shows_something(&pixels) {
                wrong = wrong.or(Some(Wrong::EmptyPicture));
            }
            if frame.pts_us <= last_us {
                wrong = wrong.or(Some(Wrong::PictureOrder));
            }
            last_us = frame.pts_us;
        }
        while let Step::Got(()) = worker.audio(1024, &mut pcm)? {
            moved = true;
            report.sound += pcm.samples.len() as u64 / 2;
            report.loudest = pcm.samples.iter().map(|s| s.unsigned_abs()).fold(report.loudest, u16::max);
        }
        while let Step::Got(cue) = worker.text()? {
            moved = true;
            report.texts += 1;
            if cue.text.trim().is_empty() || cue.to_us <= cue.from_us {
                wrong = wrong.or(Some(Wrong::EmptyText));
            }
        }
        if ended {
            break;
        }
        match worker.pump()? {
            Step::End => ended = true,
            Step::Full if !moved => {
                wrong = wrong.or(Some(Wrong::NoProgress));
                break;
            }
            _ => {}
        }
    }
    // After the end everything has to say so, not "nothing yet".
    let clean = ended && worker.pump()? == Step::End && worker.video(0, 0)? == Step::End && worker.audio(1024, &mut pcm)? == Step::End;
    worker.close()?;
    report.took = began.elapsed();
    let checks = [
        (clean, Wrong::NoEnd),
        (report.video_codec == expected.video_codec, Wrong::Codec),
        (report.pictures >= expected.pictures, Wrong::TooFewPictures),
        (report.sound >= expected.sound, Wrong::TooLittleSound),
        (report.loudest > 0, Wrong::Silence),
        (report.texts == expected.texts, Wrong::Texts),
    ];
    match wrong.or_else(|| checks.into_iter().find(|(ok, _)| !ok).map(|(_, what)| what)) {
        Some(what) => Err(Failed::Result(what, report)),
        None => Ok(report),
    }
}

/// More than one colour. The fourth byte of a pixel means nothing.
fn shows_something(pixels: &[u8]) -> bool {
    pixels.chunks_exact(4).any(|p| p[..3] != pixels[..3])
}
