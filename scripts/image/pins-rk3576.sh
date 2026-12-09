# Pinned inputs of the RK3576 image family (Anbernic RG Vita Pro), sourced by scripts/image/pins.sh when this file exists.

# ---------------------------------------------------------------------------------------------------------------
# RK3576 family (Rockchip): scripts/make-image-family.sh. A pre-alpha test build, not tried on real hardware yet.
# ROCKNIX 20261101, the release and commit the RK3566 family is on: its RG Vita Pro tree asks the USB-C charger for up to
# 10 W (20261001's for 1 W) and gives the battery its real internal resistance. ROCKNIX's RK3576 image has one handheld, so
# its U-Boot (in the 16 MiB before the first partition, a GPT card with the same offsets as the RK3566's) and its
# extlinux/extlinux.conf (LINUX /KERNEL, FDT /device_trees/rk3576-anbernic-rg-vita-pro.dtb) already start the RG Vita Pro:
# the card keeps both byte for byte (pins.sh is_default_fdt), as the X55's card does on the RK3566.
# Android stays on the handheld's eMMC; the card never writes there.
# ---------------------------------------------------------------------------------------------------------------
RK3576_TAG=20261101
RK3576_COMMIT=cefc14339a4ae18c02bb69888f27835e50664b60
# ROCKNIX's LICENSE.md plus its licenses/ folder at 20261101.
RK3576_LICENSE_FILES=75
RK3576_IMG=ROCKNIX-RK3576.aarch64-20261101.img
RK3576_URL=https://github.com/ROCKNIX/distribution/releases/download/20261101/ROCKNIX-RK3576.aarch64-20261101.img.gz
# sha256 of the .img.gz as published next to it (ROCKNIX-RK3576.aarch64-20261101.img.gz.sha256), and of the unpacked image.
RK3576_GZ_SHA256=0dc9d327019d1fb3bd67bfafa27f8619639ba9b9bed9a5d6aa71cd5864293db1
RK3576_IMG_SHA256=043e02393507ce948a599bd416cfbd39d3f8bb6dcdcd1f2d67ceacde70958177
RK3576_KERNEL_MD5=749fa6e212a8fb3f53d50a9155278843
RK3576_SYSTEM_MD5=ad8d1b9a56d73922d76e9334e3633134
# The first 16 MiB of the card (GPT, ROCKNIX's idbloader and U-Boot) and ROCKNIX's extlinux.conf, both unchanged.
RK3576_LOADER_MD5=b137e1ac2b1cf16f93d79245d08283f9
RK3576_EXTLINUX_MD5=1217d562defba96d5a0a1e555e74123e
RK3576_DEFAULT_FDT=/device_trees/rk3576-anbernic-rg-vita-pro.dtb
# Models: as H700_MODELS (key, tree, tree md5, `model` with spaces as _). The only tree in the image's device_trees/.
RK3576_MODELS="
rg-vita-pro rk3576-anbernic-rg-vita-pro 0f05317d896e3a1660c380aed829604e Anbernic_RG_Vita_Pro
"
# SYSTEM on an RK3576 card: as on the RK3566 (the same SKick tables and DOOM data in this SYSTEM, read 2026-12-07).
RK3576_SYSTEM_REMOVE="
usr/config/amiberry/whdboot/save-data/Kickstarts/kick33180.A500.RTB
usr/config/amiberry/whdboot/save-data/Kickstarts/kick33192.A500.RTB
usr/config/amiberry/whdboot/save-data/Kickstarts/kick34005.A500.RTB
usr/config/amiberry/whdboot/save-data/Kickstarts/kick40063.A600.RTB
usr/config/amiberry/whdboot/save-data/Kickstarts/kick40068.A1200.RTB
usr/config/amiberry/whdboot/save-data/Kickstarts/kick40068.A4000.RTB
usr/share/idtech/doom.tar.gz
"
RK3576_SYSTEM_ZIP_REMOVE="
usr/config/amiberry/whdboot/boot-data.zip Devs/Kickstarts/*.RTB
"
# md5 of the repacked RK3576 SYSTEM (mksquashfs from scripts/image/Dockerfile, zstd level 19, 1 MiB blocks as ROCKNIX's).
RK3576_POCKET_SYSTEM_MD5=e463e0ba73fc274de1800d558d484c7a
RK3576_GAMES_DRIVE_MODELS=""

# The firmware licence texts this family shares with deploy/image/firmware-licences/.
RK3576_FW_SHARED="LICENCE.rtlwifi_firmware.txt wireless-regdb-LICENSE"
