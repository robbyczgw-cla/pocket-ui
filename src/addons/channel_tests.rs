use super::super::testkit::{hash, key, list_of, LIST, LIST_SIG};
use super::*;
use crate::testutil::TestDir;

fn slot(list: &SignedList) -> Slot {
    Slot::Good(ChannelState::of(&list.list))
}

/// The card: what was put on it, in order, and whether it still takes anything.
#[derive(Default)]
struct Card {
    lists: Vec<SignedList>,
    state: Option<ChannelState>,
    list_fails: bool,
    state_fails: bool,
}

impl Keep for Card {
    fn save_list(&mut self, list: &SignedList) -> io::Result<()> {
        if self.list_fails { return Err(io::ErrorKind::StorageFull.into()) }
        self.lists.push(list.clone());
        Ok(())
    }
    fn save_state(&mut self, state: &ChannelState) -> io::Result<()> {
        if self.state_fails { return Err(io::ErrorKind::StorageFull.into()) }
        assert!(self.lists.iter().any(|l| l.list.sha256 == state.list_sha256), "the list has to be on the card before the slots name it");
        self.state = Some(state.clone());
        Ok(())
    }
}

impl Card {
    /// What the next start of the app finds.
    fn read_again(&self) -> Known {
        let slot = self.state.clone().map_or(Slot::Empty, Slot::Good);
        Known::new([slot.clone(), slot], Ok(self.lists.clone()))
    }
}

fn admit(known: &mut Known, list: &SignedList) -> Result<(), Refusal> {
    known.admit(list, &mut Card::default()).map(|a| assert_eq!(a.list(), &list.list))
}

fn fresh() -> Known {
    Known::new([Slot::Empty, Slot::Empty], Ok(vec![]))
}

#[test]
fn lists_only_go_forward_also_after_a_restart() {
    let (seven, seven_too, eight, six) = (list_of(7, &[], ""), list_of(7, &[], " "), list_of(8, &[], ""), list_of(6, &[], ""));
    let mut card = Card::default();
    let mut known = fresh();
    known.admit(&seven, &mut card).unwrap();
    for mut known in [known, card.read_again()] {
        assert_eq!(admit(&mut known, &six), Err(Refusal::Older));
        assert_eq!(admit(&mut known, &seven_too), Err(Refusal::Changed), "the same serial with other bytes");
        assert_eq!(admit(&mut known, &seven), Ok(()), "the same list again");
        assert_eq!(admit(&mut known, &eight), Ok(()));
    }
}

/// The newer slot was damaged after list 8. The older slot only knows list 7, but list 8 itself is on the card.
#[test]
fn a_damaged_slot_lets_no_other_list_pass() {
    let (seven, eight) = (list_of(7, &[], ""), list_of(8, &[], ""));
    for slots in [[Slot::Damaged, slot(&seven)], [slot(&seven), Slot::Damaged]] {
        let known = Known::new(slots.clone(), Ok(vec![seven.clone(), eight.clone()]));
        assert_eq!(admit(&mut known.clone(), &list_of(8, &[], " ")), Err(Refusal::Changed));
        assert_eq!(admit(&mut known.clone(), &seven), Err(Refusal::Older));
        assert_eq!(admit(&mut known.clone(), &eight), Ok(()));
        // Without a signed list to back the one slot, nobody can say what the other one knew.
        assert_eq!(admit(&mut Known::new(slots, Ok(vec![])), &eight), Err(Refusal::Repair));
    }
}

#[test]
fn what_cannot_be_read_is_never_taken_for_empty() {
    let seven = list_of(7, &[hash("bad one")], "");
    let nine = list_of(9, &[hash("bad one")], "");
    let failed = || Err(io::Error::from_raw_os_error(libc::EIO));
    for (what, slots, lists) in [
        ("a read error in one slot", [slot(&seven), Slot::Unreadable], Ok(vec![seven.clone()])),
        ("the lists can't be read", [slot(&seven), slot(&seven)], failed()),
        ("the lists can't be read, no slot yet", [Slot::Empty, Slot::Empty], failed()),
        ("both slots damaged", [Slot::Damaged, Slot::Damaged], Ok(vec![seven.clone()])),
    ] {
        let mut known = Known::new(slots, lists);
        assert_eq!(admit(&mut known, &nine), Err(Refusal::Repair), "{what}");
        assert_eq!(known.may_start(&hash("good one")), Err(Refusal::Repair), "{what}");
    }
    let known = Known::new([slot(&seven), Slot::Unreadable], failed());
    assert_eq!(known.may_start(&hash("bad one")), Err(Refusal::Blocked), "blocked whatever else is broken");
}

/// The card is full: nothing is installed, what is there goes on working, and what the new list blocks is blocked.
#[test]
fn a_list_that_cannot_be_remembered_installs_nothing() {
    let (old, new) = (list_of(7, &[hash("first")], ""), list_of(8, &[hash("first"), hash("second")], ""));
    for (list_fails, state_fails) in [(true, false), (false, true)] {
        let mut known = Known::new([slot(&old), slot(&old)], Ok(vec![old.clone()]));
        let mut card = Card { list_fails, state_fails, ..Card::default() };
        assert_eq!(known.admit(&new, &mut card), Err(Refusal::NotSaved));
        assert_eq!(known.may_start(&hash("installed")), Ok(()));
        assert_eq!(known.may_start(&hash("first")), Err(Refusal::Blocked));
        assert_eq!(known.may_start(&hash("second")), Err(Refusal::Blocked));
        // With room again the same list goes through.
        assert_eq!(admit(&mut known, &new), Ok(()));
    }
}

/// Looking at the page again writes nothing. A list that got lost beside two good slots is put back.
#[test]
fn a_list_that_is_remembered_is_not_written_again() {
    let seven = list_of(7, &[], "");
    let admit_with = |lists: Vec<SignedList>| {
        let mut card = Card::default();
        Known::new([slot(&seven), slot(&seven)], Ok(lists)).admit(&seven, &mut card).unwrap();
        (card.lists.len(), card.state)
    };
    assert_eq!(admit_with(vec![seven.clone()]), (0, None));
    assert_eq!(admit_with(vec![]), (1, None));
}

#[test]
fn nothing_is_ever_unblocked() {
    let old = list_of(7, &[hash("a"), hash("b")], "");
    let mut known = Known::new([slot(&old), slot(&old)], Ok(vec![old]));
    assert_eq!(admit(&mut known, &list_of(8, &[hash("a")], "")), Err(Refusal::ForgetsBlocked));
    assert_eq!(admit(&mut known, &list_of(8, &[hash("a"), hash("b"), hash("c")], "")), Ok(()));
    assert_eq!(known.may_start(&hash("c")), Err(Refusal::Blocked));
}

/// The newer slot is damaged, the older one doesn't know the blocked version yet, the signed list beside them does.
#[test]
fn a_blocked_version_stays_blocked_when_a_slot_is_lost() {
    let (old, new) = (list_of(7, &[], ""), list_of(8, &[hash("bad one")], ""));
    let known = Known::new([slot(&old), Slot::Damaged], Ok(vec![old.clone(), new.clone()]));
    assert_eq!(known.may_start(&hash("bad one")), Err(Refusal::Blocked));
    assert_eq!(known.may_start(&hash("good one")), Ok(()));
    // Only one of two readable slots names it.
    let known = Known::new([slot(&old), slot(&new)], Ok(vec![]));
    assert_eq!(known.may_start(&hash("bad one")), Err(Refusal::Blocked));
}

#[test]
fn an_installed_version_needs_a_state_to_start() {
    assert_eq!(fresh().may_start(&hash("installed")), Err(Refusal::Repair), "two empty slots beside an installed version are a loss");
    assert_eq!(admit(&mut fresh(), &list_of(1, &[], "")), Ok(()), "and the beginning for a first install");
}

#[test]
fn a_slot_holds_64_blocked_versions_and_reads_back_the_same() {
    let blocked: Vec<String> = (0..64).map(|i| hash(&i.to_string())).collect();
    let state = ChannelState::of(&list_of(MAX_SERIAL, &blocked, "").list);
    let text = serde_json::to_vec_pretty(&state).unwrap();
    assert!(text.len() < 8 << 10, "{} bytes", text.len());
    assert_eq!(ChannelState::read(&text), Ok(state));
    let first = serde_json::to_vec(&ChannelState::default()).unwrap();
    assert_eq!(ChannelState::read(&first), Ok(ChannelState::default()));
    // Broken fields make it a damaged slot, never an empty one.
    for broken in [r#"{}"#, r#"{"serial":7,"list_sha256":"","revoked":[]}"#, r#"{"serial":0,"list_sha256":"","revoked":["x"]}"#, r#"{"serial":7,"revoked":[]}"#] {
        assert!(ChannelState::read(broken.as_bytes()).is_err(), "{broken}");
    }
}

#[test]
fn every_signed_list_on_the_card_is_found_and_nothing_else() {
    let dir = TestDir::new("addon-channel");
    let put = |name: &str, bytes: &[u8]| std::fs::write(dir.join(name), bytes).unwrap();
    let seven = SignedList::read(LIST, LIST_SIG, &key()).unwrap();
    put(&format!("{}.json", stem(&seven.list)), LIST);
    put(&format!("{}.sig", stem(&seven.list)), LIST_SIG);
    let eight = list_of(8, &[], "");
    put("8-half.json", &eight.raw);
    put("9-changed.json", &eight.raw);
    put("9-changed.sig", LIST_SIG);
    put("notes.txt", b"mine");
    let folder = DirFd::open_root_no_follow(&dir).unwrap();
    assert_eq!(saved_lists(&folder, &key()).unwrap(), [seven]);
}
