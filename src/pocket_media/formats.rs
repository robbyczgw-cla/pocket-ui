//! What Pocket Media plays, in one table: the library, uploads, messages and the documentation all read it.

use super::identity::Kind;

/// A kind of file, by its name's ending.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Format {
    pub endings: &'static [&'static str],
    pub kind: Kind,
}

impl Format {
    /// Its name for a person: `MP4`, `MKV`.
    pub fn name(&self) -> String {
        self.endings[0].to_ascii_uppercase()
    }
}

/// Files the engine opens. MPEG-PS (`.mpg`, `.vob`) is not among them: it has not been tried with real files.
pub const FORMATS: &[Format] = &[
    Format { endings: &["mp4", "m4v", "mov"], kind: Kind::Video },
    Format { endings: &["mkv", "webm"], kind: Kind::Video },
    Format { endings: &["avi"], kind: Kind::Video },
    Format { endings: &["ts", "m2ts", "mts"], kind: Kind::Video },
    Format { endings: &["mp3"], kind: Kind::Music },
    Format { endings: &["flac"], kind: Kind::Music },
    Format { endings: &["ogg", "oga", "opus"], kind: Kind::Music },
    Format { endings: &["wav"], kind: Kind::Music },
    Format { endings: &["m4a"], kind: Kind::Music },
];

/// Pictures that go with a film or an album.
pub const COVERS: &[&str] = &["jpg", "jpeg", "png"];

/// What a file may hold, by the engine's names.
pub const CODECS: &[&str] = &[
    "h264", "hevc", "mpeg4", "mpeg1video", "mpeg2video", "vp8", "vp9", "aac", "aac_latm", "mp3", "mp3float", "mp2", "flac", "vorbis", "opus",
    "alac", "ac3", "eac3",
];

/// What people have and this version can't play. The jailed worker knows them by their names in the file (`pocket_media_worker::codec`),
/// so that a message can say what is missing.
pub const NOT_PLAYED: &[&str] = &["av1", "dts"];

/// The ending of a file name in lower case. None for a name without one and for hidden files (`._film.mp4` as well, which
/// a Mac leaves beside every file).
fn ending(name: &str) -> Option<String> {
    if name.starts_with('.') {
        return None;
    }
    let (stem, end) = name.rsplit_once('.')?;
    (!stem.is_empty() && !end.is_empty()).then(|| end.to_ascii_lowercase())
}

/// The table's line for a file name.
pub fn of(name: &str) -> Option<&'static Format> {
    let end = ending(name)?;
    FORMATS.iter().find(|f| f.endings.contains(&end.as_str()))
}

/// Whether this is a picture that can be a cover.
pub fn is_cover(name: &str) -> bool {
    ending(name).is_some_and(|e| COVERS.contains(&e.as_str()))
}

/// A codec's name for a person: `HEVC` for `hevc`.
pub fn codec_name(id: &str) -> String {
    id.split('_').next().unwrap_or(id).to_ascii_uppercase()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_are_known_by_their_ending() {
        for (name, kind) in [("Film.MKV", Kind::Video), ("a.b.mp4", Kind::Video), ("01 Song.flac", Kind::Music), ("x.Opus", Kind::Music), ("show.m2ts", Kind::Video)] {
            assert_eq!(of(name).unwrap().kind, kind, "{name}");
        }
        // MPEG-PS in all its spellings, playlists, and what is no media file at all.
        for name in ["old.mpg", "old.MPEG", "disc.vob", "old.m2p", "list.m3u8", "game.iso", "mkv", ".mkv", "._film.mp4", "film.", "film.srt", ""] {
            assert_eq!(of(name), None, "{name}");
        }
        assert!(is_cover("folder.JPG") && is_cover("poster.png") && !is_cover("folder.webp") && !is_cover("._folder.jpg"));
    }

    #[test]
    fn an_ending_or_codec_stands_in_the_table_once() {
        let mut endings: Vec<&str> = FORMATS.iter().flat_map(|f| f.endings).chain(COVERS).copied().collect();
        let count = endings.len();
        endings.sort_unstable();
        endings.dedup();
        assert_eq!(endings.len(), count);
        assert!(endings.iter().all(|e| e.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())));
        assert!(NOT_PLAYED.iter().all(|id| !CODECS.contains(id)));
        assert_eq!([codec_name("hevc"), codec_name("eac3"), codec_name("pcm_s16le"), of("a.webm").unwrap().name()], ["HEVC", "EAC3", "PCM", "MKV"]);
    }
}
