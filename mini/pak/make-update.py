#!/usr/bin/env python3
"""pocket-ui mini's update for its own channel (mini/src/update.rs, updates/mini/ beside the big pocket-ui's):

    make-update.py PAK_DIR OUT_DIR [--base-url URL] [--key PRIVATE_KEY_PATH | --test-seed HEX64]

--base-url URL: the files as release assets with flat names (mini-<version>-bin-pocket-mini …) under URL (a GitHub
release's download address), so the site serves only update.json and its signature; OUT_DIR/assets/ holds them.

PAK_DIR: the app folder as make-dist.sh stages it (dist/card/Apps/pocket-ui mini.pak). OUT_DIR gets
  update.json          {"format":1,"mini":{"version","platform":"miyoo-armv7","files":[{path,sha256,size,url}]}}
  files/<path>         every file the list names (the mini downloads only those whose bytes differ from its own)
  update.json.sig      with --key: `store-tool sign` with the store key at that path (never read here), as the big
                       pocket-ui's channel is signed; with --test-seed: a test key's signature (simulations only:
                       a card trusts it only with <data>/update/test-key.pub, and only for file:// lists and card files)
  pocket-ui-mini-update-<version>.zip   the same, for a card without Wi-Fi (stored, not compressed: the mini reads it
                       straight from the card); only when signed.
config.sh (the player's settings) is never part of an update."""
import hashlib, json, os, shutil, subprocess, sys, zipfile

args = [a for a in sys.argv[1:] if not a.startswith("--")]
pak, out = args[0], args[1]
opt = lambda k: sys.argv[sys.argv.index(k) + 1] if k in sys.argv else None
key, seed, base = opt("--key"), opt("--test-seed"), opt("--base-url")
args = [a for a in args if a not in (key, seed, base)]
# The files an update may write (mini/src/update.rs ALLOWED).
ALLOWED = ["bin/pocket-mini", "launch.sh", "config.json", "VERSION", "README.txt"]
version = open(os.path.join(pak, "VERSION")).read().split()[0]
files = []
shutil.rmtree(out, ignore_errors=True)
for p in ALLOWED:
    src = os.path.join(pak, p)
    if not os.path.isfile(src):
        continue
    b = open(src, "rb").read()
    dst = os.path.join(out, "files", p)
    os.makedirs(os.path.dirname(dst), exist_ok=True)
    shutil.copyfile(src, dst)
    url = f"files/{p}"
    if base:
        flat = f"mini-{version}-" + p.replace("/", "-")
        os.makedirs(os.path.join(out, "assets"), exist_ok=True)
        shutil.copyfile(src, os.path.join(out, "assets", flat))
        url = f"{base.rstrip('/')}/{flat}"
    files.append({"path": p, "sha256": hashlib.sha256(b).hexdigest(), "size": len(b), "url": url})
manifest = {"format": 1, "mini": {"version": version, "platform": "miyoo-armv7", "files": files, "notes": ""}}
listing = json.dumps(manifest, indent=1).encode()
open(os.path.join(out, "update.json"), "wb").write(listing)
sig = None
if key:
    tool = os.environ.get("STORE_TOOL", "store-tool")
    subprocess.run([tool, "sign", key, os.path.join(out, "update.json")], check=True)
    sig = open(os.path.join(out, "update.json.sig"), "rb").read()
elif seed:
    import base64
    from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey
    k = Ed25519PrivateKey.from_private_bytes(bytes.fromhex(seed))
    sig = base64.b64encode(k.sign(listing))
    open(os.path.join(out, "update.json.sig"), "wb").write(sig)
if sig is not None:
    z = zipfile.ZipFile(os.path.join(out, f"pocket-ui-mini-update-{version}.zip"), "w", zipfile.ZIP_STORED)
    z.writestr("update.json", listing)
    z.writestr("update.json.sig", sig)
    for f in files:
        z.write(os.path.join(out, "files", f["path"]), f"files/{f['path']}")
    z.close()
print(f"pocket-ui mini {version}: {len(files)} files, {sum(f['size'] for f in files)} bytes, {'signed' if sig else 'NOT signed'} -> {out}")
