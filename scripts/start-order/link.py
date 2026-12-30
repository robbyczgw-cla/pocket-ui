#!/usr/bin/env python3
"""Links pocket-ui with the functions its start runs side by side, and proves what came out.

`link.py link` stands in for the linker of one rustc call (build-preview.sh puts it there). It lets the original linker
do its work, takes the ld.lld line of that link from the zig driver (`-###`) and repeats it from the same objects:

  profile   original, then the same link again with a map: byte for byte the original
  compare   the same, then twice with `--symbol-ordering-file`, then once more without it

The program cargo gets is always the original. Everything else goes to the folder `--out`, with `report.json`.

`link.py verify` believes none of the report's numbers: it reads programs, maps and list again and works them out anew.
"""
import argparse
import bisect
import collections
import hashlib
import json
import os
import re
import shlex
import shutil
import struct
import subprocess
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
from names import Names  # noqa: E402

TOOLS = ("link.py", "names.py")
SHARE = 0.90                            # of the list, side by side in one block
RELR = {0x24: "DT_RELR", 0x23: "DT_RELRSZ", 0x25: "DT_RELRENT"}
RELR_NEED = "GLIBC_ABI_DT_RELR"
VALUED = {"-mllvm", "--entry", "-e", "-z", "-m", "-o", "--dynamic-linker", "-soname", "-rpath", "--version-script", "-T"}


class Fault(Exception):
    """Something that must not pass."""


def need(ok, text):
    if not ok:
        raise Fault(text)


def sha(path):
    with open(path, "rb") as f:
        return hashlib.file_digest(f, "sha256").hexdigest() if hasattr(hashlib, "file_digest") else hashlib.sha256(f.read()).hexdigest()


def read_list(path):
    with open(path, encoding="utf-8") as f:
        keys = [line.rstrip("\n") for line in f]
    need(keys and all(keys), f"{path} is empty or has an empty line")
    need(keys == sorted(set(keys)), f"{path} is not sorted, or names something twice")
    return keys


# --- the program ---------------------------------------------------------------------------------------------------

Section = collections.namedtuple("Section", "name type flags addr off size link info entsize")
Segment = collections.namedtuple("Segment", "type flags off addr filesz memsz align")
Symbol = collections.namedtuple("Symbol", "name kind bind section addr size")


class Elf:
    """A little-endian ELF64 file."""

    def __init__(self, path):
        with open(path, "rb") as f:
            self.data = d = f.read()
        need(d[:6] == b"\x7fELF\x02\x01", f"{path} is not a 64-bit ELF file")
        self.kind, self.machine = struct.unpack_from("<HH", d, 16)
        phoff, shoff = struct.unpack_from("<QQ", d, 32)
        phnum, _, shnum, names = struct.unpack_from("<HHHH", d, 56)
        raw = [struct.unpack_from("<IIQQQQIIQQ", d, shoff + 64 * i) for i in range(shnum)]
        table = raw[names][4] if raw else 0
        self.sections = [Section(self._text(table + r[0]), r[1], r[2], r[3], r[4], r[5], r[6], r[7], r[9]) for r in raw]
        self.segments = [Segment(p[0], p[1], p[2], p[3], p[5], p[6], p[7])
                         for p in (struct.unpack_from("<IIQQQQQQ", d, phoff + 56 * i) for i in range(phnum))]

    def _text(self, at):
        return self.data[at:self.data.index(b"\0", at)].decode("utf-8", "replace")

    def section(self, name):
        return next((s for s in self.sections if s.name == name), None)

    def code(self):
        """The sections that hold code: allocated, executable, with bytes in the file."""
        return [s for s in self.sections if s.flags & 6 == 6 and s.type != 8 and s.size]

    def bytes(self, s):
        return self.data[s.off:s.off + s.size]

    def symbols(self):
        table = self.section(".symtab")
        need(table is not None and table.size, "the program has no symbol table, build it with strip=none")
        text = self.sections[table.link].off
        for at in range(table.off, table.off + table.size, 24):
            name, info, _, shndx, addr, size = struct.unpack_from("<IBBHQQ", self.data, at)
            yield Symbol(self._text(text + name), info & 15, info >> 4, shndx, addr, size)

    def dynamic(self):
        s = next((p for p in self.segments if p.type == 2), None)
        out = []
        for at in range(s.off, s.off + s.filesz, 16) if s else ():
            tag, value = struct.unpack_from("<QQ", self.data, at)
            if tag == 0:
                break
            out.append((tag, value))
        return out

    def versions_needed(self):
        """(library, version) of every version the program asks for."""
        s, out = self.section(".gnu.version_r"), set()
        if s is None:
            return out
        text, at = self.sections[s.link].off, s.off
        for _ in range(s.info):
            _, count, lib, aux, after = struct.unpack_from("<HHIII", self.data, at)
            a = at + aux
            for _ in range(count):
                _, _, _, name, step = struct.unpack_from("<IHHII", self.data, a)
                out.add((self._text(text + lib), self._text(text + name)))
                a += step
            at += after
        return out

    def offers(self):
        """The names a shared library defines."""
        s = self.section(".dynsym")
        text = self.sections[s.link].off
        return {self._text(text + struct.unpack_from("<I", self.data, at)[0]) for at in range(s.off, s.off + s.size, 24)
                if struct.unpack_from("<H", self.data, at + 6)[0]}

    def versions_defined(self):
        s, out = self.section(".gnu.version_d"), set()
        if s is None:
            return out
        text, at = self.sections[s.link].off, s.off
        for _ in range(s.info):
            aux, after = struct.unpack_from("<II", self.data, at + 12)
            out.add(self._text(text + struct.unpack_from("<I", self.data, at + aux)[0]))
            at += after
        return out

    def protected(self, relro):
        """([name, size] of the sections that lie in the RELRO segment as a whole, names of those only a part of which does)"""
        start, end, whole, cut = relro.addr, relro.addr + relro.memsz, [], []
        for s in self.sections:
            if not s.flags & 2 or s.name == ".relro_padding":
                continue
            room = 0 if s.type == 8 and s.flags & 0x400 else s.size     # .tbss has a size, but no place in memory
            if start <= s.addr < end and s.addr + room <= end:
                whole.append([s.name, s.size])
            elif s.addr < end and s.addr + room > start:
                cut.append(s.name)
        return whole, cut

    def shape(self):
        """What an order of functions must not change."""
        dyn = self.dynamic()
        text = next((v for t, v in dyn if t == 5), None)
        strings = next((s.off for s in self.sections if s.addr == text and s.type == 3), 0)
        flags1 = next((v for t, v in dyn if t == 0x6FFFFFFB), 0)
        interp = next((p for p in self.segments if p.type == 3), None)
        relro = [self.protected(p) for p in self.segments if p.type == 0x6474E552]
        return {
            "type": self.kind, "machine": self.machine,
            "load": [p.flags for p in self.segments if p.type == 1],
            # What RELRO protects. The segment itself is filled up to a page, by less or more as the code before it ends.
            "relro": [whole for whole, _ in relro], "relro_cut": [name for _, cut in relro for name in cut],
            "pie": bool(flags1 & 0x08000000), "now": bool(flags1 & 1),
            "needed": [self._text(strings + v) for t, v in dyn if t == 1],
            "versions": sorted(map(list, self.versions_needed())),
            "interpreter": self._text(interp.off) if interp else None,
            "relr": sorted(RELR[t] for t, _ in dyn if t in RELR),
        }


def glibc(name):
    m = re.fullmatch(r"GLIBC_(\d+)\.(\d+)(?:\.\d+)?", name)
    return (int(m[1]), int(m[2])) if m else (0, 0)


def check_shape(shape, target):
    need(shape["type"] == 3 and shape["machine"] == 183, "not a position independent aarch64 program")
    need(shape["pie"] and shape["now"], "PIE or NOW is missing")
    need(len(shape["relro"]) == 1, "expected one RELRO segment")
    need(not shape["relro_cut"], f"RELRO protects only a part of {shape['relro_cut']}")
    need(not shape["relr"], f"RELR is in the program: {shape['relr']}")
    names = [v for _, v in shape["versions"]]
    need(RELR_NEED not in names, f"the program asks for {RELR_NEED}")
    top = max(map(glibc, names), default=(0, 0))
    need(top <= tuple(map(int, target.split("."))), f"the program asks for glibc {top}, the target is {target}")


# --- the map -------------------------------------------------------------------------------------------------------

Input = collections.namedtuple("Input", "addr size align file section out")
LINE = re.compile(r"^ *([0-9a-f]+) +([0-9a-f]+) +([0-9a-f]+) +(\d+) ( *)(.*)$")


def read_map(path):
    """The output sections {name: (address, size)} and the input sections, by address, of ld.lld's `--Map`."""
    outs, inputs, out = {}, [], None
    with open(path, encoding="utf-8", errors="replace") as f:
        head = f.readline()
        need(head.split() == ["VMA", "LMA", "Size", "Align", "Out", "In", "Symbol"], f"{path} is not a map of ld.lld")
        for line in f:
            m = LINE.match(line.rstrip("\n"))
            if not m:
                continue
            addr, size, align, depth = int(m[1], 16), int(m[3], 16), int(m[4]), len(m[5])
            if depth == 0:
                out = m[6]
                outs.setdefault(out, (addr, size))
            elif depth == 8 and m[6].endswith(")") and ":(" in m[6]:
                name, _, section = m[6][:-1].rpartition(":(")
                inputs.append(Input(addr, size, align, name, section, out))
    need(outs and inputs, f"{path} names no sections")
    return outs, inputs


class Program:
    """A program together with the map of the same link. `shared` names functions a library of that link has as well."""

    def __init__(self, binary, map_path, shared=None):
        self.shared = shared or {}
        self.elf = Elf(binary)
        outs, inputs = read_map(map_path)
        code = self.elf.code()
        for s in code:
            need(outs.get(s.name) == (s.addr, s.size), f"the map does not belong to this program: {s.name} differs")
        text = self.elf.section(".text")
        self.text = text
        self.inputs = sorted((i for i in inputs if i.size and i.out == ".text"), key=lambda i: i.addr)
        for a, b in zip(self.inputs, self.inputs[1:]):
            need(a.addr + a.size <= b.addr, f"the map's sections overlap at {b.addr:#x}")
        starts = [i.addr for i in self.inputs]
        index = {n: s for n, s in enumerate(self.elf.sections)}
        self.at = collections.defaultdict(set)          # raw name -> numbers of its input sections
        self.here = collections.defaultdict(list)       # number of an input section -> its raw names
        for y in self.elf.symbols():
            if y.kind not in (0, 2, 10) or not y.name or y.name.startswith("$") or index.get(y.section) is not text:
                continue
            n = bisect.bisect_right(starts, y.addr) - 1
            if n < 0 or y.addr >= self.inputs[n].addr + self.inputs[n].size:
                continue
            i = self.inputs[n]
            if i.section == ".text." + y.name:
                need(i.addr == y.addr, f"the map does not belong to this program: {y.name} is not where the map has it")
            if n not in self.at[y.name]:
                self.at[y.name].add(n)
                self.here[n].append(y.name)
        need(self.here, "no function of the program is in the map")
        self.names = Names(self.at)
        self.keys = collections.defaultdict(set)        # key -> raw names
        for raw in self.at:
            self.keys[self.names.key(raw)].add(raw)

    def find(self, key):
        """(numbers of the input sections, raw names) of a key."""
        raws = self.keys.get(key, ())
        return {n for raw in raws for n in self.at[raw]}, sorted(raws)

    def key_of(self, n):
        """The one key an input section goes by: its own function's name first. None if no name is only here."""
        own = self.inputs[n].section.removeprefix(".text.")
        for raw in sorted(self.here[n], key=lambda r: (r != own, r)):
            key = self.names.key(raw)
            if self.find(key)[0] == {n}:
                return key
        return None

    def bag(self):
        """Which input sections were placed, without where."""
        return collections.Counter((i.file, i.section, i.size) for i in self.inputs)


def choose(program, keys):
    """The raw names to order, in the list's order, and what could not be used."""
    raw, missing, ambiguous, alias, seen = [], [], [], [], set()
    for key in keys:
        where, raws = program.find(key)
        if not where:
            missing.append(key)
        elif len(where) > 1 or all(r in program.shared for r in raws):
            places = [f"{program.inputs[n].file}:({program.inputs[n].section})" for n in sorted(where)]
            ambiguous.append({"key": key, "places": places + sorted({program.shared[r] for r in raws if r in program.shared})})
        elif where <= seen:
            alias.append(key)
        else:
            seen |= where
            raw.append(next(r for r in raws if r not in program.shared))
    return raw, {"missing": missing, "ambiguous": ambiguous, "alias": alias}


def block(program, keys):
    """The longest stretch of `.text` that holds nothing but functions of the list, and how much of the list is in it."""
    _, left = choose(program, keys)
    unusable = set(left["missing"]) | {a["key"] for a in left["ambiguous"]}
    places = {key: next(iter(program.find(key)[0])) for key in keys if key not in unusable}
    hot, best, run = set(places.values()), [], []
    for n, i in enumerate(program.inputs):
        before = program.inputs[n - 1] if n else None
        if n not in hot:
            run = []
            continue
        if run and i.addr - (before.addr + before.size) >= max(i.align, 4):
            run = []
        run = run + [n] if not run else (run.append(n) or run)
        if len(run) > len(best):
            best = run
    inside = set(best)
    placed = [k for k, n in places.items() if n in inside]
    first, last = (program.inputs[best[0]], program.inputs[best[-1]]) if best else (None, None)
    return {
        "entries": len(keys), "in_block": len(placed), "share": len(placed) / len(keys),
        "outside": sorted(k for k, n in places.items() if n not in inside),
        "start": first.addr if best else 0, "end": last.addr + last.size if best else 0,
        "code": sum(program.inputs[n].size for n in best),
        "text_start": program.text.addr, "text_size": program.text.size, **left,
    }


def check_block(b):
    need(b["share"] >= SHARE, f"only {b['in_block']} of {b['entries']} entries ({b['share']:.1%}) are side by side, "
                              f"{len(b['missing'])} missing, {len(b['ambiguous'])} ambiguous, {len(b['outside'])} elsewhere")
    need(not b["outside"], f"{len(b['outside'])} entries are placed outside the block, first {b['outside'][:1]}")


# --- linking -------------------------------------------------------------------------------------------------------

def expand(args):
    """The arguments with every response file read; one that is missing or names another is refused."""
    out = []
    for a in args:
        if not a.startswith("@"):
            out.append(a)
            continue
        need(os.path.isfile(a[1:]), f"response file {a[1:]} is missing")
        with open(a[1:], encoding="utf-8") as f:
            inner = shlex.split(f.read())
        need(inner and not any(x.startswith("@") for x in inner), f"response file {a[1:]} is empty or names another")
        out += inner
    return out


def lld_line(original, args):
    """The arguments the zig driver gives ld.lld for this link."""
    p = subprocess.run([original, *args, "-###"], capture_output=True, text=True)
    lines = [x for x in p.stderr.splitlines() if x.startswith("ld.lld ")]
    need(p.returncode == 0 and len(lines) == 1, f"no single ld.lld line from {original}: exit {p.returncode}, {p.stderr[-800:]}")
    out = shlex.split(lines[0])[1:]
    skip = False
    for a in out:
        if skip:
            skip = False
        elif a in VALUED:
            skip = True
        elif not a.startswith("-"):
            need(os.path.isfile(a), f"the ld.lld line names {a!r}, which is no file")
    need(out.count("-o") == 1, "the ld.lld line has no single -o")
    odd = [a for a in out if a.startswith("@") or "symbol-ordering" in a or "relr" in a or "relative-relocs" in a or a.startswith(("-Map", "--Map"))]
    need(not odd, f"unexpected in the ld.lld line: {odd}")
    return out


def inputs_of(line):
    skip, out = False, []
    for a in line:
        if skip or a in VALUED:
            skip = not skip
        elif not a.startswith("-"):
            out.append(a)
    return out


def check_target(line, original, target):
    """The link is for aarch64 and the glibc named, whatever the caller believes."""
    need("aarch64linux" in line and line[line.index("-m") + 1] == "aarch64linux", "the link is not for aarch64")
    libc = [a for a in inputs_of(line) if os.path.basename(a) == "libc.so.6"]
    need(len(libc) == 1, "the ld.lld line names no single libc.so.6")
    top = max(map(glibc, Elf(libc[0]).versions_defined()), default=(0, 0))
    need(top == tuple(map(int, target.split("."))), f"the link is for glibc {top[0]}.{top[1]}, not {target}")
    with open(original, "rb") as f:
        said = re.findall(rb"-target +(\S+)", f.read(65536))
    need(not said or said == [f"aarch64-linux-gnu.{target}".encode()], f"the linker script is for {said}")


def zig_of(original):
    with open(original, "rb") as f:
        m = re.search(rb"(?:ZIG_COMMAND=|exec +)\"?([^\s\"]*/zig)\"?\s", f.read(65536))
    zig = os.environ.get("CARGO_ZIGBUILD_ZIG_PATH") or (os.path.expandvars(m[1].decode()) if m else shutil.which("zig"))
    need(zig and os.access(zig, os.X_OK), "zig is not found")
    return zig


def run_lld(zig, line, out, extra=()):
    """One link to `out`; any word from the linker is a fault."""
    line = list(line)
    line[line.index("-o") + 1] = out
    p = subprocess.run([zig, "ld.lld", *line, *extra], capture_output=True, text=True)
    said = (p.stdout + p.stderr).strip()
    need(p.returncode == 0, f"ld.lld failed: {said[-1500:]}")
    need(not said, f"ld.lld warned: {said[-1500:]}")


def same_but_for_the_order(plain, ordered):
    a, b = plain.elf.shape(), ordered.elf.shape()
    need(a == b, f"the order changed the program: {[k for k in a if a[k] != b[k]]}")
    need(plain.bag() == ordered.bag(), "the order changed which functions are in the program")


def same_loaded(full, stripped):
    """Stripping took nothing the program runs with."""
    a, b = Elf(full), Elf(stripped)
    pick = lambda e: [(s.name, s.addr, s.size, hashlib.sha256(e.bytes(s) if s.type != 8 else b"").hexdigest()) for s in e.sections if s.flags & 2]
    need(pick(a) == pick(b) and a.shape() == b.shape(), f"{stripped} is not {full} without its symbols")
    need(b.section(".symtab") is None, f"{stripped} still has its symbols")


def link(a):
    os.makedirs(a.out, exist_ok=True)
    at = lambda name: os.path.join(a.out, name)
    for name in ("report.json", "base.elf", "base.map", "base.stripped", "ordered.elf", "ordered.map", "ordered.stripped", "order.txt",
                 "list.txt", "again", "again.map", "lld.json"):
        if os.path.exists(at(name)):
            os.unlink(at(name))
    need(os.path.isfile(a.original) and os.path.realpath(a.original) != os.path.realpath(sys.argv[0]), "no original linker")
    args = expand(a.args)
    need(args.count("-o") == 1, "the linker call has no single -o")
    product = args[args.index("-o") + 1]
    p = subprocess.run([a.original, *a.args])
    if p.returncode:
        sys.exit(p.returncode)
    line, zig = lld_line(a.original, a.args), zig_of(a.original)
    check_target(line, a.original, a.glibc)
    files = inputs_of(line)
    before, first = {f: sha(f) for f in files}, sha(product)
    run_lld(zig, line, at("base.elf"), [f"--Map={at('base.map')}"])
    need(sha(at("base.elf")) == first, "the repeated link is not the original")
    plain = Program(at("base.elf"), at("base.map"))
    check_shape(plain.elf.shape(), a.glibc)
    # ld.lld can't order a name it also finds in a shared library, and says so.
    shared = {n: os.path.basename(f) for f in files if ".so" in os.path.basename(f) for n in Elf(f).offers() if n in plain.at}
    plain.shared = shared
    report = {
        "mode": a.mode, "variant": a.variant, "glibc": a.glibc, "order": "off", "relr": "off",
        "lld": subprocess.run([zig, "ld.lld", "--version"], capture_output=True, text=True).stdout.strip(),
        "zig": subprocess.run([zig, "version"], capture_output=True, text=True).stdout.strip(),
        "objects": before, "original": first, "functions": len(plain.here),
        "shared": shared, "tools": {t: sha(os.path.join(HERE, t)) for t in TOOLS},
    }
    run_lld(zig, line, at("base.stripped"), ["--strip-all"])         # as rustc has it done for a release
    same_loaded(at("base.elf"), at("base.stripped"))
    made = ["base.elf", "base.map", "base.stripped"]
    if a.mode == "compare":
        shutil.copyfile(a.list, at("list.txt"))
        keys = read_list(a.list)
        raw, _ = choose(plain, keys)
        with open(at("order.txt"), "w", encoding="utf-8") as f:
            f.write("".join(r + "\n" for r in raw))
        extra = [f"--symbol-ordering-file={at('order.txt')}"]
        run_lld(zig, line, at("ordered.elf"), [*extra, f"--Map={at('ordered.map')}"])
        run_lld(zig, line, at("again"), [*extra, f"--Map={at('again.map')}"])
        need(sha(at("again")) == sha(at("ordered.elf")), "two ordered links of the same objects differ")
        need(sha(at("again.map")) == sha(at("ordered.map")), "the maps of two ordered links differ")
        ordered = Program(at("ordered.elf"), at("ordered.map"), shared)
        same_but_for_the_order(plain, ordered)
        run_lld(zig, line, at("again"))
        need(sha(at("again")) == first, "without the order the original does not come back")
        os.unlink(at("again"))
        os.unlink(at("again.map"))
        run_lld(zig, line, at("ordered.stripped"), [*extra, "--strip-all"])
        same_loaded(at("ordered.elf"), at("ordered.stripped"))
        report |= {"order": "on", "twice_the_same": True, "back_to_original": True, "block": block(ordered, keys)}
        made += ["list.txt", "order.txt", "ordered.elf", "ordered.map", "ordered.stripped"]
    need({f: sha(f) for f in files} == before, "an object changed between the links")
    need(sha(product) == first, "the original changed")
    report["files"] = {name: sha(at(name)) for name in made}
    with open(at("report.json.new"), "w", encoding="utf-8") as f:
        json.dump(report, f, indent=1, sort_keys=True)
    os.replace(at("report.json.new"), at("report.json"))
    if a.mode == "compare":
        check_block(report["block"])


def verify(folder, variant, target, order, list_path=None, profile=None):
    """Raises `Fault` unless the folder holds what `order` ("on" or "off") promises. Gives back the numbers."""
    at = lambda name: os.path.join(folder, name)
    need(os.path.isfile(at("report.json")) and os.path.getsize(at("report.json")), "there is no report")
    with open(at("report.json"), encoding="utf-8") as f:
        report = json.load(f)
    want = {"variant": variant, "glibc": target, "order": order, "relr": "off"}
    for k, v in want.items():
        need(report.get(k) == v, f"the report is for {k} {report.get(k)!r}, not {v!r}")
    names = {"base.elf", "base.map", "base.stripped"} | ({"list.txt", "order.txt", "ordered.elf", "ordered.map", "ordered.stripped"} if order == "on" else set())
    need(set(report["files"]) == names, "the report names other files")
    for name, h in report["files"].items():
        need(os.path.isfile(at(name)) and sha(at(name)) == h, f"{name} is not the file the report is about")
    for tool, h in report["tools"].items():
        need(sha(os.path.join(HERE, tool)) == h, f"the link was made with another {tool}")
    need(report["original"] == report["files"]["base.elf"], "the repeated link is not the original")
    plain = Program(at("base.elf"), at("base.map"), report["shared"])
    check_shape(plain.elf.shape(), target)
    same_loaded(at("base.elf"), at("base.stripped"))
    out = {"functions": len(plain.here), "text": plain.text.size}
    if profile:
        other = Elf(os.path.join(profile, "base.elf"))
        code = lambda e: [(s.name, s.addr, s.size, e.bytes(s)) for s in e.code()]
        need(code(other) == code(plain.elf), "the profile was taken from a program with other code or other addresses")
        out["same_code_as_profile"] = True
    if order == "on":
        need(list_path, "which list?")
        need(sha(list_path) == report["files"]["list.txt"], "the link was made with another list")
        keys = read_list(list_path)
        with open(at("order.txt"), encoding="utf-8") as f:
            need(f.read().splitlines() == choose(plain, keys)[0], "the ordering file is not this list for this program")
        ordered = Program(at("ordered.elf"), at("ordered.map"), report["shared"])
        check_shape(ordered.elf.shape(), target)
        same_but_for_the_order(plain, ordered)
        same_loaded(at("ordered.elf"), at("ordered.stripped"))
        need(report.get("twice_the_same") and report.get("back_to_original"), "the second ordered link or the way back was not made")
        out["block"] = block(ordered, keys)
        check_block(out["block"])
    return out


def main():
    p = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    sub = p.add_subparsers(dest="do", required=True)
    k = sub.add_parser("link")
    k.add_argument("--original", required=True)
    k.add_argument("--out", required=True)
    k.add_argument("--mode", choices=("profile", "compare"), required=True)
    k.add_argument("--list")
    k.add_argument("args", nargs="+")
    v = sub.add_parser("verify")
    v.add_argument("folder")
    v.add_argument("--order", choices=("on", "off"), default="on")
    v.add_argument("--list")
    v.add_argument("--profile", help="the unpacked folder of the profile build")
    for x in (k, v):
        x.add_argument("--variant", choices=("brick",), required=True)
        x.add_argument("--glibc", required=True)
    a = p.parse_args()
    try:
        if a.do == "link":
            link(a)
            return
        out = verify(a.folder, a.variant, a.glibc, a.order, a.list, a.profile)
        b = out.pop("block", None)
        if b:
            out |= {k: b[k] for k in ("entries", "in_block", "code", "start", "end", "text_start")}
            out |= {k: len(b[k]) for k in ("missing", "ambiguous", "alias", "outside")} | {"share": round(b["share"], 4)}
        print(json.dumps(out, sort_keys=True))
    except Fault as e:
        sys.exit(f"start order: {e}")


if __name__ == "__main__":
    main()
