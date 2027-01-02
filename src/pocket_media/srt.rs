//! Subtitles from an `.srt` file beside a film. The file comes from anywhere, so it is read here, in our own code and
//! within fixed limits, and never by the engine.

use std::io::{self, Read};

/// The whole text, as the file has it and once more as UTF-8: a file in UTF-16 or Windows-1252 grows when it is converted.
pub const MAX_BYTES: usize = 2 << 20;
/// More entries than any film has.
pub const MAX_CUES: usize = 20_000;
/// One entry's text, as the file has it and once more as UTF-8.
pub const MAX_CUE_BYTES: usize = 2 << 10;
/// Entries shown at the same time.
pub const MAX_AT_ONCE: usize = 2;

/// One subtitle: shown from `from_ms` until just before `to_ms`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cue {
    pub from_ms: u64,
    pub to_ms: u64,
    /// Plain text; lines are split by `\n`.
    pub text: String,
}

/// The subtitles of a file, by their start.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Srt {
    cues: Vec<Cue>,
}

/// Why a file gave no subtitles. The film plays on.
#[derive(Debug)]
pub enum Refused {
    /// Over one of the limits, before or after the conversion to UTF-8.
    TooBig,
    /// Not one entry could be read.
    Nothing,
    Io(io::Error),
}

impl Srt {
    /// Reads at most a byte more than the limit, whatever the file says its size is.
    pub fn read(file: impl Read) -> Result<Srt, Refused> {
        let mut bytes = Vec::new();
        file.take(MAX_BYTES as u64 + 1).read_to_end(&mut bytes).map_err(Refused::Io)?;
        Srt::parse(&bytes)
    }

    /// UTF-8, UTF-16 with its mark, or else Windows-1252. An entry whose times make no sense costs only itself.
    pub fn parse(bytes: &[u8]) -> Result<Srt, Refused> {
        if bytes.len() > MAX_BYTES {
            return Err(Refused::TooBig);
        }
        let text = crate::gamelist::decode(bytes);
        if text.len() > MAX_BYTES {
            return Err(Refused::TooBig);
        }
        let mut cues: Vec<Cue> = Vec::new();
        // The entry being read: its times (None: they made no sense, or its text ended) and its lines so far.
        let mut open: Option<(u64, u64)> = None;
        let mut lines: Vec<&str> = Vec::new();
        let mut entries = 0;
        // Only UTF-16 can take more room in the file than its text does here.
        let wide = bytes.starts_with(&[0xFF, 0xFE]) || bytes.starts_with(&[0xFE, 0xFF]);
        let size = |line: &&str| (line.len() + 1).max(if wide { 2 * (line.encode_utf16().count() + 1) } else { 0 });
        let mut close = |open: &mut Option<(u64, u64)>, lines: &mut Vec<&str>| {
            if let (Some((from_ms, to_ms)), true) = (open.take(), lines.iter().map(size).sum::<usize>() <= MAX_CUE_BYTES) {
                let text = plain(&lines.join("\n"));
                if !text.is_empty() {
                    cues.push(Cue { from_ms, to_ms, text });
                }
            }
            lines.clear();
        };
        for line in text.split(['\n', '\r']) {
            if line.contains("-->") {
                // The last line before the times is the entry's number.
                if lines.last().is_some_and(|l| l.trim().bytes().all(|b| b.is_ascii_digit())) {
                    lines.pop();
                }
                close(&mut open, &mut lines);
                entries += 1;
                if entries > MAX_CUES {
                    return Err(Refused::TooBig);
                }
                open = times(line);
            } else if open.is_some() && !line.trim().is_empty() {
                // An empty line doesn't end the entry: some files have them inside the text.
                lines.push(line);
            }
        }
        close(&mut open, &mut lines);
        if cues.is_empty() {
            return Err(Refused::Nothing);
        }
        cues.sort_by_key(|c| c.from_ms);
        Ok(Srt { cues })
    }

    pub fn cues(&self) -> &[Cue] {
        &self.cues
    }

    /// What is shown at a time, the earlier entry first. Where more than [`MAX_AT_ONCE`] overlap, the ones that began last.
    pub fn at(&self, ms: u64) -> impl Iterator<Item = &Cue> {
        let begun = &self.cues[..self.cues.partition_point(|c| c.from_ms <= ms)];
        let mut shown: Vec<&Cue> = begun.iter().rev().filter(|c| ms < c.to_ms).take(MAX_AT_ONCE).collect();
        shown.reverse();
        shown.into_iter()
    }
}

/// `00:01:02,500 --> 00:01:04,000`, with whatever stands behind it.
fn times(line: &str) -> Option<(u64, u64)> {
    let (from, to) = line.split_once("-->")?;
    let (from, to) = (time(from.trim())?, time(to.split_whitespace().next()?)?);
    (from < to).then_some((from, to))
}

/// `h:mm:ss,mmm` or `mm:ss,mmm`, a point for the comma too.
fn time(s: &str) -> Option<u64> {
    let number = |s: &str| (!s.is_empty() && s.len() <= 4 && s.bytes().all(|b| b.is_ascii_digit())).then(|| s.parse::<u64>().ok()).flatten();
    let (clock, part) = s.split_once([',', '.']).unwrap_or((s, "0"));
    let ms = number(part).filter(|_| part.len() <= 3)? * 10u64.pow(3 - part.len() as u32);
    let mut fields = clock.rsplit(':').map(number);
    let (sec, min) = (fields.next()??, fields.next()??);
    let hours = fields.next().unwrap_or(Some(0))?;
    if sec > 59 || min > 59 || fields.next().is_some() {
        return None;
    }
    Some(((hours * 60 + min) * 60 + sec) * 1000 + ms)
}

/// The text without its markup: `<i>`, `<font color=…>` and the like, and `{\an8}`. A "<" that starts no such tag stays.
fn plain(text: &str) -> String {
    const TAGS: &[&str] = &["i", "b", "u", "s", "font", "span", "c", "v", "ruby", "rt"];
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find(['<', '{']) {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let end = if rest.starts_with("{\\") {
            rest.find('}')
        } else {
            let name = rest[1..].trim_start_matches('/');
            let len = name.find(|c: char| !c.is_ascii_alphanumeric()).unwrap_or(name.len());
            let tag = rest.starts_with('<') && TAGS.iter().any(|t| t.eq_ignore_ascii_case(&name[..len]));
            rest.find('>').filter(|_| tag)
        };
        match end {
            Some(end) => rest = &rest[end + 1..],
            None => {
                out.push_str(&rest[..1]);
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    let lines: Vec<&str> = out.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    lines.join("\n")
}

/// Whether `other` holds subtitles for the film `film` in the same folder: `Film.srt` gives "", `Film.en.srt` gives "en".
pub fn language<'a>(film: &str, other: &'a str) -> Option<&'a str> {
    let (stem, _) = film.rsplit_once('.')?;
    let (name, end) = other.rsplit_once('.')?;
    if !end.eq_ignore_ascii_case("srt") || !name.get(..stem.len())?.eq_ignore_ascii_case(stem) {
        return None;
    }
    let rest = &name[stem.len()..];
    if rest.is_empty() {
        return Some("");
    }
    rest.strip_prefix('.').filter(|l| (2..=16).contains(&l.len()) && l.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_'))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(srt: &Srt) -> Vec<(u64, u64, &str)> {
        srt.cues().iter().map(|c| (c.from_ms, c.to_ms, c.text.as_str())).collect()
    }

    fn utf16(text: &str, little: bool) -> Vec<u8> {
        let mark = if little { [0xFF, 0xFE] } else { [0xFE, 0xFF] };
        mark.into_iter().chain(text.encode_utf16().flat_map(|u| if little { u.to_le_bytes() } else { u.to_be_bytes() })).collect()
    }

    const FILM: &str = "1\r\n00:00:01,000 --> 00:00:02,500\r\n<i>Grüße</i>,\r\n<font color=\"#fff\">Käpt'n</font>\r\n\r\n2\r\n01:02:03,004 --> 01:02:04,000\r\n{\\an8}Zwei\r\n";

    /// The same film in every encoding people have.
    #[test]
    fn every_encoding_gives_the_same_text() {
        let want = [(1000, 2500, "Grüße,\nKäpt'n"), (3_723_004, 3_724_000, "Zwei")];
        let bom = [&[0xEF, 0xBB, 0xBF], FILM.as_bytes()].concat();
        let latin: Vec<u8> = FILM.chars().map(|c| c as u32 as u8).collect();
        for (what, bytes) in [("UTF-8", FILM.as_bytes().to_vec()), ("its mark", bom), ("UTF-16 LE", utf16(FILM, true)), ("UTF-16 BE", utf16(FILM, false)), ("Windows-1252", latin)] {
            assert_eq!(texts(&Srt::parse(&bytes).unwrap()), want, "{what}");
        }
        // Old Mac line ends, and Unix ones.
        for end in ["\r", "\n"] {
            assert_eq!(texts(&Srt::parse(FILM.replace("\r\n", end).as_bytes()).unwrap()), want);
        }
        assert_eq!(Srt::parse(b"0:1 --> 0:2\n\x93Hi\x94 \x80\n").unwrap().cues()[0].text, "“Hi” €");
    }

    /// Entries that are empty, broken, out of order, on top of each other or run together: only a broken one is missing.
    #[test]
    fn a_broken_entry_costs_only_itself() {
        let text = "1\n00:00:05,000 --> 00:00:09,000\nlate\n\n\
                    2\n00:00:01,000 --> 00:00:06,000\nearly\n\n\
                    3\n00:00:0x,000 --> 00:00:07,000\nbroken\n\n\
                    4\n00:00:08,000 --> 00:00:07,000\nbackwards\n\n\
                    5\n00:00:07,000 --> 00:00:08,000\n\n\
                    6\n00:00:07,000 --> 00:00:08,000\n<i></i>\n\n\
                    7\n00:61:07,000 --> 00:62:08,000\nminutes\n\n\
                    8\n100:00:00.5 --> 100:00:01.25 X1:10\nfar\n\
                    9\n00:20,000 --> 00:21,000\nno hours, no gap\n1984\n";
        let srt = Srt::parse(text.as_bytes()).unwrap();
        assert_eq!(
            texts(&srt),
            [(1000, 6000, "early"), (5000, 9000, "late"), (20_000, 21_000, "no hours, no gap\n1984"), (360_000_500, 360_001_250, "far")]
        );
        let at = |ms| srt.at(ms).map(|c| c.text.as_str()).collect::<Vec<_>>();
        assert_eq!((at(999), at(1000), at(5500), at(6000), at(9000)), (vec![], vec!["early"], vec!["early", "late"], vec!["late"], vec![]));
        let three = "0:01 --> 0:05\none\n0:02 --> 0:05\ntwo\n0:03 --> 0:04\nthree\n";
        let srt = Srt::parse(three.as_bytes()).unwrap();
        let at = |ms| srt.at(ms).map(|c| c.text.as_str()).collect::<Vec<_>>();
        assert_eq!((at(2500), at(3000), at(4000)), (vec!["one", "two"], vec!["two", "three"], vec!["one", "two"]), "never three at once");
        for nothing in ["", "\n\n", "no subtitles here", "00:00:01,000 --> \ntext", "--> -->"] {
            assert!(matches!(Srt::parse(nothing.as_bytes()), Err(Refused::Nothing)), "{nothing:?}");
        }
    }

    #[test]
    fn markup_goes_and_what_only_looks_like_it_stays() {
        for (raw, want) in [
            ("<B>a</b> <u>b</U>", "a b"),
            ("I <3 you, 1 < 2 > 0", "I <3 you, 1 < 2 > 0"),
            ("<Applause>", "<Applause>"),
            ("{\\an8}{\\i1}up{\\i0}", "up"),
            ("{sic}", "{sic}"),
            ("<i>open", "open"),
            ("<i never closed", "<i never closed"),
            ("ends with <", "ends with <"),
            ("é<i>é</i>é{", "ééé{"),
        ] {
            assert_eq!(plain(raw), want, "{raw}");
        }
    }

    /// The limits hold for the file and again for its text: 1.4 MB of UTF-16 are 2.1 MB of UTF-8.
    #[test]
    fn the_limits_hold_before_and_after_the_conversion() {
        let entry = |text: &str| format!("0:01 --> 0:02\n{text}\n\n");
        let fill = |unit: &str, bytes: usize| entry(&unit.repeat(600 / unit.len())).repeat(bytes / 616);
        let three = fill("a", 3 << 20);
        assert!(three.len() > MAX_BYTES);
        assert!(matches!(Srt::parse(three.as_bytes()), Err(Refused::TooBig)));
        assert!(matches!(Srt::read(io::repeat(b'a')), Err(Refused::TooBig)), "it stops reading");
        let wide = utf16(&fill("字", MAX_BYTES + 40_000), true);
        assert!(wide.len() < MAX_BYTES, "small enough as a file: {}", wide.len());
        assert!(matches!(Srt::parse(&wide), Err(Refused::TooBig)));
        assert!(Srt::parse(&utf16(&fill("字", MAX_BYTES - 40_000), true)).is_ok());

        assert_eq!(Srt::parse(entry("a").repeat(MAX_CUES).as_bytes()).unwrap().cues().len(), MAX_CUES);
        assert!(matches!(Srt::parse(entry("a").repeat(MAX_CUES + 1).as_bytes()), Err(Refused::TooBig)));

        // One entry over its own limit, counted in the text as it is shown and stored: 1.5 KB of Windows-1252 are 3 KB.
        let mut old = format!("0:01 --> 0:02\n{}\n\n0:03 --> 0:04\n", "a".repeat(MAX_CUE_BYTES)).into_bytes();
        old.extend(std::iter::repeat_n(0xE9, 1500));
        old.extend(b"\n\n0:05 --> 0:06\nleft\n");
        assert_eq!(texts(&Srt::parse(&old).unwrap()), [(5000, 6000, "left")]);
        // And counted as the file has it: in UTF-16 every letter of a plain text takes two bytes, the line end too.
        let letters = |n: usize| format!("0:01 --> 0:02\n{}\n\n0:05 --> 0:06\nleft\n", "a".repeat(n));
        for little in [true, false] {
            let count = |n| Srt::parse(&utf16(&letters(n), little)).unwrap().cues().len();
            assert_eq!((count(1023), count(1024), count(1100)), (2, 1, 1), "little {little}");
        }
        assert_eq!(Srt::parse(letters(1100).as_bytes()).unwrap().cues().len(), 2, "as UTF-8 it is small enough");
        // Short in the file, too long as UTF-8.
        assert_eq!(Srt::parse(&utf16(&letters(1).replace('a', &"字".repeat(700)), true)).unwrap().cues().len(), 1);
    }

    #[test]
    fn subtitles_are_found_by_the_films_name() {
        for (other, want) in [("Film.srt", Some("")), ("film.EN.SRT", Some("EN")), ("Film.pt-BR.srt", Some("pt-BR")), ("Film 2.srt", None), ("Film.srt.bak", None), ("Film..srt", None), ("Fil.srt", None), ("Film.a b.srt", None)] {
            assert_eq!(language("Film.mkv", other), want, "{other}");
        }
        assert_eq!(language("Fé.mkv", "Fe\u{301}.srt"), None, "cut inside a letter: no match, no panic");
    }
}
