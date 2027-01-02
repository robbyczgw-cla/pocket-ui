//! What a power cut leaves of a Continue that is being replaced (`fsutil::owned`), for a run on card images.
//!
//! `power_cut write DIR MARK` replaces a moment in `DIR/states` the way a player does and runs the program `MARK` with a name
//! after every step that has to be safe by then. Whoever recorded the writes to the image can cut them off anywhere, mount
//! what is left, and ask `power_cut check DIR LAST_MARK`: exit 0 when everything that was safe at that mark is still there,
//! 1 with the reason when it isn't.
//!
//! `power_cut write-import DIR MARK` and `power_cut check-import DIR LAST_MARK` are the same for a save import: whatever is left
//! of it, the next start brings the game to its old saves or to the backup's, and never loses one of the player's.

use pocket_ui::fsutil::owned::{confirm, look, make, move_own, own, retire, Confirmed, Content, Kind, Known, Look, Own, Retired};
use pocket_ui::save_import;
use pocket_ui::save_transfer;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

const AUTO: &str = "Game.pstate.auto.z";
const TAKEN: &str = "Game.pstate.auto.z.taken";

/// A moment of about 600 KB: longer than one written part, and noise, as a packed state is.
fn moment(seed: u32) -> Vec<u8> {
    let mut x = seed.wrapping_mul(2_654_435_761) | 1;
    let raw: Vec<u8> = (0..600_000)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            (x >> 11) as u8
        })
        .collect();
    pocket_ui::state_file::pack(&raw).expect("a moment")
}

fn mark(program: &str, name: &str) {
    let done = Command::new(program).arg(name).status().expect("the mark program starts");
    assert!(done.success(), "mark {name}: {done}");
}

fn publish(dir: &Path, bytes: &[u8], before_the_name: impl FnOnce()) -> Own {
    let mut made = make(dir, AUTO.as_ref(), Kind::New).expect("a private file");
    made.append(bytes).expect("written");
    made.finish(bytes).expect("read back");
    before_the_name();
    let (own, _) = made.publish(&dir.join(AUTO)).expect("a name");
    own
}

fn write(dir: &Path, program: &str) {
    let states = dir.join("states");
    std::fs::create_dir(&states).expect("the folder");
    std::fs::File::open(dir).and_then(|d| d.sync_all()).expect("the folder on the card");
    let (old, new) = (moment(1), moment(2));
    let mut before = publish(&states, &old, || ());
    assert!(matches!(confirm(&before, &Content::of(&old)), Confirmed::Settled(_)));
    mark(program, "old_proven");
    move_own(&mut before, &states.join(TAKEN)).expect("aside");
    mark(program, "old_aside");
    let now = publish(&states, &new, || mark(program, "new_private"));
    let Confirmed::Settled(after) = confirm(&now, &Content::of(&new)) else { panic!("the new moment isn't proven") };
    mark(program, "new_proven");
    let done = retire(before, &Known::of(&old).expect("ours"), after);
    assert!(matches!(done, Retired::Emptied(_)), "{done:?}");
    // Writes nobody asked the card to finish: the cut may take any of them, in any order.
    std::fs::write(states.join("later"), vec![7u8; 64 << 10]).expect("more writes");
    mark(program, "old_emptied");
}

fn holds(path: &Path, bytes: &[u8]) -> bool {
    matches!(look(path), Look::File(_)) && own(path).and_then(|f| f.content()).is_ok_and(|c| c == Content::of(bytes))
}

fn check(dir: &Path, last_mark: &str) -> Result<String, String> {
    let states = dir.join("states");
    let (old, new) = (moment(1), moment(2));
    let files: Vec<PathBuf> = std::fs::read_dir(&states).map_err(|e| format!("states: {e}"))?.flatten().map(|e| e.path()).collect();
    let seen = files.iter().map(|p| format!("{} {}", p.file_name().unwrap_or_default().to_string_lossy(), p.metadata().map_or(0, |m| m.len()))).collect::<Vec<_>>().join(", ");
    let safe = match last_mark {
        "old_proven" => files.iter().any(|p| holds(p, &old)),
        "old_aside" | "new_private" => holds(&states.join(TAKEN), &old),
        "new_proven" | "old_emptied" => holds(&states.join(AUTO), &new),
        // Written after the last step (the unmount): the same as after it.
        _ => holds(&states.join(AUTO), &new),
    };
    if safe { Ok(seen) } else { Err(format!("lost after {last_mark}: {seen}")) }
}

const KEY: &str = "00000000000000aa";
const OLD_SAVE: &[u8] = b"what the player played";
const NEW_SAVE: &[u8] = b"the backup's battery save";
/// Lay in the game's folder without a note that the player wrote it: an import never throws it away.
const FOUND: &[u8] = b"a clock from somewhere else";

fn saves() -> String {
    format!("saves/{KEY}/Game.srm")
}

fn states(ending: &str) -> String {
    format!("states/{KEY}/Game.pstate{ending}")
}

/// `bytes` at `name` below `root`, on the card.
fn lay(root: &Path, name: &str, bytes: &[u8]) {
    use std::io::Write;
    let path = root.join(name);
    std::fs::create_dir_all(path.parent().expect("a folder")).expect("the folder");
    let mut file = std::fs::File::create(&path).expect("the file");
    file.write_all(bytes).and_then(|()| file.sync_all()).expect("written");
}

fn write_import(dir: &Path, program: &str) {
    lay(dir, &states(".auto.z"), &moment(1));
    lay(dir, &saves(), OLD_SAVE);
    save_import::note_battery(&dir.join(save_import::NOTES).join(KEY), &dir.join(saves()), OLD_SAVE);
    lay(dir, &format!("saves/{KEY}/Game.rtc"), FOUND);
    // SAFETY: no arguments and no memory.
    unsafe { libc::sync() };
    mark(program, "old_proven");
    let new = [(states(".auto.z"), moment(2)), (states("1"), moment(3)), (saves(), NEW_SAVE.to_vec())];
    let known = [save_transfer::Known { key: KEY.into(), system: "gba".into(), file: "Game.gba".into(), title: "Game".into(), core: String::new() }];
    let dated: std::collections::BTreeMap<&str, u64> = new.iter().map(|(n, _)| (n.as_str(), 1_700_000_000_000)).collect();
    let manifest = serde_json::json!({ "format": 1, "app": "pocket-ui", "files": dated }).to_string();
    let names: Vec<String> = new.iter().map(|(n, _)| n.clone()).chain([save_transfer::MANIFEST.to_string()]).collect();
    let plan = save_transfer::read_backup(dir, Some(&manifest), &names, &known).expect("a backup").plan(true);
    for (name, bytes) in &new {
        lay(&dir.join(save_import::IMPORT_PART), name, bytes);
    }
    mark(program, "unpacked");
    let ended = save_import::commit_import(dir, plan);
    assert!(matches!(ended, save_import::Imported::Done(_)), "{ended:?}");
    mark(program, "imported");
    std::fs::write(dir.join("later"), vec![7u8; 64 << 10]).expect("more writes");
    mark(program, "later");
}

/// Every file below `dir`.
fn below(dir: &Path) -> Vec<PathBuf> {
    let entries = std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path());
    entries.flat_map(|p| if p.is_dir() { below(&p) } else { vec![p] }).collect()
}

fn check_import(dir: &Path, last_mark: &str) -> Result<String, String> {
    let list = || below(dir).iter().map(|p| format!("{} {}", p.strip_prefix(dir).unwrap_or(p).display(), p.metadata().map_or(0, |m| m.len()))).collect::<Vec<_>>().join(", ");
    let found = list();
    let bad = |why: &str| Err(format!("{why} after {last_mark}: found {found}; now {}", list()));
    // What a start does.
    let ended = save_import::recover_import(dir);
    if save_import::unfinished(dir) {
        return bad(&format!("the import stays open ({ended:?})"));
    }
    let lock = match pocket_ui::save_copy::try_lock_game(dir, KEY) {
        Ok(Some(lock)) => lock,
        other => return bad(&format!("the game stays locked ({:?})", other.err())),
    };
    let there = |name: String, bytes: &[u8]| std::fs::read(dir.join(name)).is_ok_and(|b| b == bytes);
    let old = there(states(".auto.z"), &moment(1)) && there(saves(), OLD_SAVE);
    let new = there(states(".auto.z"), &moment(2)) && there(states("1"), &moment(3)) && there(saves(), NEW_SAVE);
    if !(new || old && matches!(last_mark, "old_proven" | "unpacked")) {
        return bad("neither the old saves nor the backup's");
    }
    if !below(&dir.join("states").join(KEY)).iter().any(|p| holds(p, &moment(1))) {
        return bad("the player's Continue is gone");
    }
    if !below(dir).iter().any(|p| holds(p, FOUND)) {
        return bad("the file nobody noted is gone");
    }
    drop(lock);
    Ok(format!("{} ({ended:?})", if new { "the backup's" } else { "the old ones" }))
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["write", dir, program] => write(Path::new(dir), program),
        ["write-import", dir, program] => write_import(Path::new(dir), program),
        ["check" | "check-import", dir, last_mark] => match if args[0] == "check" { check(Path::new(dir), last_mark) } else { check_import(Path::new(dir), last_mark) } {
            Ok(seen) => println!("OK after {last_mark}: {seen}"),
            Err(why) => {
                eprintln!("{why}");
                return ExitCode::FAILURE;
            }
        },
        _ => {
            eprintln!("usage: power_cut write|write-import DIR MARK_PROGRAM | power_cut check|check-import DIR LAST_MARK");
            return ExitCode::from(2);
        }
    }
    ExitCode::SUCCESS
}
