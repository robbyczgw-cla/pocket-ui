"""Stable names for the functions of one linked program.

A Rust symbol (v0 mangling) carries one hash per crate. The hash of pocket-ui's own crates changes with the version and
the build folder, so a list of raw symbols would stop matching after the next release. `Names` turns every symbol of a
link into a key that survives that, without two functions ever getting the same key:

* A crate that occurs with one hash loses it.
* `pocket_ui` is the name of the library and of the program. The hash that `pocket_ui::main` or `std::rt::lang_start`
  names is the program's (`pocket_ui@bin`), the other one is the library's (`pocket_ui@lib`).
* Any other crate with several hashes keeps them.
* Back references count bytes of the raw symbol. They are replaced by what they point at.
* Everything else (C names, the older Rust mangling, suffixes such as `.llvm.123`) stays as it is.
"""
import hashlib

OWN = "pocket_ui"
LONGEST = 1200          # a longer key is cut and carries the hash of the whole one
EXPANDED = 1 << 20      # a symbol whose references expand beyond this stays raw
BASIC = set("abcdefhijlmnopstuvxyz")


class Bad(ValueError):
    """Not a v0 symbol this reader knows."""


class _Reader:
    """Reads one v0 symbol. `crate(name, hash)` gives the text of a crate root."""

    def __init__(self, sym, crate):
        self.s, self.i, self.crate, self.depth, self.at = sym, 2, crate, 0, {}

    def peek(self):
        return self.s[self.i:self.i + 1]

    def take(self, want=None):
        c = self.peek()
        if not c or (want is not None and c != want):
            raise Bad(f"{want or 'a character'} expected at {self.i}")
        self.i += 1
        return c

    def base62(self):
        start = self.i
        while self.peek() != "_":
            if not (self.peek().isascii() and self.peek().isalnum()):
                raise Bad(f"bad number at {self.i}")
            self.i += 1
        self.i += 1
        digits = self.s[start:self.i - 1]
        if not digits:
            return 0
        n = 0
        for c in digits:
            n = n * 62 + "0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ".index(c)
        return n + 1

    def optional(self, tag):
        """`tag` and a number, as written, or nothing."""
        if self.peek() != tag:
            return ""
        start = self.i
        self.i += 1
        self.base62()
        return self.s[start:self.i]

    def plain_ident(self):
        """(as written, the name)"""
        start = self.i
        if self.peek() == "u":
            self.i += 1
        first = self.i
        while self.peek().isascii() and self.peek().isdigit():
            self.i += 1
            if self.s[first] == "0":
                break
        if first == self.i:
            raise Bad(f"length expected at {first}")
        n = int(self.s[first:self.i])
        if self.peek() == "_":
            self.i += 1
        if self.i + n > len(self.s):
            raise Bad("name longer than the symbol")
        name = self.s[self.i:self.i + n]
        self.i += n
        return self.s[start:self.i], name

    def ident(self):
        return self.optional("s") + self.plain_ident()[0]

    def nested(self, read):
        """`read`, remembered by its place for the references to it."""
        self.depth += 1
        if self.depth > 200:
            raise Bad("too deep")
        start = self.i
        out = read()
        if len(out) > EXPANDED:
            raise Bad("too long")
        self.at[start] = out
        self.depth -= 1
        return out

    def reference(self, read):
        """The text of what a `B` points at."""
        here = self.i
        self.take("B")
        to = self.base62() + 2
        if to >= here:
            raise Bad("a reference forwards")
        if to not in self.at:
            back, self.i = self.i, to
            self.at[to] = self.reference(read) if self.peek() == "B" else self.nested(read)     # one can lead to another
            self.i = back
        return self.at[to]

    def path(self):
        return self.reference(self._path) if self.peek() == "B" else self.nested(self._path)

    def _path(self):
        c = self.take()
        if c == "C":
            mark = self.optional("s")
            return "C(" + self.crate(self.plain_ident()[1], mark) + ")"
        if c == "N":
            space = self.take()
            if not (space.isascii() and space.isalpha()):
                raise Bad(f"bad namespace at {self.i - 1}")
            return "N" + space + self.path() + self.ident()
        if c == "M":
            return "M" + self.optional("s") + self.path() + self.type()
        if c == "X":
            return "X" + self.optional("s") + self.path() + self.type() + self.path()
        if c == "Y":
            return "Y" + self.type() + self.path()
        if c == "I":
            out = "I" + self.path()
            while self.peek() != "E":
                out += self.generic()
            return out + self.take("E")
        raise Bad(f"path {c!r} at {self.i - 1}")

    def generic(self):
        if self.peek() == "L":
            return self.optional("L")
        if self.peek() == "K":
            return self.take() + self.const()
        return self.type()

    def type(self):
        c = self.peek()
        if c and c in BASIC:
            return self.take()
        return self.reference(self._type) if c == "B" else self.nested(self._type)

    def _type(self):
        c = self.peek()
        if c and c in BASIC:
            return self.take()
        if c in ("C", "M", "X", "Y", "N", "I"):
            return self._path()
        self.take()
        if c == "A":
            return "A" + self.type() + self.const()
        if c in ("S", "P", "O"):
            return c + self.type()
        if c in ("R", "Q"):
            return c + self.optional("L") + self.type()
        if c == "T":
            out = "T"
            while self.peek() != "E":
                out += self.type()
            return out + self.take("E")
        if c == "F":
            out = "F" + self.optional("G")
            if self.peek() == "U":
                out += self.take()
            if self.peek() == "K":
                out += self.take()
                out += self.take() if self.peek() == "C" else self.plain_ident()[0]
            while self.peek() != "E":
                out += self.type()
            return out + self.take("E") + self.type()
        if c == "D":
            out = "D" + self.optional("G")
            while self.peek() != "E":
                out += self.path()
                while self.peek() == "p":
                    out += self.take() + self.plain_ident()[0]
                    out += self.take() + self.const() if self.peek() == "K" else self.type()
            out += self.take("E")
            if self.peek() != "L":
                raise Bad(f"lifetime expected at {self.i}")
            return out + self.optional("L")
        if c == "W":
            return "W" + self.type() + self.pattern()
        raise Bad(f"type {c!r} at {self.i - 1}")

    def pattern(self):
        c = self.take()
        if c == "R":
            return "R" + self.const() + self.const()
        if c == "N":
            return "N"
        if c == "O":
            out = "O"
            while self.peek() != "E":
                out += self.pattern()
            return out + self.take("E")
        raise Bad(f"pattern {c!r} at {self.i - 1}")

    def const(self):
        return self.reference(self._const) if self.peek() == "B" else self.nested(self._const)

    def _const(self):
        c = self.take()
        if c == "p":
            return "p"
        if c in ("R", "Q"):
            return c + self.const()
        if c in ("A", "T"):
            out = c
            while self.peek() != "E":
                out += self.const()
            return out + self.take("E")
        if c == "V":
            out = "V" + self.path()
            kind = self.take()
            if kind == "U":
                return out + kind
            if kind == "T":
                out += kind
                while self.peek() != "E":
                    out += self.const()
                return out + self.take("E")
            if kind == "S":
                out += kind
                while self.peek() != "E":
                    out += self.ident() + self.const()
                return out + self.take("E")
            raise Bad(f"constant {kind!r} at {self.i - 1}")
        if c in BASIC:
            start = self.i
            if self.peek() == "n":
                self.i += 1
            while self.peek() and self.peek() in "0123456789abcdef":
                self.i += 1
            self.take("_")
            return c + self.s[start:self.i]
        raise Bad(f"constant {c!r} at {self.i - 1}")

    def symbol(self):
        if self.peek().isdigit():
            raise Bad("a newer encoding")
        out = self.path()
        if self.peek() and self.peek() not in ".$":
            out += self.path()          # the crate that instantiated it
        rest = self.s[self.i:]
        if rest and rest[0] not in ".$":
            raise Bad(f"left over at {self.i}")
        return "_R" + out + rest


def is_v0(sym):
    return sym.startswith("_R") and sym[2:3].isalpha()


def crates(sym):
    """The crate roots (name, hash) a symbol names; empty for anything that is not a v0 symbol."""
    found = set()
    if is_v0(sym):
        try:
            _Reader(sym, lambda name, mark: found.add((name, mark)) or name).symbol()
        except (Bad, RecursionError):
            return set()
    return found


def _names_the_program(sym):
    """The hash of `pocket_ui` in `pocket_ui::main` or in the program's own copy of `std::rt::lang_start`, else None."""
    if f"{len(OWN)}{OWN}" not in sym or ("4main" not in sym and "10lang_start" not in sym):
        return None
    try:
        text = _Reader(sym, lambda name, mark: f"{name}#{mark}").symbol()
    except (Bad, RecursionError):
        return None
    root = f"C({OWN}#"
    if text.startswith("_RNv" + root) and text[text.index(")") + 1:].split(".")[0] == "4main":
        return text[len("_RNv" + root):text.index(")")]
    if "2rt10lang_start" in text and root in text:
        return text[text.rindex(root) + len(root):].split(")")[0]
    return None


class Names:
    """The keys of one link; `symbols` are all its symbols, since what is unique depends on all of them."""

    def __init__(self, symbols):
        self.marks, program = {}, set()
        for s in symbols:
            for name, mark in crates(s):
                self.marks.setdefault(name, set()).add(mark)
            p = _names_the_program(s)
            if p is not None:
                program.add(p)
        self.program = None
        own = self.marks.get(OWN, set())
        if len(own) > 2:
            raise ValueError(f"{OWN} occurs with {len(own)} hashes, expected the library and the program")
        if len(own) == 2:
            if len(program) != 1:
                raise ValueError(f"can't tell {OWN}'s program from its library: {len(program)} candidates")
            self.program = program.pop()

    def _crate(self, name, mark):
        if len(self.marks.get(name, ())) == 1:
            return name
        if name == OWN and self.program is not None:
            return f"{name}@{'bin' if mark == self.program else 'lib'}"
        return f"{name}#{mark}"

    def key(self, sym):
        if not is_v0(sym):
            return sym
        try:
            text = _Reader(sym, self._crate).symbol()
        except (Bad, RecursionError):
            return sym
        if len(text) > LONGEST:
            text = f"{text[:LONGEST]}~{hashlib.sha256(text.encode()).hexdigest()}"
        return text
