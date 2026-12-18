#!/bin/sh
# Fast offline tests for --storage-once in scripts/make-image-family.sh,
# POCKET_GROW_CHECK_REF_SHA256 in scripts/check-image*.sh and scripts/image/check*.sh,
# canonical STORAGE fingerprinting (scripts/image/storage-fingerprint.py), and
# receipt verification (scripts/image/receipt.py).
# Runs completely locally with real mke2fs/debugfs/dumpe2fs/sfdisk/xz (no Docker, no network).
set -u
export PATH="$PATH:/usr/sbin:/sbin"

ROOT=$(cd "$(dirname "$0")/.." && pwd)
for tool in mke2fs debugfs dumpe2fs sfdisk xz python3 shasum; do
  command -v "$tool" >/dev/null 2>&1 || { echo "FAIL missing required host tool: $tool" >&2; exit 1; }
done

T=$(mktemp -d "${TMPDIR:-/tmp}/test-storage-once.XXXXXX") || exit 1
trap 'chmod -R u+rwx "$T" 2>/dev/null || true; rm -rf "$T"' EXIT HUP INT TERM

pass=0
fail=0
ok()  { echo "ok   $*"; pass=$((pass + 1)); }
bad() { echo "FAIL $*" >&2; fail=$((fail + 1)); }

VERSION=9.8.7
P2_MIN=$(sed -n 's/^P2_MIN_HEADROOM_BLOCKS=\([0-9]*\)$/\1/p' "$ROOT/scripts/image/pins.sh")
[ -n "$P2_MIN" ] || { echo "FAIL could not read P2_MIN_HEADROOM_BLOCKS" >&2; exit 1; }

# Prepare an isolated fixture repo containing the real unmodified scripts under test.
REPO=$T/repo
mkdir -p "$REPO/scripts/image" "$REPO/deploy/image/firmware-licences-h700" \
         "$REPO/deploy/image/firmware-licences" "$REPO/assets/fonts"
for f in make-image-family.sh check-image-family.sh check-image.sh; do
  cp "$ROOT/scripts/$f" "$REPO/scripts/$f"
  chmod +x "$REPO/scripts/$f"
done
for f in storage-fingerprint.py grow-check-gate.sh receipt.py card-texts.sh tools.sh check-h700.sh check.sh Dockerfile; do
  cp "$ROOT/scripts/image/$f" "$REPO/scripts/image/$f"
done
chmod +x "$REPO/scripts/image/storage-fingerprint.py" "$REPO/scripts/image/receipt.py"

# Minimal helper scripts called by make-image-family.sh outside the tested STORAGE path.
printf '#!/bin/sh\nexit 0\n' >"$REPO/scripts/check-binary-paths.sh"
printf '#!/bin/sh\nmkdir -p "$1"; printf "ok\\n" >"$1/LICENSE"\n' >"$REPO/scripts/licence-files.sh"
chmod +x "$REPO/scripts/check-binary-paths.sh" "$REPO/scripts/licence-files.sh"
printf 'GPL\n' >"$REPO/LICENSE"
printf 'NOTICE\n' >"$REPO/NOTICE.md"
printf 'fw\n' >"$REPO/deploy/image/firmware-licences-h700/README.txt"
printf 'README @VERSION@ @MODEL_NAME@ @IMAGE_NAME@ @HOSTNAME@\n' >"$REPO/deploy/image/README-h700.txt.in"
printf 'SOURCE @VERSION@ @MODEL_NAME@ @IMAGE_NAME@ @ROCKNIX_TAG@ @ROCKNIX_COMMIT@ @POCKET_UI_SOURCE@ @RELEASE_URL@ @ISSUES_URL@\n' >"$REPO/deploy/image/SOURCE-OFFER-h700.txt.in"

# Fake binaries directory and ROCKNIX cache with a tiny synthetic base.img and pinned license dir.
BIN_DIR=$T/bins
CACHE=$T/rocknix-cache
mkdir -p "$BIN_DIR" "$CACHE/licenses-deadbeef/licenses"
printf 'stub\n' >"$BIN_DIR/pocket-ui"
printf 'stub\n' >"$BIN_DIR/pocket-core"
printf 'stub\n' >"$BIN_DIR/pocket-splash"
chmod +x "$BIN_DIR/pocket-ui" "$BIN_DIR/pocket-core" "$BIN_DIR/pocket-splash"
printf 'ROCKNIX LICENSE\n' >"$CACHE/licenses-deadbeef/LICENSE.md"
printf 'base-image-placeholder\n' >"$CACHE/base-h700.img"
BASE_SHA=$(shasum -a 256 "$CACHE/base-h700.img" | cut -d' ' -f1)
printf 'sys\n' >"$T/SYSTEM-H700"
SYS_MD5=$(md5sum "$T/SYSTEM-H700" | cut -d' ' -f1)

# Synthetic pins.sh matching the real H700 (including GAMES-drive models) and SM8250 model tables.
cat >"$REPO/scripts/image/pins.sh" <<PINS
P2_MIN_HEADROOM_BLOCKS=$P2_MIN
ROCKNIX_TAG=20261001
ROCKNIX_COMMIT=deadbeef
ROCKNIX_REPO=ROCKNIX/distribution
ROCKNIX_BASE_TAG=20261001
ROCKNIX_BASE_COMMIT=deadbeef
ROCKNIX_BASE_LICENSE_FILES=1
POCKET_OS_NAME="pocket-ui OS"
P1_START=64
P1_SIZE=1984
P2_START=2048
P2_SIZE=8192

H700_IMG=base-h700.img
H700_URL=https://example.invalid/base-h700.img.gz
H700_GZ_SHA256=$BASE_SHA
H700_IMG_SHA256=$BASE_SHA
H700_POCKET_SYSTEM_MD5=$SYS_MD5
H700_SYSTEM_REMOVE="a"
H700_FW_SHARED=""
H700_GAMES_DRIVE_MODELS="rg28xx rg35xx-2024"
H700_MODELS="
rg35xx-plus d1 m1 Anbernic_RG35XX_Plus
rg35xx-sp d2 m2 Anbernic_RG35XX_SP
rg40xx-h d3 m3 Anbernic_RG40XX_H
rg28xx d4 m4 Anbernic_RG28XX
rg35xx-2024 d5 m5 Anbernic_RG35XX_2024
"

image_hostname() {
  case \${1:-} in rp-mini-v2 | "") echo pocket-mini-v2 ;; *) echo "pocket-\$1" ;; esac
}
has_games_drive() {
  case "\$1:\$2" in H700:rg28xx | H700:rg35xx-2024) return 0 ;; *) return 1 ;; esac
}
is_ddr3() { return 1; }
is_generic() { return 1; }
is_image_b() { return 1; }
is_devtest() { return 1; }
is_efi_card() { return 1; }
is_default_fdt() { return 1; }
rk3326_r36s_card() { return 1; }
version_of() { basename "\$1" | sed -n 's/^pocket-ui-\([0-9A-Za-z.+-]*\)-[a-z0-9-]*\.img.*/\1/p'; }
sm8250_pins() { SM8250_MODEL=\${1:-rp-mini-v2}; }
family_pins() {
  if [ "\$1" = H700 ]; then
    FAM_IMG=\$H700_IMG
    FAM_URL=\$H700_URL
    FAM_GZ_SHA256=\$H700_GZ_SHA256
    FAM_IMG_SHA256=\$H700_IMG_SHA256
    FAM_POCKET_SYSTEM_MD5=\$H700_POCKET_SYSTEM_MD5
    FAM_SYSTEM_REMOVE=\$H700_SYSTEM_REMOVE
    FAM_FW_SHARED=\$H700_FW_SHARED
    FAM_MODELS=\$H700_MODELS
  else
    FAM_IMG=; FAM_URL=; FAM_GZ_SHA256=; FAM_IMG_SHA256=; FAM_POCKET_SYSTEM_MD5=
    FAM_SYSTEM_REMOVE=; FAM_FW_SHARED=; FAM_MODELS=
  fi
}
PINS

# Spy grow-check.sh: records every model that executes grow-check and runs real e2fsck -fn.
cat >"$REPO/scripts/image/grow-check.sh" <<'GC'
#!/bin/sh
set -u
P=$1
[ -z "${TEST_GROW_LOG:-}" ] || printf '%s\n' "${TEST_CUR_MODEL:-unknown}" >>"$TEST_GROW_LOG"
e2fsck -fn "$P" >/dev/null 2>&1
rc=$?
[ "$rc" -le 1 ] || exit 1
exit 0
GC
chmod +x "$REPO/scripts/image/grow-check.sh"

# Helper that builds a real MBR or GPT disk image containing a real mke2fs ext4 STORAGE partition.
cat >"$T/make-real-img.py" <<'MKIMG'
#!/usr/bin/env python3
import os, shutil, subprocess, sys, tempfile
from pathlib import Path

img_path = Path(sys.argv[1])
scheme = sys.argv[2]   # dos | gpt
version = sys.argv[3]
model = sys.argv[4]
mode = sys.argv[5]     # normal | games-drive | 1byte | mode | symlink | bad-host | dup-host | no-host | p2start | corrupt-mbr | corrupt-gpt

host = 'pocket-mini-v2' if model == 'rp-mini-v2' else f'pocket-{model}'
p2_start = 4096 if mode == 'p2start' else 2048
p2_size = 8192  # 4 MiB ext4 (1024 x 4 KiB blocks)

with tempfile.TemporaryDirectory(prefix='mkimg-') as tmp:
    root = Path(tmp) / 'storage'
    (root / f'pocket-ui/releases/{version}/fonts').mkdir(parents=True)
    (root / '.pocket-seed/.config/autostart').mkdir(parents=True)
    (root / '.pocket-seed/.config/system.d/rocknix-automount.service.d').mkdir(parents=True)
    (root / '.please_resize_me').write_text('')
    os.chmod(root / '.please_resize_me', 0o644)

    ui_bytes = b'ELF-pocket-ui-payload-0123456789'
    if mode == '1byte':
        ui_bytes = b'ELF-pocket-ui-payload-012345678X'
    (root / f'pocket-ui/releases/{version}/pocket-ui').write_bytes(ui_bytes)
    os.chmod(root / f'pocket-ui/releases/{version}/pocket-ui', 0o755)
    (root / 'pocket-ui/run-pocket-ui.sh').write_text('#!/bin/sh\nexec /storage/pocket-ui/pocket-ui\n')
    os.chmod(root / 'pocket-ui/run-pocket-ui.sh', 0o644 if mode == 'mode' else 0o755)
    (root / 'pocket-ui/games-card.sh').write_text('#!/bin/sh\nexit 0\n')
    os.chmod(root / 'pocket-ui/games-card.sh', 0o755)
    os.symlink(f'releases/{version}-alt' if mode == 'symlink' else f'releases/{version}', root / 'pocket-ui/current')

    defaults = root / '.pocket-seed/.config/autostart/pocket-ui-image-defaults'
    if mode == 'bad-host':
        defaults.write_text('#!/bin/sh\nNAME=pocket-wrong-host\nUPDATES=off\n')
    elif mode == 'dup-host':
        defaults.write_text(f'#!/bin/sh\nNAME={host}\nNAME={host}\nUPDATES=off\n')
    elif mode == 'no-host':
        defaults.write_text('#!/bin/sh\nUPDATES=off\n')
    else:
        defaults.write_text(f'#!/bin/sh\nNAME={host}\nUPDATES=off\n')
    os.chmod(defaults, 0o755)

    if mode == 'games-drive':
        (root / 'pocket-ui/games-mount.sh').write_text('#!/bin/sh\n# games drive mount\n')
        os.chmod(root / 'pocket-ui/games-mount.sh', 0o755)
        (root / '.pocket-seed/.config/system.d/rocknix-automount.service.d/10-pocket-games.conf').write_text('[Service]\n')
        os.chmod(root / '.pocket-seed/.config/system.d/rocknix-automount.service.d/10-pocket-games.conf', 0o644)

    p2 = Path(tmp) / 'p2.ext4'
    mke2fs = shutil.which('mke2fs') or '/usr/sbin/mke2fs'
    subprocess.run(
        [mke2fs, '-q', '-F', '-t', 'ext4', '-b', '4096', '-L', 'STORAGE',
         '-U', '11111111-2222-3333-4444-555555555555',
         '-d', str(root), str(p2), str(p2_size // 8)],
        check=True,
    )

    total_sectors = p2_start + p2_size + (64 if scheme == 'gpt' else 0)
    with img_path.open('wb') as f:
        f.truncate(total_sectors * 512)

    sfdisk = shutil.which('sfdisk') or '/usr/sbin/sfdisk'
    if scheme == 'gpt':
        spec = (
            'label: gpt\nfirst-lba: 34\n'
            'start=64, size=1984, type=EBD0A0A2-B9E5-4433-87C0-68B6B72699C7, name="system"\n'
            f'start={p2_start}, size={p2_size}, type=0FC63DAF-8483-4772-8E79-3D69D8477DE4, name="storage"\n'
        )
    else:
        spec = (
            'label: dos\n'
            'start=64, size=1984, type=c, bootable\n'
            f'start={p2_start}, size={p2_size}, type=83\n'
        )
    subprocess.run([sfdisk, '-q', str(img_path)], input=spec, text=True, check=True, stdout=subprocess.DEVNULL)

    with img_path.open('r+b') as dst, p2.open('rb') as src:
        dst.seek(p2_start * 512)
        shutil.copyfileobj(src, dst)
        if mode == 'corrupt-mbr':
            dst.seek(510)
            dst.write(b'\x00\x00')
        elif mode == 'corrupt-gpt':
            dst.seek(512 + 16)
            dst.write(b'\xde\xad\xbe\xef')
MKIMG
chmod +x "$T/make-real-img.py"

# Fixture build.sh and check-runner executed via the local docker shim (using real grow-check-gate.sh & storage-fingerprint.py!).
cat >"$REPO/scripts/image/build.sh" <<'BLD'
#!/bin/sh
set -eu
ACTION=$1
VERSION=${2:-9.8.7}
case $ACTION in
  assemble)
    mode=normal
    case "$FAMILY:$MODEL" in
      H700:rg28xx | H700:rg35xx-2024) mode=games-drive ;;
    esac
    if [ "${FAULT_MODEL:-}" = "$MODEL" ] && [ -n "${FAULT_KIND:-}" ]; then
      mode=$FAULT_KIND
    fi
    scheme=dos
    [ "$FAMILY" != SM8250 ] || scheme=gpt
    python3 -I "$TEST_MKIMG" "${TEST_WORK:-/w}/image.img" "$scheme" "$VERSION" "$MODEL" "$mode"
    ;;
  *) exit 0 ;;
esac
BLD
chmod +x "$REPO/scripts/image/build.sh"

# Real-path check harness run inside the docker shim: extracts real p2.ext4, runs real debugfs rdump,
# sources the REAL scripts/image/grow-check-gate.sh, and outputs the exact receipt-checked summary lines.
cat >"$T/run-real-check-inner.sh" <<'CHK'
#!/bin/sh
set -u
IMG=$1
VERSION=$2
W=$3
MODEL=$4
FAMILY=$5
REPO_DIR=$6
export IMAGE_REPO=$REPO_DIR
export TEST_CUR_MODEL=$MODEL

. "$REPO_DIR/scripts/image/pins.sh"
. "$REPO_DIR/scripts/image/grow-check-gate.sh"

fails=0
check() {
  if eval "$2"; then
    echo "ok   $1"
  else
    echo "FAIL $1"
    fails=$((fails + 1))
    return 1
  fi
}

[ -z "${TEST_MODEL_CHECK_LOG:-}" ] || printf '%s\n' "$MODEL" >>"$TEST_MODEL_CHECK_LOG"
mkdir -p "$W/lists" "$W/releases/$VERSION"
rm -f "$W/p2.ext4"

# Determine p2 start/size from the image's actual partition table (fallback to pins.sh on corrupt table).
PT_LINE=$(python3 -I - "$REPO_DIR/scripts/image" "$IMG" "$P2_START" "$P2_SIZE" <<'PY'
import importlib.util, sys
from pathlib import Path
spec = importlib.util.spec_from_file_location('sf', Path(sys.argv[1]) / 'storage-fingerprint.py')
mod = importlib.util.module_from_spec(spec)
spec.loader.exec_module(mod)
try:
    pt = mod.read_partition_table_from_image(Path(sys.argv[2]))
    print(pt['p2_start'], pt['p2_size'])
except Exception:
    print(sys.argv[3], sys.argv[4])
PY
)
set -- $PT_LINE
CUR_P2_START=$1
CUR_P2_SIZE=$2
P2_START=$CUR_P2_START
dd if="$IMG" of="$W/p2.ext4" bs=512 skip="$CUR_P2_START" count="$CUR_P2_SIZE" status=none

if [ "${FAULT_FAIL_MODEL:-}" = "$MODEL" ]; then
  echo "FAIL injected failure for $MODEL"
  exit 1
fi

S=$(mktemp -d "${TMPDIR:-/tmp}/chk-storage.XXXXXX")
trap 'rm -rf "$S"' EXIT
debugfs -R "rdump / $S" "$W/p2.ext4" >/dev/null 2>&1

run_storage_grow_check "$IMG" "$W/p2.ext4" "$S" "$FAMILY" "$VERSION" "$MODEL" "$W/lists"

FREE=$((P2_MIN_HEADROOM_BLOCKS + 100))
echo "STORAGE before the first boot: 1M used of 4 MB, $FREE of 1024 blocks (4 KiB) free"
check "STORAGE keeps at least $P2_MIN_HEADROOM_BLOCKS blocks ($((P2_MIN_HEADROOM_BLOCKS * 4)) KiB) free for the programs to grow" '[ "$FREE" -ge "$P2_MIN_HEADROOM_BLOCKS" ]'

if [ "$fails" -eq 0 ]; then
  echo "all checks passed (0 warnings)"
  exit 0
fi
echo "$fails checks failed (0 warnings)"
exit 1
CHK
chmod +x "$T/run-real-check-inner.sh"

# Local docker shim translating -e and -v mounts (/w, /in, /repo) and running real host tools.
SHIM_BIN=$T/bin
mkdir -p "$SHIM_BIN"
cat >"$SHIM_BIN/docker" <<'DOCK'
#!/usr/bin/env python3
import os, subprocess, sys

args = sys.argv[1:]
if args[:2] == ['image', 'inspect']:
    # Pretend pocket-image-tools exists, pocket-vdev-base does not (triggers the allowed --version WARN).
    sys.exit(1 if 'pocket-vdev-base:' in args[-1] else 0)
if not args or args[0] != 'run':
    sys.exit(0)

env = dict(os.environ)
mounts = {}
i = 1
while i < len(args):
    a = args[i]
    if a == '--rm':
        i += 1
    elif a == '-e':
        k, _, v = args[i + 1].partition('=')
        env[k] = v
        i += 2
    elif a == '-v':
        spec = args[i + 1]
        parts = spec.split(':')
        mounts[parts[1]] = parts[0]
        i += 2
    elif a.startswith('-'):
        i += 1
    else:
        # Image name reached; remainder is container command
        cmd = args[i + 1:]
        break
else:
    sys.exit(0)

def map_path(tok: str) -> str:
    for mnt, host in sorted(mounts.items(), key=lambda kv: -len(kv[0])):
        if tok == mnt or tok.startswith(mnt + '/'):
            return host + tok[len(mnt):]
    return tok

if '/w' in mounts:
    env['TEST_WORK'] = mounts['/w']

# Intercept check-h700.sh / check.sh to run the real grow-check-gate.sh + storage-fingerprint.py harness on host.
if len(cmd) >= 2 and cmd[1] in ('/repo/scripts/image/check-h700.sh', '/repo/scripts/image/check.sh'):
    is_sm8250 = cmd[1].endswith('/check.sh')
    img = map_path(cmd[2])
    ver = cmd[3]
    work = map_path(cmd[4])
    model = env.get('MODEL', 'rp-mini-v2') if is_sm8250 else cmd[5]
    family = 'SM8250' if is_sm8250 else env.get('FAMILY', 'H700')
    repo = mounts['/repo']
    p = subprocess.run(['sh', os.environ['TEST_CHECK_INNER'], img, ver, work, model, family, repo], env=env)
    sys.exit(p.returncode)

if cmd and cmd[0] == 'chown':
    sys.exit(0)

mapped = []
for tok in cmd:
    if tok.startswith('/'):
        mapped.append(map_path(tok))
    else:
        # Rewrite /w/ and /in/ paths inside `sh -c '...'` snippets used for xz compression/decompression.
        t = tok
        for mnt, host in sorted(mounts.items(), key=lambda kv: -len(kv[0])):
            t = t.replace(mnt + '/', host + '/')
        mapped.append(t)

p = subprocess.run(mapped, env=env)
sys.exit(p.returncode)
DOCK
chmod +x "$SHIM_BIN/docker"

export PATH="$SHIM_BIN:$PATH"
export ROCKNIX_CACHE="$CACHE"
export TEST_MKIMG="$T/make-real-img.py"
export TEST_CHECK_INNER="$T/run-real-check-inner.sh"
unset FORCE_PER_MODEL_GROW POCKET_GROW_CHECK_REF_SHA256 POCKET_GROW_CHECK_REF_MODEL POCKET_GROW_CHECK_REF_RECEIPT

run_family() {
  _out=$1; shift
  sh "$REPO/scripts/make-image-family.sh" \
    --family H700 --version "$VERSION" --bin-dir "$BIN_DIR" \
    --system-file "$T/SYSTEM-H700" --source "test-source" \
    --release-url "https://github.com/example/test/releases/tag/v$VERSION" \
    --out "$_out" "$@"
}

# T1: Default (no --storage-once) is 100% backwards-compatible: every model runs full grow-check.
OUT1=$T/out-t1; GLOG1=$T/grow-t1.log; MLOG1=$T/mchk-t1.log
rm -f "$GLOG1" "$MLOG1"
if TEST_GROW_LOG="$GLOG1" TEST_MODEL_CHECK_LOG="$MLOG1" \
   run_family "$OUT1" --models "rg35xx-plus rg35xx-sp rg40xx-h" >"$T/t1.log" 2>&1; then
  glist=$(tr '\n' ' ' <"$GLOG1")
  mlist=$(tr '\n' ' ' <"$MLOG1")
  cp "$OUT1/SHA256SUMS" "$OUT1/SHA256SUMS-images"
  if [ "$glist" = "rg35xx-plus rg35xx-sp rg40xx-h " ] && [ "$mlist" = "rg35xx-plus rg35xx-sp rg40xx-h " ] \
     && python3 -I "$REPO/scripts/image/receipt.py" release "$OUT1" --tag "v$VERSION" >/dev/null \
     && python3 -I "$REPO/scripts/image/receipt.py" verify "$OUT1" --tag "v$VERSION" >/dev/null \
     && python3 -I - "$OUT1" "$VERSION" <<'PY'
import json, sys
from pathlib import Path
out, ver = Path(sys.argv[1]), sys.argv[2]
for m in ('rg35xx-plus', 'rg35xx-sp', 'rg40xx-h'):
    r = json.loads((out / f'pocket-ui-{ver}-{m}.img.xz.receipt.json').read_text())
    assert r['state'] == 'checked' and r['check']['grow_check'] is True
    assert 'grow_check_ref' not in r['check']
    assert len(r['check']['storage']['canonical_sha256']) == 64
PY
  then
    ok "T1 default mode (no --storage-once): 3/3 full grow-checks, 3/3 model checks, valid checked receipts + release"
  else
    bad "T1 default mode assertions failed (grow='$glist' model='$mlist')"
  fi
else
  bad "T1 default mode exited non-zero"
  tail -n 30 "$T/t1.log" >&2
fi

# T2: --storage-once with 3 equal H700 siblings -> grow-check runs ONCE (m_0), siblings reuse with verified ref hash!
OUT2=$T/out-t2; GLOG2=$T/grow-t2.log; MLOG2=$T/mchk-t2.log
rm -f "$GLOG2" "$MLOG2"
if TEST_GROW_LOG="$GLOG2" TEST_MODEL_CHECK_LOG="$MLOG2" \
   run_family "$OUT2" --storage-once --models "rg35xx-plus rg35xx-sp rg40xx-h" >"$T/t2.log" 2>&1; then
  glist=$(tr '\n' ' ' <"$GLOG2")
  mlist=$(tr '\n' ' ' <"$MLOG2")
  cp "$OUT2/SHA256SUMS" "$OUT2/SHA256SUMS-images"
  if [ "$glist" = "rg35xx-plus " ] && [ "$mlist" = "rg35xx-plus rg35xx-sp rg40xx-h " ] \
     && [ ! -e "$OUT2/.storage-once-fp" ] \
     && python3 -I "$REPO/scripts/image/receipt.py" release "$OUT2" --tag "v$VERSION" >/dev/null \
     && python3 -I "$REPO/scripts/image/receipt.py" verify "$OUT2" --tag "v$VERSION" >/dev/null \
     && python3 -I - "$OUT2" "$VERSION" <<'PY'
import json, sys
from pathlib import Path
out, ver = Path(sys.argv[1]), sys.argv[2]
r0 = json.loads((out / f'pocket-ui-{ver}-rg35xx-plus.img.xz.receipt.json').read_text())
assert r0['state'] == 'checked' and r0['check']['grow_check'] is True
assert 'grow_check_ref' not in r0['check']
ref_sha = r0['check']['storage']['canonical_sha256']
assert len(ref_sha) == 64
for m in ('rg35xx-sp', 'rg40xx-h'):
    r = json.loads((out / f'pocket-ui-{ver}-{m}.img.xz.receipt.json').read_text())
    assert r['state'] == 'checked' and r['check']['grow_check'] is True
    assert r['check']['storage']['canonical_sha256'] == ref_sha
    assert r['check']['grow_check_ref'] == {'model': 'rg35xx-plus', 'storage_sha256': ref_sha}
PY
  then
    ok "T2 --storage-once equal siblings (3 models): grow-check ran 1/3 (rg35xx-plus), model checks 3/3, receipts + release verified, no temp dir left"
  else
    bad "T2 --storage-once equal siblings failed (grow='$glist' model='$mlist')"
    grep -E 'storage-once:|note |STORAGE canonical|verified via|FAIL|WARN' "$T/t2.log" >&2 || true
  fi
else
  bad "T2 --storage-once equal siblings exited non-zero"
  tail -n 30 "$T/t2.log" >&2
fi

# T3: Mixed H700 batch with GAMES-drive models (rg28xx, rg35xx-2024) -> automatic fail-closed fallback on BOTH!
OUT3=$T/out-t3; GLOG3=$T/grow-t3.log; MLOG3=$T/mchk-t3.log
rm -f "$GLOG3" "$MLOG3"
if TEST_GROW_LOG="$GLOG3" TEST_MODEL_CHECK_LOG="$MLOG3" \
   run_family "$OUT3" --storage-once --models "rg35xx-plus rg35xx-sp rg28xx rg35xx-2024" >"$T/t3.log" 2>&1; then
  glist=$(tr '\n' ' ' <"$GLOG3")
  mlist=$(tr '\n' ' ' <"$MLOG3")
  cp "$OUT3/SHA256SUMS" "$OUT3/SHA256SUMS-images"
  if [ "$glist" = "rg35xx-plus rg28xx rg35xx-2024 " ] && [ "$mlist" = "rg35xx-plus rg35xx-sp rg28xx rg35xx-2024 " ] \
     && python3 -I "$REPO/scripts/image/receipt.py" release "$OUT3" --tag "v$VERSION" >/dev/null \
     && python3 -I - "$OUT3" "$VERSION" <<'PY'
import json, sys
from pathlib import Path
out, ver = Path(sys.argv[1]), sys.argv[2]
r0 = json.loads((out / f'pocket-ui-{ver}-rg35xx-plus.img.xz.receipt.json').read_text())
rsp = json.loads((out / f'pocket-ui-{ver}-rg35xx-sp.img.xz.receipt.json').read_text())
assert rsp['check']['grow_check_ref']['model'] == 'rg35xx-plus'
for gd in ('rg28xx', 'rg35xx-2024'):
    rg = json.loads((out / f'pocket-ui-{ver}-{gd}.img.xz.receipt.json').read_text())
    assert 'grow_check_ref' not in rg['check']
    assert rg['check']['storage']['canonical_sha256'] != r0['check']['storage']['canonical_sha256']
PY
  then
    ok "T3 --storage-once mixed GAMES-drive batch: rg35xx-sp reused ref, rg28xx & rg35xx-2024 fell back to full grow-check"
  else
    bad "T3 mixed GAMES-drive batch failed (grow='$glist' model='$mlist')"
  fi
else
  bad "T3 mixed GAMES-drive batch exited non-zero"
  tail -n 30 "$T/t3.log" >&2
fi

# T4: FORCE_PER_MODEL_GROW=1 overrides --storage-once and runs full grow-check on every model.
OUT4=$T/out-t4; GLOG4=$T/grow-t4.log
rm -f "$GLOG4"
if FORCE_PER_MODEL_GROW=1 TEST_GROW_LOG="$GLOG4" \
   run_family "$OUT4" --storage-once --models "rg35xx-plus rg35xx-sp rg40xx-h" >"$T/t4.log" 2>&1; then
  glist=$(tr '\n' ' ' <"$GLOG4")
  if [ "$glist" = "rg35xx-plus rg35xx-sp rg40xx-h " ]; then
    ok "T4 FORCE_PER_MODEL_GROW=1 with --storage-once: ran full grow-check 3/3"
  else
    bad "T4 FORCE_PER_MODEL_GROW=1 failed (grow='$glist')"
  fi
else
  bad "T4 FORCE_PER_MODEL_GROW=1 exited non-zero"
fi

# T5: Any 1-byte content diff, mode diff, symlink target diff, wrong hostname, or p2_start geometry shift -> automatic fallback!
for kind in 1byte mode symlink bad-host dup-host no-host p2start; do
  OUTK=$T/out-fault-$kind; GLOGK=$T/grow-$kind.log
  rm -f "$GLOGK"
  if FAULT_MODEL=rg35xx-sp FAULT_KIND=$kind TEST_GROW_LOG="$GLOGK" \
     run_family "$OUTK" --storage-once --models "rg35xx-plus rg35xx-sp" >"$T/fault-$kind.log" 2>&1; then
    glist=$(tr '\n' ' ' <"$GLOGK")
    if [ "$glist" = "rg35xx-plus rg35xx-sp " ] \
       && python3 -I - "$OUTK/pocket-ui-$VERSION-rg35xx-sp.img.xz.receipt.json" <<'PY'
import json, sys
r = json.loads(open(sys.argv[1]).read())
assert r['state'] == 'checked' and r['check']['grow_check'] is True
assert 'grow_check_ref' not in r['check']
PY
    then
      ok "T5-$kind deviation on sibling rg35xx-sp: fail-closed fallback to full per-model grow-check"
    else
      bad "T5-$kind did not fall back (grow='$glist')"
    fi
  else
    bad "T5-$kind run failed unexpectedly"
    tail -n 20 "$T/fault-$kind.log" >&2
  fi
done

# T6: Corrupt partition tables (missing MBR 0x55AA, corrupt GPT CRC32), failing/empty dumpe2fs, unreadable dir -> all fail closed!
FP6=$T/fp6; mkdir -p "$FP6"
python3 -I "$T/make-real-img.py" "$FP6/ok-mbr.img" dos "$VERSION" rg35xx-plus normal
python3 -I "$T/make-real-img.py" "$FP6/bad-mbr.img" dos "$VERSION" rg35xx-sp corrupt-mbr
python3 -I "$T/make-real-img.py" "$FP6/ok-gpt.img" gpt "$VERSION" rp-mini-v2 normal
python3 -I "$T/make-real-img.py" "$FP6/bad-gpt.img" gpt "$VERSION" rp5 corrupt-gpt
t6_ok=1
python3 -I "$REPO/scripts/image/storage-fingerprint.py" fingerprint --img "$FP6/bad-mbr.img" --family H700 --version "$VERSION" --model rg35xx-sp >/dev/null 2>&1 && t6_ok=0
python3 -I "$REPO/scripts/image/storage-fingerprint.py" fingerprint --img "$FP6/bad-gpt.img" --family SM8250 --version "$VERSION" --model rp5 >/dev/null 2>&1 && t6_ok=0
# MBR vs GPT mismatch (same model hostname, different partition scheme) must compare unequal (rc=3)
python3 -I "$T/make-real-img.py" "$FP6/ok-gpt-h700.img" gpt "$VERSION" rg35xx-sp normal
python3 -I "$REPO/scripts/image/storage-fingerprint.py" fingerprint --img "$FP6/ok-mbr.img" --family H700 --version "$VERSION" --model rg35xx-plus --out "$FP6/mbr.json" >/dev/null
python3 -I "$REPO/scripts/image/storage-fingerprint.py" fingerprint --img "$FP6/ok-gpt-h700.img" --family H700 --version "$VERSION" --model rg35xx-sp --out "$FP6/gpt.json" >/dev/null
python3 -I "$REPO/scripts/image/storage-fingerprint.py" compare-json "$FP6/mbr.json" "$FP6/gpt.json" >/dev/null 2>&1 && t6_ok=0
# Failing and empty dumpe2fs must fail closed
FAKE_D2=$T/fake-d2; mkdir -p "$FAKE_D2"
printf '#!/bin/sh\nexit 1\n' >"$FAKE_D2/dumpe2fs"; chmod +x "$FAKE_D2/dumpe2fs"
PATH="$FAKE_D2:$PATH" python3 -I "$REPO/scripts/image/storage-fingerprint.py" fingerprint --img "$FP6/ok-mbr.img" --family H700 --version "$VERSION" --model rg35xx-plus >/dev/null 2>&1 && t6_ok=0
printf '#!/bin/sh\nexit 0\n' >"$FAKE_D2/dumpe2fs"; chmod +x "$FAKE_D2/dumpe2fs"
PATH="$FAKE_D2:$PATH" python3 -I "$REPO/scripts/image/storage-fingerprint.py" fingerprint --img "$FP6/ok-mbr.img" --family H700 --version "$VERSION" --model rg35xx-plus >/dev/null 2>&1 && t6_ok=0
# Unreadable subdirectory (non-root) must fail closed on walk error
if [ "$(id -u)" != 0 ]; then
  UDIR=$FP6/unreadable-tree
  mkdir -p "$UDIR/.pocket-seed/.config/autostart" "$UDIR/secret"
  printf '#!/bin/sh\nNAME=pocket-rg35xx-plus\n' >"$UDIR/.pocket-seed/.config/autostart/pocket-ui-image-defaults"
  printf 'x\n' >"$UDIR/secret/extra"
  chmod 000 "$UDIR/secret"
  python3 -I "$REPO/scripts/image/storage-fingerprint.py" fingerprint --storage-dir "$UDIR" --family H700 --version "$VERSION" --model rg35xx-plus >/dev/null 2>&1 && t6_ok=0
  chmod 755 "$UDIR/secret"
fi
[ "$t6_ok" = 1 ] && ok "T6 corrupt MBR/GPT, MBR-vs-GPT mismatch, failing/empty dumpe2fs, unreadable dir: all fail closed" || bad "T6 fail-closed storage-fingerprint guards"

# T7: Reference model failure in --storage-once batch -> batch fails AND sibling still runs full grow-check (never skips)!
OUT7=$T/out-t7; GLOG7=$T/grow-t7.log
rm -f "$GLOG7"
rc7=0
FAULT_FAIL_MODEL=rg35xx-plus TEST_GROW_LOG="$GLOG7" \
  run_family "$OUT7" --storage-once --models "rg35xx-plus rg35xx-sp" >"$T/t7.log" 2>&1 || rc7=$?
glist7=$(tr '\n' ' ' <"$GLOG7" 2>/dev/null || true)
if [ "$rc7" != 0 ] && [ "$glist7" = "rg35xx-sp " ]; then
  ok "T7 failed reference model: batch exits non-zero and sibling rg35xx-sp runs full grow-check"
else
  bad "T7 failed reference model guard (rc=$rc7 grow='$glist7')"
fi

# T8: Direct check-image-family.sh with forged/assembled/missing ref receipt OR tampered sibling -> falls back to full grow-check!
OUT8=$T/out-t8; mkdir -p "$OUT8"
REF_IMG="$OUT2/pocket-ui-$VERSION-rg35xx-plus.img.xz"
SIB_IMG="$OUT2/pocket-ui-$VERSION-rg35xx-sp.img.xz"
cp "$REF_IMG" "$OUT2/pocket-ui-$VERSION-rg35xx-plus.txt" "$OUT2/pocket-ui-$VERSION-rg35xx-plus.img.xz.receipt.json" \
   "$OUT2/pocket-ui-$VERSION-rg35xx-plus.img.xz.check.log" "$OUT8/"
cp "$SIB_IMG" "$OUT2/pocket-ui-$VERSION-rg35xx-sp.txt" "$OUT8/"
(cd "$OUT8" && shasum -a 256 "pocket-ui-$VERSION-rg35xx-plus.img.xz" "pocket-ui-$VERSION-rg35xx-plus.txt" \
   "pocket-ui-$VERSION-rg35xx-sp.img.xz" "pocket-ui-$VERSION-rg35xx-sp.txt" >SHA256SUMS)
REF_SHA=$(python3 -I -c "import json; print(json.load(open('$OUT8/pocket-ui-$VERSION-rg35xx-plus.img.xz.receipt.json'))['check']['storage']['canonical_sha256'])")

# 8a: Missing ref receipt -> ignores POCKET_GROW_CHECK_REF_SHA256 and runs full grow-check.
GLOG8A=$T/grow-t8a.log; rm -f "$GLOG8A"
CHECK_WORK=$T/cw8a TEST_GROW_LOG="$GLOG8A" \
  POCKET_GROW_CHECK_REF_SHA256="$REF_SHA" POCKET_GROW_CHECK_REF_MODEL="rg35xx-plus" \
  POCKET_GROW_CHECK_REF_RECEIPT="$OUT8/does-not-exist.receipt.json" \
  sh "$REPO/scripts/check-image-family.sh" "$OUT8/pocket-ui-$VERSION-rg35xx-sp.img.xz" >"$T/t8a.log" 2>&1
# 8b: Assembled-only ref receipt -> ignores ref and runs full grow-check.
cp "$OUT8/pocket-ui-$VERSION-rg35xx-plus.img.xz.receipt.json" "$OUT8/ref-good.receipt.json"
python3 -I "$REPO/scripts/image/receipt.py" assemble "$OUT8/pocket-ui-$VERSION-rg35xx-plus.img.xz" --version "$VERSION" >/dev/null
GLOG8B=$T/grow-t8b.log; rm -f "$GLOG8B"
CHECK_WORK=$T/cw8b TEST_GROW_LOG="$GLOG8B" \
  POCKET_GROW_CHECK_REF_SHA256="$REF_SHA" POCKET_GROW_CHECK_REF_MODEL="rg35xx-plus" \
  sh "$REPO/scripts/check-image-family.sh" "$OUT8/pocket-ui-$VERSION-rg35xx-sp.img.xz" >"$T/t8b.log" 2>&1
# Restore good ref receipt, then tamper sibling .img.xz (1-byte STORAGE diff) while still passing valid ref receipt ->
# host ref verification passes, container grow-check-gate.sh catches hash mismatch and runs full grow-check!
mv "$OUT8/ref-good.receipt.json" "$OUT8/pocket-ui-$VERSION-rg35xx-plus.img.xz.receipt.json"
python3 -I "$T/make-real-img.py" "$T/tampered-sp.img" dos "$VERSION" rg35xx-sp 1byte
xz -1 -c "$T/tampered-sp.img" >"$OUT8/pocket-ui-$VERSION-rg35xx-sp.img.xz"
(cd "$OUT8" && shasum -a 256 "pocket-ui-$VERSION-rg35xx-plus.img.xz" "pocket-ui-$VERSION-rg35xx-plus.txt" \
   "pocket-ui-$VERSION-rg35xx-sp.img.xz" "pocket-ui-$VERSION-rg35xx-sp.txt" >SHA256SUMS)
GLOG8C=$T/grow-t8c.log; rm -f "$GLOG8C"
CHECK_WORK=$T/cw8c TEST_GROW_LOG="$GLOG8C" \
  POCKET_GROW_CHECK_REF_SHA256="$REF_SHA" POCKET_GROW_CHECK_REF_MODEL="rg35xx-plus" \
  sh "$REPO/scripts/check-image-family.sh" "$OUT8/pocket-ui-$VERSION-rg35xx-sp.img.xz" >"$T/t8c.log" 2>&1
if [ "$(tr '\n' ' ' <"$GLOG8A")" = "rg35xx-sp " ] \
   && [ "$(tr '\n' ' ' <"$GLOG8B")" = "rg35xx-sp " ] \
   && [ "$(tr '\n' ' ' <"$GLOG8C")" = "rg35xx-sp " ] \
   && grep -q 'STORAGE canonical sha256 differs from rg35xx-plus' "$T/t8c.log"; then
  ok "T8 direct check-image-family.sh: missing ref, assembled-only ref, and post-assembly tampered sibling all fall back to full grow-check"
else
  bad "T8 direct check-image-family.sh guards failed"
fi

# T9: SM8250 GPT path (scripts/check-image.sh -> scripts/image/check.sh -> grow-check-gate.sh):
# rp-mini-v2 (pocket-mini-v2) -> rp5 (pocket-rp5) reuses grow-check; 1-byte diff on flip2 falls back to full grow-check!
OUT9=$T/out-t9; mkdir -p "$OUT9"
python3 -I "$T/make-real-img.py" "$T/sm-mini.img" gpt "$VERSION" rp-mini-v2 normal
python3 -I "$T/make-real-img.py" "$T/sm-rp5.img" gpt "$VERSION" rp5 normal
python3 -I "$T/make-real-img.py" "$T/sm-flip2.img" gpt "$VERSION" flip2 1byte
for pair in "rp-mini-v2:$T/sm-mini.img" "rp5:$T/sm-rp5.img" "flip2:$T/sm-flip2.img"; do
  m=${pair%%:*}; src=${pair#*:}
  xz -1 -c "$src" >"$OUT9/pocket-ui-$VERSION-$m.img.xz"
  printf 'notes %s\n' "$m" >"$OUT9/pocket-ui-$VERSION-$m.txt"
done
(cd "$OUT9" && shasum -a 256 pocket-ui-"$VERSION"-*.img.xz pocket-ui-"$VERSION"-*.txt >SHA256SUMS)
cp "$OUT9/SHA256SUMS" "$OUT9/SHA256SUMS-images"
GLOG9=$T/grow-t9.log; rm -f "$GLOG9"
CHECK_WORK=$T/cw9 TEST_GROW_LOG="$GLOG9" \
  sh "$REPO/scripts/check-image.sh" "$OUT9/pocket-ui-$VERSION-rp-mini-v2.img.xz" --version "$VERSION" >"$T/t9-ref.log" 2>&1
SM_REF_SHA=$(python3 -I -c "import json; print(json.load(open('$OUT9/pocket-ui-$VERSION-rp-mini-v2.img.xz.receipt.json'))['check']['storage']['canonical_sha256'])")
CHECK_WORK=$T/cw9 TEST_GROW_LOG="$GLOG9" \
  POCKET_GROW_CHECK_REF_SHA256="$SM_REF_SHA" POCKET_GROW_CHECK_REF_MODEL="rp-mini-v2" \
  sh "$REPO/scripts/check-image.sh" "$OUT9/pocket-ui-$VERSION-rp5.img.xz" --version "$VERSION" >"$T/t9-rp5.log" 2>&1
CHECK_WORK=$T/cw9 TEST_GROW_LOG="$GLOG9" \
  POCKET_GROW_CHECK_REF_SHA256="$SM_REF_SHA" POCKET_GROW_CHECK_REF_MODEL="rp-mini-v2" \
  sh "$REPO/scripts/check-image.sh" "$OUT9/pocket-ui-$VERSION-flip2.img.xz" --version "$VERSION" >"$T/t9-flip2.log" 2>&1
glist9=$(tr '\n' ' ' <"$GLOG9")
if [ "$glist9" = "rp-mini-v2 flip2 " ] \
   && python3 -I "$REPO/scripts/image/receipt.py" release "$OUT9" --tag "v$VERSION" >/dev/null \
   && python3 -I "$REPO/scripts/image/receipt.py" verify "$OUT9" --tag "v$VERSION" >/dev/null \
   && python3 -I - "$OUT9" "$VERSION" "$SM_REF_SHA" <<'PY'
import json, sys
out, ver, ref_sha = sys.argv[1], sys.argv[2], sys.argv[3]
r_rp5 = json.loads(open(f'{out}/pocket-ui-{ver}-rp5.img.xz.receipt.json').read())
r_fl2 = json.loads(open(f'{out}/pocket-ui-{ver}-flip2.img.xz.receipt.json').read())
assert r_rp5['check']['grow_check_ref'] == {'model': 'rp-mini-v2', 'storage_sha256': ref_sha}
assert 'grow_check_ref' not in r_fl2['check']
PY
then
  ok "T9 SM8250 GPT path (check-image.sh): rp5 reused rp-mini-v2 grow-check, 1-byte-diff flip2 fell back, release verified"
else
  bad "T9 SM8250 GPT path failed (grow='$glist9')"
fi

# T10: Production check-h700.sh and check.sh both wire grow-check-gate.sh and pass --storage-once help.
if grep -q 'grow-check-gate\.sh' "$ROOT/scripts/image/check-h700.sh" \
   && grep -q 'run_storage_grow_check ' "$ROOT/scripts/image/check-h700.sh" \
   && grep -q 'grow-check-gate\.sh' "$ROOT/scripts/image/check.sh" \
   && grep -q 'run_storage_grow_check ' "$ROOT/scripts/image/check.sh" \
   && sh "$ROOT/scripts/make-image-family.sh" --help | grep -q -- '--storage-once'; then
  ok "T10 production wiring: check-h700.sh, check.sh, and make-image-family.sh --help wired cleanly"
else
  bad "T10 production wiring check failed"
fi

# T11: Hardened storage-fingerprint.py catches P1 partition geometry diffs (MBR & GPT), extended
# dumpe2fs geometry diffs (reserved blocks / RAID stride / stripe width), hardlink identity diffs
# (in both directory trees and real ext4 p2 images), and CRLF line endings on NAME=.
FP11=$T/fp11; mkdir -p "$FP11"
if python3 -I - "$REPO/scripts/image/storage-fingerprint.py" "$FP11" "$VERSION" <<'PY11'
import importlib.util, json, os, shutil, subprocess, sys
from pathlib import Path

sf_path, work, ver = Path(sys.argv[1]), Path(sys.argv[2]), sys.argv[3]
spec = importlib.util.spec_from_file_location('sf', sf_path)
sf = importlib.util.module_from_spec(spec)
spec.loader.exec_module(sf)

mke2fs = shutil.which('mke2fs') or '/usr/sbin/mke2fs'
sfdisk = shutil.which('sfdisk') or '/usr/sbin/sfdisk'

def mk_tree(dst: Path, model: str, crlf=False, hardlink=False):
    host = 'pocket-mini-v2' if model == 'rp-mini-v2' else f'pocket-{model}'
    (dst / '.pocket-seed/.config/autostart').mkdir(parents=True)
    (dst / 'pocket-ui').mkdir(parents=True)
    eol = '\r\n' if crlf else '\n'
    (dst / '.pocket-seed/.config/autostart/pocket-ui-image-defaults').write_bytes(
        f'#!/bin/sh\nNAME={host}{eol}UPDATES=off\n'.encode('utf-8')
    )
    a = dst / 'pocket-ui/a.bin'
    b = dst / 'pocket-ui/b.bin'
    a.write_bytes(b'shared-payload-bytes')
    if hardlink:
        os.link(a, b)
    else:
        b.write_bytes(b'shared-payload-bytes')

def mk_ext4(src: Path, p2: Path, extra_args=()):
    subprocess.run(
        [mke2fs, '-q', '-F', '-t', 'ext4', '-b', '4096', '-L', 'STORAGE',
         '-U', '11111111-2222-3333-4444-555555555555',
         *extra_args, '-d', str(src), str(p2), '1024'],
        check=True, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
    )

def mk_img(p2: Path, img: Path, scheme: str, p1_start=64, p1_size=1984, p1_type=None, p2_start=2048):
    total = p2_start + 8192 + (64 if scheme == 'gpt' else 0)
    with img.open('wb') as f:
        f.truncate(total * 512)
    if scheme == 'gpt':
        t1 = p1_type or 'EBD0A0A2-B9E5-4433-87C0-68B6B72699C7'
        s = (
            'label: gpt\nfirst-lba: 34\n'
            f'start={p1_start}, size={p1_size}, type={t1}, name="system"\n'
            f'start={p2_start}, size=8192, type=0FC63DAF-8483-4772-8E79-3D69D8477DE4, name="storage"\n'
        )
    else:
        t1 = p1_type or 'c'
        s = (
            'label: dos\n'
            f'start={p1_start}, size={p1_size}, type={t1}, bootable\n'
            f'start={p2_start}, size=8192, type=83\n'
        )
    subprocess.run([sfdisk, '-q', str(img)], input=s, text=True, check=True, stdout=subprocess.DEVNULL)
    with img.open('r+b') as dst, p2.open('rb') as src:
        dst.seek(p2_start * 512)
        shutil.copyfileobj(src, dst)

# 1. Strict LF-only NAME= normalization: CRLF must fail closed, never match LF!
t_lf = work / 'tree-lf'; mk_tree(t_lf, 'rg35xx-plus', crlf=False)
t_crlf = work / 'tree-crlf'; mk_tree(t_crlf, 'rg35xx-sp', crlf=True)
fp_lf = sf.fingerprint_storage_dir(t_lf, 'H700', ver, 'rg35xx-plus')
fp_crlf = sf.fingerprint_storage_dir(t_crlf, 'H700', ver, 'rg35xx-sp')
assert fp_lf['ok'] is True, fp_lf
assert fp_crlf['ok'] is False and 'CRLF' in fp_crlf['error'], fp_crlf

# 2. Hardlink identity (nlink > 1) in directory mode AND real ext4 p2 mode!
t_hl1 = work / 'tree-hl1'; mk_tree(t_hl1, 'rg35xx-plus', hardlink=True)
t_hl2 = work / 'tree-hl2'; mk_tree(t_hl2, 'rg35xx-sp', hardlink=True)
t_sep = work / 'tree-sep'; mk_tree(t_sep, 'rg40xx-h', hardlink=False)
f_hl1 = sf.fingerprint_storage_dir(t_hl1, 'H700', ver, 'rg35xx-plus')
f_hl2 = sf.fingerprint_storage_dir(t_hl2, 'H700', ver, 'rg35xx-sp')
f_sep = sf.fingerprint_storage_dir(t_sep, 'H700', ver, 'rg40xx-h')
eq_hl, diffs_hl = sf.compare_fingerprints(f_hl1, f_hl2)
assert eq_hl, diffs_hl
assert f_hl1['entries']['pocket-ui/a.bin']['hardlink_group'] == 'pocket-ui/a.bin'
assert f_hl1['entries']['pocket-ui/b.bin']['hardlink_group'] == 'pocket-ui/a.bin'
eq_sep, diffs_sep = sf.compare_fingerprints(f_hl1, f_sep)
assert not eq_sep and any('hardlink_group' in d for d in diffs_sep), diffs_sep

p2_hl1 = work / 'p2-hl1.ext4'; mk_ext4(t_hl1, p2_hl1)
p2_hl2 = work / 'p2-hl2.ext4'; mk_ext4(t_hl2, p2_hl2)
p2_sep = work / 'p2-sep.ext4'; mk_ext4(t_sep, p2_sep)
fp_p2_hl1 = sf.fingerprint_p2_and_dir(p2_hl1, None, 'H700', ver, 'rg35xx-plus')
fp_p2_hl2 = sf.fingerprint_p2_and_dir(p2_hl2, None, 'H700', ver, 'rg35xx-sp')
fp_p2_sep = sf.fingerprint_p2_and_dir(p2_sep, None, 'H700', ver, 'rg40xx-h')
eq_p2_hl, d_p2_hl = sf.compare_fingerprints(fp_p2_hl1, fp_p2_hl2)
assert eq_p2_hl, d_p2_hl
assert fp_p2_hl1['entries']['pocket-ui/b.bin']['hardlink_group'] == 'pocket-ui/a.bin'
eq_p2_sep, d_p2_sep = sf.compare_fingerprints(fp_p2_hl1, fp_p2_sep)
assert not eq_p2_sep and any('hardlink_group' in d for d in d_p2_sep), d_p2_sep

# 3. Full partition geometry: changing P1 size/type while keeping P2 identical MUST fail equality!
img_mbr_ref = work / 'mbr-ref.img'; mk_img(p2_hl1, img_mbr_ref, 'dos', p1_start=64, p1_size=1984, p1_type='c')
img_mbr_p1 = work / 'mbr-p1diff.img'; mk_img(p2_hl2, img_mbr_p1, 'dos', p1_start=64, p1_size=1900, p1_type='c')
fp_mbr_ref = sf.fingerprint_image(img_mbr_ref, None, None, 'H700', ver, 'rg35xx-plus')
fp_mbr_p1 = sf.fingerprint_image(img_mbr_p1, None, None, 'H700', ver, 'rg35xx-sp')
assert fp_mbr_ref['ok'] and fp_mbr_p1['ok']
assert fp_mbr_ref['geometry']['partition_table']['p1_size'] == 1984
eq_p1, d_p1 = sf.compare_fingerprints(fp_mbr_ref, fp_mbr_p1)
assert not eq_p1 and any('geometry.partition_table' in d for d in d_p1), d_p1

img_gpt_ref = work / 'gpt-ref.img'; mk_img(p2_hl1, img_gpt_ref, 'gpt', p1_start=64, p1_size=1984)
img_gpt_p1 = work / 'gpt-p1diff.img'; mk_img(p2_hl2, img_gpt_p1, 'gpt', p1_start=128, p1_size=1920)
fp_gpt_ref = sf.fingerprint_image(img_gpt_ref, None, None, 'SM8250', ver, 'rg35xx-plus')
fp_gpt_p1 = sf.fingerprint_image(img_gpt_p1, None, None, 'SM8250', ver, 'rg35xx-sp')
eq_gp1, d_gp1 = sf.compare_fingerprints(fp_gpt_ref, fp_gpt_p1)
assert not eq_gp1 and any('geometry.partition_table' in d for d in d_gp1), d_gp1

# 4. Extended dumpe2fs fields: reserved block %, RAID stride/stripe width MUST fail equality!
p2_rsv = work / 'p2-rsv.ext4'; mk_ext4(t_hl2, p2_rsv, extra_args=('-m', '10'))
p2_raid = work / 'p2-raid.ext4'; mk_ext4(t_hl2, p2_raid, extra_args=('-E', 'stride=2,stripe_width=4'))
fp_rsv = sf.fingerprint_p2_and_dir(p2_rsv, None, 'H700', ver, 'rg35xx-sp')
fp_raid = sf.fingerprint_p2_and_dir(p2_raid, None, 'H700', ver, 'rg35xx-sp')
assert fp_rsv['ok'] and fp_raid['ok']
assert fp_raid['geometry']['superblock'].get('RAID stride') == '2'
assert fp_raid['geometry']['superblock'].get('RAID stripe width') == '4'
eq_rsv, d_rsv = sf.compare_fingerprints(fp_p2_hl1, fp_rsv)
assert not eq_rsv and any('geometry.superblock' in d for d in d_rsv), d_rsv
eq_raid, d_raid = sf.compare_fingerprints(fp_p2_hl1, fp_raid)
assert not eq_raid and any('geometry.superblock' in d for d in d_raid), d_raid
PY11
then
  ok "T11 storage-fingerprint.py hardening: P1+P2 geometry, extended dumpe2fs (reserved/RAID stride+stripe), ext4+dir hardlinks, strict LF-only NAME="
else
  bad "T11 storage-fingerprint.py hardening assertions failed"
fi

echo "test-image-storage-once: $pass passed, $fail failed"
[ "$fail" -eq 0 ]
