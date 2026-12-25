"""Small offline negative cases. The full card test lives in the checker."""
import base64
import contextlib
import io
import json
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest

import bosupd as b

TARGET = "rg35xxsp"


class Payload(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.work = Path(tmp.name)

    def test_upstream(self):
        archive = self.work / "input"
        with archive.open("wb") as out:
            out.truncate(b.PINS[TARGET]["size"])
        with self.assertRaisesRegex(ValueError, "SHA-256"):
            b.pinned(TARGET, archive)
        archive.write_bytes(b"short")
        with self.assertRaisesRegex(ValueError, "size"):
            b.pinned(TARGET, archive)

    def test_loader(self):
        self.assertEqual(len(b.PINS), 11)
        for target, pins in b.PINS.items():
            toc = pins["uboot"]["1.6.0"]
            b.check_uboot(target, b.FROM, toc)
            for version in ("1.6.0", "1.6.1", "unknown"):
                with self.assertRaisesRegex(ValueError, "U-Boot"):
                    b.check_uboot(target, [version], "0" * 64)

    def test_paths(self):
        changes = {name: 1 for name in ("/etc/baseos-release", "/etc/inittab",
                   "/usr/share/baseos/pocket-boot.sh", "/usr/share/baseos/pocket-cards.sh")}
        with contextlib.redirect_stdout(io.StringIO()):
            self.assertEqual(b.check_delta({}, changes), set(changes))
            with self.assertRaisesRegex(ValueError, "unexpected"):
                b.check_delta({}, dict(changes, extra=1))
            for path in ("/pocket-seed.tgz", "/private.key"):
                with self.assertRaisesRegex(ValueError, "seed or key"):
                    b.check_delta({path: 1}, {**changes, path: 1})

    def test_signed_payload(self):
        work = self.work
        key = work / "temporary.pem"
        pub = work / "public.pem"
        subprocess.run(["openssl", "genpkey", "-algorithm", "Ed25519", "-out", key], check=True)
        subprocess.run(["openssl", "pkey", "-in", key, "-pubout", "-out", pub], check=True)
        image = b.sha(b"image")
        gen = b.sha(b"generation")
        manifest = (f"format=baseos-update/1\ntarget={TARGET}\nversion=1.7.2.1\nbuild=v1.7.2-pocket.1\n"
                    f"slot-sectors=1048576\nimage-size=536870912\nimage-sha256={image}\nnative-generation={gen}\n").encode()
        with self.assertRaisesRegex(ValueError, "manifest"):
            b.check_manifest(manifest, TARGET, b.VERSION, b.BUILD, "0" * 64, gen)
        compressed = b"compressed"
        desc = {"kind": "pocket-ui-system/1", "target": TARGET, "version": "1.7.2.1",
                "build": "v1.7.2-pocket.1", "from": ["1.6.0", "1.6.1", "1.7.2"], "min_app": "1.0.1",
                "manifest_sha256": b.sha(manifest), "manifest_size": len(manifest), "image_sha256": image,
                "native_generation": gen, "rootfs_gz_size": len(compressed), "rootfs_gz_sha256": b.sha(compressed)}
        data = json.dumps(desc).encode()
        (work / "input").write_bytes(data)
        sig = base64.b64encode(subprocess.check_output(
            ["openssl", "pkeyutl", "-sign", "-rawin", "-inkey", key, "-in", work / "input"]))
        parts = {"manifest": manifest, b.JSON: data, b.GZ: compressed, b.UPDATE: b"updater"}
        payload = work / b.filename(TARGET)
        replay = work / "replay"
        b.package(payload, parts, sig)
        b.package(replay, parts, sig)
        self.assertEqual(b.signed_header(payload, pub, work), (desc, sig))
        b.check_archive(replay, payload, desc)
        with self.assertRaisesRegex(ValueError, "compressed"):
            b.check_archive(replay, payload, dict(desc, rootfs_gz_size=1))
        with self.assertRaises(subprocess.CalledProcessError):
            b.signed_header(payload, None, work)
        wrong = work / b.filename("rgsp")
        shutil.copyfile(payload, wrong)
        with self.assertRaisesRegex(ValueError, "name"):
            b.signed_header(wrong, pub, work)
        b.package(payload, {**parts, b.JSON: data + b" "}, sig)
        with self.assertRaises(subprocess.CalledProcessError):
            b.signed_header(payload, pub, work)
        b.package(payload, {**parts, b.UPDATE: b"changed"}, sig)
        with self.assertRaises(subprocess.CalledProcessError):
            b.check_archive(replay, payload, desc)
        b.package(payload, parts, None)
        with self.assertRaisesRegex(ValueError, "header"):
            b.signed_header(payload, pub, work)


if __name__ == "__main__":
    unittest.main()
