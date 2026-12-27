//! One pairing per Pocket. Network work stays on a worker. Only the approval code and
//! the link built from the chosen server may be shown while it runs.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use crate::romm::{self, Account, Failure, Net, Pairing, Poll};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Owner {
    server: String,
    user: String,
}

impl From<&Account> for Owner {
    fn from(a: &Account) -> Self {
        Self { server: romm::normalize_server(&a.server).unwrap_or_else(|_| a.server.clone()), user: a.user.clone() }
    }
}

#[derive(Deserialize)]
struct Header {
    owner: Option<Owner>,
}

pub(crate) fn load_book<T: serde::de::DeserializeOwned + Default>(data: &Path, path: &Path) -> T {
    let Ok(bytes) = std::fs::read(path) else { return T::default() };
    let Ok(header) = serde_json::from_slice::<Header>(&bytes) else { return T::default() };
    if header.owner.is_some() && header.owner != romm::account(data).as_ref().map(Owner::from) {
        return T::default();
    }
    serde_json::from_slice(&bytes).unwrap_or_default()
}

pub(crate) fn book_bytes(data: &Path, book: &impl Serialize) -> serde_json::Result<Vec<u8>> {
    #[derive(Serialize)]
    struct Stored<'a, T> {
        #[serde(skip_serializing_if = "Option::is_none")]
        owner: Option<Owner>,
        #[serde(flatten)]
        book: &'a T,
    }
    serde_json::to_vec(&Stored { owner: romm::account(data).as_ref().map(Owner::from), book })
}

pub(crate) fn pending(data: &Path) -> usize {
    crate::romm_saves::Book::load(data).waiting().len() + crate::romm_states::Book::load(data).pending().len()
}

fn remove(path: &Path) -> Result<(), Failure> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(_) => Err(Failure::CantWrite),
    }
}

static ACTIVE: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

/// Held through the account change, including the trip to the event loop.
#[derive(Debug)]
pub struct Slot(PathBuf);

impl Slot {
    pub fn take(data: &Path) -> Option<Self> {
        let mut active = ACTIVE.lock().unwrap();
        if active.iter().any(|d| d == data) {
            return None;
        }
        active.push(data.to_owned());
        Some(Self(data.to_owned()))
    }

    /// The one-time code is only used for older servers. It grants read access.
    pub fn pair(&self, net: &dyn Net, server: &str, code: Option<&str>, stopped: &dyn Fn() -> bool, show: &dyn Fn(Pairing)) -> Result<Verified, Failure> {
        if stopped() {
            return Err(Failure::Stopped);
        }
        let (token, device_id, saves, private) = if let Some(code) = code {
            let (token, id) = romm::exchange_code(net, server, code)?;
            (token, id, false, None)
        } else {
            let name = match crate::device::current().model {
                Some(m) => format!("pocket-ui ({})", m.name()),
                None => "pocket-ui".into(),
            };
            let mut p = romm::device_init(net, server, &romm::device_identifier(&self.0), &name)?;
            if p.user_code.len() > 32 || !p.user_code.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') || p.user_code.contains(&p.device_code) {
                return Err(Failure::NotRomm);
            }
            // Never forward a server-supplied path, query or private code to either UI.
            let private = std::mem::take(&mut p.device_code);
            p.url = format!("{server}/pair/device?user_code={}", p.user_code);
            let until = Instant::now() + Duration::from_secs(p.expires_in);
            let mut interval = Duration::from_secs(p.interval);
            if stopped() {
                return Err(Failure::Stopped);
            }
            show(p);
            loop {
                let next = (Instant::now() + interval).min(until);
                while Instant::now() < next && !stopped() {
                    std::thread::sleep(Duration::from_millis(100));
                }
                if stopped() {
                    return Err(Failure::Stopped);
                }
                if Instant::now() >= until {
                    return Err(Failure::Expired);
                }
                match romm::device_poll(net, server, &private) {
                    Poll::Waiting => {}
                    Poll::SlowDown => interval += Duration::from_secs(5),
                    Poll::Approved { token, device_id, saves } => break (token, device_id, saves, Some(private)),
                    Poll::Failed(f) => return Err(f),
                }
            }
        };
        if stopped() {
            return Err(Failure::Stopped);
        }
        // Profiles without me.read can pair, but must never echo credentials as a name.
        let profile = match romm::whoami(net, server, &token) {
            Err(Failure::Unreachable | Failure::Server(500..=599)) if !stopped() => romm::whoami(net, server, &token),
            other => other,
        };
        let user = match profile {
            Ok(u) if u.contains(&token) || private.as_ref().is_some_and(|s| u.contains(s)) => return Err(Failure::NotRomm),
            Ok(u) => u,
            Err(Failure::SignedOut) => return Err(Failure::SignedOut),
            Err(_) => String::new(),
        };
        if stopped() {
            return Err(Failure::Stopped);
        }
        let mut previous = romm::account(&self.0).as_ref().map(Owner::from);
        if let Some(old) = previous.as_mut().filter(|o| o.server == server && o.user.is_empty()) {
            if let Some(t) = romm::token(&self.0) {
                if let Ok(name) = romm::whoami(net, server, &t) {
                    if !name.contains(&t) && !name.contains(&token) && !private.as_ref().is_some_and(|s| name.contains(s)) {
                        old.user = name;
                    }
                }
            }
        }
        if stopped() { return Err(Failure::Stopped); }
        Ok(Verified { account: Account { server: server.into(), user, device_id, saves }, token, previous })
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        ACTIVE.lock().unwrap().retain(|d| d != &self.0);
    }
}

#[derive(Clone, PartialEq)]
pub struct Verified {
    account: Account,
    token: String,
    previous: Option<Owner>,
}

impl std::fmt::Debug for Verified {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("RomM")
    }
}

impl Verified {
    pub fn same_account(&self) -> bool {
        !self.account.user.is_empty() && self.previous.as_ref() == Some(&Owner::from(&self.account))
    }

    /// The pairing worker waits for both syncs, then holds their locks through the
    /// short account edit. No network request or lock acquisition in that edit.
    pub(crate) fn install<T>(self, data: &Path, apply: impl FnOnce(Self) -> Result<T, Failure>) -> Result<T, Failure> {
        let saves = crate::romm_saves::ONE.lock().unwrap_or_else(|e| e.into_inner());
        let states = crate::romm_states::ONE.lock().unwrap_or_else(|e| e.into_inner());
        let old = romm::account(data).as_ref().map(Owner::from);
        let next = Owner::from(&self.account);
        let keep = self.same_account();
        if self.previous.as_ref().is_some_and(|o| o.server == next.server && (o.user.is_empty() || next.user.is_empty()))
            && pending(data) != 0 {
            return Err(Failure::UnknownOwner);
        }
        let paths = [crate::romm_saves::Book::path(data), crate::romm_states::Book::path(data)];
        let mut recovered = Vec::new();
        for path in &paths {
            let bytes = match std::fs::read(path) {
                Ok(bytes) => bytes,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                Err(_) => return Err(Failure::CantWrite),
            };
            let Ok(header) = serde_json::from_slice::<Header>(&bytes) else { remove(path)?; continue };
            if old.is_none() || (header.owner.is_some() && header.owner != old) {
                remove(path)?;
            } else if header.owner.is_none() || (keep && old != self.previous) {
                // Bind legacy books before replacing the account. When whoami just
                // recovered the same name, both logins can read a legacy book.
                let mut value: serde_json::Value = serde_json::from_slice(&bytes).map_err(|_| Failure::CantWrite)?;
                let fields = value.as_object_mut().ok_or(Failure::CantWrite)?;
                if keep && old != self.previous {
                    fields.remove("owner");
                } else {
                    fields.insert("owner".into(), serde_json::json!(old));
                }
                crate::fsutil::write_atomic(path, &serde_json::to_vec(&value).unwrap()).map_err(|_| Failure::CantWrite)?;
                if keep && old != self.previous {
                    recovered.push((path, value));
                }
            }
        }
        let result = apply(self);
        if result.is_ok() && !keep {
            crate::romm_saves::forget_locked(data, &saves);
            crate::romm_states::forget_locked(data, &states);
        }
        // A failed edit leaves the previous login in place. If the card is full,
        // the legacy file still works and the next book write adds its owner.
        for (path, mut value) in recovered {
            value["owner"] = if result.is_ok() { serde_json::json!(next) } else { serde_json::json!(old) };
            let _ = crate::fsutil::write_atomic(path, &serde_json::to_vec(&value).unwrap());
        }
        result
    }

    /// Called only on the pairing worker for a handheld pairing.
    pub fn save(self, data: &Path) -> Result<Self, Failure> {
        self.install(data, |v| {
            v.commit(data)?;
            Ok(v)
        })
    }

    pub(crate) fn commit(&self, data: &Path) -> Result<(), Failure> {
        let account = &self.account;
        if !self.same_account() {
            remove(&romm::dir(data).join("catalog.json"))?;
        }
        // save_account writes the private token first. If the second write fails,
        // never leave the old profile pointing at a different server's token.
        let previous_token = romm::token(data);
        if romm::save_account(data, account, &self.token).is_err() {
            let file = romm::dir(data).join("token");
            if romm::token(data) != previous_token {
                if !previous_token.is_some_and(|t| crate::secret::write_private(&file, t.as_bytes()).is_ok()) {
                    let _ = std::fs::remove_file(file);
                }
            }
            return Err(Failure::CantWrite);
        }
        if self.previous.is_none() {
            crate::romm_shelf::Prefs::first_pairing(data);
        }
        let _ = std::fs::remove_file(romm::dir(data).join("server"));
        Ok(())
    }

    pub fn into_parts(self) -> (Account, String) {
        (self.account, self.token)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::romm_saves::{decide, Base, Book, ServerSave, Step};

    fn replacement(data: &Path, server: &str, user: &str) -> Verified {
        Verified {
            account: Account { server: server.into(), user: user.into(), ..Default::default() },
            token: "replacement".into(),
            previous: romm::account(data).as_ref().map(Owner::from),
        }
    }

    #[test]
    fn an_unknown_old_user_can_pair_after_a_download_but_not_with_pending_uploads() {
        let data = crate::testutil::TestDir::new("romm-files");
        let server = "https://games.test";
        for (old, new) in [("", "River"), ("River", ""), ("", "")] {
            romm::save_account(&data, &Account { server: server.into(), user: old.into(), ..Default::default() }, "prior").unwrap();
            let mut book = Book::default();
            book.files.insert(17, "signature".into());
            book.games.insert(17, Base { waiting: true, ..Default::default() });
            book.save(&data).unwrap();
            assert_eq!(replacement(&data, server, new).save(&data), Err(Failure::UnknownOwner));
            assert_eq!(Book::load(&data).waiting(), [17]);
            book.games.clear();
            book.save(&data).unwrap();
            replacement(&data, server, new).save(&data).unwrap();
            assert_eq!(romm::account(&data).unwrap().user, new);
        }
    }

    #[test]
    fn orphan_books_never_supply_another_accounts_versions() {
        use crate::romm_states::{Book as States, Pending};
        let data = crate::testutil::TestDir::new("romm-orphan");
        let server = "https://games.test";
        replacement(&data, server, "River").save(&data).unwrap();
        crate::romm_saves::update_book(&data, |b| b.games.entry(17).or_default().waiting = true);
        let mut states = States::default();
        states.games.entry(17).or_default().pending = Some(Pending { core: "core".into(), size: 12, time: 1 });
        std::fs::write(States::path(&data), book_bytes(&data, &states).unwrap()).unwrap();
        assert_eq!(pending(&data), 2);
        assert_eq!(replacement(&data, server, "").save(&data), Err(Failure::UnknownOwner));
        crate::romm_saves::update_book(&data, |b| b.games.clear());
        assert_eq!(replacement(&data, server, "").save(&data), Err(Failure::UnknownOwner));
        crate::romm_saves::update_book(&data, |b| b.games.entry(17).or_default().waiting = true);
        // Power loss after the new login was written but before cleanup.
        romm::save_account(&data, &Account { server: server.into(), user: "Sam".into(), ..Default::default() }, "other").unwrap();
        assert_eq!(pending(&data), 0);
        assert!(Book::load(&data).games.is_empty());
        romm::forget_login(&data);
        replacement(&data, "https://other.test", "River").save(&data).unwrap();
        assert!(!Book::path(&data).exists() && !States::path(&data).exists());
    }

    #[test]
    fn legacy_books_survive_equivalent_addresses_and_gain_an_owner() {
        for (typed, server) in [("HTTPS://Games.TEST.:443/path/", "https://games.test/path"), ("http://games.test:80", "http://games.test")] {
            let data = crate::testutil::TestDir::new("romm-port");
            romm::save_account(&data, &Account { server: typed.into(), user: "Sam".into(), ..Default::default() }, "prior").unwrap();
            let mut book = Book::default();
            book.games.entry(17).or_default().waiting = true;
            std::fs::write(Book::path(&data), serde_json::to_vec(&book).unwrap()).unwrap();
            replacement(&data, server, "Sam").save(&data).unwrap();
            assert_eq!(Book::load(&data).waiting(), [17]);
            let header: Header = serde_json::from_slice(&std::fs::read(Book::path(&data)).unwrap()).unwrap();
            assert_eq!(header.owner.unwrap().server, server);
        }
    }

    #[test]
    fn an_unknown_user_cannot_take_over_pending_saves() {
        let data = crate::testutil::TestDir::new("romm-unknown");
        let account = Account { server: "https://games.test".into(), user: "Sam".into(), ..Default::default() };
        romm::save_account(&data, &account, "original").unwrap();
        let mut book = Book::default();
        book.games.insert(17, Base { waiting: true, ..Default::default() });
        book.save(&data).unwrap();
        let unknown = Account { user: String::new(), ..account.clone() };
        assert_eq!(Verified { account: unknown, token: "replacement".into(), previous: Some(Owner::from(&account)) }.save(&data), Err(Failure::UnknownOwner));
        assert_eq!(romm::account(&data), Some(account));
        assert!(romm::token(&data).as_deref() == Some("original"));
        assert_eq!(Book::load(&data).waiting(), [17]);
    }

    #[test]
    fn pairing_preserves_waiting_saves_only_for_the_same_account() {
        let data = crate::testutil::TestDir::new("romm-pair");
        let account = Account { server: "https://games.test".into(), user: "Sam".into(), ..Default::default() };
        let remote = ServerSave { id: 8, md5: Some("old".into()), size: 12, updated: 1, device: None, played: None };
        for (server, user, keep) in [("https://games.test", "Sam", true), ("https://other.test", "Sam", false), ("https://games.test", "Alex", false)] {
            romm::save_account(&data, &account, "original").unwrap();
            let mut book = Book { on: Some(true), ..Default::default() };
            book.games.insert(17, Base { md5: "old".into(), id: 8, waiting: true, ..Default::default() });
            book.save(&data).unwrap();
            let next = Account { server: server.into(), user: user.into(), device_id: Some("new".into()), saves: true };
            Verified { account: next.clone(), token: "replacement".into(), previous: Some(Owner::from(&account)) }.save(&data).unwrap();
            assert_eq!(romm::account(&data), Some(next));
            let saved = Book::load(&data);
            if keep {
                assert_eq!(saved.waiting(), [17]);
                assert_eq!(decide(Some("new"), saved.games.get(&17), Some(&remote)), Step::Send);
                assert_eq!(saved, book);
            } else {
                assert!(!Book::path(&data).exists());
            }
        }
    }
}
