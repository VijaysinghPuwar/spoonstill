"""spoonstill's fetcher for the Piper voices (D-232).

Written by spoonstill into the Piper environment and run by it, once, when the operator presses
Install:

    fetch MANIFEST DEST    fetch every file MANIFEST names into DEST, checking each one

MANIFEST has one line per file, tab-separated: NAME URL SIZE SHA256. The list is spoonstill's
(`piper.rs`), so this script knows no voice by name and cannot drift from it.

Only the standard library and `certifi` are used. This script does not import Piper: Piper is
GPL-3.0 and runs as its own program (`python -m piper_tts`), the way FFmpeg does (D-062).

A file already in DEST with the right size and digest is kept. Anything else is fetched to a
`.partial` name and moved into place only once its size and digest are right, so an interrupted
install leaves nothing that a readiness check could mistake for a voice. Errors are one line on
stderr and a non-zero exit; spoonstill shows that line to the operator.
"""
import hashlib
import os
import ssl
import sys
import urllib.request


class Refused(Exception):
    pass


def sha256_of(path):
    digest = hashlib.sha256()
    with open(path, "rb") as f:
        for block in iter(lambda: f.read(1 << 20), b""):
            digest.update(block)
    return digest.hexdigest()


def context():
    try:
        import certifi
        return ssl.create_default_context(cafile=certifi.where())
    except ImportError:
        return ssl.create_default_context()


def fetch(name, url, size, sha, dest):
    path = os.path.join(dest, name)
    if os.path.exists(path) and os.path.getsize(path) == size and sha256_of(path) == sha:
        print(f"{name}: already here", flush=True)
        return
    partial = path + ".partial"
    got, step = 0, -1
    try:
        request = urllib.request.Request(url, headers={"User-Agent": "spoonstill"})
        with urllib.request.urlopen(request, timeout=120, context=context()) as r, \
                open(partial, "wb") as f:
            while True:
                block = r.read(1 << 20)
                if not block:
                    break
                f.write(block)
                got += len(block)
                if got > size:
                    break
                if got * 10 // size > step:
                    step = got * 10 // size
                    print(f"{name}: {min(100, got * 100 // size)}%", flush=True)
    except OSError as err:
        if os.path.exists(partial):
            os.remove(partial)
        raise Refused(f"could not download {name}: {err}")
    if os.path.getsize(partial) != size or sha256_of(partial) != sha:
        os.remove(partial)
        raise Refused(f"{name} arrived damaged (wrong size or checksum); install again")
    os.replace(partial, path)


def read_manifest(path):
    entries = []
    with open(path, encoding="utf-8") as f:
        for number, line in enumerate(f, 1):
            line = line.rstrip("\r\n")
            if not line:
                continue
            parts = line.split("\t")
            if len(parts) != 4 or not parts[2].isdigit() or len(parts[3]) != 64:
                raise Refused(f"line {number} of the manifest is not NAME URL SIZE SHA256")
            name = parts[0]
            if name != os.path.basename(name) or name in ("", ".", ".."):
                raise Refused(f"line {number} of the manifest names a path, not a file")
            entries.append((name, parts[1], int(parts[2]), parts[3].lower()))
    if not entries:
        raise Refused("the manifest is empty")
    return entries


def main(argv):
    command, args = (argv[1], argv[2:]) if len(argv) > 1 else ("", [])
    try:
        if command == "fetch" and len(args) == 2:
            entries = read_manifest(args[0])
            os.makedirs(args[1], exist_ok=True)
            for name, url, size, sha in entries:
                fetch(name, url, size, sha, args[1])
            print(f"voices: {len(entries)} files ready", flush=True)
        else:
            raise Refused(f"unknown command {' '.join(argv[1:])!r}")
    except Refused as refusal:
        print(f"spoonstill piper fetch: {refusal}", file=sys.stderr)
        return 2
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
