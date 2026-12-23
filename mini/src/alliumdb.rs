//! Does Allium's index know a game? A read-only look into `Saves/CurrentProfile/allium.db` (SQLite) for one row of
//! its `games` table, by path. Needed because Allium's daemon, when a game ends, adds the play time to that row and
//! records the session with a foreign key on it: for a game that has no row (copied to the card after Allium indexed it,
//! never opened in Allium's own list), that write fails, alliumd stops on the error and the device reboots into the same
//! game (`current_game` is still there), again and again. Allium's own launcher writes the row just before a start; we
//! have no SQLite to write with, so we only read, and start unknown games without the hand-over (launch.rs).
//!
//! The SQLite file format (sqlite.org/fileformat.html) as far as a table scan needs it: the header, table b-tree pages
//! (interior and leaf), overflow pages, records. Anything unexpected is an error, and an error means "not known" (the
//! safe side). Never writes, never locks: what a running writer has not yet put into the main file is not seen (also
//! the safe side).

use std::os::unix::fs::FileExt;
use std::path::Path;

type R<T> = Result<T, String>;

struct Db {
    file: std::fs::File,
    page_size: usize,
    usable: usize,
    pages: u32,
}

fn varint(b: &[u8]) -> R<(u64, usize)> {
    let mut v: u64 = 0;
    for i in 0..9 {
        let c = *b.get(i).ok_or("varint past the end")?;
        if i == 8 {
            return Ok(((v << 8) | c as u64, 9));
        }
        v = (v << 7) | (c & 0x7f) as u64;
        if c & 0x80 == 0 {
            return Ok((v, i + 1));
        }
    }
    unreachable!()
}

fn be(b: &[u8], at: usize, n: usize) -> R<u64> {
    let s = b.get(at..at + n).ok_or("field past the end")?;
    Ok(s.iter().fold(0u64, |v, c| (v << 8) | *c as u64))
}

/// A record's values: text as Some(bytes) (blobs too), integers as their value, the rest as None.
#[derive(Debug, PartialEq)]
enum Val {
    Null,
    Int(i64),
    Text(Vec<u8>),
    Other,
}

fn record(p: &[u8]) -> R<Vec<Val>> {
    let (hlen, mut at) = varint(p)?;
    let hlen = hlen as usize;
    let mut types = Vec::new();
    while at < hlen {
        let (t, n) = varint(p.get(at..).ok_or("record header")?)?;
        types.push(t);
        at += n;
    }
    let mut body = hlen;
    let mut out = Vec::new();
    for t in types {
        let (len, v) = match t {
            0 => (0, Val::Null),
            1..=6 => {
                let n = [1, 2, 3, 4, 6, 8][t as usize - 1];
                let raw = be(p, body, n)?;
                // Sign-extend from n bytes.
                let shift = 64 - 8 * n as u32;
                (n, Val::Int(((raw << shift) as i64) >> shift))
            }
            7 => (8, Val::Other),
            8 => (0, Val::Int(0)),
            9 => (0, Val::Int(1)),
            n if n >= 12 => {
                let len = ((n - 12) / 2) as usize;
                (len, Val::Text(p.get(body..body + len).ok_or("value past the end")?.to_vec()))
            }
            _ => return Err(format!("serial type {t}")),
        };
        out.push(v);
        body += len;
    }
    Ok(out)
}

impl Db {
    fn open(path: &Path) -> R<Self> {
        let file = std::fs::File::open(path).map_err(|e| e.to_string())?;
        let mut h = [0u8; 100];
        file.read_exact_at(&mut h, 0).map_err(|e| format!("header: {e}"))?;
        if &h[..16] != b"SQLite format 3\0" {
            return Err("not an SQLite file".into());
        }
        let ps = be(&h, 16, 2)? as usize;
        let page_size = if ps == 1 { 65536 } else { ps };
        if !(512..=65536).contains(&page_size) || !page_size.is_power_of_two() {
            return Err(format!("page size {page_size}"));
        }
        if be(&h, 56, 4)? != 1 {
            return Err("text not UTF-8".into());
        }
        let usable = page_size - h[20] as usize;
        let len = file.metadata().map_err(|e| e.to_string())?.len();
        let pages = (len / page_size as u64) as u32;
        Ok(Self { file, page_size, usable, pages })
    }

    fn read_page(&self, n: u32, buf: &mut Vec<u8>) -> R<()> {
        if n == 0 || n > self.pages {
            return Err(format!("page {n} of {}", self.pages));
        }
        buf.resize(self.page_size, 0);
        self.file.read_exact_at(buf, (n as u64 - 1) * self.page_size as u64).map_err(|e| format!("page {n}: {e}"))
    }

    /// A leaf cell's whole payload, following its overflow pages (reuses `out` and `ov` buffers).
    fn payload_into<'a>(&self, page: &'a [u8], at: usize, out: &'a mut Vec<u8>, ov: &mut Vec<u8>) -> R<&'a [u8]> {
        let (p, a) = varint(&page[at..])?;
        let (_, b) = varint(&page[at + a..])?;
        let start = at + a + b;
        let p = p as usize;
        let u = self.usable;
        let x = u - 35;
        let local = if p <= x {
            p
        } else {
            let m = ((u - 12) * 32 / 255) - 23;
            let k = m + (p - m) % (u - 4);
            if k <= x {
                k
            } else {
                m
            }
        };
        let slice = page.get(start..start + local).ok_or("cell past the page")?;
        if local == p {
            return Ok(slice);
        }
        out.clear();
        out.reserve(p);
        out.extend_from_slice(slice);
        let mut next = be(page, start + local, 4)? as u32;
        let mut hops = 0;
        while out.len() < p {
            hops += 1;
            if next == 0 || hops > self.pages {
                return Err("overflow chain broken".into());
            }
            self.read_page(next, ov)?;
            next = be(ov, 0, 4)? as u32;
            let take = (p - out.len()).min(u - 4);
            out.extend_from_slice(&ov[4..4 + take]);
        }
        Ok(out.as_slice())
    }

    /// Calls `f` with every row of the table b-tree at `root` until it returns true; true if it did.
    fn scan(&self, root: u32, f: &mut dyn FnMut(&[Val]) -> bool) -> R<bool> {
        let mut stack = vec![root];
        let mut seen = 0u32;
        let mut page = Vec::with_capacity(self.page_size);
        let mut overflow_buf = Vec::new();
        let mut payload_buf = Vec::new();
        while let Some(n) = stack.pop() {
            seen += 1;
            if seen > self.pages + 1 {
                return Err("b-tree loops".into());
            }
            self.read_page(n, &mut page)?;
            let h = if n == 1 { 100 } else { 0 };
            let kind = page[h];
            let cells = be(&page, h + 3, 2)? as usize;
            match kind {
                0x05 => {
                    stack.push(be(&page, h + 8, 4)? as u32);
                    for i in 0..cells {
                        let at = be(&page, h + 12 + 2 * i, 2)? as usize;
                        stack.push(be(&page, at, 4)? as u32);
                    }
                }
                0x0d => {
                    for i in 0..cells {
                        let at = be(&page, h + 8 + 2 * i, 2)? as usize;
                        let payload = self.payload_into(&page, at, &mut payload_buf, &mut overflow_buf)?;
                        let row = record(payload)?;
                        if f(&row) {
                            return Ok(true);
                        }
                    }
                }
                k => return Err(format!("page {n}: kind {k:#x} in a table")),
            }
        }
        Ok(false)
    }

    #[cfg_attr(not(test), allow(dead_code))]
    fn root_of(&self, table: &str) -> R<u32> {
        self.table(table).map(|(r, _)| r)
    }

    /// A table's root page and its columns' names in their order, from the `CREATE TABLE` sqlite keeps (columns added
    /// later with `ALTER TABLE … ADD COLUMN` are appended there, as in the records).
    fn table(&self, table: &str) -> R<(u32, Vec<String>)> {
        let mut found = None;
        self.scan(1, &mut |row| {
            if let [Val::Text(t), Val::Text(name), _, Val::Int(r), sql, ..] = row {
                if t == b"table" && name == table.as_bytes() {
                    let sql = if let Val::Text(s) = sql { String::from_utf8_lossy(s).into_owned() } else { String::new() };
                    found = Some((*r as u32, columns(&sql)));
                    return true;
                }
            }
            false
        })?;
        found.ok_or_else(|| format!("no table {table}"))
    }
}

/// The column names of a `CREATE TABLE name (a TEXT, b INTEGER, FOREIGN KEY …)`: the first word of each definition at
/// the outer level, without the table's constraints.
fn columns(sql: &str) -> Vec<String> {
    let (Some(open), Some(close)) = (sql.find('('), sql.rfind(')')) else { return Vec::new() };
    let body = &sql[open + 1..close.max(open + 1)];
    let (mut out, mut depth, mut start) = (Vec::new(), 0, 0);
    let mut defs = Vec::new();
    for (i, c) in body.char_indices() {
        match c {
            '(' => depth += 1,
            ')' => depth -= 1,
            ',' if depth == 0 => {
                defs.push(&body[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    defs.push(&body[start..]);
    for d in defs {
        let word = d.split_whitespace().next().unwrap_or("").trim_matches(|c| c == '"' || c == '`' || c == '[' || c == ']');
        if word.is_empty() || ["constraint", "primary", "unique", "check", "foreign"].contains(&word.to_ascii_lowercase().as_str()) {
            continue;
        }
        out.push(word.to_string());
    }
    out
}

/// What Allium's index has of one game (its `games` row): how often and how long it was played and when last (Unix
/// seconds; 0: never), Allium's own star, and the picture Allium took of the screen at its last saved state.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Row {
    pub play_count: i64,
    pub play_time: i64,
    pub last_played: i64,
    pub favorite: bool,
    pub screenshot: Option<std::path::PathBuf>,
}

/// Every game's row, by path, in one pass. Columns are found by name, so an index from an older Allium (without the
/// star or the screenshot) is read too: what it lacks stays at its default.
#[cfg(test)]
pub fn rows(db: &Path) -> R<std::collections::HashMap<Vec<u8>, Row>> {
    let d = Db::open(db)?;
    rows_from(&d)
}

fn rows_from(d: &Db) -> R<std::collections::HashMap<Vec<u8>, Row>> {
    let (root, cols) = d.table("games")?;
    let at = |name: &str| cols.iter().position(|c| c.eq_ignore_ascii_case(name));
    let path_at = at("path").unwrap_or(2);
    let (count, time, last, fav, shot) = (at("play_count"), at("play_time"), at("last_played"), at("favorite"), at("screenshot_path"));
    let mut map = std::collections::HashMap::new();
    d.scan(root, &mut |row| {
        let int = |i: Option<usize>| match i.and_then(|i| row.get(i)) {
            Some(Val::Int(v)) => *v,
            _ => 0,
        };
        if let Some(Val::Text(p)) = row.get(path_at) {
            let screenshot = match shot.and_then(|i| row.get(i)) {
                Some(Val::Text(s)) if !s.is_empty() => Some(std::path::PathBuf::from(String::from_utf8_lossy(s).into_owned())),
                _ => None,
            };
            map.insert(p.clone(), Row { play_count: int(count), play_time: int(time), last_played: int(last), favorite: int(fav) != 0, screenshot });
        }
        false
    })?;
    Ok(map)
}

fn sessions_from(d: &Db) -> R<std::collections::HashMap<Vec<u8>, i64>> {
    let (root, cols) = d.table("game_sessions")?;
    let at = |name: &str| cols.iter().position(|c| c.eq_ignore_ascii_case(name));
    let (path_at, end_at) = (at("game_path").ok_or("no game_path")?, at("end_time").ok_or("no end_time")?);
    let mut map: std::collections::HashMap<Vec<u8>, i64> = std::collections::HashMap::new();
    d.scan(root, &mut |row| {
        if let (Some(Val::Text(p)), Some(Val::Int(end))) = (row.get(path_at), row.get(end_at)) {
            let e = map.entry(p.clone()).or_insert(0);
            *e = (*e).max(*end);
        }
        false
    })?;
    Ok(map)
}

/// Reads both `games` and `game_sessions` from one open file handle.
pub fn rows_and_sessions(db: &Path) -> R<(std::collections::HashMap<Vec<u8>, Row>, std::collections::HashMap<Vec<u8>, i64>)> {
    let d = Db::open(db)?;
    let r = rows_from(&d)?;
    let s = sessions_from(&d).unwrap_or_default();
    Ok((r, s))
}

/// When each game was last played in a session alliumd recorded (`game_sessions.end_time`, Unix seconds), by path.
/// (`games.last_played` is no time: Allium counts it up, MAX + 1, at every start.)
pub fn last_sessions(db: &Path) -> R<std::collections::HashMap<Vec<u8>, i64>> {
    let d = Db::open(db)?;
    sessions_from(&d)
}

/// Allium's index schemas this writes into: `PRAGMA user_version` as rusqlite_migration leaves it (12 migrations in
/// Allium v1.0.0 to v1.0.3). Any other: read only, as before (a newer Allium may have changed what a row needs).
pub const KNOWN_SCHEMAS: [i64; 1] = [12];

/// Adds a game Allium's index does not have yet, exactly as Allium's own list does just before it starts a game
/// (`Database::increment_play_count`: a new row with play count 1, no play time, `last_played` one past the highest),
/// so alliumd can record the session and its time (foreign key on `games.path`), its in-game menu knows the game, and a
/// power-off resumes it. Never touches a row that is there (Ok(false)), never changes the schema; one transaction.
/// Refuses (Err, nothing written) an index of an unknown schema, a missing table or column, a locked one after two
/// seconds (alliumd writing), or one that is damaged.
pub fn add_game(db: &Path, name: &str, path: &str, image: Option<&str>) -> R<bool> {
    use rusqlite::{params, Connection, OpenFlags, OptionalExtension, TransactionBehavior};
    let err = |e: rusqlite::Error| e.to_string();
    let mut conn = Connection::open_with_flags(db, OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX).map_err(err)?;
    conn.busy_timeout(std::time::Duration::from_secs(2)).map_err(err)?;
    let version: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0)).map_err(err)?;
    if !KNOWN_SCHEMAS.contains(&version) {
        return Err(format!("Allium's index has schema version {version}, not one this knows ({KNOWN_SCHEMAS:?}): read only"));
    }
    let cols: Vec<String> = conn.prepare("PRAGMA table_info(games)").and_then(|mut s| s.query_map([], |r| r.get::<_, String>(1))?.collect()).map_err(err)?;
    for c in ["name", "path", "image", "play_count", "play_time", "last_played", "core", "rating", "release_date"] {
        if !cols.iter().any(|x| x == c) {
            return Err(format!("Allium's index has no games.{c}: read only"));
        }
    }
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate).map_err(err)?;
    let there: Option<i64> = tx.query_row("SELECT 1 FROM games WHERE path = ?", [path], |r| r.get(0)).optional().map_err(err)?;
    if there.is_some() {
        tx.rollback().map_err(err)?;
        return Ok(false);
    }
    tx.execute(
        "INSERT INTO games (name, path, image, play_count, play_time, last_played, core, rating, release_date)
         VALUES (?, ?, ?, 1, 0, (SELECT COALESCE(MAX(last_played), 0) + 1 FROM games), NULL, NULL, NULL)",
        params![name, path, image],
    )
    .map_err(err)?;
    tx.commit().map_err(err)?;
    Ok(true)
}

#[cfg(test)]
/// Whether `db`'s `games` table has a row whose path (its third column) is `path`, exactly as Allium compares it.
pub fn knows(db: &Path, path: &str) -> R<bool> {
    let d = Db::open(db)?;
    let root = d.root_of("games")?;
    d.scan(root, &mut |row| matches!(row.get(2), Some(Val::Text(p)) if p == path.as_bytes()))
}

/// Every path in `games` (the keys of [`rows`]).
#[cfg(test)]
pub fn paths(db: &Path) -> R<std::collections::HashSet<Vec<u8>>> {
    Ok(rows(db)?.into_keys().collect())
}

#[cfg(test)]
/// How many rows `games` has.
pub fn games(db: &Path) -> R<usize> {
    let d = Db::open(db)?;
    let root = d.root_of("games")?;
    let mut n = 0;
    d.scan(root, &mut |_| {
        n += 1;
        false
    })?;
    Ok(n)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A database with Allium's games schema (as its migrations leave it, with the full-text index and the sessions'
    /// foreign key), made by Python's sqlite3; `None` when there is no python3 (the test then says so and passes).
    fn make(name: &str, rows: usize, long: bool, page_size: u32) -> Option<std::path::PathBuf> {
        let path = std::env::temp_dir().join(format!("mini-alliumdb-{name}-{}.db", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let script = format!(
            r#"
import sqlite3, sys
c = sqlite3.connect(sys.argv[1])
c.execute("PRAGMA page_size={page_size}")
c.executescript('''
CREATE TABLE games (id INTEGER PRIMARY KEY, name TEXT NOT NULL, path TEXT NOT NULL UNIQUE, image TEXT,
  play_count INTEGER NOT NULL, play_time INTEGER NOT NULL, last_played INTEGER NOT NULL, core TEXT, rating INTEGER,
  release_date STRING, developer STRING, publisher STRING, genres STRING NOT NULL DEFAULT '[]',
  favorite INTEGER NOT NULL DEFAULT 0, screenshot_path TEXT);
CREATE VIRTUAL TABLE games_fts USING fts5(name, path, developer, publisher, content='games', content_rowid='id');
CREATE TRIGGER games_fts_ai AFTER INSERT ON games BEGIN
  INSERT INTO games_fts(rowid, name, path, developer, publisher) VALUES (new.id, new.name, new.path, new.developer, new.publisher);
END;
CREATE TABLE key_value (key TEXT PRIMARY KEY, value TEXT NOT NULL);
CREATE TABLE game_sessions (id INTEGER PRIMARY KEY, game_path TEXT NOT NULL, start_time INTEGER NOT NULL,
  end_time INTEGER NOT NULL, duration INTEGER NOT NULL, FOREIGN KEY (game_path) REFERENCES games(path));
''')
for i in range({rows}):
    name = 'Game %05d' % i
    pad = ('x' * 5000) if ({long} and i % 7 == 3) else ''
    c.execute("INSERT INTO games (name, path, image, play_count, play_time, last_played, core) VALUES (?,?,?,?,?,?,?)",
              (name, '/mnt/SDCARD/Roms/GBA/%s%s.gba' % (name, pad), '/mnt/SDCARD/Roms/GBA/Imgs/%s.png' % name, i % 3, i * 60, i, 'gpsp'))
c.execute("INSERT INTO key_value VALUES ('has_indexed', 'true')")
c.commit()
"#,
            long = if long { "True" } else { "False" }
        );
        let ok = std::process::Command::new("python3").arg("-c").arg(script).arg(&path).status().map(|s| s.success()).unwrap_or(false);
        if !ok {
            eprintln!("python3 with sqlite3 missing: alliumdb not checked");
            return None;
        }
        Some(path)
    }

    #[test]
    fn a_game_in_alliums_index_is_known_one_not_in_it_is_not() {
        let Some(db) = make("small", 5, false, 4096) else { return };
        assert_eq!(games(&db), Ok(5));
        assert_eq!(knows(&db, "/mnt/SDCARD/Roms/GBA/Game 00003.gba"), Ok(true));
        assert_eq!(knows(&db, "/mnt/SDCARD/Roms/GBA/Game 00005.gba"), Ok(false));
        // Exactly as Allium compares: a doubled slash or another case is another path.
        assert_eq!(knows(&db, "/mnt/SDCARD//Roms/GBA/Game 00003.gba"), Ok(false));
        assert_eq!(knows(&db, "/mnt/sdcard/Roms/GBA/Game 00003.gba"), Ok(false));
        std::fs::remove_file(&db).unwrap();
    }

    #[test]
    fn a_big_index_with_interior_pages_and_overflowing_rows_is_read_whole() {
        let Some(db) = make("big", 3000, true, 1024) else { return };
        assert_eq!(games(&db), Ok(3000));
        // The last row (2999 % 7 == 3 is a long one, so 2998).
        assert_eq!(knows(&db, "/mnt/SDCARD/Roms/GBA/Game 02998.gba"), Ok(true));
        let long = format!("/mnt/SDCARD/Roms/GBA/Game 00010{}.gba", "x".repeat(5000));
        assert_eq!(knows(&db, &long), Ok(true));
        assert_eq!(knows(&db, "/mnt/SDCARD/Roms/GBA/Game 00010.gba"), Ok(false));
        let set = paths(&db).unwrap();
        assert_eq!(set.len(), 3000);
        assert!(set.contains(long.as_bytes()));
        std::fs::remove_file(&db).unwrap();
    }

    #[test]
    fn a_rows_plays_time_star_and_screenshot_are_read_by_column_name() {
        let Some(db) = make("rows", 4, false, 4096) else { return };
        let ok = std::process::Command::new("python3")
            .arg("-c")
            .arg("import sqlite3,sys\nc=sqlite3.connect(sys.argv[1])\nc.execute(\"UPDATE games SET favorite=1, screenshot_path='/mnt/SDCARD/Saves/CurrentProfile/screenshots/X.png' WHERE name='Game 00002'\")\nc.commit()")
            .arg(&db)
            .status()
            .is_ok_and(|s| s.success());
        assert!(ok);
        let rows = rows(&db).unwrap();
        let r = &rows[b"/mnt/SDCARD/Roms/GBA/Game 00002.gba".as_slice()];
        assert_eq!((r.play_count, r.play_time, r.last_played, r.favorite), (2, 120, 2, true));
        assert_eq!(r.screenshot.as_deref(), Some(Path::new("/mnt/SDCARD/Saves/CurrentProfile/screenshots/X.png")));
        let r0 = &rows[b"/mnt/SDCARD/Roms/GBA/Game 00000.gba".as_slice()];
        assert_eq!((r0.play_count, r0.favorite, r0.screenshot.is_none()), (0, false, true));
        std::fs::remove_file(&db).unwrap();
    }

    #[test]
    fn columns_come_from_the_create_statement_without_its_constraints() {
        let c = columns("CREATE TABLE games (id INTEGER PRIMARY KEY, name TEXT NOT NULL, genres STRING NOT NULL DEFAULT '[]', x NUMERIC(10, 2), FOREIGN KEY (a) REFERENCES b(c), screenshot_path TEXT)");
        assert_eq!(c, ["id", "name", "genres", "x", "screenshot_path"]);
    }


    /// Allium's index as its 12 migrations leave it (games, the full-text index and its triggers, game_sessions with the
    /// foreign key), schema version `version`, with `rows` (name, path, play_count, last_played).
    fn allium_db(name: &str, version: i64, rows: &[(&str, &str, i64, i64)]) -> std::path::PathBuf {
        let path = std::env::temp_dir().join(format!("mini-alliumdb-w-{name}-{}.db", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let c = rusqlite::Connection::open(&path).unwrap();
        c.execute_batch(
            "CREATE TABLE games (id INTEGER PRIMARY KEY, name TEXT NOT NULL, path TEXT NOT NULL UNIQUE, image TEXT,
               play_count INTEGER NOT NULL, play_time INTEGER NOT NULL, last_played INTEGER NOT NULL, core TEXT, rating INTEGER,
               release_date STRING, developer STRING, publisher STRING, genres STRING NOT NULL DEFAULT '[]',
               favorite INTEGER NOT NULL DEFAULT 0, screenshot_path TEXT);
             CREATE VIRTUAL TABLE games_fts USING fts5(name, path, developer, publisher, content='games', content_rowid='id');
             CREATE TRIGGER games_fts_ai AFTER INSERT ON games BEGIN
               INSERT INTO games_fts(rowid, name, path, developer, publisher) VALUES (new.id, new.name, new.path, new.developer, new.publisher);
             END;
             CREATE TABLE key_value (key TEXT PRIMARY KEY, value TEXT NOT NULL);
             CREATE TABLE game_sessions (id INTEGER PRIMARY KEY, game_path TEXT NOT NULL, start_time INTEGER NOT NULL,
               end_time INTEGER NOT NULL, duration INTEGER NOT NULL, FOREIGN KEY (game_path) REFERENCES games(path));",
        )
        .unwrap();
        for (n, p, count, last) in rows {
            c.execute("INSERT INTO games (name, path, image, play_count, play_time, last_played) VALUES (?, ?, NULL, ?, 600, ?)", rusqlite::params![n, p, count, last]).unwrap();
        }
        c.pragma_update(None, "user_version", version).unwrap();
        path
    }

    fn row(db: &Path, p: &str) -> Option<(String, i64, i64, i64)> {
        let c = rusqlite::Connection::open(db).unwrap();
        c.query_row("SELECT name, play_count, play_time, last_played FROM games WHERE path = ?", [p], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))).ok()
    }

    /// alliumd at a game's end (`update_play_time`): the play time, then the session with the foreign key on.
    fn alliumd_records(db: &Path, p: &str) -> Result<(), rusqlite::Error> {
        let c = rusqlite::Connection::open(db)?;
        c.execute_batch("PRAGMA foreign_keys = ON")?;
        c.execute("UPDATE games SET play_time = play_time + 60 WHERE path = ?", [p])?;
        c.execute("INSERT INTO game_sessions (game_path, start_time, end_time, duration) VALUES (?, 1, 61, 60)", [p])?;
        Ok(())
    }

    #[test]
    fn a_game_missing_from_an_empty_index_is_added_as_allium_adds_it_and_alliumd_can_record_it() {
        let db = allium_db("empty", 12, &[]);
        let p = "/mnt/SDCARD/Roms/GBA/Golden Sun (USA).gba";
        assert!(alliumd_records(&db, p).is_err(), "without the row alliumd's session write fails (the reboot loop)");
        assert_eq!(add_game(&db, "Golden Sun", p, Some("/mnt/SDCARD/Roms/GBA/Imgs/Golden Sun (USA).png")), Ok(true));
        assert_eq!(row(&db, p), Some(("Golden Sun".into(), 1, 0, 1)));
        alliumd_records(&db, p).unwrap();
        assert_eq!(row(&db, p).unwrap().2, 60, "alliumd added the play time");
        // Allium's search finds it (the trigger filled the full-text index).
        let c = rusqlite::Connection::open(&db).unwrap();
        let n: i64 = c.query_row("SELECT COUNT(*) FROM games_fts WHERE games_fts MATCH 'Golden'", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 1);
        assert_eq!(last_sessions(&db).unwrap().get(p.as_bytes()), Some(&61));
        std::fs::remove_file(&db).unwrap();
    }

    #[test]
    fn a_row_allium_has_is_never_changed_and_a_new_one_comes_last_played() {
        let a = "/mnt/SDCARD/Roms/GBA/A.gba";
        let db = allium_db("partly", 12, &[("Allium's own name", a, 7, 41)]);
        assert_eq!(add_game(&db, "Our title", a, None), Ok(false));
        assert_eq!(row(&db, a), Some(("Allium's own name".into(), 7, 600, 41)), "untouched");
        let b = "/mnt/SDCARD/Roms/GBA/B.gba";
        assert_eq!(add_game(&db, "B", b, None), Ok(true));
        assert_eq!(row(&db, b).unwrap().3, 42, "one past the highest, as Allium counts");
        std::fs::remove_file(&db).unwrap();
    }

    #[test]
    fn a_locked_index_an_unknown_schema_a_damaged_or_missing_file_are_left_as_they_are() {
        let p = "/mnt/SDCARD/Roms/GBA/X.gba";
        // alliumd writing at the same moment: its write lock held past our two seconds.
        let db = allium_db("locked", 12, &[]);
        let holder = rusqlite::Connection::open(&db).unwrap();
        holder.execute_batch("BEGIN IMMEDIATE; UPDATE games SET play_time = 1;").unwrap();
        let t = std::time::Instant::now();
        assert!(add_game(&db, "X", p, None).is_err());
        assert!(t.elapsed() < std::time::Duration::from_secs(5));
        holder.execute_batch("ROLLBACK").unwrap();
        assert_eq!(row(&db, p), None);
        // Once alliumd is done, it goes in.
        assert_eq!(add_game(&db, "X", p, None), Ok(true));
        std::fs::remove_file(&db).unwrap();
        for v in [11, 13, 0] {
            let db = allium_db(&format!("v{v}"), v, &[]);
            assert!(add_game(&db, "X", p, None).unwrap_err().contains("schema version"), "version {v}");
            assert_eq!(row(&db, p), None);
            std::fs::remove_file(&db).unwrap();
        }
        let junk = std::env::temp_dir().join(format!("mini-alliumdb-w-junk-{}.db", std::process::id()));
        std::fs::write(&junk, vec![7u8; 8192]).unwrap();
        assert!(add_game(&junk, "X", p, None).is_err());
        assert_eq!(std::fs::read(&junk).unwrap(), vec![7u8; 8192], "a damaged file is not touched");
        std::fs::remove_file(&junk).unwrap();
        let missing = std::env::temp_dir().join(format!("mini-alliumdb-w-none-{}.db", std::process::id()));
        assert!(add_game(&missing, "X", p, None).is_err());
        assert!(!missing.exists(), "no index is made where there is none");
    }

    #[test]
    fn no_file_or_another_file_is_an_error_which_means_unknown() {
        assert!(knows(Path::new("/nonexistent/allium.db"), "/x").is_err());
        let p = std::env::temp_dir().join(format!("mini-alliumdb-junk-{}", std::process::id()));
        std::fs::write(&p, vec![7u8; 4096]).unwrap();
        assert!(knows(&p, "/x").is_err());
        std::fs::remove_file(&p).unwrap();
    }
}
