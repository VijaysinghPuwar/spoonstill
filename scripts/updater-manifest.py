#!/usr/bin/env python3
"""Write the file an installed copy reads to find a release (D-218).

    python3 scripts/updater-manifest.py --tag v0.1.30 \\
        --repo VijaysinghPuwar/spoonstill --notes notes.txt --assets . > updater.json

`tauri.conf.json` points every installed copy at
`releases/latest/download/updater.json`. This is what writes that file, from
the assets the build jobs uploaded: the version, what to say about it, and for
each kind of machine where its file is and what its signature is.

It is a script in the tree rather than twenty lines in `release.yml` for one
reason. A workflow is executed by nobody until a tag is cut, and this is the
file that every installed copy will trust to tell it what to download — a
wrong asset name here publishes cleanly and every "Update now" is a 404.
`release_assets.rs` runs this, on a made-up release, on every push.

It **refuses** rather than writes a list that would be refused later: a
signature that is missing, empty, not a signature, or made for another version
is an error here, where the release has not been published yet.

The signatures are not *verified* here — that needs the key and is the publish
job's `minisign -V`, which runs before this does. This reads what they claim.
"""

from __future__ import annotations

import argparse
import base64
import binascii
import datetime
import json
import pathlib
import re
import sys
from typing import NoReturn

# What an installed copy looks its own machine up as (`{os}-{arch}`), and the
# release asset that machine updates from.
#
# One archive serves both kinds of Mac, because the `.app` in it is universal
# (release.yml builds `universal-apple-darwin`). On Windows the update *is* the
# installer: one file, downloaded by a person or by the app.
PLATFORMS = {
    "darwin-aarch64": "updater-macOS.app.tar.gz",
    "darwin-x86_64": "updater-macOS.app.tar.gz",
    "windows-x86_64": "spoonstill-Windows-Installer.exe",
}


def refuse(why: str) -> NoReturn:
    sys.exit(f"updater-manifest: {why}")


def signed_version(signature: str, asset: str) -> str:
    """The version a signature says it was made for.

    A `.sig` is a minisign signature file, base64'd so it can sit in JSON. Its
    third line is the trusted comment — `timestamp:…<TAB>file:…<TAB>version:…`
    — which the signature covers.
    """
    try:
        text = base64.b64decode(signature, validate=True).decode("utf-8")
    except (binascii.Error, UnicodeDecodeError):
        refuse(f"{asset}.sig is not a signature the bundler wrote (not base64 text)")
    lines = text.splitlines()
    if len(lines) < 4 or not lines[2].startswith("trusted comment: "):
        refuse(f"{asset}.sig is not a minisign signature (no trusted comment)")
    for field in lines[2][len("trusted comment: "):].split("\t"):
        if field.startswith("version:"):
            return field[len("version:"):]
    refuse(
        f"{asset}.sig does not say which version it was signed for — it was made "
        "by a Tauri CLI older than the one release.yml pins, and an installed "
        "copy would refuse it (requireSignedVersion)"
    )


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("--tag", required=True, help="the release tag, e.g. v0.1.30")
    parser.add_argument("--repo", required=True, help="owner/name on GitHub")
    parser.add_argument("--notes", type=pathlib.Path, help="a file holding what the dialog should say")
    parser.add_argument("--assets", type=pathlib.Path, required=True, help="the folder the release's assets were downloaded into")
    parser.add_argument("--date", help="publication time, RFC 3339 (default: now)")
    args = parser.parse_args()

    # The tag is the version (D-102), and it becomes part of every URL below.
    if not re.fullmatch(r"v\d+\.\d+\.\d+", args.tag):
        refuse(f"{args.tag!r} is not a release tag (vMAJOR.MINOR.PATCH)")
    version = args.tag[1:]
    if not re.fullmatch(r"[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+", args.repo):
        refuse(f"{args.repo!r} is not an owner/name")

    platforms = {}
    for platform, asset in PLATFORMS.items():
        file = args.assets / asset
        if not file.is_file() or file.stat().st_size == 0:
            refuse(f"{asset} is not among the release's assets")
        signature_file = args.assets / f"{asset}.sig"
        if not signature_file.is_file():
            refuse(f"{asset} has no signature beside it ({asset}.sig)")
        signature = signature_file.read_text(encoding="utf-8").strip()
        if not signature:
            refuse(f"{asset}.sig is empty")
        signed = signed_version(signature, asset)
        if signed != version:
            refuse(f"{asset} is signed for version {signed}, and this release is {version}")
        platforms[platform] = {
            "signature": signature,
            "url": f"https://github.com/{args.repo}/releases/download/{args.tag}/{asset}",
        }

    notes = args.notes.read_text(encoding="utf-8").strip() if args.notes else ""
    date = args.date or datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")

    json.dump(
        {"version": version, "notes": notes, "pub_date": date, "platforms": platforms},
        sys.stdout,
        indent=2,
        ensure_ascii=False,
    )
    sys.stdout.write("\n")


if __name__ == "__main__":
    main()
