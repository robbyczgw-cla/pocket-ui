"""Render launch keyframes with the app's offline snapshot driver.

Run from the project root with the executable and a fresh output directory.
"""
import json
import os
import re
from pathlib import Path
import subprocess
import sys
import tempfile
import time

SYSTEMS = dict(pair.split('.') for pair in """
gb.gb gbc.gbc gba.gba gba-sp.gba nds.nds 3ds.3ds nes.nes famicom.nes snes.sfc snes-us.sfc
n64.z64 gamecube.rvz wii.wbfs wiiu.wua psx.chd ps2.iso ps3.iso psp.iso megadrive.md mastersystem.sms
gamegear.gg saturn.chd dreamcast.chd pcengine.pce xbox.iso neogeo.zip arcade.zip atari2600.a26 amiga.adf ngpc.ngc
wonderswan.ws psvita.vpk msx.rom
""".split())


def render(binary, out, root, check):
    out.mkdir()
    data = root / "data"
    data.mkdir()
    offline = root / "curl"
    offline.write_text("#!/bin/sh\nexit 7\n")
    offline.chmod(0o755)
    cfg = root / "es_systems.cfg"
    env = dict(os.environ, PATH=f"{root}:{os.environ['PATH']}", WAYLAND_DISPLAY=str(root / "wl"),
               POCKETUI_MOCK="1", POCKETUI_MOCK_NOW="1797004800", POCKETUI_LANG="en",
               POCKETUI_RETRO="cocoa", POCKETUI_ROOM_TIME="20:30", POCKETUI_SHARES="1",
               POCKETUI_DATA=str(data), POCKETUI_ES_SYSTEMS=str(cfg))
    systems = SYSTEMS.copy()
    if check:
        systems.update(atarilynx="lnx", pokemini="min")
    for model, ext in systems.items():
        system = {"gba-sp": "gba", "snes-us": "snes", "famicom": "nes"}.get(model, model)
        roms = root / model
        roms.mkdir()
        (roms / f"Solar Run.{ext}").touch()
        cfg.write_text(f"<systemList>\n<system><name>{system}</name><fullname>{system}</fullname>"
                       f"<path>{roms}</path><extension>.{ext}</extension></system>\n</systemList>")
        settings = dict(onboarded=True, theme="shelf", appearance="dark",
                        gba_model="sp" if model == "gba-sp" else "advance",
                        console_names={system: model} if model in ("snes-us", "famicom") else {})
        (data / "settings.json").write_text(json.dumps(settings))
        for view, size in [("desk", "1920x1080"), ("shelf", "1280x720"), ("compact", "1280x960")]:
            times = [0, 675 if view == "shelf" else 575, 900, 1085, 1210]
            if view == "compact":
                times = [1210]
            if model in ("ps2", "xbox"):
                times += [1300, 1380]
            if check:
                if view == "compact":
                    continue
                times = [0, 900, 1085, 1210] if view == "desk" else [900, 1210]
                if view == "desk" and model in ("gb", "gba", "nds"):
                    times.append(510)
            elif model == "arcade":
                times[-1] = 1450
            for ms in times:
                args = dict(env, POCKETUI_SNAPSHOT_SIZE=size)
                if view == "shelf":
                    state = f"shelf:{system}:shelf:games:0"
                    args.update(POCKETUI_SNAPSHOT_LAUNCH_MS=str(ms))
                else:
                    state = f"second:start:{system}:solar:{ms}"
                    args.update(POCKETUI_ANDROID_PROFILE="1", POCKETUI_ANDROID_SECOND_DISPLAY="355.6,355.6,360")
                name = f"{model}-{view}-{ms:04}"
                print(name, flush=True)
                result = subprocess.run([binary, "--snapshot", state + ":device=rgdsplus", out / (name + ".png")],
                                        env=args, check=True, stdout=subprocess.PIPE, text=True)
                if not check:
                    print(result.stdout, flush=True)
                if view == "shelf":
                    assert "share insert-stage " in result.stdout, name
                else:
                    mark = re.search(r"share deck-console x=(-?\d+) y=(-?\d+) w=(\d+) h=(\d+)", result.stdout)
                    assert mark, name
                    x, y, w, h = map(int, mark.groups())
                    # Where the console stands, for the checks of a medium against it (tests/second_screen.rs).
                    (out / (name + ".console")).write_text(f"{x} {y} {w} {h}\n")
                    width, height = map(int, size.split("x"))
                    assert x >= 0 and y > 0 and x + w <= width and y + h < height, name
                    assert width // 8 < w < width * 3 // 5 and height // 5 < h < height * 2 // 3, name
                    if check and ms == 0:
                        art = Path("assets/media/rig") / model
                        if (art / "pixel_closed.png").exists():
                            spec = json.loads((art / "rig.json").read_text())["pixel_rig"]
                            if not spec.get("desk_live_screen"):
                                with (art / "pixel_closed.png").open("rb") as png:
                                    source_width = int.from_bytes(png.read(20)[16:20], "big")
                                assert w <= source_width * 3, (model, w, source_width)
                    if ms == 0 and model not in ("arcade", "msx"):
                        assert "share deck-medium " in result.stdout, name


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as tmp:
        path = Path(tmp)
        stub = subprocess.Popen(["python3", "-I", "scripts/wayland-stub.py", path / "wl"])
        try:
            for _ in range(100):
                if (path / "wl").exists():
                    break
                time.sleep(0.02)
            render(sys.argv[1], Path(sys.argv[2]), path, "--check" in sys.argv)
        finally:
            stub.terminate()
            stub.wait()
