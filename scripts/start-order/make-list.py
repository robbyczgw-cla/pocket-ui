#!/usr/bin/env python3
"""Finds out which functions pocket-ui runs until its first shelf is on screen, with the real program under QEMU.

  make   runs the profile build through every start scene and writes the list (`brick.txt`)
  cold   starts an ordered program with a cold file cache and measures how much of its code the start read

Nothing is written to the inputs. `--work` gets a copy of what runs, the made-up games and one folder per scene. It is a
folder of its own: new, empty, or marked by an earlier run. Only folders with the mark are ever emptied.
"""
import argparse
import concurrent.futures
import ctypes
import glob
import importlib.util
import itertools
import json
import mmap
import os
import pathlib
import random
import shutil
import signal
import struct
import subprocess
import sys
import time
import zlib

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
_spec = importlib.util.spec_from_file_location("start_order_link", os.path.join(HERE, "link.py"))
L = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(L)
Fault, need = L.Fault, L.need

SCREEN = (640, 480)
FIRST = b"first frame after"
MARK = ".start-order-work"              # in every folder made here
GAMES = {
    "gb": ("gb", ["Tetris (World)", "Super Mario Land (World)", "Kirby's Dream Land (USA, Europe)", "Donkey Kong (World)",
                  "Metroid II - Return of Samus (World)", "Wario Land - Super Mario Land 3 (World)"]),
    "gbc": ("gbc", ["Super Mario Bros. Deluxe (USA, Europe)", "Wario Land 3 (World)", "Shantae (USA)", "Dragon Warrior III (USA)"]),
    "gba": ("gba", ["Advance Wars (USA)", "Metroid Fusion (USA)", "Golden Sun (USA, Europe)", "Fire Emblem (USA, Australia)",
                    "Kirby - Nightmare in Dream Land (USA)", "Mario Kart - Super Circuit (USA)"]),
    "nes": ("nes", ["Super Mario Bros. 3 (USA)", "Kirby's Adventure (USA)", "Mega Man 2 (USA)", "Contra (USA)", "DuckTales (USA)"]),
    "snes": ("sfc", ["Super Mario World (USA)", "Super Metroid (Japan, USA)", "Chrono Trigger (USA)", "F-Zero (USA)", "EarthBound (USA)"]),
    "megadrive": ("md", ["Sonic The Hedgehog (USA, Europe)", "Streets of Rage 2 (USA)", "Gunstar Heroes (USA)", "Ristar (USA, Europe)"]),
    "psx": ("chd", ["Crash Bandicoot (USA)", "Final Fantasy VII (USA)", "Gran Turismo (USA)", "Spyro the Dragon (USA)"]),
}
COVER = {"snes": (512, 369), "gb": (512, 512), "gbc": (512, 512), "gba": (512, 512), "psx": (512, 512)}


def read(path):
    """A file's bytes; none while it isn't there yet."""
    try:
        with open(path, "rb") as f:
            return f.read()
    except FileNotFoundError:
        return b""


def colours(picture):
    """How many colours a sample of the picture has: 1 before anything is painted, hundreds for a shelf."""
    return len({picture[i:i + 3] for i in range(0, len(picture), 4 * 37)})


def enough(scene):
    """The colours a finished picture has at least: the page of an empty library in Retro has 42, an unpainted screen 1."""
    return 100 if scene["games"] else 30


# --- folders -------------------------------------------------------------------------------------------------------

def marked(folder):
    return os.path.isfile(os.path.join(folder, MARK)) and not os.path.islink(folder)


def mark(folder):
    os.makedirs(folder, exist_ok=True)
    with open(os.path.join(folder, MARK), "w", encoding="utf-8") as f:
        f.write("made by scripts/start-order/make-list.py, which may delete this folder\n")


def fresh(folder):
    """An empty folder in place of the one an earlier run made; anything else that is there stays, and is a fault."""
    if os.path.lexists(folder):
        need(marked(folder), f"{folder} was not made here (no {MARK} in it), it is left alone")
        shutil.rmtree(folder)
    mark(folder)
    return folder


def work_folder(work, inputs, out=None):
    """The real path of `--work`, marked. A folder that holds an input, is in one, or has somebody else's files is refused."""
    here = pathlib.Path(work).resolve()
    for given in [*inputs, *([out] if out else [])]:
        need(given == out or os.path.exists(given), f"{given} is missing")
        # Where it is written as well as where it leads: a link in the folder would be deleted with it.
        for path in (pathlib.Path(given).resolve(), pathlib.Path(given).parent.resolve() / pathlib.Path(given).name):
            need(not path.is_relative_to(here), f"--work {work} holds {given}")
            need(given == out or not here.is_relative_to(path), f"--work {work} is in {given}")
    if os.path.lexists(here):
        need(here.is_dir(), f"--work {work} is no folder")
        need(marked(here) or not os.listdir(here), f"--work {work} has files in it and no {MARK}, it is left alone")
    mark(here)
    return str(here)


# --- the page cache ------------------------------------------------------------------------------------------------

_libc = ctypes.CDLL(None, use_errno=True)
_libc.mmap.restype = ctypes.c_void_p
_libc.mmap.argtypes = [ctypes.c_void_p, ctypes.c_size_t, ctypes.c_int, ctypes.c_int, ctypes.c_int, ctypes.c_long]
_libc.mincore.argtypes = [ctypes.c_void_p, ctypes.c_size_t, ctypes.c_char_p]
_libc.munmap.argtypes = [ctypes.c_void_p, ctypes.c_size_t]


def resident(path):
    """One byte per page of the file, 1 for the pages in memory. Asking reads none of them."""
    size = os.path.getsize(path)
    fd = os.open(path, os.O_RDONLY)
    try:
        at = _libc.mmap(None, size, mmap.PROT_READ, mmap.MAP_SHARED, fd, 0)
        need(at not in (None, ctypes.c_void_p(-1).value), "mmap failed")
        pages = (size + mmap.PAGESIZE - 1) // mmap.PAGESIZE
        out = ctypes.create_string_buffer(pages)
        failed = _libc.mincore(at, size, out)
        _libc.munmap(at, size)
        need(not failed, "mincore failed")
        return bytes(b & 1 for b in out.raw[:pages])
    finally:
        os.close(fd)


def drop(path):
    fd = os.open(path, os.O_RDONLY)
    try:
        os.fsync(fd)
        os.posix_fadvise(fd, 0, 0, os.POSIX_FADV_DONTNEED)
    finally:
        os.close(fd)


# --- games ---------------------------------------------------------------------------------------------------------

def png(path, w, h, seed):
    """A picture with some detail; decoding it is what counts."""
    r = random.Random(seed)
    tiles = [[bytes(r.randrange(256) for _ in range(3)) for _ in range(w // 16 + 1)] for _ in range(h // 16 + 1)]
    rows = b"".join(b"\0" + b"".join(t * 16 for t in tiles[y // 16])[:w * 3] for y in range(h))
    part = lambda kind, data: struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))
    with open(path, "wb") as f:
        f.write(b"\x89PNG\r\n\x1a\n" + part(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 2, 0, 0, 0)) + part(b"IDAT", zlib.compress(rows, 6)) + part(b"IEND", b""))


def make_games(folder, count, covers):
    """The games card of a scene: `Roms/<system>/` and pocket-ui's data. Gives back (system, path on the device) of each."""
    made = []
    for i in itertools.count():
        for system, (ext, names) in GAMES.items():
            if len(made) >= count:
                break
            name = names[i] if i < len(names) else f"{system.upper()} Game {i:03d} (USA)"
            os.makedirs(f"{folder}/Roms/{system}", exist_ok=True)
            with open(f"{folder}/Roms/{system}/{name}.{ext}", "wb") as f:
                f.write(bytes([i & 255]) * (32768 + i))
            if covers:
                os.makedirs(f"{folder}/storage/.config/pocket-ui/covers/{system}", exist_ok=True)
                png(f"{folder}/storage/.config/pocket-ui/covers/{system}/{name}.png", *COVER.get(system, (420, 600)), f"{system}{i}")
            made.append((system, name, f"/storage/roms/{system}/{name}.{ext}"))
        if len(made) >= count:
            return made


# --- scenes --------------------------------------------------------------------------------------------------------

def scenes():
    """Every start the list stands for: name -> what is set."""
    out = {}
    for look, (games, covers), size, font, light, lang in itertools.product(
            ("cabinet", "shelf"), ((0, False), (46, False), (46, True), (200, False), (200, True)), ("normal", "large"),
            ("barlow", "retro"), ("dark", "light"), ("en", "ja", "ko")):
        name = f"{look}-{games}{'c' if covers else ''}-{size}-{font}-{light}-{lang}"
        out[name] = {"look": look, "games": games, "covers": covers, "size": size, "font": font, "light": light, "lang": lang, "start": "home"}
    for look, covers in itertools.product(("cabinet", "shelf"), (False, True)):
        out[f"{look}-46{'c' if covers else ''}-continue"] = {
            "look": look, "games": 46, "covers": covers, "size": "normal", "font": "barlow", "light": "dark", "lang": "en", "start": "continue"}
    return out


class Rig:
    """What every run shares: read-only copies under `work`."""

    def __init__(self, a):
        said = vars(a)
        inputs = [said[k] for k in ("bin", "rootfs", "payload", "qemu", "fonts", "map", "keep", "folder", "list") if said.get(k)]
        self.work = work_folder(a.work, inputs, said.get("out"))
        self.rootfs, self.qemu = map(os.path.realpath, (a.rootfs, a.qemu))
        self.app = fresh(os.path.join(self.work, "app"))
        os.makedirs(self.app + "/bin")
        shutil.copytree(os.path.join(a.payload, "lib"), self.app + "/lib")
        shutil.copy2(os.path.join(a.payload, "es_systems.cfg"), self.app)
        shutil.copy2(os.path.join(a.payload, "bin/pocket-fb"), self.app + "/bin")
        if a.fonts:
            shutil.copytree(a.fonts, self.app + "/fonts")
        self.bin = shutil.copy2(a.bin, self.app + "/bin/pocket-ui")

    def games(self, scene):
        """A games card for one run: what makes it is copied, so no run sees another one's files."""
        kept = os.path.join(self.work, f"games-{scene['games']}{'c' if scene['covers'] else ''}")
        if not os.path.exists(kept + "/made.json"):
            fresh(kept)
            os.makedirs(kept + "/Roms")
            made = make_games(kept, scene["games"], scene["covers"])
            with open(kept + "/made.json", "w", encoding="utf-8") as f:
                json.dump(made, f)
        return kept

    def run(self, name, scene, trace, cold=False, hold=0.0, limit=30):
        """One start until the shelf stands still. Gives back the folder and what was seen."""
        folder = fresh(os.path.join(self.work, "run", name))
        os.makedirs(folder + "/r/hwroot")
        card = folder + "/card"
        shutil.copytree(self.games(scene), card)
        with open(card + "/made.json", encoding="utf-8") as f:
            made = json.load(f)
        data = card + "/storage/.config/pocket-ui"
        for d in (data, card + "/storage/.config/emulationstation", card + "/storage/home", card + "/storage/roms"):
            os.makedirs(d, exist_ok=True)
        shutil.copy2(self.app + "/es_systems.cfg", card + "/storage/.config/emulationstation/es_systems.cfg")
        with open(data + "/settings.json", "w", encoding="utf-8") as f:
            json.dump({"onboarded": True, "theme": scene["look"], "text_size": scene["size"], "font": scene["font"],
                       "appearance": scene["light"], "language": scene["lang"], "on_start": scene["start"], "seen_version": "99.0.0"}, f)
        if made:            # the game played last, for Continue
            with open(data + "/recents.json", "w", encoding="utf-8") as f:
                json.dump([{"system": s, "name": n, "path": p, "last_played": 1798000000 - i * 90000, "play_secs": 3600}
                           for i, (s, n, p) in enumerate(made[:6])], f)
            with open(data + "/last-game.json", "w", encoding="utf-8") as f:
                json.dump({"path": made[0][2], "ended": "ok"}, f)
        x, st, app = "/run/pu", "/storage", "/tmp/app"
        env = {
            "HOME": st + "/home", "BRICK_STATE": st + "/.config/pocket-ui", "BRICK_RUN": x, "POCKETUI_DATA": st + "/.config/pocket-ui",
            "POCKETUI_ES_SYSTEMS": st + "/.config/emulationstation/es_systems.cfg", "POCKETUI_HOST": "paperplane",
            "POCKETUI_DEVICE": "rg35xx-plus", "POCKETUI_HW_ROOT": x + "/hwroot", "XDG_RUNTIME_DIR": x, "WAYLAND_DISPLAY": x + "/wayland-0",
            "SWAYSOCK": x + "/sway.sock", "LD_LIBRARY_PATH": app + "/lib:/usr/lib/aarch64-linux-gnu", "PATH": "/nowhere", "MALLOC_ARENA_MAX": "1",
            "POCKETUI_POWER_KEY": "1", "POCKETUI_H700_SUSPEND_MODE": "inherit", "POCKETUI_BACKLIGHT": x + "/bl", "POCKETUI_BATTERY": x + "/bat",
            "BRICK_AMIXER": "/nowhere/amixer", "BRICK_HW": "/nowhere/brick-hw", "BRICK_FB": app + "/bin/pocket-fb",
            "MESA_SHADER_CACHE_DISABLE": "true", "TMPDIR": "/tmp", "POCKETUI_FRAME_FILE": x + "/drawn", "TZ": "UTC",
            "POCKETUI_FONTS_DIR": app + "/fonts",
        }
        w, h = SCREEN
        with open(folder + "/r/fb.raw", "wb") as f:
            f.write(bytes(w * h * 4))
        q = "/tmp/qemu"
        cmd = ["bwrap", "--unshare-all", "--die-with-parent", "--clearenv"]
        for k, v in env.items():
            cmd += ["--setenv", k, v]
        for d in ("usr", "lib", "etc", "bin", "sbin"):
            cmd += ["--ro-bind", f"{self.rootfs}/{d}", "/" + d]
        cmd += ["--dev", "/dev", "--proc", "/proc", "--dir", st, "--tmpfs", "/run", "--dir", x, "--bind", folder + "/r", x, "--tmpfs", "/tmp",
                "--ro-bind", self.app, app, "--ro-bind", self.qemu, q, "--bind", card + "/storage", st, "--bind", card + "/Roms", st + "/roms",
                "--ro-bind", shutil.which("busybox") or "/usr/bin/busybox", "/tmp/busybox"]
        log = f"-d in_asm,page -D {x}/asm.log" if trace else ""
        script = f"""cd /; {q} {app}/bin/pocket-fb --wayland {x}/wayland-0 --ipc {x}/sway.sock --fb {x}/fb.raw --mode {w}x{h}x32 --no-vsync --no-save-fb --sockets-first >{x}/fb.log 2>&1 &
n=0; while [ $n -lt 400 ]; do [ -S {x}/wayland-0 ] && [ -S {x}/sway.sock ] && break; /tmp/busybox sleep 0.02; n=$((n+1)); done
exec {q} {log} {app}/bin/pocket-ui >{x}/ui.log 2>&1"""
        if cold:
            for p in [self.bin] + [os.path.join(r, f) for r, _, fs in os.walk(card) for f in fs]:
                drop(p)
            time.sleep(0.2)
            need(not any(resident(self.bin)), "the program is still in the file cache, the start would not be cold")
        with open(folder + "/bwrap.log", "wb") as out:
            p = subprocess.Popen([*cmd, "--", "/tmp/busybox", "sh", "-c", script], stdout=out, stderr=subprocess.STDOUT, start_new_session=True)
        seen = {"first": None, "pages": None, "traced": None, "shown": None, "pages_shown": None, "settled": False}
        began, since, last, shown = time.time(), time.time(), None, False
        try:
            while time.time() - began < limit and p.poll() is None:
                time.sleep(0.004 if seen["first"] is None else 0.03)
                if seen["first"] is None:
                    if FIRST in read(folder + "/r/ui.log"):
                        seen["first"] = time.time() - began
                        seen["pages"] = resident(self.bin)
                        seen["traced"] = os.path.getsize(folder + "/r/asm.log") if trace else None
                    continue
                picture = read(folder + "/r/fb.raw")[:w * h * 4]
                now = zlib.crc32(picture)
                if now != last:
                    last, since, shown = now, time.time(), colours(picture) >= enough(scene)
                    if shown and seen["shown"] is None:
                        seen["shown"], seen["pages_shown"] = time.time() - began, resident(self.bin)
                elif shown and time.time() - since >= hold:
                    seen["settled"] = True
                    break
        finally:
            self.stop(p)
        seen["took"] = time.time() - began
        seen["colours"] = colours(read(folder + "/r/fb.raw")[:w * h * 4])
        return folder, seen

    @staticmethod
    def stop(p):
        """Ends the sandbox this started; everything in it goes with its first process."""
        if p.poll() is None:
            p.send_signal(signal.SIGKILL)
        p.wait()


class Trace:
    """Which bytes of the program a trace ran. Every block is compared with the program's own bytes."""

    def __init__(self, elf):
        self.elf = elf
        self.code = [(s, elf.bytes(s)) for s in elf.code()]
        need(self.code, "the program has no code sections")
        self.start = min(p.addr for p in elf.segments if p.type == 1 and p.flags & 1)

    def read(self, path, until=None):
        """{section name: one byte per byte of it, 1 where it ran}"""
        ran = {s.name: bytearray(s.size) for s, _ in self.code}
        base, at, blocks, done = None, None, 0, 0
        with open(path, "rb") as f:
            for line in f:
                done += len(line)
                if until is not None and done > until:
                    break
                if line.startswith(b"0x"):
                    at = int(line.split(b":")[0], 16)
                elif line.startswith(b"OBJD-T:"):
                    code = bytes.fromhex(line[7:].strip().decode())
                    need(base is not None and at is not None, "the trace does not say where the program is")
                    here = at - base
                    at += len(code)
                    for s, own in self.code:
                        if s.addr <= here < s.addr + s.size:
                            i = here - s.addr
                            need(own[i:i + len(code)] == code, f"the trace ran other bytes at {here:#x} than the program has")
                            ran[s.name][i:i + len(code)] = b"\1" * len(code)
                            blocks += 1
                            break
                elif base is None and line.startswith(b"start_code"):
                    base = int(line.split()[1], 16) - self.start
        need(blocks > 1000, f"the trace is empty or not of this program ({blocks} blocks)")
        return ran


def code_pages(elf, pages):
    """How many of the pages in memory belong to the program's executable segments; each page of the file counts once."""
    size, wanted = mmap.PAGESIZE, set()
    for p in elf.segments:
        if p.type == 1 and p.flags & 1:
            wanted.update(range(p.off // size, (p.off + p.filesz + size - 1) // size))
    return sum(pages[n] for n in wanted if n < len(pages))


def check_start(name, scene, folder, seen):
    """The run got to the shelf it was for: not a page over it, not an empty screen."""
    log = read(folder + "/r/ui.log").decode("utf-8", "replace")
    need(seen["first"] is not None and seen["settled"], f"{name}: no finished picture, {seen}")
    need(seen["colours"] >= enough(scene), f"{name}: the screen shows {seen['colours']} colours, no shelf")
    need("\nnew in " not in log, f"{name}: the page about new features was in front")
    if scene["games"]:
        need(f" systems, {scene['games']} games" in log, f"{name}: the library does not have {scene['games']} games")
    if scene["start"] == "continue":
        need("on start: continuing /storage/roms/" in log, f"{name}: the start did not continue a game")


# --- the list ------------------------------------------------------------------------------------------------------

_rig = _program = _trace = None


def _begin(rig, binary, map_path):
    global _rig, _program, _trace
    _rig, _program = rig, L.Program(binary, map_path)
    _trace = Trace(_program.elf)


def _scene(item):
    """The numbers of the input sections a scene ran, and what ran outside of `.text`."""
    name, scene = item
    folder, seen = _rig.run(name, scene, trace=True, hold=0.25)
    check_start(name, scene, folder, seen)
    ran = _trace.read(folder + "/r/asm.log")
    text, base = ran[".text"], _program.text.addr
    hot = [n for n, i in enumerate(_program.inputs) if text.find(1, i.addr - base, i.addr - base + i.size) >= 0]
    inside = sum(text[i.addr - base:i.addr - base + i.size].count(1) for i in (_program.inputs[n] for n in hot))
    need(inside == text.count(1), f"{name}: code ran that the map does not know")
    shutil.copy2(folder + "/r/fb.raw", os.path.join(_rig.work, "pictures", name + ".raw"))
    shutil.rmtree(folder)
    return name, hot, {k: v.count(1) for k, v in ran.items()}


def make(a):
    rig, todo = Rig(a), scenes()
    fresh(rig.work + "/pictures")
    for scene in todo.values():
        rig.games(scene)
    per_scene, hot = {}, set()
    with concurrent.futures.ProcessPoolExecutor(a.jobs, initializer=_begin, initargs=(rig, a.bin, a.map)) as pool:
        for name, ran, counts in pool.map(_scene, todo.items()):
            per_scene[name] = {"functions": len(ran), "new": len(set(ran) - hot), "ran": counts}
            hot |= set(ran)
    program = L.Program(a.bin, a.map)
    keys, nameless = set(), []
    for n in sorted(hot):
        key = program.key_of(n)
        keys.add(key) if key else nameless.append(f"{program.inputs[n].file}:({program.inputs[n].section})")
    kept = [k for k in (L.read_list(a.keep) if a.keep else ()) if len(program.find(k)[0]) == 1]
    lines = sorted(keys | set(kept))
    with open(a.out + ".new", "w", encoding="utf-8") as f:
        f.write("".join(k + "\n" for k in lines))
    os.replace(a.out + ".new", a.out)
    result = {"variant": a.variant, "program": L.sha(a.bin), "scenes": per_scene, "functions": len(lines), "nameless": nameless,
              "bytes": sum(program.inputs[n].size for n in hot), "kept": len(kept)}
    with open(rig.work + "/scenes.json", "w", encoding="utf-8") as f:
        json.dump(result, f, indent=1)
    print(json.dumps({"scenes": len(per_scene), "functions": len(lines), "nameless": len(nameless), "MiB": round(result["bytes"] / 2**20, 2),
                      "new_in_the_last_40": sum(s["new"] for s in list(per_scene.values())[-40:])}))


# --- the cold start ------------------------------------------------------------------------------------------------

def cold_faults(look, mib, inside):
    """What is wrong with a cold start that had `mib` MiB of code in memory and ran `inside` (0 to 1) of it in the block."""
    out = []
    if not 0 < mib <= 4:
        out.append(f"{look}: {mib:.2f} MiB of code were read, 4 are allowed")
    if inside < 0.9:
        out.append(f"{look}: only {inside:.1%} of what ran is in the block")
    return out


def cold(a):
    """The start with 46 games, once from a cold cache and once traced."""
    which = "ordered" if a.order == "on" else "base"
    at = lambda end: os.path.join(a.folder, which + end)
    with open(os.path.join(a.folder, "report.json"), encoding="utf-8") as f:
        shared = json.load(f).get("shared")
    program, keys = L.Program(at(".elf"), at(".map"), shared), L.read_list(a.list)
    L.same_loaded(at(".elf"), at(".stripped"))
    b, faults, out = L.block(program, keys), [], {}
    for look in ("cabinet", "shelf"):
        name = f"{look}-46-normal-barlow-dark-en"
        scene = scenes()[name]
        a.bin = at(".stripped")
        rig = Rig(a)
        folder, seen = rig.run("cold-" + name, scene, trace=False, cold=True, hold=0.25)
        check_start(name, scene, folder, seen)
        first, shown = (code_pages(program.elf, seen[k]) * mmap.PAGESIZE / 2**20 for k in ("pages", "pages_shown"))
        a.bin = at(".elf")
        rig = Rig(a)
        folder, seen = rig.run("trace-" + name, scene, trace=True, hold=0.25)
        check_start(name, scene, folder, seen)
        ran = Trace(program.elf).read(folder + "/r/asm.log")
        total = sum(v.count(1) for v in ran.values())
        inside = ran[".text"].count(1, b["start"] - program.text.addr, b["end"] - program.text.addr)
        out[look] = {"code_MiB_first_frame": round(first, 2), "code_MiB_picture": round(shown, 2),
                     "ran_KiB": total // 1024, "ran_in_block": round(inside / total, 4)}
        faults += cold_faults(look, max(first, shown), inside / total)
    print(json.dumps(out | {"order": a.order, "block_MiB": round((b["end"] - b["start"]) / 2**20, 2)}))
    need(not faults, "; ".join(faults))


def main():
    p = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    sub = p.add_subparsers(dest="do", required=True)
    m = sub.add_parser("make", help="write the list from a profile build")
    m.add_argument("--bin", required=True, help="the profile build with its symbols (base.elf)")
    m.add_argument("--map", required=True, help="the map of the same link (base.map)")
    m.add_argument("--out", required=True)
    m.add_argument("--keep", help="a list whose functions stay, for what QEMU can't show")
    m.add_argument("--jobs", type=int, default=4)
    c = sub.add_parser("cold", help="measure a cold start of a compare build")
    c.add_argument("--folder", required=True, help="the unpacked result of the compare build")
    c.add_argument("--list", required=True)
    c.add_argument("--order", choices=("on", "off"), default="on")
    for x in (m, c):
        x.add_argument("--rootfs", required=True)
        x.add_argument("--payload", required=True, help="pocket-fb, its libraries and es_systems.cfg")
        x.add_argument("--fonts", required=True, help="the shipped fonts")
        x.add_argument("--qemu", required=True, help="a static qemu-aarch64")
        x.add_argument("--work", required=True, help="a folder of its own: new, empty, or from an earlier run")
        x.add_argument("--variant", choices=("brick",), required=True)
    a = p.parse_args()
    if a.do == "cold":
        a.bin = a.folder
    try:
        make(a) if a.do == "make" else cold(a)
    except Fault as e:
        sys.exit(f"start order: {e}")


if __name__ == "__main__":
    main()
