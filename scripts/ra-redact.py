#!/usr/bin/env python3
"""Blank the RetroAchievements sign-in (token, password) in device files copied to this machine.

Since feat/ra-standalone-091 pocket-ui hands its RetroAchievements token to ROCKNIX's emulators (src/achievements/
rocknix.rs), so a copy of a device's configs can hold it: system.cfg, retroarch.cfg, the emulators' inis, the token
files, pocket-ui's retroachievements.json. Whatever a tool brings to a development machine (results, logs, backups) goes through this
first. It never prints a value, only which files it changed.

    ra-redact.py PATH...        files or folders (recursively), changed in place; exit 0
    ra-redact.py --check PATH...  exit 1 when a sign-in is still there (names the files), nothing changed
    ra-redact.py --tar          a tar stream on stdin to stdout with every member blanked (ssh 'tar -cf - ...' | ... | tar -x)
    ra-redact.py selftest

Copies that stay on the device to be put back (rocknix-compare-device.sh's /storage/.cmpbak, device-check.sh's
backup.tar, latency.py's saved system.cfg) are NOT blanked: a restore from them must give the player's sign-in back.

What counts (keys compared without case):
- `key=value` / `key = value` / `key = "value"` lines whose key is a RetroAchievements token or password:
  `global.retroachievements.token`, `*.retroachievements.password` (system.cfg), `cheevos_token`, `cheevos_password`
  (retroarch.cfg), `ApiToken` (Dolphin), `RA_Token`, `RA_Password` (melonDS), `AchievementsToken` (PPSSPP), and `Token`
  / `Password` inside an `[Achievements]` or `[Cheevos]` section (ARMSX2, AetherSX2, DuckStation, Flycast);
- the whole content of `ppsspp_retroachievements.dat` and SkyEmu's `ra_token.txt`;
- `"token"` / `"password"` in pocket-ui's `retroachievements.json`.
"""
import io
import os
import re
import sys
import tarfile

KEYS = re.compile(r"^(?:[\w\[\]\".-]*\.)?retroachievements\.(?:token|password)$|^(?:cheevos_token|cheevos_password|apitoken|ra_token|ra_password|achievementstoken)$", re.I)
SECTION_KEYS = {"token", "password"}
SECTIONS = {"achievements", "cheevos"}
WHOLE = {"ppsspp_retroachievements.dat", "ra_token.txt"}
JSON_NAMES = {"retroachievements.json"}
LINE = re.compile(r"^(\s*)([^=\s#;][^=]*?)(\s*=\s*)(.*?)(\r?)$")
JSON_SECRET = re.compile(r'("(?:token|password)"\s*:\s*)"(?:[^"\\]|\\.)*"', re.I)


def blank_text(name, text):
    """`text` of a file called `name` with the sign-in blanked; None when there was none."""
    base = os.path.basename(name)
    if base in WHOLE:
        return "" if text.strip() else None
    if base in JSON_NAMES:
        out = JSON_SECRET.sub(lambda m: m.group(1) + '""', text)
        return out if out != text else None
    section, changed, lines = "", False, []
    for line in text.split("\n"):
        s = line.strip()
        if s.startswith("[") and s.endswith("]"):
            section = s[1:-1].strip().lower()
        m = LINE.match(line)
        if m:
            key, value = m.group(2).strip(), m.group(4).strip()
            secret = KEYS.match(key) or (section in SECTIONS and key.lower() in SECTION_KEYS)
            # melonDS's script writes "null" for no token: nothing to blank.
            if secret and value.strip('"\'').lower() not in ("", "null"):
                quote = '""' if value.startswith('"') else ""
                line = f"{m.group(1)}{m.group(2)}{m.group(3)}{quote}{m.group(5)}"
                changed = True
        lines.append(line)
    return "\n".join(lines) if changed else None


def blank_bytes(name, data):
    try:
        text = data.decode("utf-8")
    except UnicodeDecodeError:
        return None
    out = blank_text(name, text)
    return None if out is None else out.encode("utf-8")


def files(paths):
    for p in paths:
        if os.path.isdir(p) and not os.path.islink(p):
            for root, _, names in os.walk(p):
                for n in names:
                    f = os.path.join(root, n)
                    if os.path.isfile(f) and not os.path.islink(f):
                        yield f
        elif os.path.isfile(p) and not os.path.islink(p):
            yield p


def redact_paths(paths, check):
    found = []
    for f in files(paths):
        try:
            if os.path.getsize(f) > 8 << 20:
                continue
            with open(f, "rb") as fh:
                data = fh.read()
        except OSError:
            continue
        out = blank_bytes(f, data)
        if out is None:
            continue
        found.append(f)
        if not check:
            st = os.stat(f)
            tmp = f + ".ra-redact"
            with open(tmp, "wb") as fh:
                fh.write(out)
            os.chmod(tmp, st.st_mode & 0o7777)
            os.replace(tmp, f)
            print(f"ra-redact: blanked the RetroAchievements sign-in in {f}", file=sys.stderr)
    if check and found:
        for f in found:
            print(f"ra-redact: RetroAchievements sign-in in {f}", file=sys.stderr)
        return 1
    return 0


def redact_tar(src, dst):
    with tarfile.open(fileobj=src, mode="r|*") as tin, tarfile.open(fileobj=dst, mode="w|") as tout:
        for m in tin:
            data = tin.extractfile(m).read() if m.isfile() else None
            if data is not None and len(data) <= 8 << 20:
                out = blank_bytes(m.name, data)
                if out is not None:
                    data = out
                    m.size = len(data)
                    print(f"ra-redact: blanked the RetroAchievements sign-in in {m.name}", file=sys.stderr)
            tout.addfile(m, io.BytesIO(data) if data is not None else None)
    return 0


def selftest():
    import tempfile
    tok = "SeLfTeStToKeN0123456789"
    cases = {
        "system.cfg": (f"wifi.key=keep\nglobal.retroachievements=1\nglobal.retroachievements.username=Player\nglobal.retroachievements.token={tok}\nglobal.retroachievements.password=pw{tok}\nn64.retroachievements.password=x{tok}\n",
                       "wifi.key=keep\nglobal.retroachievements=1\nglobal.retroachievements.username=Player\nglobal.retroachievements.token=\nglobal.retroachievements.password=\nn64.retroachievements.password=\n"),
        "retroarch.cfg": (f'video_driver = "gl"\ncheevos_username = "Player"\ncheevos_token = "{tok}"\ncheevos_password = "pw"\n',
                          'video_driver = "gl"\ncheevos_username = "Player"\ncheevos_token = ""\ncheevos_password = ""\n'),
        "RetroAchievements.ini": (f"[Achievements]\nEnabled = True\nUsername = Player\nApiToken = {tok}\n",
                                  "[Achievements]\nEnabled = True\nUsername = Player\nApiToken = \n"),
        "secrets.ini": (f"[Achievements]\nToken = {tok}\nToken = {tok}\nToken =\n", "[Achievements]\nToken = \nToken = \nToken =\n"),
        "settings.ini": (f"[Main]\nToken = keep-not-ra\n\n[Cheevos]\nEnabled = true\nToken = {tok}\r\n", "[Main]\nToken = keep-not-ra\n\n[Cheevos]\nEnabled = true\nToken = \r\n"),
        "melonDS.ini": (f"RA_Username=Player\nRA_Token={tok}\nRA_Password=pw\n", "RA_Username=Player\nRA_Token=\nRA_Password=\n"),
        "ppsspp_retroachievements.dat": (f"{tok}\n", ""),
        "ra_token.txt": (f"{tok}\n", ""),
        "retroachievements.json": (f'{{\n  "username": "Player",\n  "token": "{tok}"\n}}', '{\n  "username": "Player",\n  "token": ""\n}'),
        "ppsspp.ini": ("[Achievements]\nAchievementsEnable = True\nAchievementsUserName = Player\n", None),
        "melonDS-template.ini": ("RA_Token=null\nRA_Password=null\n", None),
        "screenscraper.json": (f'{{"password": "{tok}"}}', None),
    }
    bad = []
    for name, (before, after) in cases.items():
        got = blank_text(name, before)
        if got != after:
            bad.append(f"{name}: got {got!r}")
    with tempfile.TemporaryDirectory() as d:
        sub = os.path.join(d, "storage", ".config")
        os.makedirs(sub)
        for name, (before, _) in cases.items():
            with open(os.path.join(sub, name), "w") as fh:
                fh.write(before)
        buf = io.BytesIO()
        with tarfile.open(fileobj=buf, mode="w") as t:
            t.add(d, arcname="dev")
        if redact_paths([d], check=True) != 1:
            bad.append("--check didn't see the sign-in")
        out = io.BytesIO()
        redact_tar(io.BytesIO(buf.getvalue()), out)
        with tarfile.open(fileobj=io.BytesIO(out.getvalue())) as t:
            for m in t:
                if m.isfile() and tok in t.extractfile(m).read().decode() and not m.name.endswith("screenscraper.json"):
                    bad.append(f"--tar left the token in {m.name}")
        sys.stderr = io.StringIO()
        try:
            redact_paths([d], check=False)
            if redact_paths([os.path.join(sub, n) for n in cases if n != "screenscraper.json"], check=True) != 0:
                bad.append("in place: a sign-in is left")
        finally:
            sys.stderr = sys.__stderr__
        with open(os.path.join(sub, "screenscraper.json")) as fh:
            if tok not in fh.read():
                bad.append("a file that isn't RetroAchievements' was changed")
    if bad:
        print("ra-redact selftest FAILED:\n  " + "\n  ".join(bad), file=sys.stderr)
        return 1
    print("ra-redact selftest ok")
    return 0


def main(argv):
    if argv[:1] == ["selftest"]:
        return selftest()
    if argv[:1] == ["--tar"]:
        return redact_tar(sys.stdin.buffer, sys.stdout.buffer)
    check = argv[:1] == ["--check"]
    paths = argv[1:] if check else argv
    if not paths:
        print(__doc__, file=sys.stderr)
        return 2
    return redact_paths(paths, check)


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
