#!/usr/bin/env python3
"""Tests of the Lens data: scripts/curator_data.py (hardware rules, corrections), the ways scripts/build-gamedb.py writes the
player facts, scripts/curator-audit.py, and the shipped files themselves. Made-up games in a temporary folder, no network
(python3 -I scripts/test-curator-data.py)."""
import contextlib
import importlib.util
import io
import json
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import curator_data as cd


def module(name, file):
    spec = importlib.util.spec_from_file_location(name, HERE / file)
    m = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(m)
    return m


gamedb = module("build_gamedb", "build-gamedb.py")
audit = module("curator_audit", "curator-audit.py")
VOCAB = json.loads((cd.ROOT / "assets" / "data" / "curator-tags.json").read_text())
ORDER = {t["id"]: i for i, t in enumerate(VOCAB["tags"])}
BOTH = [cd.MULTI, cd.SOLO]


def correction(system="snes", qid="Q1", tags=None, **more):
    return {"system": system, "qid": qid, "title": "Fight", "tags": tags or {"couch-coop": 0, "multi": 0}, "reason": "One player.",
            "source": "https://example.org/fight", "checked": "2026-01-31", **more}


def game(qid, label, modes=BOTH, players="", year="1989", work=""):
    """A game as build-gamedb.py holds it after its queries."""
    return {f: [] for f in ("developers", "publishers", "genres", "modes", "scores", "aliases", "mechanics", "inputs", "languages", "related",
                            "follows", "followed")} | {"qid": qid, "label": label, "year": year, "series": "", "players": players, "enwiki": "",
                                                       "sitelinks": 9, "redump": "", "work": work, "modes": list(modes)}


def entry(tags, **more):
    return {"tags": tags, "length": "short", "session": "pickup", "difficulty": "hard", "text_heavy": False, "confidence": 3, "checked": False, **more}


def curator_file(systems):
    """curatordb.bin of {system: {qid: label}}."""
    sections = [("_vocab", json.dumps(VOCAB))]
    sections += [(s, "\n".join(cd.line_of(q, e, ORDER) for q, e in rows.items()) + "\n") for s, rows in systems.items()]
    return cd.join_sections(sections, "PCDB1")


def gamedb_file(systems):
    return cd.join_sections([(s, gamedb.game_lines({g["qid"]: g for g in rows})) for s, rows in systems.items()], "PGDB1")


class Corrections(unittest.TestCase):
    def read(self, *entries, version=1):
        with tempfile.TemporaryDirectory() as d:
            p = Path(d) / "c.json"
            p.write_text(json.dumps({"version": version, "corrections": entries}))
            return cd.read_corrections(VOCAB, p)

    def test_a_complete_entry_is_read(self):
        self.assertEqual(self.read(correction()), {("snes", "Q1"): {"couch-coop": 0, "multi": 0}})

    def test_an_entry_that_can_not_be_checked_again_is_refused(self):
        for field in ("reason", "source", "checked", "title", "qid", "system"):
            with self.subTest(field), self.assertRaises(SystemExit):
                self.read(correction(**{field: ""}))
        for bad in ({"qid": "Final Fight"}, {"system": "supernintendo"}, {"checked": "last week"}, {"source": "a magazine"}, {"tags": {"co-op": 0}},
                    {"tags": {"couch-coop": 4}}, {"tags": {"length-short": 2}}, {"tags": {"touch-screen": 2}}):
            with self.subTest(bad), self.assertRaises(SystemExit):
                self.read({**correction(), **bad})
        with self.assertRaises(SystemExit):
            self.read(correction(), correction())
        with self.assertRaises(SystemExit):
            self.read(correction(), version=2)

    def test_a_correction_changes_its_own_system_only(self):
        c = {("snes", "Q1"): {"couch-coop": 0, "pass-and-play": 2, "multi": 0}}
        tags = {"beat-em-up": 3, "couch-coop": 2}
        of = lambda system, qid: [cd.corrected(entry(tags), system, qid, c)[k] for k in ("tags", "off")]
        self.assertEqual(of("snes", "Q1"), [{"beat-em-up": 3, "pass-and-play": 2}, {"couch-coop"}])
        self.assertEqual(of("segacd", "Q1"), [tags, set()])
        self.assertEqual(of("snes", "Q2"), [tags, set()])
        self.assertEqual(cd.correct_facts(BOTH, "1-2", "snes", "Q1", c), ([cd.SOLO], "1"))
        self.assertEqual(cd.correct_facts(BOTH, "1-2", "segacd", "Q1", c), (BOTH, "1-2"))

    def test_a_mode_for_two_can_be_added(self):
        c = {("snes", "Q1"): {"multi": 1}}
        self.assertEqual(cd.correct_facts([cd.SOLO], "1", "snes", "Q1", c), (BOTH, ""))
        self.assertEqual(cd.correct_facts(["co-op mode"], "2", "snes", "Q1", c), (["co-op mode"], "2"))

    def test_a_corrected_row_says_nothing_about_other_systems(self):
        rows = {"snes": entry({"beat-em-up": 3}), "segacd": entry({"beat-em-up": 3, "couch-coop": 2}), "gba": entry({"beat-em-up": 3, "link-play": 2})}
        c = {("snes", "Q1"): {"couch-coop": 0}, ("gba", "Q1"): {"link-play": 2}}
        self.assertEqual(cd.joined_tags(rows, "Q1", c), {"beat-em-up": 3, "couch-coop": 2}, "co-op from the Mega-CD, no link cable from the GBA")
        rows["xbox"] = entry({"racing": 3, "couch-versus": 2})
        self.assertEqual(cd.joined_tags(rows, "Q1", c), {"beat-em-up": 3, "couch-coop": 2, "couch-versus": 2}, "what the system doesn't decide: from the first")

    def test_a_line_reads_back_as_it_was_written(self):
        for e in (entry({"beat-em-up": 3}, off=set()), entry({}, off={"couch-coop", "3d-platformer"})):
            self.assertEqual(cd.label_of(cd.line_of("Q1", e, ORDER)), ("Q1", e))


class Hardware(unittest.TestCase):
    def test_every_system_with_facts_is_sorted(self):
        self.assertEqual(cd.unsorted_systems(gamedb.SYSTEMS), [])
        self.assertEqual(cd.unsorted_systems(["snes", "gba", "a-new-console"]), ["a-new-console"])

    def test_two_on_one_screen_need_a_home_console(self):
        for tag in ("couch-coop", "couch-versus", "party-4p"):
            self.assertTrue(cd.hardware_allows(tag, "xbox"))
            self.assertFalse(cd.hardware_allows(tag, "gba"))
        self.assertTrue(cd.hardware_allows("link-play", "psx"))
        self.assertFalse(cd.hardware_allows("link-play", "snes"))

    def test_a_stick_can_not_be_needed_before_there_was_one(self):
        self.assertFalse(cd.hardware_allows("needs-analog", "psx", "1996"))
        self.assertTrue(cd.hardware_allows("needs-analog", "psx", "1997"))
        self.assertTrue(cd.hardware_allows("needs-analog", "psx", ""), "an unknown year proves nothing")
        self.assertFalse(cd.hardware_allows("needs-analog", "saturn", "1995"))
        self.assertTrue(cd.hardware_allows("needs-analog", "n64", "1996"))

    def test_the_wii_remote_is_not_on_the_playstation_2(self):
        self.assertFalse(cd.hardware_allows("motion-controls", "ps2", "2005", {"ps2", "wii"}))
        self.assertTrue(cd.hardware_allows("motion-controls", "wii", "2005", {"ps2", "wii"}))
        self.assertTrue(cd.hardware_allows("motion-controls", "ps2", "2003", {"ps2"}), "the EyeToy games")


class PlayerFacts(unittest.TestCase):
    """The three ways of build-gamedb.py: everything, `--only … --merge`, `--correct`."""

    def setUp(self):
        d = tempfile.TemporaryDirectory()
        self.addCleanup(d.cleanup)
        self.dir = Path(d.name)
        (self.dir / "c.json").write_text(json.dumps({"version": 1, "corrections": [correction()]}))
        self.out = self.dir / "gamedb.bin"
        # The query's answer: one game on three systems, another one beside it.
        self.world = {s: {g["qid"]: g for g in (game("Q1", "Fight", players="1-2"), game("Q2", "Other", players="1-2"))} for s in ("snes", "segacd", "gba")}

    def run_builder(self, *args, order=("snes", "segacd", "gba")):
        answer = lambda system, platforms, refresh: json.loads(json.dumps(self.world[system]))
        with mock.patch.object(cd, "CORRECTIONS", self.dir / "c.json"), mock.patch.object(gamedb, "OUT", self.out), \
                mock.patch.object(gamedb, "SYSTEMS", {s: [] for s in order}), mock.patch.object(gamedb, "build_system", answer), \
                mock.patch.object(gamedb, "resolve_works", lambda systems, refresh: {}), \
                mock.patch.object(sys, "argv", ["build-gamedb.py", *args]), contextlib.redirect_stderr(io.StringIO()):
            gamedb.main()
        return self.out.read_bytes()

    def uncorrected(self):
        self.out.write_bytes(gamedb_file({s: list(rows.values()) for s, rows in self.world.items()}))
        return dict(cd.split_sections(self.out.read_bytes(), "PGDB1"))

    def assert_right(self, data):
        rows = cd.gamedb_rows(data)
        self.assertEqual((rows["snes"]["Q1"]["modes"], rows["snes"]["Q1"]["players"]), (cd.SOLO, "1"))
        for system, qid in (("segacd", "Q1"), ("gba", "Q1"), ("snes", "Q2")):
            self.assertEqual((rows[system][qid]["modes"], rows[system][qid]["players"]), ("|".join(BOTH), "1-2"), f"{system} {qid}")

    def test_all_three_ways_give_the_same_file(self):
        whole = self.run_builder()
        self.assert_right(whole)
        self.uncorrected()
        self.assertEqual(self.run_builder("--correct"), whole)
        self.uncorrected()
        self.assertEqual(self.run_builder("--only", "snes", "--merge"), whole)

    def test_a_second_run_changes_nothing(self):
        self.uncorrected()
        once = self.run_builder("--correct")
        self.assertEqual(self.run_builder("--correct"), once)
        self.assertEqual(self.run_builder("--only", "snes", "--merge"), once)

    def test_the_order_of_the_systems_makes_no_difference(self):
        a = cd.gamedb_rows(self.run_builder())
        self.assertEqual(cd.gamedb_rows(self.run_builder(order=("gba", "segacd", "snes"))), a)

    def test_other_sections_stay_byte_for_byte(self):
        before = self.uncorrected()
        after = dict(cd.split_sections(self.run_builder("--correct"), "PGDB1"))
        self.assertNotEqual(after["snes"], before["snes"])
        self.assertEqual((after["segacd"], after["gba"]), (before["segacd"], before["gba"]))

    def test_swapped_player_counts_are_put_in_order(self):
        self.assertEqual([gamedb.player_range(4, 1), gamedb.player_range(1, 4), gamedb.player_range(2, 2)], ["1-4", "1-4", "2"])
        line = "\t".join("4-1" if f == "players" else "Q9" if f == "qid" else "" for f in gamedb.FIELDS)
        self.assertIn("\t1-4\t", gamedb.correct_text("psx", line + "\n", {}))


class Audit(unittest.TestCase):
    """One mistake of every kind, each found by its own message; the same file without it is clean."""

    def data(self, tags=None, facts=None, system="snes", **label):
        rows = {system: {"Q1": entry(tags or {"beat-em-up": 3}, **label)}}
        games = {system: [facts or game("Q1", "Fight")], "segacd": [game("Q1", "Fight")]}
        return audit.Data(curator_file(rows), gamedb_file(games))

    def found(self, data, corrections=None):
        return "\n".join(audit.errors(data, corrections or {}, VOCAB))

    def test_a_clean_file_has_no_errors(self):
        self.assertEqual(self.found(self.data({"beat-em-up": 3, "couch-coop": 2, "pace-fast": 1})), "")

    def test_every_kind_of_error_is_found(self):
        self.assertIn("unknown tag co-op", self.found(self.data_with_unknown_tag()))
        self.assertIn("couch-coop has weight 7", self.found(self.data({"couch-coop": 7})))
        self.assertIn("touch-screen can't be on this system", self.found(self.data({"touch-screen": 2})))
        self.assertIn("needs-analog can't be on this system", self.found(self.data({"needs-analog": 2}, game("Q1", "Fight", year="1995"), "psx")))
        self.assertIn("more than one pace", self.found(self.data({"pace-fast": 2, "pace-calm": 2})))
        self.assertIn("length is 'huge'", self.found(self.data(length="huge")))
        self.assertIn("players '4-1'", self.found(self.data(facts=game("Q1", "Fight", players="4-1"))))
        self.assertIn("doesn't have it on this system", self.found(self.data(facts=game("Q2", "Other"))))

    def data_with_unknown_tag(self):
        line = "Q1\tco-op:2\tshort\tpickup\thard\t0\t3\t\n"
        return audit.Data(cd.join_sections([("_vocab", json.dumps(VOCAB)), ("snes", line)], "PCDB1"), gamedb_file({"snes": [game("Q1", "Fight")]}))

    def test_a_game_that_is_there_twice_is_found(self):
        line = cd.line_of("Q1", entry({"beat-em-up": 3}), ORDER) + "\n"
        d = audit.Data(cd.join_sections([("_vocab", json.dumps(VOCAB)), ("snes", line * 2)], "PCDB1"), gamedb_file({"snes": [game("Q1", "Fight")]}))
        self.assertIn("snes Q1 is there 2 times", self.found(d))

    def test_a_correction_that_is_not_in_the_files_is_found(self):
        c = {("snes", "Q1"): {"couch-coop": 0, "multi": 0}}
        wrong = self.found(self.data({"beat-em-up": 3, "couch-coop": 2}), c)
        self.assertIn("couch-coop is 2, not 0", wrong)
        self.assertIn('"Two or more" is not corrected', wrong)
        self.assertIn("doesn't say that this version lacks couch-coop", self.found(self.data(facts=game("Q1", "Fight", [cd.SOLO], "1")), c))
        self.assertEqual(self.found(self.data(facts=game("Q1", "Fight", [cd.SOLO], "1"), off={"couch-coop"}), c), "")
        one = game("Q1", "Fight", [cd.SOLO], "1")
        self.assertIn("for one player, but tagged couch-versus", self.found(self.data({"couch-versus": 2}, one), {("snes", "Q1"): {"multi": 0}}))
        self.assertIn("isn't in the data any more", self.found(self.data(), {("snes", "Q77"): {"couch-coop": 0}}))

    def test_what_the_lens_still_has_from_the_genre_is_found(self):
        facts = {**game("Q1", "Fight"), "genres": ["3D platform game"]}
        c = {("snes", "Q1"): {"3d-platformer": 0}}
        self.assertEqual(self.found(self.data(facts=facts, off={"3d-platformer"}), c), "")
        with mock.patch.object(audit, "picks", lambda *a: {"3d-platformer"}):
            self.assertIn("the Lens still has 3d-platformer", self.found(self.data(facts=facts, off={"3d-platformer"}), c))
        self.assertIn("the Lens lacks couch-coop", self.found(self.data(facts=facts), {("snes", "Q1"): {"couch-coop": 2}}))
        self.assertIn("3d-platformer is taken off without a correction", self.found(self.data(facts=facts, off={"3d-platformer"})))
        here, there = self.data(facts=facts, off={"3d-platformer"}), self.data(facts=facts)
        self.assertEqual([d.vocab["genre_map"]["3D platform game"] for d in (here, there)], [["platformer", "3d-platformer"]] * 2)
        self.assertEqual(audit.picks(there, "snes", "Q1") - audit.picks(here, "snes", "Q1"), {"3d-platformer"}, "this one tag, the family stays")

    def test_lines_of_one_game_that_disagree_are_found(self):
        def found(snes, segacd, corrections=None, **more):
            rows = {"snes": {"Q1": entry(snes)}, "segacd": {"Q1": entry(segacd, **more)}, "gba": {"Q1": entry({"beat-em-up": 3})}}
            return self.found(audit.Data(curator_file(rows), gamedb_file({s: [game("Q1", "Fight")] for s in rows})), corrections)
        both = {"beat-em-up": 3, "couch-coop": 2}
        self.assertEqual(found(both, both), "", "the handheld can't have it")
        self.assertIn("disagree on couch-coop (segacd 0, snes 2)", found(both, {"beat-em-up": 3}))
        self.assertEqual(found(both, {"beat-em-up": 3}, {("segacd", "Q1"): {"couch-coop": 0}}, off={"couch-coop"}), "", "corrected")
        self.assertIn("disagree on length (gba short, segacd long, snes short)", found(both, both, length="long"))

    def test_two_sources_that_disagree_are_a_warning(self):
        d = self.data({"couch-coop": 2}, game("Q1", "Fight", [cd.SOLO]))
        self.assertEqual(self.found(d), "")
        self.assertEqual(audit.warnings(d)["couch-coop-solo"], [("snes", "Q1")])
        total, by_filter = audit.filters(d)
        self.assertEqual((total, by_filter["Players"]), (1, (1, 0, 1)))

    def test_3d_platforming_on_a_game_boy_is_a_warning_when_a_3d_console_has_the_game(self):
        rows = {"gba": {q: entry({"3d-platformer": 2}) for q in ("Q1", "Q2")}}
        d = audit.Data(curator_file(rows), gamedb_file({"gba": [game("Q1", "Shark"), game("Q2", "Isometric")], "ps2": [game("Q1", "Shark")]}))
        self.assertEqual(self.found(d), "")
        self.assertEqual(audit.warnings(d)["3d-on-a-game-boy"], [("gba", "Q1")])

    def test_every_share_adds_up_to_the_entries(self):
        total, by_filter = audit.filters(self.data())
        self.assertTrue(all(known + missing == total for known, missing, _ in by_filter.values()))


class Shipped(unittest.TestCase):
    """The two files of the repository."""

    @classmethod
    def setUpClass(cls):
        cls.data = audit.load()
        cls.corrections = cd.read_corrections(cls.data.vocab)

    def test_no_errors(self):
        self.assertEqual(audit.errors(self.data, self.corrections, VOCAB), [])

    def test_final_fight_is_for_one_player_on_the_snes_only(self):
        q = "Q1141946"
        self.assertEqual(self.corrections.get(("snes", q)), {"couch-coop": 0, "multi": 0}, "the list keeps it that way in the next build")
        self.assertFalse(audit.picks(self.data, "snes", q) & {"couch-coop", "multi"})
        for system in ("segacd", "megadrive"):
            self.assertLessEqual({"couch-coop", "multi"}, audit.picks(self.data, system, q), system)
        for sequel in ("Q1321249", "Q2601047"):
            self.assertLessEqual({"couch-coop", "multi"}, audit.picks(self.data, "snes", sequel), sequel)

    def test_two_consoles_and_a_cable_are_not_one_screen(self):
        """Final Doom and Ridge Racer Revolution. That is about these games, not a rule: others have both ways."""
        for q in ("Q1088780", "Q2698346"):
            shown = audit.picks(self.data, "psx", q)
            self.assertLessEqual({"multi", "link-play"}, shown, q)
            self.assertFalse(shown & {"couch-coop", "couch-versus"}, q)
        self.assertTrue([q for q in self.data.tags["psx"] if {"link-play", "couch-versus"} <= audit.picks(self.data, "psx", q)])

    def test_the_xbox_has_its_games_for_one_screen_and_not_the_others(self):
        shown = lambda q: audit.picks(self.data, "xbox", q)
        for q, want in {"Q276217": {"couch-coop", "couch-versus", "party-4p"}, "Q7812895": {"couch-coop"}, "Q5222288": {"couch-versus", "party-4p"},
                        "Q3982557": {"couch-coop"}, "Q859380": {"couch-versus"}}.items():
            self.assertLessEqual(want | {"multi"}, shown(q), self.data.label("xbox", q))
        screen = {"couch-coop", "couch-versus", "party-4p"}
        self.assertFalse(shown("Q163628") & screen, "Counter-Strike")
        self.assertIn("multi", shown("Q163628"), "Counter-Strike over Xbox Live and system link")
        for q in ("Q11231423", "Q814975", "Q942588"):
            self.assertFalse(shown(q) & (screen | {"multi"}), self.data.label("xbox", q))
            self.assertIn("solo", shown(q))

    def test_an_xbox_without_its_tags_for_one_screen_is_an_error(self):
        """The file as it once was, everything else in it right."""
        rows = {s: {q: {**e, "tags": {t: w for t, w in e["tags"].items() if s != "xbox" or t not in ("couch-coop", "couch-versus", "party-4p")}}
                    for q, e in r.items()} for s, r in self.data.tags.items()}
        wrong = audit.errors(audit.Data(curator_file(rows), self.data.gamedb), self.corrections, VOCAB)
        self.assertGreater(len(wrong), 200)
        self.assertTrue(all("disagree on" in x and "xbox 0" in x for x in wrong), wrong[:3])

    def test_a_correction_beats_the_genre_on_its_own_system_only(self):
        for system, q, tag, others in (("gba", "Q3288573", "3d-platformer", ["ps2", "gamecube", "xbox"]), ("gbc", "Q1143139", "3d-platformer", ["psx", "n64"]),
                                       ("gba", "Q974537", "platformer", []), ("nds", "Q974537", "platformer", [])):
            given = {t for g in self.data.games[system][q]["genres"].split("|") for t in self.data.vocab["genre_map"][g]}
            self.assertIn(tag, given, "its genre says so")
            self.assertNotIn(tag, audit.picks(self.data, system, q), f"{system} {q}")
            for other in others:
                self.assertIn(tag, audit.picks(self.data, other, q), f"{other} {q}")
        for q in ("Q3288573", "Q1143139"):
            self.assertLessEqual({"platformer", "2d-platformer"}, audit.picks(self.data, "gba" if q == "Q3288573" else "gbc", q))

    def test_the_ways_through_the_lens_shown_on_the_site(self):
        names = lambda *steps: {self.data.label(steps[0], q) for q in audit.lens(self.data, steps[0], steps[1:])[1]}
        self.assertEqual(names("psx", "story-driven", "length-medium", "stealth"), {"Metal Gear Solid", "Syphon Filter", "In Cold Blood"})
        cute = names("gba", "session-pickup", "difficulty-easy", "cute", "2d-platformer")
        self.assertIn("Kirby: Nightmare in Dream Land", cute)
        self.assertNotIn("Winx Club: Quest for the Codex", cute, "a shooter")
        drift = names("psx", "arcade-racing", "drifting", "couch-versus")
        self.assertIn("R4: Ridge Racer Type 4", drift)
        self.assertNotIn("Ridge Racer Revolution", drift, "two consoles and a cable")


if __name__ == "__main__":
    unittest.main()
