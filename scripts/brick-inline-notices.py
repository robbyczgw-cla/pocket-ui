#!/usr/bin/env python3
"""Collect the copyright and licence comments of a source folder that carries no licence file of its own.

    scripts/brick-inline-notices.py ROOT FOLDER OUT      ROOT: the core's source tree; FOLDER: a folder inside it

Writes every different notice once, under the path of the first file that has it. The same rule as the Android builds'
INLINE-NOTICES (scripts/android/build-cores.py). arqGBA links parts of libretro-common this way.
"""
from pathlib import Path
import re
import sys

TERMS = ('permission is hereby granted', 'permission to use, copy', 'redistribution and use', 'this software is provided',
         'general public license')
COMMENT = re.compile(r"/\*.*?\*/|(?m:(?:^[ \t]*//[^\n]*\n)+)", re.S)


def notices(root, folder):
    found, seen = [], set()
    for path in sorted((root / folder).rglob('*'), key=lambda p: p.relative_to(root).as_posix()):
        if path.suffix.lower() not in ('.c', '.cpp', '.h', '.hpp', '.cc') or not path.is_file():
            continue
        for comment in COMMENT.findall(path.read_text(errors='replace')):
            low = comment.lower()
            if (any(t in low for t in TERMS) or ('copyright' in low and 'licen' in low)) and comment not in seen:
                seen.add(comment)
                found.append(path.relative_to(root).as_posix() + '\n' + comment)
    return found


if __name__ == '__main__':
    if len(sys.argv) != 4:
        sys.exit('usage: brick-inline-notices.py ROOT FOLDER OUT')
    root, folder, out = Path(sys.argv[1]), sys.argv[2].strip('/'), Path(sys.argv[3])
    found = notices(root, folder)
    if not found:
        sys.exit(f'brick-inline-notices: no licence notice in {root / folder}')
    head = f'Copyright and licence notices of the source files in {folder}/ ({len(found)} different ones), word for word.\n\n'
    out.parent.mkdir(parents=True, exist_ok=True)
    out.write_text(head + '\n\n'.join(found) + '\n')
