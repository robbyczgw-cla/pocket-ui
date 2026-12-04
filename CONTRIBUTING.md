# Contributing

Thanks for looking. pocket-ui is a small project with one maintainer. It runs as pocket-ui OS on many Anbernic,
Retroid, AYN and R36S handhelds, from its own card on TrimUI handhelds and on dArkOS, and as pocket-ui for Android.
Most work is tested on a few of those devices and a virtual device in Docker. That shapes what helps most.

## Reports from real devices are the most useful thing

Unit tests and the virtual device cover a lot, but not every handheld; [docs/STATUS.md](docs/STATUS.md) says what is
proven where. An issue that says "I tried X on my <handheld> with pocket-ui <version>, and this happened" is worth more
than a feature idea. Use the bug form; it asks for the details that matter (device, system, pocket-ui version, how you
installed it). No GitHub account? Write to robby@robbyczesany.com.

Questions, ideas, or a handheld you would like to test on? Join the Discord: https://discord.gg/sDqUV4M49g (#help, #ideas, and
#testers for device testers).

## Before you open a pull request

- For anything larger than a fix, open an issue first, so we can agree on the approach before you spend the time.
- Build and test as [docs/DEVELOPING.md](docs/DEVELOPING.md) describes. At least `cargo test --release` must pass;
  the documentation checks in it also cover the manual (`docs/user/`) and the links.
- Maintainers merge only after the full gate (`scripts/gate.sh`: tests at release level, the launcher and package checks,
  the documentation and leak checks) is green; a pull request gets the same run.
- If your change makes a feature work better or worse on the device, update its row in
  [docs/STATUS.md](docs/STATUS.md) in the same pull request, and say what you ran it on.
- A change people see goes into the manual (`docs/user/`) in the same pull request. New interface text needs its
  German line in `assets/i18n/de.tsv` (the tests tell you which); the other languages in `assets/i18n/` are welcome
  and get filled in before a release.
- Keep speed in mind: the shelf has a speed guard (`scripts/latency.sh`, [docs/LATENCY.md](docs/LATENCY.md)).

## Ground rules

- **No ROMs, BIOS files, firmware, keys or links to them.** Not in code, tests, issues or screenshots.
  `scripts/check-release-tree.py` checks the tree; test data is either generated or our own.
- **No private data** in logs, screenshots or test fixtures: Wi-Fi names, addresses, tailnet names, serial
  numbers, Bluetooth addresses of your devices. Replace them with made-up values (the documentation ranges
  `192.0.2.0/24` and `198.51.100.0/24` work well).
- Contributions are accepted under the project's licence, GPL-2.0-or-later ([LICENSE](LICENSE)). By opening a pull
  request you confirm that you have the right to contribute the code under that licence.
- Third-party code or assets need their licence and source recorded in [NOTICE.md](NOTICE.md).

## Code of conduct

Everyone who takes part is expected to follow the [code of conduct](CODE_OF_CONDUCT.md).
