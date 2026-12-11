# Pinned inputs of the RK3566A image family (MiniLoong Pocket 1 on AURKNIX, github.com/AveyondFly/distribution_rocknix),
# sourced by scripts/image/pins.sh alongside pins-rk3566.sh and pins-rk3326.sh. Independent of the ROCKNIX RK3566 family
# (which stays unchanged on ROCKNIX 20261101). Experimental: no real MiniLoong Pocket 1 has booted this card yet.
#
# Why AURKNIX: ROCKNIX has no tree for the Pocket 1; AURKNIX ships `rk3566-miniloong.dtb` and its U-Boot carries
# `005-rk817-not-save-power-en.patch` (without it the stock LoongOS on the eMMC restarts by itself after every shutdown).
# The image has the same offsets and sizes as ROCKNIX's (p1 FAT at 16 MiB, 2 GiB; p2 STORAGE 32 MiB, 7027 free
# blocks; 2198863872 bytes), with an MBR (dos) table, the FAT label AURKNIX and an extlinux.conf that boots by UUID (the FAT's
# serial 2511-2905 and STORAGE's ext4 UUID, both kept by the build: files are only added, resize2fs keeps the UUID).
RK3566A_TAG=20261125
RK3566A_COMMIT=ed86c5dceb11b3d5e548224376da535e05701760
RK3566A_REPO=AveyondFly/distribution_rocknix
# AURKNIX's LICENSE.md plus its licenses/ folder at 20261125.
RK3566A_LICENSE_FILES=54
RK3566A_IMG=AURKNIX-RK3566.aarch64-20261125-Specific.img
RK3566A_URL=https://github.com/AveyondFly/distribution_rocknix/releases/download/20261125/AURKNIX-RK3566.aarch64-20261125-Specific.img.gz
RK3566A_GZ_SHA256=57ba3a31b55b47666269afd3fbd4c46118e83b3c80a69de971072d7f348c888f
RK3566A_IMG_SHA256=981d81e29ae1b480aa4c856dbcba324d3818133b0662b96b08d6b946890ac641
RK3566A_KERNEL_MD5=5087bb9abc0c16d0df665c8c981af82f
RK3566A_SYSTEM_MD5=170447911ab6e722974c20176b42f9b3
# The first 16 MiB (MBR, AURKNIX's idbloader and U-Boot with the rk817 patch), unchanged; AURKNIX's extlinux.conf (the X55's tree).
RK3566A_LOADER_MD5=e4f1b5bafc005fda8ef41c2118890cb6
RK3566A_EXTLINUX_MD5=8e7cb883c551a8cfeef37dce75972a72
RK3566A_DEFAULT_FDT=/device_trees/rk3566-powkiddy-x55.dtb
# Partition table, FAT label and boot APPEND line of AURKNIX's Specific image.
RK3566A_TABLE=dos
RK3566A_BOOT_LABEL=AURKNIX
RK3566A_APPEND="boot=UUID=2511-2905 disk=UUID=ecb05682-6819-46c5-949b-1257c071679f"
# Files of AURKNIX's FAT our card leaves off. resize_storage_10G: AURKNIX's first start would end STORAGE at 10 GiB and make the
# rest an exFAT GAMES partition; our card grows STORAGE over the whole card as every pocket-ui card does (fs-resize's plain path).
# dtbselect, dtb_selector.py, DtbselectWin64.exe: AURKNIX's tree picker; this card is for the Pocket 1 only and names its tree.
RK3566A_FAT_DROP="resize_storage_10G dtbselect dtb_selector.py DtbselectWin64.exe"
# Files of AURKNIX's FAT that stay, for check-h700.sh's list: ms_unsupported (one storage, no GAMES partition: AURKNIX's
# initramfs then looks for updates in /storage/.update, where our mount-storage.sh hook guards them).
RK3566A_FAT_KEEP="ms_unsupported"
# One model: the Pocket 1's tree from AURKNIX's device_trees/ (its `model` with spaces as _).
RK3566A_MODELS="
miniloong rk3566-miniloong 48d0284292d6c67eba39ff67dba34743 MINILOONG_Pocket1
"
# SYSTEM_REMOVE:
#   - SKick Kickstart relocation tables and DOOM shareware data (same as ROCKNIX's RK3566 list; full check-release-tree.py audit
#     on unpacked AURKNIX 20261125 SYSTEM found 0 BIOS, 0 BIOS-MD5, only the same false-positive configs/models).
#   - Three units AURKNIX starts on every boot that a pocket-ui card does not want: its stats timer (rocknix-report-stats posts
#     the machine id and device details to rocknix.dpdns.org once online, no setting asked), rpcbind (TCP/UDP 111 on every
#     interface) and wsdd2 (starts smbd even with Samba off). Only their "wants" links go; the units stay.
#   - 80 firmware files for other handhelds that state no firmware redistribution licence (the Pocket 1 uses Realtek RTL8723DS):
#     aic8800/ (73 files, Radxa Zero 3W only), rtl8733b/ (2 files, GameMT E5P/E6P only), rtl_bt/rtl8723fs_* (2 files, GameMT),
#     and rtl_bt/rtl8723fu_* + rtl_bt/rtl8761b_fw.bin (3 unused ROCKNIX extra-firmware Bluetooth blobs).
RK3566A_SYSTEM_REMOVE="
usr/config/amiberry/whdboot/save-data/Kickstarts/kick33180.A500.RTB
usr/config/amiberry/whdboot/save-data/Kickstarts/kick33192.A500.RTB
usr/config/amiberry/whdboot/save-data/Kickstarts/kick34005.A500.RTB
usr/config/amiberry/whdboot/save-data/Kickstarts/kick40063.A600.RTB
usr/config/amiberry/whdboot/save-data/Kickstarts/kick40068.A1200.RTB
usr/config/amiberry/whdboot/save-data/Kickstarts/kick40068.A4000.RTB
usr/share/idtech/doom.tar.gz
usr/lib/systemd/system/timers.target.wants/rocknix-report-stats.timer
usr/lib/systemd/system/multi-user.target.wants/rpcbind.service
usr/lib/systemd/system/multi-user.target.wants/wsdd2.service
usr/lib/kernel-overlays/base/lib/firmware/aic8800
usr/lib/kernel-overlays/base/lib/firmware/rtl8733b
usr/lib/kernel-overlays/base/lib/firmware/rtl_bt/rtl8723fs_config.bin
usr/lib/kernel-overlays/base/lib/firmware/rtl_bt/rtl8723fs_fw.bin
usr/lib/kernel-overlays/base/lib/firmware/rtl_bt/rtl8723fu_config.bin
usr/lib/kernel-overlays/base/lib/firmware/rtl_bt/rtl8723fu_fw.bin
usr/lib/kernel-overlays/base/lib/firmware/rtl_bt/rtl8761b_fw.bin
"
RK3566A_SYSTEM_ZIP_REMOVE="
usr/config/amiberry/whdboot/boot-data.zip Devs/Kickstarts/*.RTB
"
# AURKNIX's system.cfg turns SSH and Samba on by default (root password "rocknix"); a pocket-ui card keeps every way in
# off until the player turns it on in pocket-ui (docs/SECURITY-HARDENING.md), so the repacked SYSTEM says 0 (build.sh).
RK3566A_SYSTEM_DEFAULTS="
usr/config/system/configs/system.cfg ssh.enabled=0
usr/config/system/configs/system.cfg samba.enabled=0
"
# md5 of the repacked SYSTEM (mksquashfs from scripts/image/Dockerfile, zstd level 19, 1 MiB blocks).
RK3566A_POCKET_SYSTEM_MD5=fae74ea5e848615d73fabd8360359cf3
RK3566A_GAMES_DRIVE_MODELS=""
# The firmware licence texts this family shares with deploy/image/firmware-licences/.
RK3566A_FW_SHARED="LICENCE.rtlwifi_firmware.txt wireless-regdb-LICENSE"
