# The update channel on pocketui.xyz

The signed lists live on pocketui.xyz, the files they name on the public repository's GitHub releases. How the device
installs an update and rolls back is in [UPDATES.md](UPDATES.md); this page is about where the files live and how a
release gets there.

## Bounded downloads and alternate sources (0.3)

A release may add `"mirrors": ["https://github.com/owner/repo/releases/download/vX/file"]`.
Without `preferred_sources`, `url` is the first source. From 0.3.2, an optional signed
`"preferred_sources": ["https://github.com/owner/repo/releases/download/vX/file"]`
is tried before `url`, then `mirrors`. Duplicate resolved addresses are tried once; at most four distinct
sources are allowed. Every source serves **identical bytes**, with the same mandatory size and SHA-256 check.
Every channel names one source, the GitHub release, in `url`, and leaves `mirrors` empty. Clients 0.1.0 through 0.2.5
read only `url`, and 0.3.0 through 0.3.1 ignore `preferred_sources`, so all of them can install such an update. A
website copy is for an emergency only ([below](#when-github-cannot-serve-the-files)). A changed source requires a new
signature.
The complete list of sources is signed with the existing Ed25519 key. Size and SHA-256 checks
apply equally to every source. HTTPS and HTTPS-only redirects remain enforced (`file://` for offline tests).
A changed mirror list without a fresh signature is refused.

The worker tries at most four signed sources, once each. It stops a source after 30 seconds
without any file growth, or after five minutes plus the file's size at 10 KB/s (`source_deadline`: a 15 MB
app gets about 30 minutes, a 1.5 GB system update a day), including DNS, TLS and redirects. A flat five minutes
cut every system update and, on weak Wi-Fi, the app, and the next source began from nothing. Curl also has
20-second connect and 30-second low-speed timeouts. There are no hidden curl retries. A host that stalls is left
after 30 seconds; one that trickles is bounded by that deadline. When the deadline ends while bytes
still come, the page says "The download is too slow on this network"; curl's own limit is 10 s after the
worker's. Before the download the app update checks the SD card's room: the rest of the download, three times
the archive unpacked, and 32 MB to spare (`update::room_for_app`); curl's write error (23) says the card is
full, not Wi-Fi. A failed secure connection (curl 35, 60) with the clock before this build (`clock_check`) names
the clock.
Cancellation stops the operation rather than starting the next host. On a host change, partial
bytes are discarded: a corrupt prefix from one host cannot poison the next. A partial file from
the same source can still resume on a later attempt; the final full-file hash remains mandatory. A file that is
complete already is used as it is once its hash matches: the server then answers 416, which curl before 8 reports
as an error.

The page names connecting, trying the next server, downloading, checking and preparing phases;
a stalled final source reports “The download server stopped responding. Nothing was installed.
Try again.” Failure leaves the active installation unchanged. Source-index failures go to the
UI log without URLs or credentials. The progress counter restarts on a change of host.

On pocket-ui's ROCKNIX SD images, an app update over Wi-Fi or from an offline ZIP also refreshes the installed
`/storage/pocket-ui/games-card.sh` and, on R36S images that have it, `/flash/r36s-panels/README.txt`.
The new app does this after its first frame confirms the release. It uses copies embedded in the verified app,
checks SHA-256 before each replacement and keeps the previous file as `.bak`. The games-card script takes
effect the next time ROCKNIX runs automount, including on reboot.

`scripts/release-channel.sh` writes the signed website list under `/updates/<channel>/`; the app it names is on the
GitHub release only (`--github-primary` is still accepted and says the same). With `--direct-app` the website carries
the app, and hakuX if the release has it, as well; neither may then be over 80,000,000 bytes, to leave margin below the
Hobby upload limit. The script refuses a version on the stable channel that is not plain `X.Y.Z` (older pocket-ui clients up to 0.11.0 compared versions by bare number groups only,
where `0.3.0-rc1` would count as newer than `0.3.0`). From 0.11.1 on, `update::channel::newer` uses SemVer pre-release
ordering (`0.12.0 > 0.12.0-rc.2 > 0.12.0-rc.1 > 0.12.0-beta.2 > 0.12.0-beta.1 > 0.11.1`) while keeping full
compatibility with Android build counters (`0.11.0-android.2 > 0.11.0-android.1 > 0.11.0-rc.1`,
`0.12.0-android.1 > 0.11.0-android.6`), Brick numbered and four-part hotfix builds (`0.3.0.1 > 0.3.0`), dArkOS builds
(`0.6.0-darkos-1 > 0.6.0`), and OS date versions (`20261101 > 20261001`). Only `--channel brick` also accepts
four numeric groups, such as `0.3.0.1`: this hotfix updates `0.3.0` and is superseded by `0.3.1`.
The ROCKNIX stable channel still requires three groups; beta and test channels (`beta`, `*-beta`, `beta-*`, `*-test`, `test-*`) also accept `X.Y.Z-beta.N`, `X.Y.Z-rc.N`, and four-part `X.Y.Z.W` test versions. It publishes nothing.
`store-tool mirror KEY update.json app URL [URL] [URL]` signs alternate sources;
`store-tool prefer KEY update.json app URL [URL] [URL]` signs preferred sources for new clients;
`store-tool list` and `release-channel.sh --check` check every source, not only the primary.
Card images, source archives and installers are only on the release.

## Layout

A small signed list on the website, every file it names on GitHub Releases of the public repository:

| What | Where | Size |
|---|---|---|
| The update list | `https://pocketui.xyz/updates/stable/update.json` (`update::DEFAULT_URL`) | about 1 KB |
| Its signature | `https://pocketui.xyz/updates/stable/update.json.sig` (base64 Ed25519 of the exact bytes) | 88 bytes |
| The store catalog, once there is one | `https://pocketui.xyz/updates/store/catalog.json` and `.sig` ([below](#the-store-catalog)) | a few KB |
| The app update | `https://github.com/<owner>/pocket-ui/releases/download/v<version>/pocket-ui-<version>-aarch64.tar.gz` | about 15 MB |
| The install package for a ROCKNIX card | `https://github.com/<owner>/pocket-ui/releases/download/v<version>/pocket-ui-<version>-rocknix-install.zip` | about 15 MB |
| The SD card image and its notes | `…/v<version>/pocket-ui-<version>-rp-mini-v2.img.xz`, `.txt` | about 1.5 GB |
| Checksums for people | `…/v<version>/SHA256SUMS` | |

`<owner>/pocket-ui` is the public repository (not created yet). The list names every file with its absolute URL, size
and sha256:

```json
{ "format": 1,
  "app": { "version": "0.2.0", "url": "https://github.com/<owner>/pocket-ui/releases/download/v0.2.0/pocket-ui-0.2.0-aarch64.tar.gz",
           "sha256": "…", "size": 8471397, "notes": "…" },
  "os": null,
  "sd_image": { "version": "0.2.0", "url": "…/v0.2.0/pocket-ui-0.2.0-rp-mini-v2.img.xz", "sha256": "…", "size": 1518697476, "notes": "…" },
  "install_zip": { "version": "0.2.0", "url": "…/v0.2.0/pocket-ui-0.2.0-rocknix-install.zip", "sha256": "…", "size": 8518997, "notes": "…" } }
```

`app` and `os` are what a device installs. `sd_image` and `install_zip` are for people (a download page, a checksum to
compare); a device ignores them. `os` stays empty until our own system build exists ([UPDATES.md](UPDATES.md#os-next-start-never-the-bootloader)).

Why the split:

- **Vercel** (the website, static) documents a 100 MB static CLI upload limit on the Hobby plan (1 GB on Pro), and the
  website is about 31 MB already. An image of 1.5 GB cannot go there; a list of 1 KB is ideal there.
- **GitHub Releases** takes files under 2 GiB each (the image is 1.52 GB: watch it; `release-channel.sh` refuses
  2 GiB or more), serves them to anyone without a token as long as the repository is public, and costs nothing. A
  download URL answers with a redirect (302) to GitHub's download host with a short-lived address; pocket-ui follows
  it (below).
- **Neither host is trusted.** The list is signed and every file is checked against its sha256, so a changed file or
  list on either host is refused. What the hosts have to provide is HTTPS, anonymous reads and stable URLs.

### When GitHub cannot serve the files

Each packer has a switch that adds the website as a second source, for a release that players could not get otherwise:

| Channel | Switch | Where the app comes from | Where the parts come from |
|---|---|---|---|
| stable | `release-channel.sh --direct-app` | website in `url`; GitHub in `preferred_sources` and `mirrors` | no parts |
| brick | `brick-update-pack.py --site-mirror` | website only | GitHub, then the website |
| dArkOS | `SITE_MIRROR=1 deploy/darkos/prepare-update.sh` | website only | GitHub, then the website |

The parts' addresses are inside the app archive, so an archive with website sources has other bytes, and another hash,
than the one on the GitHub release. That is why such a Brick or dArkOS app comes from the website alone, and why the
archive on the release is never replaced.

`scripts/check-channel-sources.py CHANNEL update.json` refuses a list whose app, hakuX, system, card image, install
package or parts name any other source than the repository's GitHub releases; `--app TARBALL` lets it read the parts of the
archive the list names. `--site-mirror` allows the website addresses of the table above and nothing else.

Before a deploy with website copies, check the complete website deployment size and the remaining monthly transfer.
To end the emergency, sign the next version without the switch.

## The Brick card

The TrimUI Brick's own card (TRIMUI-BRICK-REMOTE.md) has a channel of its own, laid out the same way:
the signed list at `https://pocketui.xyz/updates/brick/update.json` (`update::BRICK_DEFAULT_URL`, asked by a card that has no
`app/update-url`, which is every card from the public zip), the files on the same GitHub release as the ROCKNIX ones. `app` is
`pocket-ui-brick-<version>.tar.gz`, the card's whole program folder (the device installs it with `update::install_brick`);
`install_zip` is `pocket-ui-trimui-card-<version>.zip`, for people. Same key, same checks, same caching rule (it is under
`/updates/`). The cores' source is not in the tarball: it is `pocket-ui-trimui-sources-<version>.zip` on the same release, next to
the card zip. No Tailscale and no account are involved; a private beta card asks the channel its `app/update-url` names instead.

    BRICK_PARTS=PARTS BRICK_SOURCES_APART=1 BRICK_POCKETUI_SOURCE=pocket-ui-<v>.tar.gz \
      scripts/brick-make-card.sh OUT BINS LIBS CORES <v>                 # no BRICK_UPDATE_URL: the card asks the public channel
    # the maintainers' publisher (not in this repository) signs the app archive and the list into brick-public/
    gh release upload v<v> brick-public/release/* OUT/pocket-ui-trimui-sources-<v>.zip --repo OWNER/pocket-ui
    scripts/release-channel.sh --check brick-public/updates/brick/update.json
    # then brick-public/updates/brick/ into the website's updates/brick/, deployed with it

The publisher refuses a build with an `app/update-url`, a beta version (`X.Y.Z-brick.N`) and a key pocket-ui does not
trust, and publishes nothing itself.
Public Brick releases may also use `X.Y.Z.W` for a Brick-only hotfix. If it becomes GitHub Latest,
its notes must direct other handhelds to their unchanged ROCKNIX release; the stable channel stays unchanged.

## The dArkOS port

`updates/darkos/` (releases) and `updates/darkos-test/` (betas): the Brick card's component format with `target: darkos-port`,
no `os` entry and an app carrying `DARKOS-PORT`. Channels, versions and how a release fills both lists: [DARKOS.md](DARKOS.md#channels-and-versions-from-05).

## BaseOS (Anbernic H700)

`updates/baseos/` (`update::BASEOS_DEFAULT_URL`) and its opt-in beta twin `beta-feeds/baseos-update.json`: the Brick card's
component format with `target: baseos-h700`, no `os` entry and an app carrying `BASEOS-PORT` (`1`). The device installs it with
`update::install_baseos`: the same download checks, `app.new` → `app` swap with `app.previous` kept, `update-pending` and
`known-good` as on the Brick card. The card's `pocket-ui/start.sh` is the shared boot script (`deploy/brick/boot.sh`), which
`System/launch_frontend.sh` runs: it finishes an interrupted swap and takes back a version that does not show its first picture
or keeps ending before it ran two minutes. A private test card names its own list in `pocket-ui/update-url`.

### BaseOS system offers

Keep `"format": 1`, `"target": "baseos-h700"` and the usual `app` release on both channels.
**Never put an `os` key in a BaseOS list**, even with a null value. Version 1.0.0 ignores the new
`system` key and can still offer the app update. It tries to read `os` as a single release and
rejects the whole list if that fails or if it finds an OS release. A missing target also blocks the app update.

If the channel has no system offer, omit `system`. An empty object or an empty `targets` map offers nothing.
For a system release, add this member alongside `app`. The example shortens the hashes for readability.

```json
{
  "system": {
    "kind": "baseos-bosupd/1",
    "version": "1.7.2.1",
    "build": "v1.7.2-pocket.1",
    "min_app": "1.0.1",
    "from": ["1.6.0", "1.6.1", "1.7.2"],
    "notes": "Starts faster.",
    "targets": {
      "rg35xxsp": {
        "url": "https://github.com/robbyczgw-cla/pocket-ui/releases/download/baseos-system-1.7.2.1/pocket-ui-system-1.7.2.1-rg35xxsp.bosupd",
        "mirrors": [],
        "size": 68024320,
        "sha256": "...",
        "image_sha256": "...",
        "native_generation": "..."
      }
    }
  }
}
```

The four version numbers give the upstream version and a positive pocket-ui revision.
`build` must match `vX.Y.Z-pocket.N`. All models share the minimum app version, starting
versions (`from`) and release notes. The app update comes first. Once the app is current
and confirmed, eligible models can receive a system update even when the app versions on
Stable and Beta are equal.

Each model has one HTTPS download and up to three HTTPS mirrors serving identical bytes.
`size` counts the entire tar file, including padding. The size must be at least one byte
and at most 544 MiB. `sha256` covers that entire file. `image_sha256` covers
the unpacked root filesystem. `native_generation` identifies the loader generation and cannot
be all zeroes. All three are 64 lowercase hexadecimal characters.

### Preparing a BaseOS list

Start with a checked BaseOS app archive named `pocket-ui-baseos-V.tar.gz`. Use
`scripts/release-channel.sh --channel baseos` for Stable or `--channel baseos-beta` for Beta,
with the usual `--repo`, `--in`, `--out` and `--key` options. Both channels require
`--previous FILE` with the live `update.json` and its `.sig` alongside it. This keeps the
current system offer when you update just the app. For the first list on a new BaseOS
channel only, use `--initial` instead of `--previous FILE`. Put either option before `--system`.
`store-tool update`, `mirror` and `prefer` preserve other top-level fields, including `target`,
`system` and extensions unknown to the tool. They sign the resulting JSON again.

To change just the system offer, work on a copy of the signed list and its adjacent `.sig`.

```sh
file=pocket-ui-system-1.7.2.1-rg35xxsp.bosupd
base=https://github.com/robbyczgw-cla/pocket-ui/releases/download/baseos-system-1.7.2.1
store-tool system "$KEY" update.json "Starts faster." --target "$file" "$base/$file"
python3 scripts/check-channel-sources.py baseos update.json
scripts/release-channel.sh --channel baseos --check update.json
```

Each `--target FILE URL [MIRROR ...]` adds a model to this invocation. Supply the complete
set to keep. Leaving a model out withdraws it. `store-tool system "$KEY" update.json --clear`
removes the entire offer. To do the same while building the app list, put `--system` last,
followed by the notes and target groups or by `--clear`.

Use archives that passed the BaseOS payload checker. The tool verifies the existing list
and the detached base64 Ed25519 signature in `pocket-ui-system.sig` over the exact bytes of
`pocket-ui-system.json` (`pocket-ui-system/1`). It checks the signed sizes and hashes of
`manifest` and `rootfs.img.gz`, the slot layout and the model identity before signing the
new list. The source check runs offline. The final `--check` verifies the list signature and
downloads every listed source, including mirrors, to compare sizes and hashes.

Keep the payloads in a separate GitHub release tagged `baseos-system-X.Y.Z.N` with
**Set as the latest release** off. Allow about 68 MB per model or 750 MB for all eleven.
Only the Stable list and signature go on the website. Never put payloads on Vercel or
upload them again with an app release. The Beta pair uses the names `baseos-update.json`
and `baseos-update.json.sig` under `beta-feeds`.

Start on Beta with `rg35xxsp` after hardware checks. Add the models you can test directly,
then the others with Beta testers. Promote each model to Stable only after it passes on
hardware. The other target IDs are `rg28xx`, `rg34xx`, `rg34xxsp`, `rg35xxh`, `rg35xxplus`
(also RG35XX 2024), `rg35xxpro`, `rg40xxh`, `rg40xxv`, `rgcubexx` and `rgsp`.

## Android APK channel

Android reads its own signed list at `https://pocketui.xyz/updates/android/update.json`, plus
`update.json.sig`. This is a prepared channel; the implementation does not publish it. The key,
exact-byte Ed25519 verification, `Release`/`Manifest` format and numeric version ordering are shared
with Linux (`signed_data.rs`, `update/channel.rs`). `app` names the APK with its full Android
versionName, such as `0.4.0-android.2`, mandatory size and SHA-256. It never follows GitHub Latest.
No OS update or Linux tarball is installed by the Android client.

After building a release, from the private tree with a rebuilt `store-tool`:

The maintainers' APK release check (not in this repository) prepares the channel from the APK, its corresponding
sources, the previous versionCode and the immutable release URL.

All existing APK/certificate, corresponding-source and privacy checks must pass before signing.
`--channel-key FILE` overrides the usual store signing key. This is distinct from the Android
keystore: the store key authenticates the offer, while Android requires the installed app's
current APK signing certificate. Neither private key enters the output.

The prepared tree contains `updates/android/update.json`, its signature, and an immutable local
copy `updates/android/<versionName>/pocket-ui-android.apk`. A different APK cannot overwrite an
already prepared version; increment its build number. The manifest's URL is the explicitly supplied
immutable HTTPS release URL. Existing version copies stay available for clients holding an older offer.
The same check verifies a prepared channel again offline.

`scripts/android/release-channel.py --help` also supports standalone preparation and offline
`--check` against an APK. `file://` URLs are accepted by that tool for offline fixtures; the release
Android app accepts HTTPS only. Local device tests use an isolated debuggable `xyz.pocketui.qa.*`
package with an explicit `updateUrl` launch extra. Its `updateOffline` boolean extra simulates
no Wi-Fi for APK downloads; it never disables the device network or wireless debugging. Both
fixtures require that debuggable QA identity and are ignored by production. Only that identity permits HTTP, with no TLS bypass
in production. Tests sign these local manifests too. `--allow-foreign-key` is a tooling-only fixture
option; it changes no key in an app or production verifier.

The Android worker opens every connection through a Wi-Fi `Network`; it never falls back to
mobile data. Each source has bounded redirects, connect/read/deadline limits and a fresh partial file.
It checks exact size and SHA-256 before opening the APK, then package name, versionName, increasing
versionCode and the signing certificates, compared by SHA-256 (a newer key whose rotation proof names the
installed key counts as the same key). If Android can't read the APK or show its certificates, the app leaves
that part to Android's installer, which refuses another key, another package and an older version by itself.
Only a certificate that really differs is refused here.
Only then does it create a
`PackageInstaller` session. The user grants unknown-app permission once per installed app and confirms
Android's installation dialog for each update. B cancels before the session is committed; Android's
confirmation has its own Cancel button afterwards. A cancel while the download is checked ends the
update before Android's permission page opens, and a step of a cancelled update never acts on the next
one. Failure deletes only update cache files and abandons the session; a download left behind by an app
that was closed mid-update is deleted the next time the app starts. Each view (its own process) downloads under a name
with its process id, and only downloads of processes that have ended count as leftovers, so no view deletes a
download the other is still installing. Android's final word on an install acts only on the update that committed
that session. Android reports an install's end to the app's main process; the handheld view sees a cancelled
confirmation by its session being gone and ends the update, so Cancel and a new try work again. Successful replacement closes the app without clearing app data. The
confirmation explains that the user opens it again. A cache marker containing the offered version
is consumed only when the running package has that version; the first opening says “Updated to …”.
No background activity launch, overlay or alarm permission is used.

The website deployment remains a separate, approved action. Its existing `/updates/(.*)` no-cache
rule applies to this channel as well; deploy the list/signature together. Nothing in either Android
script uploads an APK, creates a GitHub release or deploys the website.

## Opt-in Beta channel

Settings → System → Updates has a single opt-in switch, **Update channel**, persisted as `"update_channel": "beta"` in
`settings.json` (absent or unknown reads as `Stable`, and `Stable` is not written).

- **Stable (default):** behaves identically to previous releases. It queries only the platform's signed stable feed on
  `pocketui.xyz` and never contacts a beta feed.
- **Beta (opt-in):** queries both the platform's signed stable feed and its signed beta feed, verifies both with the
  exact same Ed25519 key (`store::PUBLIC_KEY`), SHA-256 checksum checks, and atomic boot rollback, and selects whichever
  offer has the newer version (`update::channel::newer`). When a final stable release ships with a newer version than
  the installed pre-release (for example `0.12.0` over `0.12.0-rc.2`, or `0.12.0-android.1` over `0.12.0-rc.1`), Beta
  testers receive the final stable release automatically.
- **Integrity first:** an invalid or missing signature on either feed fails closed with `"The update list isn't signed by us. Nothing was changed."`
  When no beta feed is published yet (HTTP 404) or one host is unreachable while the other returns a valid signed list,
  the valid list is used so Beta testers are never blocked from Stable updates.
- **GitHub Releases hosting:** beta feeds live on GitHub Releases rather than Vercel, so publishing a beta feed never
  consumes website deployment bandwidth:

| Platform | Signed beta feed (`<platform>-update.json` + `.sig`) | Constant |
|---|---|---|
| ROCKNIX / Linux handhelds | `https://github.com/robbyczgw-cla/pocket-ui/releases/download/beta-feeds/stable-update.json` | `update::BETA_URL_STABLE` |
| TrimUI Brick / Smart Pro | `https://github.com/robbyczgw-cla/pocket-ui/releases/download/beta-feeds/brick-update.json` | `update::BETA_URL_BRICK` |
| dArkOS port | `https://github.com/robbyczgw-cla/pocket-ui/releases/download/beta-feeds/darkos-update.json` | `update::BETA_URL_DARKOS` |
| BaseOS (H700) | `https://github.com/robbyczgw-cla/pocket-ui/releases/download/beta-feeds/baseos-update.json` | `update::BETA_URL_BASEOS` |
| Android APK | `https://github.com/robbyczgw-cla/pocket-ui/releases/download/beta-feeds/android-update.json` | `update::BETA_URL_ANDROID` |

Custom `update_url` overrides (including `file://` fixtures, private development cards, and Android QA launch extras)
never contact the public GitHub beta feeds. Offline card update zips (`update::card`) remain unchanged and fully
compatible.

## Caching

The list must never be served stale for long, and the list and its signature must always match.

- Vercel keeps static files in its edge cache for the lifetime of a deployment; a new deployment starts with a new
  cache. A deployment switches every file at once, so `update.json` and `update.json.sig` change together: there is
  no moment in which an old signature sits next to a new list (as there would be when two files are uploaded one by
  one to a plain server).
- Browsers and any cache between the website and a device are told not to keep the files. The rule for the website's
  `vercel.json` (`release-channel.sh` writes it as `site-updates/vercel-headers.json`):

  ```json
  { "source": "/updates/(.*)",
    "headers": [
      { "key": "Cache-Control", "value": "no-cache, no-store, must-revalidate" },
      { "key": "Pragma", "value": "no-cache" } ] }
  ```

  The website's `vercel.json` already has exactly this rule, after its general `/(.*)` rule (checked 2026-10-26);
  keep it last, so its `Cache-Control` wins over the general one.
- curl on the device keeps no cache, so every check asks the website again.
- The files on GitHub never change after the upload (a new version gets a new tag and new names), so their caching
  does not matter.

## The signing key

One Ed25519 key signs the update list and the store catalog. Its public half is compiled into pocket-ui
(`store::PUBLIC_KEY`, shared from `src/signed_data.rs`); a list signed with any other key is refused ("The update list isn't signed by
us. Nothing was changed.").

- **Where the private key lives:** `~/.config/pocket-ui/store-signing.key` on the build machine, mode 0600, outside
  every repository (`POCKETUI_SIGNING_KEY=<file>` or `--key <file>` point elsewhere). It is 32 raw bytes, as
  `store-tool keygen` writes it. Never in a repository, never on Vercel, never in a CI secret: signing is a step the
  owner runs by hand on the build machine.
- **A backup:** one offline copy (a password manager or an encrypted stick). Without the key no update can reach a
  device again: a new key means a new public key in the code, and devices only learn it from an update.
- **The release key (2026-10-26):** made on the build machine with `store-tool keygen` into the default path; its
  public half is `PUBLIC_KEY` in `src/signed_data.rs`, and the test catalog is signed with it again. The earlier test key
  is retired: lists and catalogs signed with it are refused from this version on. The offline backup is the owner's.
- `release-channel.sh` signs a small probe first and refuses a key whose signature does not verify against the
  `PUBLIC_KEY` built into the same tree, before it hashes anything.
- If the key leaks, whoever has it can sign lists, but still has to get them onto pocketui.xyz or between a device
  and the website (HTTPS). Make a new pair, ship the new `PUBLIC_KEY` in a release signed with the old key, and from
  then on sign with the new one.

## Releasing, step by step

On the build machine, from a clean checkout of the release commit. Nothing below publishes anything until step 6.

1. **Build once**, so that the update, the install package and the image carry the very same programs:

   ```sh
   V=0.2.0
   POCKETUI_VERSION=$V cargo zigbuild --release --target aarch64-unknown-linux-gnu.2.38 --bin pocket-ui --bin pocket-core
   mkdir -p release-out/bin
   cp target/aarch64-unknown-linux-gnu/release/pocket-ui target/aarch64-unknown-linux-gnu/release/pocket-core release-out/bin/
   scripts/make-install-zip.sh --version $V --bin-dir release-out/bin --out release-out
   scripts/make-image.sh --version $V --bin-dir release-out/bin --out release-out     # optional: the SD image
   ```

   For an update supporting H700 GBA, build the pinned ARM64 gpSP with `scripts/build-gpsp.sh` and pass its output
   folder as `--gba-core BUILD_DIR` to both `make-install-zip.sh` and `release-channel.sh` below. This includes the
   verified core, licence, corresponding source and recipe; a prebuilt app archive missing them is refused.

2. **Check the artefacts** for BIOS files, ROMs and unapproved cores. The optional pinned gpSP is shipped only with
   its licence and corresponding source ([HOST.md](HOST.md#h700-gba)); source repositories stay free of core binaries.
   Write the release notes into `release-out/NOTES.txt` (shown on the Updates page and on the release page).
   For packaged gpSP artefacts, invoke `scripts/check-release-tree.py --allowlist deploy/gpsp/release-allowlist.txt`
   with the app archive, install zip or image. The normal source-tree check keeps rejecting third-party cores.
   armGBA (`--armgba BUILD_DIR` from `scripts/build-armgba.sh` to `make-install-zip.sh`, `make-fat-install.sh`,
   `release-channel.sh` and the image builders) is in the same list.
3. **Get the list that is live now**, so that what this release does not replace (a system update) is carried over:

   ```sh
   mkdir -p /tmp/live && cd /tmp/live && curl -fsSLO https://pocketui.xyz/updates/stable/update.json \
     && curl -fsSLO https://pocketui.xyz/updates/stable/update.json.sig; cd -
   ```

   (For the first release, omit `--previous`. On BaseOS, pass `--initial` in its place.)
4. **Make and sign the list:**

   ```sh
   scripts/release-channel.sh --repo <owner>/pocket-ui --in release-out --previous /tmp/live/update.json
   ```

   It packs `pocket-ui-$V-aarch64.tar.gz` from `release-out/bin/` (the two programs and `deploy/portmaster-setup.sh`,
   the same bytes for the same files), checks both programs are aarch64 and carry the version, refuses a file of
   2 GiB or more and a key pocket-ui does not trust, and writes `site-updates/` (gitignored):

   ```
   site-updates/updates/stable/update.json, update.json.sig   → the website
   site-updates/updates/stable/pocket-ui-$V-aarch64.tar.gz    → the website (only with --direct-app)
   site-updates/updates/store/…                               → the website (only with release-out/store/)
   site-updates/github/pocket-ui-$V-aarch64.tar.gz, SHA256SUMS, notes.md, assets.txt
   site-updates/vercel-headers.json, NEXT-STEPS.txt
   ```

   The loose Ports scripts (`Install pocket-ui.sh`, `Uninstall pocket-ui.sh`) in `release-out/` are copied to
   `github/` under the names GitHub gives them (spaces become dots: `Install.pocket-ui.sh`), and `SHA256SUMS` lists
   them so; the ports-installer and rocknix-card zips of `release-out/` are listed too.

   `--help` lists the rest (`--os-tar`/`--os-version` for a system update, `--channel`, `--base-url`).
5. **Keep a copy** of `site-updates/` per version (`release-archive/<version>/` outside the repository): it is what a
   rollback deploys again.
6. **Upload the files** (the command is in `NEXT-STEPS.txt`; `gh` must be logged in as the repository's owner):

   ```sh
   gh release create v$V --repo <owner>/pocket-ui --title "pocket-ui $V" --notes-file site-updates/github/notes.md \
     $(cat site-updates/github/assets.txt)
   ```

7. **Check the uploads against the signed list**, before the list goes live:

   ```sh
   scripts/release-channel.sh --check site-updates/updates/stable/update.json
   ```

   It downloads every file the list names the way a device does (https only, GitHub's redirect followed) and compares
   size and sha256: `ok`, `MISSING` or `CHANGED` per file, exit 1 unless all are ok. The image is 1.5 GB, so this takes
   a while. A list made with `--direct-app` also names a website copy that is not live yet at this point: with
   `--site-copy` the file next to the list is compared instead ("not live yet"). Run the check once more after step 8,
   without `--site-copy`.
8. **Deploy the list**: copy `site-updates/updates/` into the website's folder (as `updates/`, next to `index.html`;
   `cp -R site-updates/updates/. <website>/updates/`, which keeps the files of earlier versions that are there), check that its `vercel.json` still has the `/updates/(.*)` rule
   ([Caching](#caching)), and deploy the website as usual (`vercel deploy --prod` from its folder).
9. **Look at it:**

   ```sh
   curl -sI https://pocketui.xyz/updates/stable/update.json | grep -i -E '^(HTTP|cache-control)'   # 200, no-cache
   ```

   then on a device: Settings → System → Updates.

The order matters: files first (6, 7), list last (8). A list that names a file not uploaded yet makes every device
that tries it say "The update file isn't on the server. Nothing was installed."

## Rollback

**On the device** nothing has to be done: an update that does not start, or does not show its first screen within
20 seconds, is replaced by the previous version by itself, and one that keeps crashing later by the last version that
ran well ([UPDATES.md](UPDATES.md#app-live-with-automatic-way-back)).

**On the channel**, when a release turns out bad:

1. **Stop it spreading:** put the previous list back. Either Vercel's *Instant Rollback* to the deployment before, or
   copy the archived `site-updates/updates/` of the previous version (step 5) into the website and deploy. The old
   list is still validly signed. Devices that have not installed the bad version stop seeing it.
2. **Devices that installed it** are not taken back by the channel: a device only offers a version newer than its own
   (`update::newer`), so that an old signed list can never downgrade a device. The fix goes forward: release the next
   version (0.2.1) with the fix, and the devices get it as a normal update.
3. **Never delete a GitHub release, or a file of one, and never replace a file.** Devices may still hold an older signed
   list, a rollback needs the older files, and unchanged parts are named by later versions too. Without the file they
   say "The update file isn't on the server". Mark a bad release as such in its notes instead.

A stale or replayed old list (a cache that ignored the headers, someone between a device and the website) can only
hide a newer version, never install an older one. The update list has no serial number or expiry yet, unlike the
store catalog; see [what's left](#whats-left).

## What the device does

1. Settings → System → Updates checks when the page opens for the first time, and on **Check again**: curl fetches
   `update.json` and `update.json.sig` (15 s to connect, 60 s at most), and the signature is checked against
   `store::PUBLIC_KEY` before anything in the list is read.
2. It offers the app when the list's version is newer than its own, the system when it is newer than the running
   system's `OS_VERSION` (`/etc/os-release`).
3. **Install** downloads the file from GitHub: curl follows the redirect to GitHub's download host (`-L`), resumes a
   partial file from an earlier try (`-C -`), stops a file that grows past the signed size, and then the size and
   sha256 are compared with the signed list. Only then is it unpacked and checked further ([UPDATES.md](UPDATES.md)).
4. **HTTPS only.** Every curl call of the updater gets `--proto =https,file --proto-redir =https`: the list and the
   files must be on `https://` (or `file://`, a channel on the card for tests and the device test), and a redirect may
   only lead to `https://`. An `http://` address is refused before curl runs.

What the page says when something is not right:

| Situation | Message |
|---|---|
| No list on the website yet (404) or another error status | No updates published yet. A new version installs like the first one; your games and settings stay. |
| No network, or the website can't be reached | Couldn't reach the update server. Check Wi-Fi. |
| A network that wants a sign-in in a browser | Connected, but this network wants a sign-in in a browser. |
| List or signature changed, or another key | The update list isn't signed by us. Nothing was changed. |
| A file the list names is not on GitHub (404) | The update file isn't on the server. Nothing was installed. |
| A file differs from the list | The download is damaged or was changed. Nothing was installed. |
| `update_url` set to `http://…` | The update address has to start with https://. Nothing was changed. |
| The list names an `http://` file | The update list names a file that isn't on https. Nothing was installed. |
| A redirect to plain http | The update server sent an address that isn't https. Nothing was changed. |
| Not enough room on the SD card (before the download) | The SD card is too full for this update: it needs … MB more. Nothing was changed. |
| The card filled up during the download | The update couldn't be saved: the SD card is full or can't be written. Nothing was installed. |
| Still coming, but too slowly for the file's time | The download is too slow on this network. Nothing was installed. Try again on a faster Wi-Fi. |
| The clock is before this build and the secure connection fails | The clock looks wrong, so the update server can't be checked. Set it in Settings › System › Advanced › Time, or wait for network time over Wi-Fi. |

**Overrides, for tests and development:** `"update_url"` in `/storage/.config/pocket-ui/settings.json` replaces
`update::DEFAULT_URL` (`https://…` or `file:///…`); `"store_url"` is still kept by
Backup & reset.

## The store catalog

The Store page and Settings row were removed in 0.4; setting `"store_url"` no longer adds a page.
The signed package backend remains for updates, the starter pack and Android core downloads
([STORE.md](STORE.md)). Existing package records and installed files stay in place.

A development catalog can still be signed with `scripts/make-test-catalog.sh`. The release channel can
copy a signed catalog and its packages from `release-out/store/` to `site-updates/updates/store/`;
this serves package consumers without restoring the removed Store interface.

## Tests

Run `STORE_TOOL=/path/to/store-tool python3 scripts/test-baseos-channel.py -v` for the
offline BaseOS checks. They use a temporary Ed25519 key, local archives and a stand-in for
curl that reads only local files.

- `src/update.rs`: a real curl against a small server on 127.0.0.1 that answers like GitHub Releases (302 to a
  download host with a token in the URL, ranges for a resume): the file is fetched through the redirect, a partial
  file is resumed, other bytes are refused and deleted, a missing file gives its message, and with the production
  redirect rule a redirect to plain http is not followed. The test server speaks http, so that test allows http for
  the first request; the curl arguments and the scheme check of the production setting have tests of their own.
  Plus the messages for each curl exit code (stand-in curl). Further cases go through two redirects (307, then 302),
  and one lets the last of three Brick or dArkOS parts be missing: the card is never written, and the next try
  resumes. Without curl these tests are left out; `POCKETUI_REQUIRE_CURL=1` makes them fail instead.
- `tests/release_channel.rs`: `release-channel.sh` with made-up artefacts and a throwaway key from `store-tool
  keygen`: the signed list (verified with the key's public half and read with `update::parse_manifest`), the tarball's
  contents and that a rebuild gives the same bytes, the files for GitHub and their checksums, the headers file, that
  the private key ends up in none of the output; refusals (a key pocket-ui doesn't trust, no key, another
  architecture or version, 2 GiB, http); carrying a system update over from the live list and refusing a changed
  one; `--check` with all files there, one changed and one missing, and with a website copy that is not live yet.
  The lists and packages of every channel name GitHub only by default and the website only with the emergency
  switches, and `check-channel-sources.py` refuses a website address in any field of the list and in the parts.
  Every list it writes, and the live 0.2.2 list (`testdata/update-channel/`), is read with a frozen copy of the list
  as pocket-ui 0.1.7 to 0.2.2 read it: the app it finds is the same. Versions other than plain `X.Y.Z`
  are refused outside the Brick-only four-part hotfix exception above.

Not tested: anything against the real pocketui.xyz or GitHub (nothing is published), the real key (not on the build
machine), a device fetching from the public channel.

## What's left

- The owner's steps: the key ([above](#the-signing-key)), the public repository, the first release.
- A `serial` and `expires` in the update list, checked like the store catalog's (`store::check_fresh`), so that a
  replayed old list is refused instead of only hiding a newer version.
- A download page on the website that reads `sd_image` and `install_zip` from the list.

## The update file (no Wi-Fi)

For handhelds without Wi-Fi (RG28XX, R36S) or with Wi-Fi off, every release also has one file per kind of card,
`pocket-ui-update-<version>-rocknix.zip`, `…-trimui.zip` and `…-darkos.zip`, uploaded to the GitHub release next to the
other assets. The player copies it onto the card as it is ([updates.md](user/updates.md#no-wi-fi-update-from-the-card));
the device's side is `update::card`.

What is in it, all stored (not compressed), made by `scripts/make-card-update.py --channel <channel folder> [--assets
<folder> …] --out <dir>` (same input, same bytes; `SOURCE_DATE_EPOCH` sets the entries' time):

| Entry | What |
|---|---|
| `update.json`, `update.json.sig` | the channel's signed list, byte for byte (stable, brick or darkos) |
| the app's tarball | the file the list's `app` names, found by its signed size and SHA-256 |
| `assets/<name>` | Brick and dArkOS: every component package the tarball's `asset-packages.json` names that the given folders hold (`--all-assets` fails on a missing one) |
| `README.txt` | where to copy it, for a person who opens the zip |

No new key and no new format: the device checks the list's signature with `store::PUBLIC_KEY`, takes only its `app`
(never `os`), requires the card's channel (`target: darkos-port` for dArkOS, the `pocket-ui-brick-` tarball for the Brick,
the `-aarch64` tarball for ROCKNIX), a newer version and a release build, and finds the tarball by its hash. The install is
`install_app` / `update::install` unchanged; only `download_checked` takes each file from the update file
(`card::from_bundle`, checked by size and SHA-256 like a download) and never asks a server during it. After a good install
the file is deleted (`/flash` is remounted writable for that moment); of an unpacked folder only the package's own files go
(the signed list, the files the install took by their signed hash, component packages the installed release names, as its
installer read them from `asset-packages.json` (`card::note_named`, no second pass over the archive), whose content matches the
hash in their name, our `README.txt`), and the folder only when nothing else is left: a save the player put beside them
stays, and nothing behind a symbolic link is removed (`card::remove_used`). A folder without `update.json` is no update file. A file that isn't newer is passed over in silence.

Where the device looks (`card::places_for`), deduplicated in priority order: ROCKNIX `/storage/roms/pocket-ui/updates`,
`/storage/roms/pocket-ui`, `/storage/games-external/pocket-ui/updates`, `/storage/games-external/pocket-ui`, Linux SSH
`/storage/pocket-ui/updates` and `/storage/pocket-ui`, then legacy `/flash`, `/storage/games-external` (the RG28XX's GAMES
drive or a games card in the second slot) and `/storage/roms`; Brick `<card_root>/Roms/pocket-ui/updates`,
`<card_root>/Roms/pocket-ui`, `<card>/updates`, Linux SSH `/storage/pocket-ui/{updates,}`, then legacy card root and
`pocket-ui/`; dArkOS `<port>/updates` first (visible inside the chroot on both single-card `/roms` and second-card
`/roms2`), `<roms>/pocket-ui/updates` and `<roms>/pocket-ui` (visible on single-card `/roms`), `/storage/pocket-ui/{updates,}`
(`<port>/storage/pocket-ui/{updates,}`), then legacy `<port>` and single-card `<roms>`. `POCKETUI_CARD_PLACES`
(paths, `:`-separated) replaces them for tests and device checks; `POCKETUI_CARD_UPDATE=<version>` under `POCKETUI_MOCK`
stands for a good file in journeys. A real file is checked against the real key with `POCKETUI_CARD_UPDATE_FILE=<zip>
POCKETUI_CARD_UPDATE_FROM=<older version> POCKETUI_CARD_UPDATE_TARGET=<rocknix|trimui|darkos> cargo test --lib
a_real_update_file -- --ignored`.

Releasing: after step 4 (the list is signed), `scripts/make-card-update.py --channel site-updates/updates/stable --out
site-updates/github` adds the ROCKNIX file to the release's assets; the Brick's and dArkOS' with their channel folder and
`--assets` of their release folder. Sizes 15–25 MB (dArkOS with all its packages: 16 MB).

## Small standalone-card updates (public Brick channel)

New Brick app and component packages name GitHub as their only source. `--site-mirror` adds pocketui.xyz for an
[emergency](#when-github-cannot-serve-the-files). Package hashes and names remain content-based;
releases retain old GitHub parts tags for unchanged bytes. Existing app archives keep their embedded
package sources and hashes; changing the outer app URL does not repack that archive.

The first public card must be rebuilt with `update/brick_assets.rs`. The publisher
refuses a UI binary without the updater's work-file names `.asset-moves` and `.restore-assets` (the manifest's own name is not
kept as text by an optimized build); existing pre-release
candidate archives must never be distributed against the small-update channel. Old beta cards
keep their private channel and its full archives. Full legacy archives remain installable by
the new updater. The marker is a build compatibility guard; signatures and SHA-256 provide trust.

The public package builder (`scripts/brick-update-pack.py`) excludes `cores/`, `bios-data/`
and six infrequently changing helper programs (`brick-egl`, `curl`, `dropbearmulti`, `syncthing`,
`tailscale`, `tailscaled`). Everything else is a complete app archive. Its embedded
`asset-packages.json` names each required file's exact size and SHA-256, and an immutable
one-file package with its signed addresses. From 0.3.2 the cheat database is optional: the app contains
`database/cheats-download.json`, never a required cheat asset. The publisher prepares a raw hash-named `.pack` in
`assets/` and the release folder; release preflight checks this optional URL too. Only opening Options → Cheats downloads
it, via RAM first, then paced card writes after curl exits. The verified pack stays in
`storage/pocket-ui/cheats/cht.pack` across app updates. Existing legacy packs are read from `app/` or `app.previous/`
and moved (renamed, not rewritten: the 31 MB pack cost 31 MB of card writes when it was copied) into persistent storage
before a later app swap; a link is copied. The app tar's verified hash authenticates
this inventory. Neither the publisher nor the device accepts packages over 80,000,000 bytes.

A matching installed immutable asset is hashed and moved into `app.new` with a durable recovery
manifest on FAT32. The fixed boot script restores it if activation is interrupted or the new version fails.
A missing or changed asset is downloaded into RAM and verified before any card writes,
unpacked in a separate temporary directory with the existing strict tar validator, checked to
contain only its named file, and moved into staging. No component can replace application
executables or player data: allowed paths are cores, BIOS and port data, the exact six helper names and, from 0.8 on,
fonts/ (the Chinese font files: the updater takes them as parts now, while `brick-update-pack.py` still puts them into
the app archive, so that the updaters already on cards install it; a later release moves them out).
Free space includes inherited data, one temporary component and reserve; cancellation and all
failures leave `app` active. Only after every asset passes does the existing ready/pending/rename
sequence run. There is no binary patching and no dependency on one specific previous version.

The app archive itself is also unpacked only where it differs from the running `app/` (no change to the package format):
`update/brick_delta.rs` compares every file of the verified tarball with the installed one by size and SHA-256 and, after the
build has been checked, renames unchanged whole folders and unchanged files of 64 KiB and more from `app/` into `app.new/` with
`move:` lines in the same recovery manifest (docs/TRIMUI-BRICK-REMOTE.md, "Unchanged parts of the app itself"). On a
`sync`-mounted FAT32 image (32 KiB clusters, `scripts/brick-update-bench.sh`) 0.3.2 to 0.4.0 wrote 68.2 MB unpacking everything and
33.2 MB this way (51,700 write I/Os against 17,400); the two programs are most of what remains. Only an updater that has this code does it, so the saving begins with the
update after the one that brings it. The release check measures nothing here: a release whose files are all new simply unpacks
all of them.

`release-channel.sh --check` checks every embedded asset source after verifying the app tar,
including any website copy. It publishes nothing. The cores' sources remain provided alongside the full
card on the public release; they are never downloaded on the device during an app update.
Budget regular app releases separately from core changes and first installs.

Keep every GitHub release and every parts tag: retained apps reference their immutable assets. Merge new files into
the website tree; do not replace its complete updates folder with the new output, and keep website copies of an
emergency release as long as a list names them.
A player may have opened an older signed offer before the new deployment. Never overwrite an
asset filename: its archive SHA-256 is its name. A changed asset receives a different name.
