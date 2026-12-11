#!/usr/bin/env python3
"""Tests of scripts/check-changelog.py (python3 -I scripts/test-check-changelog.py; scripts/gate.sh's fast checks run it when the guard or this file changed).

The cases are the 20.11.2026 incident: the queue's union merge of CHANGELOG.md put copies of [Unreleased] lines back under
the published [0.5.1] and a rejected feature's line back under [Unreleased], and nothing noticed.
"""
import contextlib
import importlib.util
import io
from pathlib import Path
import subprocess
import tempfile
import unittest

HERE = Path(__file__).resolve().parent
spec = importlib.util.spec_from_file_location("check_changelog", HERE / "check-changelog.py")
cc = importlib.util.module_from_spec(spec)
spec.loader.exec_module(cc)

PUBLISHED_TEXT = """# Changelog

Intro.

## [0.5.1] - 2026-11-18

### Added

- **Old feature.** Shipped in 0.5.1.

### Fixed

- **Old fix.** Shipped in 0.5.1.

## [0.1.9] - 2026-11-01

- README: a table of the devices.

## [0.1.8] - 2026-10-31

- README: a table of the devices.
"""

UNRELEASED = """## [Unreleased]

### Added

- **New thing.** Only on main.

### Fixed

- **New fix.** Only on main.

"""


def with_unreleased(published_text, unreleased=UNRELEASED):
    head, _, rest = published_text.partition("## [0.5.1]")
    return head + unreleased + "## [0.5.1]" + rest


class Tree:
    """A temporary folder with CHANGELOG.md, a record of the published tag and a vetoed list."""

    def __init__(self, changelog, tag_text=PUBLISHED_TEXT, vetoed="window in the room|Fenster raus|2026-11-20\n"):
        self.dir = tempfile.TemporaryDirectory()
        self.root = Path(self.dir.name)
        self.tag = self.root / "tag-CHANGELOG.md"
        self.tag.write_text(tag_text, encoding="utf-8")
        self.changelog = self.root / "CHANGELOG.md"
        self.changelog.write_text(changelog, encoding="utf-8")
        self.record = self.root / "published.txt"
        self.vetoed = self.root / "VETOED.txt"
        self.vetoed.write_text(vetoed, encoding="utf-8")
        rc, _ = self.run("--record", "v0.5.1", "--from-file", str(self.tag))
        assert rc == 0

    def run(self, *args):
        out = io.StringIO()
        with contextlib.redirect_stdout(out), contextlib.redirect_stderr(out):
            rc = cc.main([str(self.changelog), "--published", str(self.record), *args])
        return rc, out.getvalue()

    def check(self):
        rc, out = self.run("--vetoed", str(self.vetoed))
        return rc, [line.split("\t")[1:3] for line in out.splitlines() if line.startswith("FINDING")]

    def close(self):
        self.dir.cleanup()


class CheckChangelog(unittest.TestCase):
    def tree(self, changelog, **kw):
        tree = Tree(changelog, **kw)
        self.addCleanup(tree.close)
        return tree

    def test_clean_changelog_passes(self):
        rc, findings = self.tree(with_unreleased(PUBLISHED_TEXT)).check()
        self.assertEqual((rc, findings), (0, []))

    def test_union_copy_under_a_published_section_is_red(self):
        # The train: an [Unreleased] line came back under [0.5.1] ### Fixed.
        text = with_unreleased(PUBLISHED_TEXT).replace("- **Old fix.**", "- **New fix.** Only on main.\n- **Old fix.**")
        rc, findings = self.tree(text).check()
        self.assertEqual(rc, 1)
        kinds = [kind for kind, _ in findings]
        self.assertIn("published", kinds)
        self.assertIn("duplicate", kinds)

    def test_any_byte_in_a_published_section_is_red(self):
        rc, findings = self.tree(with_unreleased(PUBLISHED_TEXT).replace("Shipped in 0.5.1.", "Shipped in 0.5.1 .", 1)).check()
        self.assertEqual((rc, [kind for kind, _ in findings]), (1, ["published"]))

    def test_a_published_section_taken_out_is_red(self):
        text = with_unreleased(PUBLISHED_TEXT)
        text = text[:text.index("## [0.1.8]")]
        rc, findings = self.tree(text).check()
        self.assertEqual(rc, 1)
        self.assertIn(["published", "CHANGELOG.md:1"], findings)

    def test_twice_under_unreleased_is_red(self):
        text = with_unreleased(PUBLISHED_TEXT, UNRELEASED.replace("- **New fix.** Only on main.\n",
                                                                "- **New fix.** Only on main.\n- **New fix.** Only on main.\n"))
        rc, findings = self.tree(text).check()
        self.assertEqual(rc, 1)
        self.assertEqual([kind for kind, _ in findings], ["duplicate", "duplicate"])

    def test_history_duplicates_and_repeated_headings_pass(self):
        # 0.1.8 and 0.1.9 share a line in the public tags; ### Fixed repeats in every section.
        rc, findings = self.tree(with_unreleased(PUBLISHED_TEXT)).check()
        self.assertEqual((rc, findings), (0, []))

    def test_vetoed_line_under_unreleased_is_red_but_not_in_history(self):
        tag = PUBLISHED_TEXT.replace("- **Old feature.**", "- **A window in the room** was shipped once.\n- **Old feature.**")
        text = with_unreleased(tag, UNRELEASED.replace("### Fixed", "- **A window in the room** (Cozy extras).\n\n### Fixed"))
        rc, findings = self.tree(text, tag_text=tag).check()
        self.assertEqual(rc, 1)
        self.assertEqual([kind for kind, _ in findings], ["vetoed"])

    def test_vetoed_pattern_with_alternation_keeps_its_bars(self):
        # The maintainers' veto check cut this pattern at its first "|" (IFS='|'), so "Switch games" passed there.
        vetoed = "Nintendo Switch|Switch (game|games|support)|nie Switch|immer\n"
        text = with_unreleased(PUBLISHED_TEXT, UNRELEASED.replace("### Fixed", "- Plays Switch games now.\n\n### Fixed"))
        rc, findings = self.tree(text, vetoed=vetoed).check()
        self.assertEqual((rc, [kind for kind, _ in findings]), (1, ["vetoed"]))

    def test_tab_separated_vetoed_list(self):
        # The list's format since 20.11.2026: pattern<TAB>reason<TAB>date, a pattern with "|" alternatives stays whole.
        vetoed = "# comment\nNintendo Switch|Switch (game|games|support)\tnie Switch\timmer\nhome screen\tnie\timmer\n"
        text = with_unreleased(PUBLISHED_TEXT, UNRELEASED.replace("### Fixed", "- Switch support.\n- The home screen.\n\n### Fixed"))
        rc, findings = self.tree(text, vetoed=vetoed).check()
        self.assertEqual((rc, [kind for kind, _ in findings]), (1, ["vetoed", "vetoed"]))

    def test_bad_vetoed_pattern_cannot_pass(self):
        tree = self.tree(with_unreleased(PUBLISHED_TEXT), vetoed="window (in|the room|why|date\n")
        rc, out = tree.run("--vetoed", str(tree.vetoed))
        self.assertEqual(rc, 2, out)

    def test_no_vetoed_skips_the_list(self):
        text = with_unreleased(PUBLISHED_TEXT, UNRELEASED.replace("### Fixed", "- A window in the room.\n\n### Fixed"))
        rc, out = self.tree(text).run("--no-vetoed")
        self.assertEqual(rc, 0, out)

    def test_a_release_the_record_missed_is_red(self):
        # 09.12.2026: the record stayed on an older tag after two releases, and a damaged published section went unseen.
        newer = "## [0.6.0] - 2026-11-20\n\n- **Newer.** Shipped in 0.6.0.\n\n"
        later = "## [0.7.0] - 2026-11-24\n\n- **Latest.** Being cut.\n\n"
        text = with_unreleased(PUBLISHED_TEXT, UNRELEASED + later + newer)
        rc, findings = self.tree(text).check()
        self.assertEqual((rc, findings), (1, [["record", "CHANGELOG.md:19"]]))
        # The newest released section alone may wait for its tag (a cut not yet published).
        rc, findings = self.tree(with_unreleased(PUBLISHED_TEXT, UNRELEASED + later)).check()
        self.assertEqual((rc, findings), (0, []))
        # The real record covers every released section of the real CHANGELOG.md but its newest.
        root = HERE.parent
        sums, _ = cc.read_published(root / "scripts" / "changelog-published.txt")
        real = cc.check((root / "CHANGELOG.md").read_bytes(), sums, ())
        self.assertEqual([f for f in real if f[0] == "record"], [])

    def test_restore_puts_the_tag_section_back_byte_for_byte(self):
        good = with_unreleased(PUBLISHED_TEXT)
        broken = good.replace("- **Old fix.**", "- **New fix.** Only on main.\n- **Old fix.**")
        tree = self.tree(broken)
        rc, out = tree.run("--restore", "0.5.1", "--from-file", str(tree.tag))
        self.assertEqual(rc, 0, out)
        self.assertEqual(tree.changelog.read_text(encoding="utf-8"), good)
        self.assertEqual(tree.check(), (0, []))

    def test_record_leaves_unreleased_out(self):
        tree = self.tree(with_unreleased(PUBLISHED_TEXT), tag_text=with_unreleased(PUBLISHED_TEXT))
        sums, tag = cc.read_published(tree.record)
        self.assertEqual((sorted(sums), tag), (["0.1.8", "0.1.9", "0.5.1"], "v0.5.1"))

    # --fix (25.11.2026): what a merge or a pick does is repaired, a real finding stays red.
    def test_fix_drops_the_second_copy_under_unreleased(self):
        good = with_unreleased(PUBLISHED_TEXT)
        tree = self.tree(good.replace("- **New fix.** Only on main.\n", "- **New fix.** Only on main.\n- **New fix.** Only on main.\n"))
        rc, out = tree.run("--fix", "--no-vetoed")
        self.assertEqual(rc, 0, out)
        self.assertIn("FIXED\tduplicate", out)
        self.assertEqual(tree.changelog.read_text(encoding="utf-8"), good)

    def test_fix_puts_a_union_damaged_published_section_back_and_drops_the_revived_copy(self):
        good = with_unreleased(PUBLISHED_TEXT)
        broken = good.replace("- **Old fix.**", "- **New fix.** Only on main.\n- **Old fix.**")
        tree = self.tree(broken)
        main = tree.root / "main-CHANGELOG.md"
        main.write_text(good, encoding="utf-8")
        rc, out = tree.run("--fix", "--no-vetoed", "--good-file", str(main))
        self.assertEqual(rc, 0, out)
        self.assertEqual(tree.changelog.read_text(encoding="utf-8"), good)

    def test_fix_drops_a_released_line_revived_under_unreleased(self):
        good = with_unreleased(PUBLISHED_TEXT)
        tree = self.tree(good.replace("- **New fix.** Only on main.\n", "- **New fix.** Only on main.\n- **Old fix.** Shipped in 0.5.1.\n"))
        rc, out = tree.run("--fix", "--no-vetoed")
        self.assertEqual(rc, 0, out)
        self.assertEqual(tree.changelog.read_text(encoding="utf-8"), good)

    def test_fix_keeps_a_published_section_red_when_no_version_has_it(self):
        tree = self.tree(with_unreleased(PUBLISHED_TEXT).replace("Shipped in 0.5.1.", "Shipped in 0.5.1 .", 1))
        rc, out = tree.run("--fix", "--no-vetoed", "--good-file", str(tree.changelog))
        self.assertEqual(rc, 1, out)
        self.assertIn("FINDING\tpublished", out)

    def test_fix_keeps_a_vetoed_line_red(self):
        text = with_unreleased(PUBLISHED_TEXT, UNRELEASED.replace("### Fixed", "- **A window in the room** (Cozy extras).\n\n### Fixed"))
        tree = self.tree(text)
        rc, out = tree.run("--fix", "--vetoed", str(tree.vetoed))
        self.assertEqual(rc, 1, out)
        self.assertIn("FINDING\tvetoed", out)
        self.assertEqual(tree.changelog.read_text(encoding="utf-8"), text)

    def test_fix_moves_a_line_the_rebase_put_into_a_published_section_to_unreleased(self):
        # 30.11./01.12.2026: a branch made before the cut wrote under [Unreleased]; the cut renamed that section, so the rebase
        # put the line into the published one, and --fix put the section back without it: four lines lost on main.
        good = with_unreleased(PUBLISHED_TEXT)
        line = "- **Branch fix.** Written before the cut.\n"
        tree = self.tree(good.replace("- **Old fix.**", line + "- **Old fix.**"))
        main = tree.root / "main-CHANGELOG.md"
        main.write_text(good, encoding="utf-8")
        rc, out = tree.run("--fix", "--no-vetoed", "--good-file", str(main))
        self.assertEqual(rc, 0, out)
        self.assertIn("FIXED\tmoved", out)
        self.assertEqual(tree.changelog.read_text(encoding="utf-8"),
                         good.replace("- **New fix.** Only on main.\n", "- **New fix.** Only on main.\n" + line))

    def test_fix_moves_lines_into_missing_unreleased_headings_in_order(self):
        # Every kind of place: an Added line while [Unreleased] has only Fixed, and no [Unreleased] at all.
        line = "- **Branch thing.** Written before the cut.\n"
        only_fixed = UNRELEASED.split("### Fixed")[0].split("### Added")[0] + "### Fixed" + UNRELEASED.split("### Fixed")[1]
        for unreleased, want in (
                (only_fixed, "## [Unreleased]\n\n### Added\n\n" + line + "\n### Fixed\n\n- **New fix.** Only on main.\n\n"),
                ("", "## [Unreleased]\n\n### Added\n\n" + line + "\n")):
            with self.subTest(unreleased=unreleased[:20]):
                good = with_unreleased(PUBLISHED_TEXT, unreleased)
                tree = self.tree(good.replace("- **Old feature.**", line + "- **Old feature.**"))
                main = tree.root / "main-CHANGELOG.md"
                main.write_text(good, encoding="utf-8")
                rc, out = tree.run("--fix", "--no-vetoed", "--good-file", str(main))
                self.assertEqual(rc, 0, out)
                self.assertEqual(tree.changelog.read_text(encoding="utf-8"), with_unreleased(PUBLISHED_TEXT, want))

    def test_fix_after_a_real_rebase_over_the_cut_keeps_the_branch_line(self):
        # The whole path with git: branch off before the cut, main cuts [0.5.2], the branch rebases onto it, --fix runs.
        import subprocess
        work = tempfile.TemporaryDirectory()
        self.addCleanup(work.cleanup)
        root = Path(work.name)
        env = dict(GIT_CONFIG_NOSYSTEM="1", GIT_CONFIG_GLOBAL="/dev/null", HOME=str(root), PATH=__import__("os").environ["PATH"],
                   GIT_AUTHOR_NAME="t", GIT_COMMITTER_NAME="t", GIT_AUTHOR_EMAIL="t@invalid", GIT_COMMITTER_EMAIL="t@invalid")

        def git(*args):
            return subprocess.run(["git", *args], cwd=root, env=env, check=True, capture_output=True, text=True).stdout
        cl = root / "CHANGELOG.md"
        git("init", "-q", "-b", "main")
        cl.write_text(with_unreleased(PUBLISHED_TEXT), encoding="utf-8")
        git("add", ".")
        git("commit", "-qm", "base")
        git("checkout", "-qb", "branch")
        line = "- **Branch fix.** Written before the cut.\n"
        cl.write_text(cl.read_text(encoding="utf-8").replace("- **New fix.** Only on main.\n", "- **New fix.** Only on main.\n" + line),
                      encoding="utf-8")
        git("commit", "-qam", "branch line")
        git("checkout", "-q", "main")
        cut = with_unreleased(PUBLISHED_TEXT, "## [Unreleased]\n\n" + UNRELEASED.replace("[Unreleased]", "[0.5.2] - 2026-11-30"))
        cl.write_text(cut, encoding="utf-8")
        tag = root / "tag.md"
        tag.write_text(cut, encoding="utf-8")
        record = root / "published.txt"
        with contextlib.redirect_stdout(io.StringIO()):
            self.assertEqual(cc.main([str(cl), "--published", str(record), "--record", "v0.5.2", "--from-file", str(tag)]), 0)
        git("commit", "-qam", "cut 0.5.2")
        before = git("rev-parse", "HEAD").strip()
        git("checkout", "-q", "branch")
        git("rebase", "-q", "main")
        self.assertIn(line, cl.read_text(encoding="utf-8").split("## [0.5.2]")[1].split("## [0.5.1]")[0],
                      "the rebase no longer puts the line into the published section; this test reproduces nothing")
        out = io.StringIO()
        with contextlib.redirect_stdout(out):
            rc = cc.main([str(cl), "--published", str(record), "--fix", "--no-vetoed", "--good-ref", before])
        self.assertEqual(rc, 0, out.getvalue())
        self.assertEqual(cl.read_text(encoding="utf-8"), cut.replace("## [Unreleased]\n\n", "## [Unreleased]\n\n### Fixed\n\n" + line + "\n", 1))

    def fixed(self, changelog, good, *extra):
        tree = self.tree(changelog)
        main = tree.root / "main-CHANGELOG.md"
        main.write_bytes(good.encode("utf-8") if isinstance(good, str) else good)
        rc, out = tree.run("--fix", "--no-vetoed", "--good-file", str(main), *extra)
        return rc, out, tree.changelog.read_bytes().decode("utf-8")

    def test_fix_moves_no_line_the_branch_start_had(self):
        # A line main took out (or reworded) at the cut, revived by a union, must not come back as new.
        good = with_unreleased(PUBLISHED_TEXT)
        broken = good.replace("- **Old fix.**", "- **A rejected line.**\n- **Old fix.**")
        tree = self.tree(broken)
        main, start = tree.root / "main.md", tree.root / "start.md"
        main.write_text(good, encoding="utf-8")
        start.write_text(good.replace("- **New fix.** Only on main.\n", "- **New fix.** Only on main.\n- **A rejected line.**\n"),
                         encoding="utf-8")
        out = io.StringIO()
        with contextlib.redirect_stdout(out):
            rc = cc.fix(broken.encode(), cc.read_published(tree.record)[0], [good.encode()], [start.read_bytes()])
        self.assertEqual(rc[0].decode(), good)

    def test_fix_moves_only_entries_and_keeps_bytes(self):
        good = with_unreleased(PUBLISHED_TEXT)
        # a continuation line would join another entry: not moved (the queue's guard keeps a branch's own line instead)
        rc, out, text = self.fixed(good.replace("- **Old fix.** Shipped in 0.5.1.\n", "- **Old fix.** Shipped in 0.5.1.\n  Now offline too.\n"), good)
        self.assertEqual(text, good)
        # a copy of a line the file has stays the only one where it was
        rc, out, text = self.fixed(good.replace("- **Old feature.**", "- **New fix.** Only on main.\n- **Old feature.**"), good)
        self.assertEqual(text, good)
        # [Unreleased] without a final newline, and CRLF files
        tail = PUBLISHED_TEXT + "\n## [Unreleased]\n\n### Fixed\n\n- Main"
        rc, out, text = self.fixed(tail.replace("- **Old fix.**", "- Branch\n- **Old fix.**"), tail)
        self.assertTrue(text.endswith("- Main\n- Branch\n"), text[-60:])
        crlf = good.replace("\n", "\r\n")
        tree = self.tree("")
        tree.changelog.write_bytes(crlf.replace("- **Old fix.**", "- **Branch.**\r\n- **Old fix.**").encode())
        main = tree.root / "main.md"
        main.write_bytes(crlf.encode())
        (tree.root / "tag-CHANGELOG.md").write_bytes(PUBLISHED_TEXT.replace("\n", "\r\n").encode())
        tree.run("--record", "v0.5.1", "--from-file", str(tree.root / "tag-CHANGELOG.md"))
        rc, out = tree.run("--fix", "--no-vetoed", "--good-file", str(main))
        self.assertEqual(tree.changelog.read_bytes().decode(), crlf.replace("Only on main.\r\n\r\n## [0.5.1]", "Only on main.\r\n- **Branch.**\r\n\r\n## [0.5.1]"))


# Built, not written: this file is tracked too and must not trip the check it tests.
OURS, THEIRS, MID = "<" * 7, ">" * 7, "=" * 7


class ConflictMarkers(unittest.TestCase):
    """03.12.2026: a rebase loop git-added CHANGELOG.md with its markers; a stray `<<<<<<< HEAD` reached main, all green."""

    def tree(self, changelog):
        tree = Tree(changelog)
        self.addCleanup(tree.close)
        return tree

    def test_a_stray_marker_in_the_changelog_is_red(self):
        for marker in (f"{OURS} HEAD", f"{THEIRS} 6ce919bdd (PS2)"):
            text = with_unreleased(PUBLISHED_TEXT, UNRELEASED.replace("- **New fix.**", f"{marker}\n- **New fix.**"))
            rc, findings = self.tree(text).check()
            self.assertEqual((rc, findings), (1, [["conflict", "CHANGELOG.md:13"]]), marker)

    def test_a_whole_conflict_is_red_and_fix_cannot_make_it_green(self):
        block = f"{OURS} HEAD\n- **Ours.**\n{MID}\n- **Theirs.**\n{THEIRS} branch\n"
        tree = self.tree(with_unreleased(PUBLISHED_TEXT, UNRELEASED.replace("- **New fix.**", block + "- **New fix.**")))
        self.assertEqual(tree.check(), (1, [["conflict", f"CHANGELOG.md:{n}"] for n in (13, 15, 17)]))
        rc, out = tree.run("--no-vetoed", "--fix", "--good-file", str(tree.tag))
        self.assertEqual(rc, 1)
        self.assertIn("resolve", out)

    def test_a_lone_heading_underline_passes_but_not_between_a_pair(self):
        text = with_unreleased(PUBLISHED_TEXT, UNRELEASED.replace("- **New fix.**", f"Heading\n{MID}\n- **New fix.**"))
        self.assertEqual(self.tree(text).check(), (0, []))
        half = with_unreleased(PUBLISHED_TEXT, UNRELEASED.replace("- **New fix.**", f"{OURS} HEAD\n{MID}\n- **New fix.**"))
        self.assertEqual(self.tree(half).check(), (1, [["conflict", "CHANGELOG.md:13"]]))

    def test_look_alikes_pass(self):
        text = with_unreleased(PUBLISHED_TEXT, UNRELEASED.replace(
            "- **New fix.**", f"- {OURS} HEAD inside a line\n{MID}=\n{OURS}\n{OURS}x\n {THEIRS} b\nHeading\n{MID}\n- **New fix.**"))
        self.assertEqual(self.tree(text).check(), (0, []))

    def test_every_tracked_text_file_of_the_tree_is_searched(self):
        with tempfile.TemporaryDirectory() as d:
            root = Path(d)
            git = lambda *a: subprocess.run(["git", "-C", d, *a], check=True, capture_output=True)
            git("init", "-q")
            (root / "CHANGELOG.md").write_text(with_unreleased(PUBLISHED_TEXT), encoding="utf-8")
            (root / "src").mkdir()
            (root / "src" / "a.rs").write_text(f"fn a() {{}}\n{OURS} HEAD\nfn b() {{}}\n{MID}\nfn c() {{}}\n{THEIRS} b\n{MID}\n",
                                               encoding="utf-8")
            (root / "README.md").write_text(f"Title\n{MID}\n\nText.\n", encoding="utf-8")
            (root / "picture.bin").write_bytes(b"\0" + f"\n{OURS} HEAD\n".encode())
            (root / "untracked.txt").write_text(f"{OURS} HEAD\n", encoding="utf-8")
            git("add", "CHANGELOG.md", "src/a.rs", "picture.bin", "README.md")
            tree = Tree(with_unreleased(PUBLISHED_TEXT))
            self.addCleanup(tree.close)
            tree.changelog = root / "CHANGELOG.md"
            rc, out = tree.run("--no-vetoed", "--tree", d)
            found = [line.split("\t")[1:3] for line in out.splitlines() if line.startswith("FINDING")]
            self.assertEqual((rc, found), (1, [["conflict", f"src/a.rs:{n}"] for n in (2, 4, 6)]))
            (root / "src" / "a.rs").write_text("fn a() {}\n", encoding="utf-8")
            rc, out = tree.run("--no-vetoed", "--tree", d)
            self.assertEqual(rc, 0, out)
            self.assertIn("no conflict markers", out)
            rc, out = tree.run("--no-vetoed", "--tree", str(root / "nothing-here"))
            self.assertEqual(rc, 2)


if __name__ == "__main__":
    unittest.main(verbosity=1)
