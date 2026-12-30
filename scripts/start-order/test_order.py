#!/usr/bin/env python3
"""Tests of the start order: python3 scripts/start-order/test_order.py

They link a small Rust program for aarch64 the way pocket-ui is linked (a library and a program that are both called
`pocket_ui`, fat LTO, zig), so they need rustc with the aarch64-unknown-linux-gnu target, cargo-zigbuild and zig ($ZIG, or on the PATH).
Every check that says yes is shown the matching fault as well, and has to say no.
"""
import importlib.util
import json
import os
import shutil
import subprocess
import sys
import tempfile
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
sys.dont_write_bytecode = True


def load(name, file):
    spec = importlib.util.spec_from_file_location(name, os.path.join(HERE, file))
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


import names  # noqa: E402
make_list = load("start_order_make_list", "make-list.py")
link = make_list.L
Fault = link.Fault

LIB = """
pub mod shelf {
    macro_rules! work { ($($n:ident $k:expr),*) => { $(
        #[inline(never)] pub fn $n(x: u64) -> u64 { let mut y = x ^ $k; for i in 0..x % 9 { y = y.rotate_left(5).wrapping_mul($k | 1) ^ i; } y } )* } }
    work!(a_hot 11, b_ice 23, c_hot 35, d_ice 47, e_hot 59, f_ice 61, g_hot 73, h_ice 85, i_hot 97, j_ice 109, k_hot 111, l_hot 123,
          m_hot 135, n_hot 147, o_hot 159, p_hot 161);
    #[inline(never)] pub fn both<T: std::fmt::Debug>(t: T) -> usize { format!("{t:?}").len() }
}
"""
MAIN = """
use pocket_ui::shelf as s;
mod shelf { #[inline(never)] pub fn a_hot(x: u64) -> u64 { (0..x % 5).fold(x, |a, b| a.wrapping_mul(31) ^ b) } }
fn main() {
    let x = std::env::args().count() as u64;
    let all: [fn(u64) -> u64; 17] = [s::a_hot, s::b_ice, s::c_hot, s::d_ice, s::e_hot, s::f_ice, s::g_hot, s::h_ice, s::i_hot, s::j_ice, s::k_hot,
        s::l_hot, s::m_hot, s::n_hot, s::o_hot, s::p_hot, shelf::a_hot];
    println!("{} {}", all.iter().fold(x, |a, f| f(std::hint::black_box(a))), s::both(Some(x)));
}
"""
HOT = "acegiklmnop"


class Build:
    """The small program, linked by link.py as the linker of rustc. `mark` is what a new version changes: the crate hashes."""

    def __init__(self, root, name, mark, keys=None):
        self.dir = os.path.join(root, name)
        self.out = self.dir + "/result"
        os.makedirs(self.dir)
        zig = os.environ.get("ZIG") or shutil.which("zig")
        rustc = os.environ.get("RUSTC") or shutil.which("rustc")
        zigbuild = shutil.which("cargo-zigbuild")
        if not zig or not rustc or not zigbuild:
            raise RuntimeError("these tests need zig ($ZIG), rustc and cargo-zigbuild")
        with open(self.dir + "/zigcc", "w") as f:
            version = subprocess.run([zig, "version"], capture_output=True, text=True, check=True).stdout.strip()
            f.write(f'#!/bin/sh\nexport CARGO_ZIGBUILD_ZIG_VERSION={version}\nexport CARGO_ZIGBUILD_ZIG_COMMAND={zig}\n'
                    f'exec "{zigbuild}" zig cc -- -g -fno-sanitize=all -target aarch64-linux-gnu.2.33 "$@"\n')
        self.list = self.dir + "/list.txt"
        if keys is not None:
            with open(self.list, "w") as f:
                f.write("".join(k + "\n" for k in sorted(keys)))
        with open(self.dir + "/a61-cc", "w") as f:
            f.write(f'#!/bin/sh\nexec "{sys.executable}" -B "{HERE}/link.py" link --mode {"profile" if keys is None else "compare"} --variant brick '
                    f'--glibc 2.33 --out "{self.out}" --list "{self.list}" --original "{self.dir}/zigcc" -- "$@"\n')
        for x in ("zigcc", "a61-cc"):
            os.chmod(f"{self.dir}/{x}", 0o755)
        for x, text in (("lib.rs", LIB), ("main.rs", MAIN)):
            with open(f"{self.dir}/{x}", "w") as f:
                f.write(text)
        env = {"ZIG_GLOBAL_CACHE_DIR": os.path.join(root, "zig")} | os.environ
        same = [rustc, "--edition=2021", "--target", "aarch64-unknown-linux-gnu", "-Copt-level=3", "-Ccodegen-units=1", "-Cpanic=abort"]
        subprocess.run([*same, "--crate-type=rlib", "--crate-name=pocket_ui", f"-Cmetadata=lib{mark}", "-Cembed-bitcode=yes", "lib.rs"], cwd=self.dir, env=env, check=True)
        self.linked = subprocess.run([*same, "--crate-type=bin", "--crate-name=pocket_ui", f"-Cmetadata=bin{mark}", "-Clto=fat", "-Cstrip=none",
                                      f"-Clinker={self.dir}/a61-cc", "--extern", "pocket_ui=libpocket_ui.rlib", "-o", "program", "main.rs"],
                                     cwd=self.dir, env=env, capture_output=True, text=True)

    def program(self, which="base"):
        return link.Program(f"{self.out}/{which}.elf", f"{self.out}/{which}.map")

    def verify(self, folder=None, **other):
        said = dict(variant="brick", target="2.33", order="on", list_path=self.list) | other
        return link.verify(folder or self.out, **said)


def hot_keys(program):
    return sorted(k for k in program.keys if any(k.endswith(f"5shelf5{c}_hot") for c in HOT))


class Names(unittest.TestCase):
    MAIN = "_RNvCs1234_9pocket_ui4main"
    LANG = "_RINvNtCsab_3std2rt10lang_startuECs1234_9pocket_ui"

    def test_library_and_program_stay_apart(self):
        a, b = "_RNvNtCs1234_9pocket_ui5shelf3new", "_RNvNtCszz_9pocket_ui5shelf3new"
        n = names.Names([self.MAIN, self.LANG, a, b])
        self.assertEqual(n.key(a), "_RNvNtC(pocket_ui@bin)5shelf3new")
        self.assertEqual(n.key(b), "_RNvNtC(pocket_ui@lib)5shelf3new")
        # Without something that names the program nobody may guess, and two programs are a contradiction.
        with self.assertRaises(ValueError):
            names.Names([a, b])
        with self.assertRaises(ValueError):
            names.Names([self.MAIN, "_RNvCszz_9pocket_ui4main", a, b])

    def test_a_new_version_changes_symbols_but_no_keys(self):
        old = [self.MAIN, "_RNvNtCszz_9pocket_ui5shelf3new", "_RNvCsQ_5serde3one"]
        new = [s.replace("1234", "9x9").replace("szz", "sAb0").replace("sQ_", "sLongEr_") for s in old]
        self.assertFalse(set(old) & set(new))
        a, b = names.Names(old), names.Names(new)
        self.assertEqual([a.key(s) for s in old], [b.key(s) for s in new])

    def test_a_crate_in_two_versions_keeps_its_hashes(self):
        a, b = "_RNvCsaa_9hashbrown4grow", "_RNvCsbb_9hashbrown4grow"
        n = names.Names([a, b])
        self.assertNotEqual(n.key(a), n.key(b))
        self.assertEqual(names.Names([a]).key(a), "_RNvC(hashbrown)4grow")

    def test_references_are_what_they_point_at(self):
        # The place a reference counts to moves with the length of the hash before it; what it means does not.
        a, b = "_RNvMs_NtCszz_9pocket_ui3fooNtB4_1X3baz", "_RNvMs_NtCszzzz_9pocket_ui3fooNtB4_1X3baz"
        self.assertEqual(names.Names([a]).key(a), "_RNvMs_NtC(pocket_ui)3fooNtNtC(pocket_ui)3foo1X3baz")
        self.assertEqual(names.Names([a]).key(a), names.Names([b]).key(b))

    def test_everything_else_stays_as_it_is(self):
        n = names.Names([self.MAIN])
        for s in ("memcpy", "_ZN3foo17h0123456789abcdefE", "_Rubbish", "_RNvC3foo", "_RNvB9_3foo", "OUTLINED_FUNCTION_1"):
            self.assertEqual(n.key(s), s)
        self.assertTrue(n.key("_RNvCsq_3foo3bar.llvm.77").endswith("3bar.llvm.77"))


class Linked(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.tmp = tempfile.TemporaryDirectory(prefix="start-order-")
        cls.addClassCleanup(cls.tmp.cleanup)
        cls.root = cls.tmp.name
        cls.profile = Build(cls.root, "profile", "one")
        if cls.profile.linked.returncode:
            raise RuntimeError(cls.profile.linked.stderr)
        cls.keys = hot_keys(cls.profile.program())
        # The next version: the same sources under other hashes, ordered by the list of the one before.
        cls.next = Build(cls.root, "next", "two", cls.keys)
        if cls.next.linked.returncode:
            raise RuntimeError(cls.next.linked.stderr)

    def copy(self):
        folder = tempfile.mkdtemp(dir=self.root)
        shutil.copytree(self.next.out, folder, dirs_exist_ok=True)
        return folder

    def forge(self, folder, **changed):
        """The report made to fit the folder's files, so only the files themselves can give it away."""
        with open(folder + "/report.json") as f:
            report = json.load(f)
        report |= changed
        report["files"] = {n: link.sha(f"{folder}/{n}") for n in report["files"]}
        report["original"] = report["files"]["base.elf"]
        with open(folder + "/report.json", "w") as f:
            json.dump(report, f)

    def refused(self, why, folder=None, **other):
        with self.assertRaisesRegex(Fault, why):
            self.next.verify(folder, **other)

    def test_the_list_of_one_version_orders_the_next(self):
        self.assertEqual(len(self.keys), 12, self.keys)         # eleven of the library, one of the program with the same path
        one, two = self.profile.program(), self.next.program()
        own = lambda p: {r for r in p.at if "9pocket_ui" in r}
        self.assertFalse(own(one) & own(two), "the raw names did not change, this shows nothing")
        # Not in order by themselves: a cold function lies between the hot ones.
        self.assertLess(link.block(two, self.keys)["share"], 0.9)
        b = self.next.verify()["block"]
        self.assertEqual((b["entries"], b["in_block"], b["missing"], b["ambiguous"], b["outside"]), (12, 12, [], [], []))
        self.assertEqual(link.block(self.next.program("ordered"), self.keys)["start"], b["start"])

    def test_the_ordered_program_runs_the_same(self):
        qemu = os.environ.get("QEMU")
        if not qemu:
            self.skipTest("$QEMU names no static qemu-aarch64")
        says = [subprocess.run([qemu, "-L", os.environ["ROOTFS"], f"{self.next.out}/{w}.stripped"], capture_output=True, text=True, check=True).stdout
                for w in ("base", "ordered")]
        self.assertTrue(says[0])
        self.assertEqual(says[0], says[1])

    def test_a_report_that_is_missing_empty_or_about_something_else(self):
        self.next.verify(self.copy())                           # an untouched copy is fine
        folder = self.copy()
        os.unlink(folder + "/report.json")                      # a linker that was passed by leaves none
        self.refused("no report", folder)
        open(folder + "/report.json", "w").close()
        self.refused("no report", folder)
        self.refused("variant", variant="rocknix")
        self.refused("glibc", target="2.38")
        self.refused("order", order="off")
        self.refused("order", self.profile.out)
        self.refused("order", self.forged_off())

    def forged_off(self):
        folder = self.copy()
        self.forge(folder, order="off")
        return folder

    def test_an_old_map(self):
        folder = self.copy()
        shutil.copy(folder + "/base.map", folder + "/ordered.map")
        self.refused("not the file", folder)
        self.forge(folder)
        self.refused("map does not belong", folder)

    def test_a_program_that_was_not_ordered(self):
        folder = self.copy()
        for end in ("elf", "map", "stripped"):
            shutil.copy(f"{folder}/base.{end}", f"{folder}/ordered.{end}")
        self.forge(folder)
        self.refused("side by side", folder)

    def test_a_list_that_is_too_old_or_another_one(self):
        other = os.path.join(self.root, "half.txt")
        with open(other, "w") as f:
            f.write("".join(k + "\n" for k in sorted(self.keys + [f"_RNvC(gone)4gon{i}" for i in range(3)])))
        self.refused("another list", list_path=other)
        folder = self.copy()
        shutil.copy(other, folder + "/list.txt")
        self.forge(folder)
        self.refused("side by side.*3 missing", folder, list_path=other)
        # One missing of thirteen is within what may be missing, and is said.
        with open(other, "w") as f:
            f.write("".join(k + "\n" for k in sorted(self.keys + ["_RNvC(gone)4gone"])))
        shutil.copy(other, folder + "/list.txt")
        self.forge(folder)
        self.assertEqual(self.next.verify(folder, list_path=other)["block"]["missing"], ["_RNvC(gone)4gone"])

    def test_other_code_than_the_profile(self):
        self.assertTrue(self.next.verify(profile=self.next.out)["same_code_as_profile"])
        folder = self.copy()
        with open(folder + "/base.elf", "r+b") as f:
            text = link.Elf(folder + "/base.elf").section(".text")
            f.seek(text.off + 8)
            f.write(b"\x1f\x20\x03\xd5")
        self.refused("other code", profile=folder)

    def test_stripping_that_took_or_changed_something(self):
        folder = self.copy()
        shutil.copy(folder + "/base.stripped", folder + "/ordered.stripped")
        self.forge(folder)
        self.refused("without its symbols", folder)

    def test_a_word_from_the_linker_is_a_fault(self):
        d = self.next.dir
        with open(d + "/f.c", "w") as f:
            f.write("int f(int a){return a+1;}")
        env = {"ZIG_GLOBAL_CACHE_DIR": self.root + "/zig"} | os.environ
        subprocess.run(["./zigcc", "-O2", "-ffunction-sections", "-c", "f.c", "-o", "f.o"], cwd=d, env=env, check=True)
        zig = link.zig_of(d + "/zigcc")
        line = ["-m", "aarch64linux", "-shared", "-o", "x", d + "/f.o"]
        with open(d + "/order", "w") as f:
            f.write("f\n")
        link.run_lld(zig, line, d + "/f.so", [f"--symbol-ordering-file={d}/order"])
        with open(d + "/order", "w") as f:
            f.write("f\nnot_there\n")
        with self.assertRaisesRegex(Fault, "warned"):
            link.run_lld(zig, line, d + "/f.so", [f"--symbol-ordering-file={d}/order"])

    def test_relr_is_refused(self):
        shape = self.next.program().elf.shape()
        link.check_shape(shape, "2.33")
        for tag in link.RELR.values():
            with self.assertRaisesRegex(Fault, "RELR"):
                link.check_shape(shape | {"relr": [tag]}, "2.33")
        with self.assertRaisesRegex(Fault, link.RELR_NEED):
            link.check_shape(shape | {"versions": shape["versions"] + [["libc.so.6", link.RELR_NEED]]}, "2.33")
        with self.assertRaisesRegex(Fault, "asks for glibc"):
            link.check_shape(shape | {"versions": shape["versions"] + [["libc.so.6", "GLIBC_2.34"]]}, "2.33")

    def test_one_name_in_two_places_is_not_ordered(self):
        p = self.next.program()
        a, b = (next(iter(p.find(k)[0])) for k in self.keys[:2])
        raw = p.inputs[a].section.removeprefix(".text.")
        p.at[raw].add(b)
        ordered, left = link.choose(p, self.keys)
        self.assertNotIn(raw, ordered)
        self.assertEqual([x["key"] for x in left["ambiguous"]], self.keys[:1])
        self.assertEqual(len(left["ambiguous"][0]["places"]), 2)

    def test_a_name_a_library_has_as_well_is_not_ordered(self):
        # As fmodf in pocket-ui: the program's own copy and libm's. ld.lld warns about such a name, so it is left out and said.
        p = self.next.program()
        raw = p.inputs[next(iter(p.find(self.keys[0])[0]))].section.removeprefix(".text.")
        p.shared = {raw: "libm.so.6"}
        ordered, left = link.choose(p, self.keys)
        self.assertEqual((raw in ordered, len(ordered)), (False, 11))
        self.assertEqual([(x["key"], x["places"][-1]) for x in left["ambiguous"]], [(self.keys[0], "libm.so.6")])
        self.assertEqual(link.block(p, self.keys)["ambiguous"], left["ambiguous"])
        with open(self.next.out + "/report.json") as f:
            libc = next(n for n in json.load(f)["objects"] if n.endswith("libm.so.6"))
        self.assertIn("fmodf", link.Elf(os.path.join(self.next.dir, libc)).offers())

    def test_what_relro_protects_may_not_change(self):
        a, b = self.next.program(), self.next.program("ordered")
        link.same_but_for_the_order(a, b)
        got = b.elf.section(".got")
        b.elf.sections[b.elf.sections.index(got)] = got._replace(size=got.size - 8)
        with self.assertRaisesRegex(Fault, "relro"):
            link.same_but_for_the_order(a, b)

    def test_relro_protects_whole_sections(self):
        # Both programs alike, so comparing them shows nothing: the check has to see it in each one.
        a, b = self.next.program(), self.next.program("ordered")
        for p in (a, b):
            elf = p.elf
            link.check_shape(elf.shape(), "2.33")
            relro = next(s for s in elf.segments if s.type == 0x6474E552)
            got = elf.section(".got.plt")
            n, end = elf.sections.index(got), relro.addr + relro.memsz
            elf.sections[n] = got._replace(size=end - got.addr)         # up to the last byte is fine
            self.assertIn([".got.plt", end - got.addr], elf.shape()["relro"][0])
            link.check_shape(elf.shape(), "2.33")
            for cut in (got._replace(size=end - got.addr + 8), got._replace(addr=relro.addr - 8, size=16)):
                elf.sections[n] = cut
                with self.assertRaisesRegex(Fault, r"only a part of \['.got.plt'\]"):
                    link.check_shape(elf.shape(), "2.33")
        link.same_but_for_the_order(a, b)

    def test_response_files(self):
        path = self.root + "/args"
        with open(path, "w") as f:
            f.write('a.o\n"-o"\nout\n')
        self.assertEqual(link.expand(["-pie", "@" + path]), ["-pie", "a.o", "-o", "out"])
        with self.assertRaisesRegex(Fault, "missing"):
            link.expand(["@" + path + "x"])
        with open(path, "w") as f:
            f.write("@" + path)
        with self.assertRaisesRegex(Fault, "names another"):
            link.expand(["@" + path])

    # --- traces ---

    def trace(self, change=lambda b: b, blocks=1200, start=0x40000000):
        elf = self.next.program().elf
        t = make_list.Trace(elf)
        text, own = elf.section(".text"), None
        own = elf.bytes(text)
        path = self.root + "/asm.log"
        with open(path, "w") as f:
            f.write(f"start_code  {start + t.start:#018x}\n")
            for i in range(blocks):
                at = i * 8
                f.write(f"IN: \n{start + text.addr + at:#x}:  \nOBJD-T: {change(own[at:at + 8]).hex()}\n\n")
        return t, path

    def test_a_trace_counts_the_bytes_that_ran(self):
        t, path = self.trace()
        ran = t.read(path)[".text"]
        self.assertEqual((ran.count(1), ran.find(1), ran.rfind(1)), (9600, 0, 9599))

    def test_a_trace_of_something_else_or_of_nothing(self):
        t, path = self.trace(change=lambda b: b"\0" + b[1:-1] + b"\xff")
        with self.assertRaisesRegex(Fault, "other bytes"):
            t.read(path)
        t, path = self.trace(blocks=0)
        with self.assertRaisesRegex(Fault, "empty"):
            t.read(path)


class Starts(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory(prefix="start-order-")
        self.addCleanup(self.tmp.cleanup)
        os.makedirs(self.tmp.name + "/r")
        self.scene = make_list.scenes()["shelf-46-normal-barlow-dark-en"]
        self.seen = {"first": 1.0, "settled": True, "colours": 800}

    def check(self, log="\nlibrary: 7 systems, 46 games, read\n", **seen):
        with open(self.tmp.name + "/r/ui.log", "w") as f:
            f.write(log)
        make_list.check_start("x", self.scene, self.tmp.name, self.seen | seen)

    def test_only_a_finished_shelf_counts(self):
        self.check()
        for why, args in (("no finished picture", {"settled": False}), ("no finished picture", {"first": None}), ("no shelf", {"colours": 1}),
                          ("does not have 46", {"log": "\nlibrary: 7 systems, 45 games, read\n"}),
                          ("new features", {"log": "\nlibrary: 7 systems, 46 games\nnew in 1.0.1: 3 features\n"})):
            with self.subTest(why), self.assertRaisesRegex(Fault, why):
                self.check(**args)
        self.scene = self.scene | {"start": "continue"}
        with self.assertRaisesRegex(Fault, "did not continue"):
            self.check()

    def test_the_scenes_cover_what_the_list_promises(self):
        all_ = make_list.scenes().values()
        for look in ("cabinet", "shelf"):
            mine = [s for s in all_ if s["look"] == look]
            self.assertEqual({(s["games"], s["covers"]) for s in mine}, {(0, False), (46, False), (46, True), (200, False), (200, True)})
            for k, want in (("size", {"normal", "large"}), ("font", {"barlow", "retro"}), ("light", {"dark", "light"}), ("lang", {"en", "ja", "ko"}),
                            ("start", {"home", "continue"})):
                self.assertEqual({s[k] for s in mine}, want)

    def test_a_cold_start_that_reads_too_much(self):
        self.assertEqual(make_list.cold_faults("shelf", 3.9, 0.97), [])
        self.assertEqual(len(make_list.cold_faults("shelf", 17.6, 0.01)), 2)        # what a program without the order does
        self.assertRegex(make_list.cold_faults("shelf", 4.1, 0.97)[0], "4 are allowed")
        self.assertRegex(make_list.cold_faults("shelf", 0, 0.97)[0], "4 are allowed")    # nothing measured is no success
        self.assertRegex(make_list.cold_faults("shelf", 3.9, 0.89)[0], "in the block")

    def test_pages_in_memory(self):
        here = os.environ.get("START_ORDER_DISK", HERE)         # a folder on a disk: a tmpfs keeps every page
        with tempfile.NamedTemporaryFile(dir=here) as f:
            f.write(bytes(1 << 20))
            f.flush()
            self.assertEqual(sum(make_list.resident(f.name)), 256)
            make_list.drop(f.name)
            self.assertEqual(sum(make_list.resident(f.name)), 0)
            fd = os.open(f.name, os.O_RDONLY)
            os.posix_fadvise(fd, 0, 0, os.POSIX_FADV_RANDOM)
            os.pread(fd, 1, 40960)
            os.close(fd)
            self.assertEqual(make_list.resident(f.name)[10], 1)
            self.assertLess(sum(make_list.resident(f.name)), 256)


def tree(folder):
    """Everything in a folder: {path: bytes, or None for a folder}."""
    out = {}
    for at, folders, files in os.walk(folder):
        out |= {os.path.join(at, d): None for d in folders}
        out |= {os.path.join(at, f): make_list.read(os.path.join(at, f)) for f in files}
    return out


class Work(unittest.TestCase):
    """make-list.py deletes nothing it did not make."""

    def setUp(self):
        tmp = tempfile.TemporaryDirectory(prefix="start-order-")
        self.addCleanup(tmp.cleanup)
        self.root = tmp.name
        self.inputs("in")

    def path(self, *parts):
        return os.path.join(self.root, *parts)

    def put(self, *parts, text="x"):
        os.makedirs(os.path.dirname(self.path(*parts)), exist_ok=True)
        with open(self.path(*parts), "w") as f:
            f.write(text)
        return self.path(*parts)

    def inputs(self, at):
        """What `make` is given, all of it in the folder `at`."""
        for x in ("payload/lib/a.so", "payload/es_systems.cfg", "payload/bin/pocket-fb", "rootfs/usr/x", "fonts/a.ttf", "qemu", "base.map"):
            self.put(at, x)
        shutil.copy2(sys.executable, self.path(at, "base.elf"))         # an ELF file, but no pocket-ui: the run ends there
        self.given = {"bin": "base.elf", "map": "base.map", "rootfs": "rootfs", "payload": "payload", "fonts": "fonts", "qemu": "qemu", "out": "list.txt"}
        self.given = {k: self.path(at, v) for k, v in self.given.items()}

    def make(self, work, **other):
        given = self.given | other
        args = [x for k, v in given.items() for x in ("--" + k, v)]
        return subprocess.run([sys.executable, "-B", HERE + "/make-list.py", "make", *args, "--work", work, "--variant", "brick", "--jobs", "1"],
                              capture_output=True, text=True, timeout=60)

    def refused(self, why, work, **other):
        before = tree(self.root)
        p = self.make(work, **other)
        self.assertEqual(tree(self.root), before, "files were changed")
        self.assertRegex(p.stderr, "^start order: .*" + why)
        self.assertEqual(p.returncode, 1)

    def test_work_may_not_hold_an_input_or_the_result(self):
        # As the worst of them: `--work X --payload X/app` emptied the payload before it was copied.
        for name in ("bin", "rootfs", "payload", "qemu", "out"):
            for folder in ("app", "deep/er/app"):
                with self.subTest(name, folder=folder):
                    work = self.path("w-" + name + folder[:4])
                    os.makedirs(work)
                    make_list.mark(work)                    # even one of its own
                    there = os.path.join(work, folder)
                    if name == "out":
                        os.makedirs(os.path.dirname(there), exist_ok=True)
                    elif os.path.isdir(self.given[name]):
                        shutil.copytree(self.given[name], there)
                    else:
                        os.makedirs(os.path.dirname(there), exist_ok=True)
                        shutil.copy2(self.given[name], there)
                    self.refused("holds", work, **{name: there})
                    self.refused("holds", work + "/../" + os.path.basename(work), **{name: there})
        # The same through a link, from either side, and the folder itself.
        work = self.path("w-payloadapp")
        os.symlink(work, self.path("link"))
        self.refused("holds", work, payload=self.path("link", "app"))
        self.refused("holds", self.path("link"), payload=work + "/app")
        self.refused("holds", self.given["payload"])
        os.symlink(self.given["payload"], work + "/to-payload")
        self.refused("holds", work, payload=work + "/to-payload")

    def test_work_may_not_be_in_an_input(self):
        for name in ("rootfs", "payload", "fonts"):
            self.refused("is in", os.path.join(self.given[name], "work"))

    def test_a_folder_without_the_mark_stays(self):
        self.put("mine", "pictures", "holiday.jpg")
        self.refused("left alone", self.path("mine"))
        self.put("file")
        self.refused("no folder", self.path("file"))
        # A folder of its own, in which somebody put pictures or anything else under a name used here.
        for name in ("pictures", "app", "games-46c", "run/cabinet-0-normal-barlow-dark-en"):
            with self.subTest(name):
                work = self.path("own-" + name[:3])
                make_list.mark(work)
                kept = self.put(work, name, "holiday.jpg")
                with self.assertRaisesRegex(Fault, "left alone"):
                    make_list.fresh(os.path.join(work, name))
                self.assertEqual(make_list.read(kept), b"x")
        work = self.path("own-pic")
        self.assertRegex(self.make(work).stderr, "pictures was not made here")
        self.assertEqual(make_list.read(work + "/pictures/holiday.jpg"), b"x")
        # Nor is a link followed to a marked folder.
        os.symlink(self.path("own-app"), self.path("own-lnk"))
        with self.assertRaisesRegex(Fault, "left alone"):
            make_list.fresh(self.path("own-lnk"))

    def test_a_new_an_empty_and_an_own_folder_are_fine(self):
        os.mkdir(self.path("empty"))
        for work in ("new", "empty", "new"):                # the second "new" is the first one's
            old = self.put(work, "pictures", "old.raw") if os.path.exists(self.path(work, "pictures")) else None
            before = tree(self.path("in"))
            args = type("Args", (), {})()
            vars(args).update(self.given, keep=None, work=self.path(work))
            rig = make_list.Rig(args)
            make_list.fresh(rig.work + "/pictures")
            self.assertEqual(make_list.read(rig.app + "/lib/a.so"), b"x")
            self.assertEqual(os.listdir(rig.work + "/pictures"), [make_list.MARK])
            self.assertFalse(old and os.path.exists(old))
            self.assertEqual(tree(self.path("in")), before)


class Preview(unittest.TestCase):
    """build-preview.sh deletes only the folder it made. It runs in a small tree of its own, with a cargo that fails."""

    def setUp(self):
        tmp = tempfile.TemporaryDirectory(prefix="start-order-")
        self.addCleanup(tmp.cleanup)
        self.root = tmp.name
        os.makedirs(self.root + "/tree/scripts/start-order")
        os.makedirs(self.root + "/tree/src")
        os.makedirs(self.root + "/bin")
        shutil.copy2(HERE + "/build-preview.sh", self.root + "/tree/scripts/start-order")
        shutil.copy2(HERE + "/../release-rustflags.sh", self.root + "/tree/scripts")
        with open(self.root + "/bin/cargo", "w") as f:
            f.write("#!/bin/sh\necho cargo was called >&2\nexit 7\n")
        os.chmod(self.root + "/bin/cargo", 0o755)
        self.out = self.root + "/target/a61"

    def run_it(self):
        env = os.environ | {"CARGO_TARGET_DIR": self.root + "/target", "PATH": self.root + "/bin:" + os.environ["PATH"], "RUSTFLAGS": ""}
        env.pop("A61_WRAPS_RUSTC", None)
        return subprocess.run(["bash", self.root + "/tree/scripts/start-order/build-preview.sh", "profile"], env=env, capture_output=True, text=True)

    def test_somebody_elses_folder_stays(self):
        os.makedirs(self.out + "/pictures")
        for path in (self.out + "/pictures/holiday.jpg", self.root + "/target/a61.tar"):
            with open(path, "w") as f:
                f.write("x")
        before = tree(self.root)
        p = self.run_it()
        self.assertEqual(tree(self.root), before, "files were changed")
        self.assertRegex(p.stderr, "left alone")
        self.assertEqual(p.returncode, 1)
        # A link to a folder that has the mark is not this script's either.
        os.rename(self.out, self.root + "/other")
        open(self.root + "/other/.a61-preview-work", "w").close()
        os.symlink(self.root + "/other", self.out)
        self.assertRegex(self.run_it().stderr, "left alone")
        self.assertTrue(os.path.islink(self.out) and os.path.exists(self.root + "/other/pictures/holiday.jpg"))

    def test_its_own_folder_is_made_anew(self):
        for _ in range(2):                                  # the first run makes it, the second finds what the first left
            self.assertEqual((self.run_it().returncode, os.path.exists(self.out + "/a61-cc")), (7, True))
            self.assertFalse(os.path.exists(self.out + "/old"))
            open(self.out + "/old", "w").close()


class Wrapper(unittest.TestCase):
    """build-preview.sh as cargo's RUSTC_WRAPPER."""

    def call(self, *args):
        with tempfile.TemporaryDirectory() as d:
            with open(d + "/rustc", "w") as f:
                f.write('#!/bin/sh\necho "$POCKETUI_BUILD_UNIX|$*"\n')
            os.chmod(d + "/rustc", 0o755)
            env = os.environ | {"A61_WRAPS_RUSTC": "1", "A61_OUT": "/o", "A61_BUILD_UNIX": "5", "POCKETUI_BUILD_UNIX": "77"}
            return subprocess.run([HERE + "/build-preview.sh", d + "/rustc", *args], env=env, capture_output=True, text=True, check=True).stdout.strip()

    def test_one_build_time_and_only_the_program_goes_through_the_linker(self):
        program = "--crate-name pocket_ui src/main.rs --crate-type bin --target aarch64-unknown-linux-gnu -o x".split()
        self.assertEqual(self.call(*program), "5|" + " ".join(program) + " -C linker=/o/a61-cc")
        for other in ("--crate-name pocket_ui src/lib.rs --crate-type lib --target aarch64-unknown-linux-gnu -o x",
                      "--crate-name build_script_build build.rs --crate-type bin -o x",
                      "--crate-name pocket_fb src/bin/pocket_fb.rs --crate-type bin --target aarch64-unknown-linux-gnu -o x"):
            self.assertEqual(self.call(*other.split()), "5|" + other)


if __name__ == "__main__":
    unittest.main()
