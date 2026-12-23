#!/bin/sh
# Installs pocket-ui on a ROCKNIX card that is already in use (Retroid Pocket Mini V2, ROCKNIX SM8250; the Pocket 5,
# Flip 2 and first Mini on the same image, the SM8550 handhelds, the Anbernic H700 models of ROCKNIX's H700 image and
# the handhelds of ROCKNIX's RK3566 image with a profile are experimental, docs/DEVICES.md). Run it on the
# device as root, from the unpacked package (README.txt):
#
#   sh install.sh             checks, installs, then restarts the interface: pocket-ui comes up
#   sh install.sh --check     only the checks; nothing changes
#   sh install.sh --check-installed   checks, then exit 0 if complete or 3 if install/repair is needed
#   sh install.sh --no-restart   installs, but pocket-ui only comes up at the next start of the device
#   --allow-untested-rocknix  a ROCKNIX older than the tested one, if pocket-ui's own check passes (newer ones need no option)
#   --allow-other-device      another SM8250 device than these (untested, unknown to pocket-ui; never for an H700 or RK3566 one)
#
# What it writes, and only after every check passed: /storage/pocket-ui/ (the programs, as the updater lays them out)
# and, in /storage/.config/system.d, the start entry essway.service.d/10-pocket-ui.conf, which makes ROCKNIX start
# pocket-ui instead of EmulationStation, and the boot screen pocket-splash.service with its link in
# sysinit.target.wants/ (docs/BOOT-SPLASH.md). Nothing on /flash, nothing of ROCKNIX's system, no bootloader. Running it again is safe:
# what is already in place stays. uninstall.sh takes it out again.
#
# Tests: deploy/package/test-package.sh (a fake root; POCKETUI_INSTALL_ROOT, POCKETUI_MODEL_FILE are for it).
set -u
HERE=$(cd "$(dirname "$0")" && pwd)
R=${POCKETUI_INSTALL_ROOT:-}
# The ROCKNIX version this release was tested on. Newer ones are accepted (pocket-ui's check still has to pass); older ones are not.
TESTED_ROCKNIX="20261001"
MODEL_WANTED="Retroid Pocket Mini V2"
# The Mini V2's siblings on the same ROCKNIX SM8250 image, as their device trees name them (src/device.rs): pocket-ui
# knows them. The project has played on the Odin 2 Mini (below); the others have not been tried.
MODELS_EXPERIMENTAL="Retroid Pocket Classic|Retroid Pocket Classic Rev Q|Retroid Pocket Classic 6 Rev Q|Retroid Pocket 5|Retroid Pocket 5 Visionox|Retroid Pocket Flip2|Retroid Pocket Flip2 Visionox|Retroid Pocket Mini|Retroid Pocket 6|Retroid Pocket 6 TOP-DPAD|Retroid Pocket Nova|AYN Odin 2|AYN Odin 2 Mini|AYN Odin 2 Portal"
# Experimental models the project has played on (docs/DEVICES.md, the 🎮 rows): the note says so.
MODELS_PLAYED="AYN Odin 2 Mini|Anbernic RG35XX Plus|Anbernic RG35XX SP"
# The Anbernic models of ROCKNIX's H700 image that pocket-ui has a profile for (src/device.rs H700_BOARDS; a test keeps the
# two in step).
MODELS_H700="Anbernic RG28XX|Anbernic RG35XX 2024|Anbernic RG35XX Plus|Anbernic RG35XX H|Anbernic RG35XX Pro|Anbernic RG35XX SP|Anbernic RG40XX H|Anbernic RG40XX V|Anbernic RG34XX|Anbernic RG34XX-SP|Anbernic RG-SP|Anbernic RG CubeXX"
# The models of ROCKNIX's RK3566 image pocket-ui has a profile for: the RG DS Plus (src/device.rs Model::RgDsPlus, its two
# screens) and the one-screen handhelds of src/device_model.rs RK3566_BOARDS, in that order (a test keeps them in step), by
# their device tree's model: the MiniLoong Pocket 1 runs AURKNIX (a ROCKNIX fork), whose tree calls it "MINILOONG Pocket1";
# the RGB10 Max 3's and X55's trees say "Powkiddy RGB10MAX3" and "Powkiddy x55".
MODELS_RK3566="Anbernic RG DS Plus|Anbernic RG353M|Anbernic RG353P|Anbernic RG353PS|Anbernic RG353V|Anbernic RG353VS|Anbernic RG503|Powkiddy RGB30|Powkiddy RGB20SX|Powkiddy RK2023|Anbernic RG ARC-D|Anbernic RG ARC-S|Powkiddy RGB10MAX3|Powkiddy RGB20 Pro|MINILOONG Pocket1|Powkiddy x55"
# The models of ROCKNIX's RK3326 image pocket-ui has a profile for (src/device_model.rs RK3326_BOARDS; the same test).
MODELS_RK3326="Game Console R36S|BatleXP G350|Generic EE clone|Powkiddy RGB20S|Powkiddy RGB10X"
# The model of ROCKNIX's RK3576 image (src/device.rs Model::RgVitaPro, its only handheld; the same test).
MODELS_RK3576="Anbernic RG Vita Pro"
MODEL_FILE=${POCKETUI_MODEL_FILE:-$R/sys/firmware/devicetree/base/model}
APP=$R/storage/pocket-ui
DROPIN_DIR=$R/storage/.config/system.d/essway.service.d
DROPIN=$DROPIN_DIR/10-pocket-ui.conf
UNITS=$R/storage/.config/system.d
SPLASH=$UNITS/pocket-splash.service
SPLASH_LINK=$UNITS/sysinit.target.wants/pocket-splash.service
ES_ONLY=$R/tmp/pocket-ui.es-only
F=$HERE/files

CHECK_ONLY=0 CHECK_INSTALLED=0 RESTART=1 ANY_ROCKNIX=0 ANY_DEVICE=0
for a in "$@"; do
  case $a in
    --check) CHECK_ONLY=1 ;;
    --check-installed) CHECK_ONLY=1 CHECK_INSTALLED=1 ;;
    --no-restart) RESTART=0 ;;
    --allow-untested-rocknix) ANY_ROCKNIX=1 ;;
    --allow-other-device) ANY_DEVICE=1 ;;
    -h | --help) sed -n '2,15p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
    *) echo "unknown option: $a (see sh install.sh --help)" >&2; exit 2 ;;
  esac
done

say() { printf '%s\n' "$@"; }
ok() { say "  ok    $*"; }
note() { say "  note  $*"; }
STAGE=
die() {
  say "" "NOT INSTALLED: $*" >&2
  [ -z "$STAGE" ] || rm -rf "$STAGE"
  say "Nothing of ROCKNIX was changed; EmulationStation stays as it was." >&2
  exit 1
}
field() { sed -n "s/^$1=\"\{0,1\}\([^\"]*\)\"\{0,1\}\$/\1/p" "$2" 2>/dev/null | head -1; }
durable() { sync || die "cannot finish writing the install to the SD card"; }
atomic_link() {
  rm -f "$2.new-link" && ln -s "$1" "$2.new-link" && mv -Tf "$2.new-link" "$2"
}

[ -f "$F/VERSION" ] || die "files/VERSION is missing: unpack the whole package and run install.sh from its folder"
VERSION=$(cat "$F/VERSION")
say "pocket-ui $VERSION for ROCKNIX (Retroid Pocket Mini V2; Pocket 5, Flip 2, Mini, Pocket 6, Nova, Odin 2, Anbernic H700 handhelds, RG DS Plus: experimental)"
say "== checks (nothing is changed yet)"

# The package itself: every file there and as built.
[ -n "$R" ] || [ "$(id -u)" = 0 ] || die "run it as root (ROCKNIX's SSH login is root)"
(cd "$F" && sha256sum -c SHA256SUMS >/dev/null 2>&1) || die "the package is damaged or incomplete (files/SHA256SUMS does not match); download and unpack it again"
ok "package complete (files/SHA256SUMS)"
# The licence texts travel with the programs (scripts/licence-files.sh); a package without them is not complete.
LIC=$HERE/licences
for f in LICENSE NOTICE.md FONTS-OFL.txt THIRD-PARTY-CRATES.md THIRD-PARTY-LICENSES.txt; do
  [ -s "$LIC/$f" ] || die "licences/$f is missing from the package: unpack the whole package and run install.sh from its folder"
done

# The system: ROCKNIX SM8250/SM8550/H700/RK3566/RK3326/RK3576 on aarch64; only the Mini V2 has hardware verification.
OSR=$R/etc/os-release
[ -f "$OSR" ] || die "no /etc/os-release: this is not ROCKNIX"
[ "$(field OS_NAME "$OSR")" = ROCKNIX ] || die "this system is $(field OS_NAME "$OSR" || echo unknown), not ROCKNIX"
dev=$(field HW_DEVICE "$OSR") arch=$(field HW_ARCH "$OSR") ver=$(field OS_VERSION "$OSR")
{ [ "$dev" = SM4450 ] || [ "$dev" = SM8250 ] || [ "$dev" = SM8550 ] || [ "$dev" = H700 ] || [ "$dev" = RK3566 ] || [ "$dev" = RK3326 ] || [ "$dev" = RK3576 ]; } && [ "$arch" = aarch64 ] || die "this is ROCKNIX for $dev/$arch; pocket-ui needs ROCKNIX for SM4450, SM8250, SM8550, H700, RK3566, RK3326 or RK3576 (aarch64)"
# ROCKNIX versions are dates (20261001). The tested one and any newer one go ahead (the compatibility check below is the
# real contract and still blocks); an older one is asked to update first.
case $ver in *[!0-9]* | '') vernum=0 ;; *) vernum=$ver ;; esac
if [ "$ver" = "$TESTED_ROCKNIX" ]; then
  ok "ROCKNIX $ver for $dev (played on: Mini V2, Odin 2 Mini, RG35XX Plus; other devices experimental)"
elif [ "$vernum" -gt "$TESTED_ROCKNIX" ] 2>/dev/null; then
  ok "ROCKNIX $ver for $dev"
  note "tested with ROCKNIX $TESTED_ROCKNIX; your ROCKNIX is newer. pocket-ui's compatibility check passed, so it goes ahead"
elif [ $ANY_ROCKNIX = 1 ]; then
  note "ROCKNIX $ver is older than the tested $TESTED_ROCKNIX; allowed by --allow-untested-rocknix"
else
  die "this ROCKNIX ($ver) is older than the one pocket-ui was tested with ($TESTED_ROCKNIX). Please update ROCKNIX first (its own updater, or a fresh image from rocknix.org), then run this again"
fi
# ROCKNIX after 20261202 draws with KWin instead of sway, and pocket-ui needs sway unless the package carries
# pocket-kwin (src/os_compat.rs KWIN_FINDING): said plainly here, before anything is copied.
if [ ! -e "$R/usr/bin/sway" ] && [ -e "$R/usr/bin/kwin_wayland" ] && [ ! -f "$F/pocket-kwin" ]; then
  die "This ROCKNIX release ($ver) uses a new display system that pocket-ui doesn't support yet. Please use ROCKNIX 20261202, or flash the pocket-ui OS SD card from https://pocketui.xyz/install."
fi
model=$(tr -d '\000' <"$MODEL_FILE" 2>/dev/null)
experimental=0
case "|$MODELS_EXPERIMENTAL|" in *"|$model|"*) [ -n "$model" ] && experimental=1 ;; esac
if [ "$dev" = SM4450 ]; then
  case $model in "Retroid Pocket Classic" | "Retroid Pocket Classic Rev Q" | "Retroid Pocket Classic 6 Rev Q") ;;
    *) die "this SM4450 model has no supported Retroid Pocket Classic profile" ;; esac
fi
if [ "$dev" = H700 ]; then
  experimental=0
  # An H700 handheld needs its own profile (screen size, buttons, what it has): no profile, no install, whatever the option.
  case "|$MODELS_H700|" in *"|$model|"*) [ -n "$model" ] && experimental=1 ;; esac
  if [ $experimental = 0 ]; then
    die "this H700 handheld is '${model:-unknown}'; pocket-ui knows the Anbernic RG28XX, RG34XX, RG34XX-SP, RG35XX (2024, Plus, H, Pro, SP), RG40XX (H, V), RG-SP and RG CubeXX. Another model has no profile yet, so nothing is installed"
  fi
fi
if [ "$dev" = RK3566 ]; then
  experimental=0
  # Many handhelds share ROCKNIX's RK3566 image; pocket-ui has a profile for these (screen size, buttons, what each has).
  case "|$MODELS_RK3566|" in *"|$model|"*) [ -n "$model" ] && experimental=1 ;; esac
  [ $experimental = 1 ] || die "this RK3566 handheld is '${model:-unknown}'; pocket-ui knows the Anbernic RG353 (M, P, PS, V, VS), RG503, RG ARC (D, S) and RG DS Plus and the Powkiddy RGB30, RGB20SX, RGB20 Pro, RGB10 Max 3, RK2023 and X55 on this image (not the first RG DS), and the MiniLoong Pocket 1 on AURKNIX. Another model has no profile yet, so nothing is installed"
fi
if [ "$dev" = RK3326 ]; then
  experimental=0
  # ROCKNIX's RK3326 images start many handhelds; pocket-ui has a profile for these, each on its own tree (the card sets it).
  case "|$MODELS_RK3326|" in *"|$model|"*) [ -n "$model" ] && experimental=1 ;; esac
  [ $experimental = 1 ] || die "this RK3326 handheld is '${model:-unknown}'; pocket-ui knows the R36S, the BatleXP G350, EE clones and the Powkiddy RGB20S and RGB10X on this image (ROCKNIX's device trees for them). Another model has no profile yet, so nothing is installed"
fi
if [ "$dev" = RK3576 ]; then
  experimental=0
  case "|$MODELS_RK3576|" in *"|$model|"*) [ -n "$model" ] && experimental=1 ;; esac
  [ $experimental = 1 ] || die "this RK3576 handheld is '${model:-unknown}'; pocket-ui knows the Anbernic RG Vita Pro on this image. Another model has no profile yet, so nothing is installed"
fi
if [ "$model" = "$MODEL_WANTED" ]; then
  ok "device: $model"
elif [ $experimental = 1 ]; then
  case "|$MODELS_PLAYED|" in
    *"|$model|"*) note "device: $model, experimental: the project has played on this model, but not everything is proven there. If something doesn't work, Settings -> System -> About -> Report a problem" ;;
    *) note "device: $model, experimental: pocket-ui hasn't been tested on one yet. Most things should work; if something doesn't, Settings -> System -> About -> Report a problem" ;;
  esac
elif [ $ANY_DEVICE = 1 ]; then
  note "device: ${model:-unknown}, not the $MODEL_WANTED; allowed by --allow-other-device"
else
  die "this device is '${model:-unknown}'; pocket-ui is made for the $MODEL_WANTED (and, experimental, the Retroid Pocket 5, Flip 2, first Mini, Pocket 6, Nova, Odin 2, the Anbernic H700 models and the RG DS Plus; --allow-other-device tries another SM8250 one anyway)"
fi

# ROCKNIX's interface unit, which the drop-in takes over, and the fallback to EmulationStation.
[ -f "$R/usr/lib/systemd/system/essway.service" ] || die "ROCKNIX's essway.service is missing"
[ -x "$R/usr/bin/start_es.sh" ] || die "/usr/bin/start_es.sh is missing (pocket-ui falls back to EmulationStation with it)"
[ "$(systemctl is-enabled essway 2>/dev/null)" != masked ] || die "essway is masked (ROCKNIX desktop mode?); switch back to the normal interface first"
[ -d "$R/storage/.config/system.d" ] || die "/storage/.config/system.d is missing: start ROCKNIX normally once (its first start sets it up), then run this again"
[ ! -d "$R/storage/.pocket-seed" ] || die "this card still finishes setting up the pocket-ui SD image: restart the device once, then run this again"
ok "essway.service, start_es.sh, /storage/.config/system.d"

# Room on /storage: the programs once more next to an older version, and some to spare.
# Only Xbox-capable hardware matching src/hakux.rs::supported (and src/device.rs::identify) carries hakuX:
# check known board compatibles first (matching Rust `by_compatible`), then fall back to `model` and RG556's panel node.
want_hakux=0
dt_dir="$R/sys/firmware/devicetree/base"
dt_compat=$(tr '\000' '\n' <"$dt_dir/compatible" 2>/dev/null)
dt_matched=0
dt_old_ifs=$IFS
IFS='
'
for dt_c in $dt_compat; do
  case "$dt_c" in
    retroidpocket,rpmini|retroidpocket,rpminiv2|retroidpocket,rp5|retroidpocket,rpflip2|retroidpocket,rp6|retroidpocket,rpnova|ayn,odin2|ayn,odin2mini|ayn,odin2portal)
      want_hakux=1; dt_matched=1; break ;;
    retroid,pocket-classic|anbernic,rg-ds-plus)
      want_hakux=0; dt_matched=1; break ;;
  esac
done
IFS=$dt_old_ifs
if [ "$dt_matched" = 0 ] && printf '%s\n' "$dt_compat" | grep -Eq '^(qcom,sm4450|rockchip,rk356[68]|rockchip,rk3326)$|sun50i-h700'; then
  dt_matched=1
fi
if [ "$dt_matched" = 0 ]; then
  case "${model% Visionox}" in
    "Retroid Pocket Mini"|"Retroid Pocket Mini V2"|"Retroid Pocket 5"|"Retroid Pocket Flip2"|"Retroid Pocket 6"|"Retroid Pocket 6 TOP-DPAD"|"Retroid Pocket Nova"|"AYN Odin 2"|"AYN Odin 2 Mini"|"AYN Odin 2 Portal"|"Anbernic RG556")
      want_hakux=1 ;;
    "Spreadtrum UMS9620"*)
      [ -d "$dt_dir/lcds/lcd_ch13721b_gvo548_truly_mipi_fhd" ] && want_hakux=1 ;;
    *)
      if printf '%s\n' "$dt_compat" | grep -Eq '^sprd,ums9620(-2h10)?$' && [ -d "$dt_dir/lcds/lcd_ch13721b_gvo548_truly_mipi_fhd" ]; then
        want_hakux=1
      fi ;;
  esac
fi
need=$(du -sk "$F" | cut -f1)
if [ "$want_hakux" = 1 ] && [ -d "$HERE/hakux" ]; then
  need=$((need + $(du -sk "$HERE/hakux" | cut -f1)))
fi
need=$((need * 2 + 10240))
free=$(df -Pk "$R/storage" 2>/dev/null | awk 'NR == 2 { print $4 }')
[ -n "$free" ] && [ "$free" -ge "$need" ] || die "not enough room on /storage: ${free:-?} KB free, $need KB needed"
ok "room on /storage: $((free / 1024)) MB free"

# The programs run on this system and are the version of the package (as the updater checks, docs/UPDATES.md).
# Staged next to /storage/pocket-ui, on the same file system (moved in with one rename), and gone again after --check.
STAGE=$R/storage/.pocket-ui-staging-$VERSION
rm -rf "$STAGE"
mkdir -p "$STAGE" || die "cannot create $STAGE"
for f in pocket-ui pocket-core pocket-splash portmaster-setup.sh; do
  cp "$F/$f" "$STAGE/$f" && chmod 755 "$STAGE/$f" || die "cannot copy $f to $STAGE"
done
HAS_KWIN_BRIDGE=0
if [ -f "$F/pocket-kwin" ]; then
  cp "$F/pocket-kwin" "$STAGE/pocket-kwin" && chmod 755 "$STAGE/pocket-kwin" || die "cannot copy pocket-kwin to $STAGE"
  HAS_KWIN_BRIDGE=1
fi
[ ! -d "$F/cores" ] || cp -r "$F/cores" "$STAGE/cores" || die "cannot copy bundled cores"
# Pass the hakuX bundle only on Xbox-capable hardware (SM8250, SM8550). Fail closed if it is
# missing or damaged on capable hardware; weak boards skip it. The first start seeds
# /storage/pocket-ui/hakux if needed; the installer never replaces a live Xbox folder.
if [ "$want_hakux" = 1 ]; then
  [ -d "$HERE/hakux" ] && [ -s "$HERE/hakux/hakux_libretro.so" ] && [ -s "$HERE/hakux/hakux_libretro.info" ] && [ -s "$HERE/hakux/SHA256SUMS" ] \
    || die "hakux/ is missing from this package (required on $dev): download the package again"
  (cd "$HERE/hakux" && sha256sum -c SHA256SUMS >/dev/null 2>&1) || die "hakux/ does not match its SHA256SUMS: unpack the package again"
  cp -r "$HERE/hakux" "$STAGE/hakux" || die "cannot copy bundled hakuX"
fi
# The Chinese font files, next to the programs (scripts/shipped-fonts.sh).
[ ! -d "$F/fonts" ] || cp -r "$F/fonts" "$STAGE/fonts" || die "cannot copy the font files"
for b in pocket-ui pocket-core pocket-splash; do
  got=$("$STAGE/$b" --version 2>&1)
  [ "$got" = "$b $VERSION" ] || die "$b does not run here (it said: '$(printf '%s' "$got" | head -c 200)'); this system lacks what it needs"
done
if [ "$HAS_KWIN_BRIDGE" = 1 ]; then
  got=$("$STAGE/pocket-kwin" --version 2>&1)
  [ "$got" = "pocket-kwin $VERSION" ] || die "pocket-kwin does not run here (it said: '$(printf '%s' "$got" | head -c 200)'); this system lacks what it needs"
fi
ok "pocket-ui, pocket-core and pocket-splash $VERSION run on this system"

# pocket-ui's own check of the running system: the libraries and symbol versions both programs link to, the programs
# and ROCKNIX scripts they call, the cores, ROCKNIX's functions (src/os_compat.rs, the one an OS update goes through).
# The bootloader guard of that check is about update tars and refuses every ROCKNIX system, so it is left out here.
report=$("$STAGE/pocket-ui" --check-os-update "${R:-/}" 2>&1)
rc=$?
blocks=$(printf '%s\n' "$report" | grep '^BLOCKS ' | grep -v -e 'rewrites the internal bootloader' -e 'would touch the bootloader or a partition')
if [ -n "$blocks" ]; then
  printf '%s\n' "$blocks" | sed 's/^BLOCKS /  missing  /'
  die "this ROCKNIX lacks something pocket-ui needs (above)"
fi
if [ $rc -ne 0 ] && ! printf '%s\n' "$report" | grep -q '^REFUSED system '; then
  printf '%s\n' "$report" | tail -n 5 | sed 's/^/  /'
  die "pocket-ui's compatibility check could not read this system"
fi
printf '%s\n' "$report" | grep '^WARNS ' | sed 's/^WARNS  */  note  /'
ok "pocket-ui's compatibility check of this system"

# Shared identity for the query and install: compare bytes, not the version marker.
REL=$APP/releases/$VERSION
REL_NAME=$VERSION
active=$(readlink "$APP/current" 2>/dev/null)
case $active in
  releases/"$VERSION"-install-*) REL=$APP/$active; REL_NAME=${active#releases/} ;;
esac
same_release() {
  # A core-only package repair must not be mistaken for an already-installed release.
  if [ -d "$STAGE/cores" ]; then
    [ -d "$REL/cores" ] && diff -r "$STAGE/cores" "$REL/cores" >/dev/null 2>&1 || return 1
  elif [ -d "$REL/cores" ]; then return 1; fi
  if [ -d "$STAGE/hakux" ]; then
    diff -r "$STAGE/hakux" "$REL/hakux" >/dev/null 2>&1 || return 1
  fi
  # A release installed before the font files came along is not the same: they are added.
  if [ -d "$STAGE/fonts" ]; then
    [ -d "$REL/fonts" ] && diff -r "$STAGE/fonts" "$REL/fonts" >/dev/null 2>&1 || return 1
  fi
  for f in pocket-ui pocket-core pocket-splash portmaster-setup.sh; do
    [ -x "$REL/$f" ] && cmp -s "$STAGE/$f" "$REL/$f" || return 1
  done
  if [ "$HAS_KWIN_BRIDGE" = 1 ]; then
    [ -x "$REL/pocket-kwin" ] && cmp -s "$STAGE/pocket-kwin" "$REL/pocket-kwin" || return 1
  fi
}
same_install() {
  [ ! -e "$APP/update-pending" ] || return 1
  [ "$(readlink "$APP/current" 2>/dev/null)" = "releases/$REL_NAME" ] && same_release || return 1
  for f in pocket-ui pocket-core portmaster-setup.sh; do
    [ "$(readlink "$APP/$f" 2>/dev/null)" = "current/$f" ] || return 1
  done
  if [ "$HAS_KWIN_BRIDGE" = 1 ]; then
    [ "$(readlink "$APP/pocket-kwin" 2>/dev/null)" = "current/pocket-kwin" ] || return 1
  fi
  [ -x "$APP/run-pocket-ui.sh" ] && cmp -s "$F/run-pocket-ui.sh" "$APP/run-pocket-ui.sh" &&
    [ -x "$APP/uninstall.sh" ] && cmp -s "$HERE/uninstall.sh" "$APP/uninstall.sh" &&
    cmp -s "$F/10-pocket-ui.conf" "$DROPIN" && cmp -s "$F/pocket-splash.service" "$SPLASH" &&
    [ "$(readlink "$SPLASH_LINK" 2>/dev/null)" = ../pocket-splash.service ] &&
    diff -r "$LIC" "$APP/licences" >/dev/null 2>&1 || return 1
  systemctl show -p DropInPaths --value essway 2>/dev/null | grep -q 10-pocket-ui.conf &&
    systemctl show -p Environment --value essway 2>/dev/null | grep -q POCKETUI_AS_ESSWAY=1
}
if [ $CHECK_ONLY = 1 ]; then
  result=0
  if [ $CHECK_INSTALLED = 1 ]; then
    same_install || result=3
  fi
  rm -rf "$STAGE"
  say "" "All checks passed. Nothing was changed (--check). Run sh install.sh to install."
  exit "$result"
fi

say "== installing"
# The programs: releases/<version>, current and the fixed links, as scripts/dev.sh and the updater lay them out.
mkdir -p "$APP/releases" || die "cannot create $APP/releases"
if [ -d "$REL" ] && same_release; then
  rm -rf "$STAGE"
  ok "releases/$VERSION already in place"
else
  # A repair/rebuilt package must never move a folder that current, previous or known-good can still name.
  n=0
  while [ -e "$REL" ] || [ -L "$REL" ]; do
    n=$((n + 1))
    REL_NAME=$VERSION-install-$n
    REL=$APP/releases/$REL_NAME
  done
  durable
  mv "$STAGE" "$REL" || die "cannot put releases/$VERSION in place"
  durable
  ok "releases/$REL_NAME"
fi
STAGE=
cp "$F/run-pocket-ui.sh" "$APP/run-pocket-ui.sh.new" && chmod 755 "$APP/run-pocket-ui.sh.new" ||
  die "cannot write the launcher $APP/run-pocket-ui.sh"
durable
mv -f "$APP/run-pocket-ui.sh.new" "$APP/run-pocket-ui.sh" || die "cannot replace the launcher $APP/run-pocket-ui.sh"
ok "launcher run-pocket-ui.sh"
# Licences of pocket-ui, its Rust crates and the fonts: /storage/pocket-ui/licences (Settings > About names the folder).
rm -rf "$APP/licences.new"
{ mkdir -p "$APP/licences.new" && cp "$LIC/"* "$APP/licences.new/" && chmod 644 "$APP/licences.new/"* &&
  rm -rf "$APP/licences" && mv "$APP/licences.new" "$APP/licences"; } || die "cannot write the licence texts $APP/licences"
ok "licences (/storage/pocket-ui/licences)"
# A copy of uninstall.sh stays with the programs, for when the package folder is gone.
cp "$HERE/uninstall.sh" "$APP/uninstall.sh" 2>/dev/null && chmod 755 "$APP/uninstall.sh"
old=$(readlink "$APP/current" 2>/dev/null)
if [ "$old" != "releases/$REL_NAME" ]; then
  [ -z "$old" ] || atomic_link "$old" "$APP/previous" || die "cannot keep the previous version"
  durable
  atomic_link "releases/$REL_NAME" "$APP/current" || die "cannot point current at releases/$REL_NAME"
  durable
  ok "current -> releases/$REL_NAME${old:+ (previous -> $old)}"
fi
for f in pocket-ui pocket-core portmaster-setup.sh; do
  atomic_link "current/$f" "$APP/$f" || die "cannot link $f"
done
if [ "$HAS_KWIN_BRIDGE" = 1 ]; then
  atomic_link "current/pocket-kwin" "$APP/pocket-kwin" || die "cannot link pocket-kwin"
fi
# A version left half-installed by the updater would be rolled back by the launcher; this one was checked above.
rm -f "$APP/update-pending"
printf 'version=%s\ninstalled=%s\n' "$VERSION" "$(date -u +%Y-%m-%dT%H:%M:%SZ)" >"$APP/installed-by-package"

# The one file that makes ROCKNIX start pocket-ui: a drop-in for essway (docs/INSTALL-DUAL-BOOT.md, phase 6).
if cmp -s "$F/10-pocket-ui.conf" "$DROPIN"; then
  ok "start entry already in place ($DROPIN)"
else
  mkdir -p "$DROPIN_DIR" && cp "$F/10-pocket-ui.conf" "$DROPIN.new" && chmod 644 "$DROPIN.new" ||
    die "cannot write $DROPIN"
  durable
  mv -f "$DROPIN.new" "$DROPIN" ||
    die "cannot write $DROPIN"
  ok "start entry $DROPIN"
fi
systemctl daemon-reload
if ! systemctl show -p DropInPaths --value essway 2>/dev/null | grep -q 10-pocket-ui.conf ||
  ! systemctl show -p Environment --value essway 2>/dev/null | grep -q POCKETUI_AS_ESSWAY=1; then
  rm -f "$DROPIN"
  rmdir "$DROPIN_DIR" 2>/dev/null
  systemctl daemon-reload
  die "systemd did not take the start entry; it was removed again (the programs stay in /storage/pocket-ui, unused)"
fi
ok "systemd took the start entry"

# The boot screen (docs/BOOT-SPLASH.md): its unit and the link that starts it early in the boot. Never started from
# here: it shows from the next start of the device.
if cmp -s "$F/pocket-splash.service" "$SPLASH" && [ "$(readlink "$SPLASH_LINK" 2>/dev/null)" = ../pocket-splash.service ]; then
  ok "boot screen already in place ($SPLASH)"
else
  cp "$F/pocket-splash.service" "$SPLASH.new" && chmod 644 "$SPLASH.new" ||
    die "cannot write the boot screen's unit $SPLASH"
  durable
  { mv -f "$SPLASH.new" "$SPLASH" && mkdir -p "$UNITS/sysinit.target.wants" &&
    atomic_link ../pocket-splash.service "$SPLASH_LINK"; } ||
    die "cannot write the boot screen's unit $SPLASH"
  systemctl daemon-reload
  ok "boot screen $SPLASH (from the next start)"
fi
durable

# Restarting essway ends EmulationStation (and a running game) and starts pocket-ui. Not from inside essway: that
# would end this script halfway (an installer started from EmulationStation's menus).
if grep -q 'essway\.service' /proc/self/cgroup 2>/dev/null && [ -z "$R" ]; then
  RESTART=0
  note "started from inside the interface: restart the device to start pocket-ui"
fi
if [ $RESTART = 1 ]; then
  rm -f "$ES_ONLY"
  systemctl reset-failed essway 2>/dev/null
  systemctl restart essway
  say "" "Installed. pocket-ui is starting now. Uninstall: sh /storage/pocket-ui/uninstall.sh"
else
  say "" "Installed. pocket-ui starts the next time the device starts. Uninstall: sh /storage/pocket-ui/uninstall.sh"
fi
