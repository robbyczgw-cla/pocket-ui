#!/bin/sh
# Package a standalone BaseOS H700 drop-in ZIP archive (single-card TF1 or portable TF2).
# Installs PSP (PPSSPP) and ScummVM BIOS engine assets into pocket-ui/app/bios-data/ ONLY
# (never under Roms/bios/ in the ZIP, so extracting over an existing card never overwrites player files;
# start.sh seeds Roms/bios on boot).
set -eu

usage() {
  echo "usage: pack-zip.sh --app <staged-app-dir> --bios <bios-assets-dir> --out <output.zip> [--version <ver>]" >&2
  exit 2
}

SCRIPT_DIR=$(cd "$(dirname "$0")" && pwd)
APP_SRC=
BIOS_SRC=
OUT_ZIP=
VER=

while [ $# -gt 0 ]; do
  case "$1" in
    --app)     APP_SRC=${2:-}; shift 2 ;;
    --bios)    BIOS_SRC=${2:-}; shift 2 ;;
    --out)     OUT_ZIP=${2:-}; shift 2 ;;
    --version) VER=${2:-}; shift 2 ;;
    *)         usage ;;
  esac
done

[ -n "$APP_SRC" ] && [ -n "$BIOS_SRC" ] && [ -n "$OUT_ZIP" ] || usage
[ -d "$APP_SRC" ] || { echo "pack-zip: missing --app dir: $APP_SRC" >&2; exit 1; }
[ -d "$BIOS_SRC" ] || { echo "pack-zip: missing --bios dir: $BIOS_SRC" >&2; exit 1; }

# Accept either <dir>/{PPSSPP,scummvm} directly or <dir>/bios/{PPSSPP,scummvm}.
if [ -d "$BIOS_SRC/bios" ] && [ ! -d "$BIOS_SRC/PPSSPP" ] && [ ! -d "$BIOS_SRC/scummvm" ]; then
  BIOS_SRC="$BIOS_SRC/bios"
fi

[ -d "$BIOS_SRC/PPSSPP" ] || { echo "pack-zip: missing PPSSPP assets under $BIOS_SRC" >&2; exit 1; }
[ -d "$BIOS_SRC/scummvm" ] || { echo "pack-zip: missing scummvm assets under $BIOS_SRC" >&2; exit 1; }

exec python3 -I - "$SCRIPT_DIR" "$APP_SRC" "$BIOS_SRC" "$OUT_ZIP" "$VER" <<'PY'
import importlib.util
import os
import shutil
import sys
import tempfile
import zipfile
from pathlib import Path

deploy_dir = Path(sys.argv[1]).resolve()
repo_root = deploy_dir.parent.parent
app_src = Path(sys.argv[2]).resolve()
bios_src = Path(sys.argv[3]).resolve()
out_zip = Path(sys.argv[4]).resolve()
ver = sys.argv[5].strip()


def load_ppsspp_hashes():
    path = repo_root / "scripts" / "ppsspp" / "system-hashes.py"
    spec = importlib.util.spec_from_file_location("ppsspp_system_hashes", path)
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


ppsspp_hashes = load_ppsspp_hashes()


def copy_tree(src: Path, dst: Path, skip_top: tuple = (), allow=None) -> None:
    for root, dirs, files in os.walk(src):
        if Path(root) == src:
            dirs[:] = [d for d in dirs if d not in skip_top]
        dirs.sort()
        files.sort()
        rel = Path(root).relative_to(src)
        for name in files:
            s = Path(root) / name
            if s.is_symlink():
                raise SystemExit(f"pack-zip: symlink not allowed in staged tree: {s}")
            rel_file = (rel / name).as_posix() if str(rel) != "." else name
            if allow is not None and not allow(rel_file):
                continue
            d = dst / rel / name
            d.parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(s, d)


with tempfile.TemporaryDirectory(prefix="baseos-zip-") as td:
    stage = Path(td) / "card"
    app_dst = stage / "pocket-ui" / "app"
    sys_dst = stage / "System"
    app_bios = app_dst / "bios-data"

    app_dst.mkdir(parents=True)
    sys_dst.mkdir(parents=True)
    app_bios.mkdir(parents=True)

    # 1. Stage prebuilt app payload (binaries, libs, cores, es_systems.cfg, VERSION/RELEASE).
    #    Its own bios-data is left out: step 3 rebuilds it from --bios, so an older nested
    #    bios-data/bios can never be seeded into Roms/bios/bios as a second copy.
    copy_tree(app_src, app_dst, skip_top=("bios-data",))

    # 2. Overlay authoritative BaseOS deploy scripts, asoundrc, hwroot shims, and licences
    shutil.copy2(deploy_dir / "System" / "launch_frontend.sh", sys_dst / "launch_frontend.sh")
    shutil.copy2(deploy_dir / "start.sh", app_dst / "start.sh")
    # The card's fixed boot script (update swap recovery and rollback), shared with the Brick card and the dArkOS port,
    # and the marker that tells the in-app update this program folder is pocket-ui for BaseOS.
    shutil.copy2(deploy_dir.parent / "brick" / "boot.sh", stage / "pocket-ui" / "start.sh")
    (app_dst / "BASEOS-PORT").write_text("1\n", encoding="utf-8")
    shutil.copy2(deploy_dir / "asoundrc", app_dst / "asoundrc")
    shutil.copy2(deploy_dir / "es_systems.cfg", app_dst / "es_systems.cfg")
    if (deploy_dir / "portmaster").is_dir():
        copy_tree(deploy_dir / "portmaster", app_dst / "portmaster")
    if (deploy_dir / "portmaster-run.sh").is_file():
        (app_dst / "bin").mkdir(parents=True, exist_ok=True)
        shutil.copy2(deploy_dir / "portmaster-run.sh", app_dst / "bin" / "portmaster-run")
    if (deploy_dir / "pico8-run.sh").is_file():
        (app_dst / "bin").mkdir(parents=True, exist_ok=True)
        shutil.copy2(deploy_dir / "pico8-run.sh", app_dst / "bin" / "pico8-run")
        (app_dst / "bin" / "pico8-run").chmod(0o755)
    brick_dir = deploy_dir.parent / "brick"
    if (brick_dir / "portmaster-runtime.sh").is_file():
        (app_dst / "bin").mkdir(parents=True, exist_ok=True)
        shutil.copy2(brick_dir / "portmaster-runtime.sh", app_dst / "bin" / "portmaster")
    for helper in ("portmaster-archive.py", "portmaster-bridge.py", "portmaster-download.sh", "portmaster-extract.py"):
        if (brick_dir / helper).is_file():
            (app_dst / "portmaster").mkdir(parents=True, exist_ok=True)
            shutil.copy2(brick_dir / helper, app_dst / "portmaster" / helper)
    copy_tree(deploy_dir / "hwroot", app_dst / "hwroot")
    copy_tree(deploy_dir / "LICENCES", stage / "LICENCES")

    if ver:
        (app_dst / "VERSION").write_text(ver + "\n", encoding="utf-8")
        (app_dst / "RELEASE").write_text(ver + "\n", encoding="utf-8")

    # 3. Install PSP/ScummVM BIOS assets ONLY into pocket-ui/app/bios-data (never under Roms/bios in the ZIP).
    #    Filter PPSSPP assets through scripts/ppsspp/system-files.txt (125 curated files for 2.0.2, no debugger/).
    copy_tree(bios_src / "PPSSPP", app_bios / "PPSSPP", allow=ppsspp_hashes.matches_allowlist)
    copy_tree(bios_src / "scummvm", app_bios / "scummvm")

    out_zip.parent.mkdir(parents=True, exist_ok=True)
    with zipfile.ZipFile(out_zip, "w", compression=zipfile.ZIP_DEFLATED) as zf:
        for path in sorted(stage.rglob("*")):
            if path.is_file():
                zf.write(path, path.relative_to(stage).as_posix())
PY
