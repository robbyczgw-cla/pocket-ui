//! Settings › Help & tools › Licences in Android's handheld view: pocket-ui's own licence and every emulator core with its
//! licence, where its source is (upstream and commit) and the patches applied to it, as one page of the manual
//! (`manual::pages`: it scrolls, takes the D-pad and touch, as every page there). The list is the APK's
//! `assets/licences/CORES.tsv` (`PocketBase.licenceList`), written by the build from the manifest the source archives come
//! from (`scripts/android/core_licences.py list`), so it names the optional downloads too. It was only in the Mobile view
//! until 0.9 (the handheld view's About hid Licences on Android). When the list can't be read the page says so; it is never
//! an empty sheet.

/// One row of `CORES.tsv`: id, systems, licence, upstream, commit, "apk" or "download", patch names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Core {
    pub id: String,
    pub systems: String,
    pub licence: String,
    pub source: String,
    pub commit: String,
    /// Loaded later over Wi-Fi (true) or inside the APK.
    pub download: bool,
    pub patches: Vec<String>,
}

/// The cores of the build's list; lines that don't have the six fields are left out.
pub fn parse(tsv: &str) -> Vec<Core> {
    tsv.lines()
        .filter_map(|line| {
            let f: Vec<&str> = line.split('\t').collect();
            (f.len() >= 6 && !f[0].is_empty()).then(|| Core {
                id: f[0].to_string(),
                systems: f[1].replace(',', ", "),
                licence: f[2].to_string(),
                source: f[3].to_string(),
                commit: f[4].to_string(),
                download: f[5] == "download",
                patches: f.get(6).map(|p| p.split(',').filter(|p| !p.is_empty()).map(str::to_string).collect()).unwrap_or_default(),
            })
        })
        .collect()
}

/// The page's name in the manual (`manual::pages`) and the Settings row's.
pub const PAGE: &str = "licences";

/// The page as the manual reads it (Markdown): the cores of `tsv`, or the line that says the list couldn't be read.
pub fn markdown(tsv: &str) -> String {
    let cores = parse(tsv);
    let mut md = String::from("# Licences\n\n");
    md.push_str("pocket-ui is free software (GPL version 2 or later). The emulators in it are separate programs with their own licences.\n\n");
    md.push_str("## pocket-ui\n\nGPL-2.0-or-later. Source: github.com/robbyczgw-cla/pocket-ui\n\n");
    md.push_str("## Emulators\n\n");
    if cores.is_empty() {
        md.push_str("The list of licences could not be read. The texts are in the app's package and next to the APK on the release page.\n\n");
    } else {
        md.push_str("The complete source of every emulator, with the patches, is next to the APK on the release page. Ask for it any time: open an issue titled \"Source request\".\n\n");
        for c in &cores {
            let commit: String = c.commit.chars().take(12).collect();
            let patches = if c.patches.is_empty() { "none".to_string() } else { c.patches.join(", ") };
            let place = if c.download { "Optional download" } else { "In the app" };
            md.push_str(&format!("### {} ({})\n\n- Licence: {}\n- Source: {} · {}\n- Patches: {}\n- {}\n\n", c.id, c.systems, c.licence, c.source, commit, patches, place));
        }
    }
    md.push_str("## Case sounds\n\n- NES door slam.mp3 · florn · freesound.org/s/454468/ · CC BY 3.0 (creativecommons.org/licenses/by/3.0/). Trimmed, mixed to mono, filtered, faded and levelled.\n- CC0 1.0 · XenosNS, lartti, ottoojala, ryanharding95, ewellis\n\n");
    md.push_str("## Fonts\n\nSIL Open Font License 1.1 (FONTS-OFL.txt in the app's package).\n");
    md
}

/// The build's list from the APK (`licenceList`); empty off Android.
pub fn core_list() -> String {
    #[cfg(target_os = "android")]
    {
        crate::platform::android::string("licenceList")
    }
    #[cfg(not(target_os = "android"))]
    {
        String::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every core of the build's list is on the page with its licence, source, commit and patches; an unreadable list says
    /// so instead of an empty page (the GPL notice the Mobile view had, now in the handheld view).
    #[test]
    fn every_core_is_on_the_page_and_an_unreadable_list_says_so() {
        let tsv = "mgba\tgb,gba\tMPL-2.0\thttps://github.com/libretro/mgba\t0123456789abcdef\tapk\t\nppsspp\tpsp\tGPL-2.0\thttps://github.com/hrydgard/ppsspp\tfedcba9876543210\tdownload\tsave-path.patch,egl.patch\nbroken line\n";
        let cores = parse(tsv);
        assert_eq!(cores.len(), 2);
        assert_eq!((cores[0].systems.as_str(), cores[1].download, cores[1].patches.len()), ("gb, gba", true, 2));
        let md = markdown(tsv);
        for want in ["# Licences", "GPL-2.0-or-later", "### mgba (gb, gba)", "MPL-2.0", "0123456789ab", "In the app", "### ppsspp (psp)", "save-path.patch, egl.patch", "Optional download", "Source request", "Case sounds"] {
            assert!(md.contains(want), "{want} missing:\n{md}");
        }
        assert!(!md.contains("0123456789abcdef"), "the commit is cut to 12 characters");
        let empty = markdown("");
        assert!(empty.contains("could not be read") && !empty.contains("###"), "{empty}");
    }
}
