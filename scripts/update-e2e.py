#!/usr/bin/env python3
"""Run the window's own update, for real, on this machine (D-218).

    python3 scripts/update-e2e.py

Everything else that checks the updater reads it: the Rust tests call its
functions, `ui_contract.rs` scans the page, the release gate verifies a
signature. None of them *installs anything*. An update is the one feature whose
whole job is to replace the program while it runs, on two operating systems
that do that differently, and a version of it that had never once been executed
would reach an operator as the thing that was supposed to save them from
reinstalling.

So this builds the tree twice — once as itself, signed, and once pretending to
be version 0.0.1 — installs the old one the way an operator has it, serves the
new one from this machine, and lets the old one update itself three times:

  tampered   one byte of the download is wrong. It must be refused.
  rollback   the list announces 9.9.9 but hands over the build signed for
             this version — an old installer under a new number. Refused.
  genuine    it must install, start again as the new version, and find
             nothing newer.

The two refusals come first, and matter as much as the install: a signature
check that has only ever been seen to say yes has not been seen to work.

**The shipped app has no test hook, and this does not add one.** The old build
is this tree's Rust unchanged. Its page is this tree's page plus one line,
appended to a copy, that presses "Update now" when the dialog appears — so
what runs is the path an operator's click takes: the page's own handler, the
Rust command, the download, the verification, the swap and the relaunch.

It uses a key made here and thrown away, and an address on this machine, both
through `--config`. The release key is not needed and is never read.

Needs: cargo, `cargo tauri` (the version release.yml pins), and a desktop
session — it opens the real window. Windows uses the NSIS installer exactly as
the release does; macOS uses the `.app`.
"""

from __future__ import annotations

import argparse
import functools
import http.server
import json
import os
import pathlib
import platform
import plistlib
import secrets
import shutil
import socket
import subprocess
import sys
import tempfile
import threading
import time
from typing import NoReturn

ROOT = pathlib.Path(__file__).resolve().parent.parent
DESKTOP = ROOT / "apps" / "desktop"
MAC = sys.platform == "darwin"
WINDOWS = sys.platform == "win32"

# The stand-in's version. Anything below the tree's own.
OLD = "0.0.1"
BINARY = "spoonstill-desktop"

# Appended to a *copy* of app.js for the old build. Once: after a refusal the
# same button reads "Try again", and pressing that for ever would be a loop.
PRESS = """
// update-e2e: press "Update now" once, the way a person would.
{
  let pressed = false;
  setInterval(() => {
    const dialog = document.getElementById("update-dialog");
    const button = document.getElementById("update-install");
    if (!pressed && !dialog.hidden && !button.disabled) {
      pressed = true;
      button.click();
    }
  }, 250);
}
"""


def say(text: str) -> None:
    print(text, flush=True)


def fail(text: str) -> NoReturn:
    raise SystemExit(f"\nFAILED: {text}")


def run(command: list[str], **kwargs) -> subprocess.CompletedProcess:
    say("  $ " + " ".join(str(part) for part in command))
    return subprocess.run(command, check=True, **kwargs)


def tree_version() -> str:
    return json.loads((DESKTOP / "tauri.conf.json").read_text(encoding="utf-8"))["version"]


def free_port() -> int:
    with socket.socket() as probe:
        probe.bind(("127.0.0.1", 0))
        return probe.getsockname()[1]


def target_dir() -> pathlib.Path:
    return pathlib.Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "target"))


def one(pattern: str, where: pathlib.Path) -> pathlib.Path:
    """The single file matching `pattern` under `where`, newest if several."""
    found = sorted(where.rglob(pattern), key=lambda path: path.stat().st_mtime)
    if not found:
        fail(f"the bundler left no {pattern} under {where}")
    return found[-1]


def bundle(config: pathlib.Path, extra_env: dict[str, str] | None = None) -> pathlib.Path:
    """`cargo tauri build` with one override file. Returns the bundle folder."""
    env = dict(os.environ)
    env.update(extra_env or {})
    kind = "app" if MAC else "nsis"
    run(
        ["cargo", "tauri", "build", "--bundles", kind, "--config", str(config), "--", "--locked"],
        cwd=DESKTOP,
        env=env,
    )
    return target_dir() / "release" / "bundle" / ("macos" if MAC else "nsis")


# ----------------------------------------------------------- the installed app


class Installed:
    """The copy an operator has: where it is, what version, is it running."""

    def __init__(self, work: pathlib.Path, into: pathlib.Path | None = None):
        if MAC:
            # Its own folder by default. `--into /Applications` puts it where
            # an operator has it, under a name that cannot be mistaken for —
            # or land on — the copy they actually use.
            self.app = (into / "spoonstill update test.app") if into else (work / "installed" / "spoonstill.app")
            self.exe = self.app / "Contents" / "MacOS" / BINARY
        else:
            # Where the NSIS installer puts a per-user install. Asked of the
            # installer's own record once it has run (see `locate`); this is
            # only the place to look before then.
            self.app = pathlib.Path(os.environ["LOCALAPPDATA"]) / "spoonstill"
            self.exe = self.app / f"{BINARY}.exe"

    def locate(self) -> None:
        """Windows: find what the installer actually installed, and where.

        This was written on a Mac and first runs on Windows in CI (D-218), so
        the two things it would otherwise assume — the folder, and the
        program's file name — are read back from the installer instead.
        """
        if not WINDOWS:
            return
        import winreg  # noqa: PLC0415 - Windows only

        try:
            with winreg.OpenKey(
                winreg.HKEY_CURRENT_USER,
                r"Software\Microsoft\Windows\CurrentVersion\Uninstall\spoonstill",
            ) as key:
                where = winreg.QueryValueEx(key, "InstallLocation")[0].strip('"')
                if where:
                    self.app = pathlib.Path(where)
        except OSError:
            say(f"  (no uninstall record found; looking in {self.app})")
        programs = [
            path for path in self.app.glob("*.exe") if not path.name.lower().startswith("uninstall")
        ]
        say(f"  installed in {self.app}: {sorted(path.name for path in self.app.glob('*'))}")
        named = [path for path in programs if path.stem == BINARY]
        if named or programs:
            self.exe = (named or programs)[0]

    def install(self, old: pathlib.Path) -> None:
        if MAC:
            shutil.rmtree(self.app, ignore_errors=True)
            self.app.parent.mkdir(parents=True, exist_ok=True)
            # `ditto`, as Finder copies an app: symlinks and attributes kept.
            run(["ditto", str(old), str(self.app)])
        else:
            run([str(old), "/S"])
            for _ in range(60):
                self.locate()
                if self.exe.is_file():
                    break
                time.sleep(1)
        if not self.exe.is_file():
            fail(f"installing the old build left no {self.exe}")

    def version(self) -> str:
        if MAC:
            with open(self.app / "Contents" / "Info.plist", "rb") as handle:
                return plistlib.load(handle)["CFBundleShortVersionString"]
        shown = subprocess.run(
            [
                "powershell",
                "-NoProfile",
                "-Command",
                f"(Get-Item -LiteralPath '{self.exe}').VersionInfo.ProductVersion",
            ],
            capture_output=True,
            text=True,
            check=False,
        )
        return shown.stdout.strip()

    def start(self) -> None:
        if MAC:
            # Through LaunchServices, as a double-click does — not as a child
            # of this script, which would lend it this script's permissions.
            run(["open", "-n", str(self.app)])
        else:
            subprocess.Popen([str(self.exe)], close_fds=True)  # noqa: S603

    def running(self) -> bool:
        if MAC:
            return subprocess.run(["pgrep", "-f", str(self.exe)], capture_output=True, check=False).returncode == 0
        listed = subprocess.run(
            ["tasklist", "/FI", f"IMAGENAME eq {self.exe.name}", "/NH"],
            capture_output=True,
            text=True,
            check=False,
        )
        return self.exe.stem.lower() in listed.stdout.lower()

    def remove(self) -> None:
        """Take the test copy away again, where it was put somewhere shared."""
        if MAC and self.app.name == "spoonstill update test.app":
            shutil.rmtree(self.app, ignore_errors=True)

    def stop(self) -> None:
        if MAC:
            subprocess.run(["pkill", "-f", str(self.exe)], check=False)
        else:
            subprocess.run(["taskkill", "/F", "/IM", self.exe.name], capture_output=True, check=False)
        for _ in range(40):
            if not self.running():
                return
            time.sleep(0.25)


# -------------------------------------------------------- the activity log


def log_path() -> pathlib.Path:
    """Where `spoonstill_state::runs::config_dir` puts `runs.csv`."""
    if MAC:
        return pathlib.Path.home() / "Library" / "Application Support" / "spoonstill" / "runs.csv"
    return pathlib.Path(os.environ["APPDATA"]) / "spoonstill" / "runs.csv"


class Log:
    """The rows the app has written since this was made."""

    def __init__(self):
        self.path = log_path()
        self.start = self.path.stat().st_size if self.path.is_file() else 0

    def rows(self) -> list[str]:
        if not self.path.is_file():
            return []
        with open(self.path, "rb") as handle:
            # A rolled-over log is shorter than where we started: read it all.
            handle.seek(self.start if self.path.stat().st_size >= self.start else 0)
            text = handle.read().decode("utf-8", "replace")
        return [row for row in text.splitlines() if '"update_' in row]

    def has(self, *needles: str) -> bool:
        return any(all(needle in row for needle in needles) for row in self.rows())


def wait_for(what: str, seconds: int, check) -> None:
    deadline = time.monotonic() + seconds
    while time.monotonic() < deadline:
        if check():
            return
        time.sleep(0.5)
    raise TimeoutError(f"waited {seconds} s and never saw: {what}")


# ------------------------------------------------------------------ the server


class Quiet(http.server.SimpleHTTPRequestHandler):
    def log_message(self, *_):  # noqa: D102 - one line per request is noise
        pass


def serve(folder: pathlib.Path, port: int) -> http.server.ThreadingHTTPServer:
    handler = functools.partial(Quiet, directory=str(folder))
    server = http.server.ThreadingHTTPServer(("127.0.0.1", port), handler)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    return server


def publish(folder: pathlib.Path, port: int, artifact: pathlib.Path, signature: str, version: str, spoil: bool) -> None:
    """Put one release in the served folder, the shape release.yml publishes."""
    shutil.rmtree(folder, ignore_errors=True)
    folder.mkdir(parents=True)
    data = bytearray(artifact.read_bytes())
    if spoil:
        # One byte, in the middle: past any header a parser would reject for
        # its own reasons, so the only thing that can object is the signature.
        data[len(data) // 2] ^= 0x01
    (folder / artifact.name).write_bytes(data)
    # What the plugin looks its own machine up as: `{os}-{arch}`.
    platform_key = {
        ("darwin", "arm64"): "darwin-aarch64",
        ("darwin", "x86_64"): "darwin-x86_64",
        ("win32", "AMD64"): "windows-x86_64",
    }.get((sys.platform, platform.machine()))
    if platform_key is None:
        fail(f"no updater platform name for {sys.platform} {platform.machine()}")
    manifest = {
        "version": version,
        "notes": "update-e2e",
        "pub_date": "2026-01-01T00:00:00Z",
        "platforms": {
            platform_key: {
                "signature": signature,
                "url": f"http://127.0.0.1:{port}/{artifact.name}",
            }
        },
    }
    (folder / "updater.json").write_text(json.dumps(manifest, indent=2), encoding="utf-8")


# ------------------------------------------------------------------- the cases


def refused(installed: Installed, name: str, because: str) -> None:
    """The old build is offered something it must not install."""
    log = Log()
    installed.start()
    try:
        wait_for(
            f"{name}: the install being refused",
            180,
            lambda: log.has('"update_install"', "window command failed"),
        )
    except TimeoutError as slow:
        say("\n".join(log.rows()))
        installed.stop()
        fail(f"{name}: {slow} — and it is now version {installed.version()}")
    rows = log.rows()
    installed.stop()
    if installed.version() != OLD:
        say("\n".join(rows))
        fail(f"{name}: it was refused and the installed version is {installed.version()}, not {OLD}")
    # Refused for *this* reason. A download that failed to arrive would also
    # leave the version alone, and would prove nothing about the signature.
    if not any(because in row for row in rows):
        say("\n".join(rows))
        fail(f"{name}: it was refused, but not because of {because!r}")
    say(f"  {name}: refused, and still {OLD}")


def installs(installed: Installed, new: str) -> None:
    """The old build is offered the real thing."""
    log = Log()
    installed.start()
    try:
        wait_for(f"version {new} on the disk", 240, lambda: installed.version() == new)
        # And it came back by itself, as the new version, with a page that ran:
        # the only thing that writes this row is the relaunched app's own
        # check, two and a half seconds after its window opens.
        wait_for(
            f"the relaunched {new} checking and finding nothing newer",
            180,
            lambda: log.has('"update_check"', f"{new} is the newest version"),
        )
    except TimeoutError as slow:
        say("\n".join(log.rows()))
        installed.stop()
        fail(f"genuine: {slow} — the installed version is {installed.version()}")
    alive = installed.running()
    rows = log.rows()
    installed.stop()
    if not alive:
        say("\n".join(rows))
        fail("genuine: the new version checked for updates and is no longer running")
    if any("window command failed" in row for row in rows):
        say("\n".join(rows))
        fail("genuine: it installed, and a failure was written down on the way")
    say(f"  genuine: {OLD} became {new}, and {new} started by itself")


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("--work", type=pathlib.Path, help="scratch folder (default: a new temporary one)")
    parser.add_argument("--keep", action="store_true", help="leave the scratch folder behind")
    parser.add_argument(
        "--into",
        type=pathlib.Path,
        help="macOS: put the old copy in this folder, as `spoonstill update test.app` "
        "(try /Applications — it is where an operator's copy is, and macOS guards it)",
    )
    args = parser.parse_args()

    if not (MAC or WINDOWS):
        fail("there is no published build for this system to update (D-071)")

    new = tree_version()
    # Not under the repository by default: on macOS a checkout often lives in
    # Desktop or Documents, which the app would need the operator's permission
    # to write to, and a dialog nobody answers looks like a hung update.
    work = (args.work or pathlib.Path(tempfile.mkdtemp(prefix="spoonstill-update-e2e-"))).resolve()
    work.mkdir(parents=True, exist_ok=True)
    port = free_port()
    say(f"updating {OLD} to {new}, in {work}, from 127.0.0.1:{port}")

    # A key for this run only.
    key = work / "throwaway.key"
    password = secrets.token_urlsafe(18)
    run(["cargo", "tauri", "signer", "generate", "--ci", "--force", "-p", password, "-w", str(key)],
        cwd=DESKTOP, stdout=subprocess.DEVNULL)
    public = key.with_suffix(".key.pub").read_text(encoding="utf-8").strip()

    here = {
        "plugins": {
            "updater": {
                "pubkey": public,
                "endpoints": [f"http://127.0.0.1:{port}/updater.json"],
                # This machine, this run. The shipped config has no such line,
                # and `release_assets.rs` asserts that.
                "dangerousInsecureTransportProtocol": True,
            }
        }
    }
    page = work / "page"
    shutil.rmtree(page, ignore_errors=True)
    shutil.copytree(DESKTOP / "ui", page)
    with open(page / "app.js", "a", encoding="utf-8") as script:
        script.write(PRESS)

    new_config = work / "new.json"
    new_config.write_text(json.dumps(here), encoding="utf-8")
    old_config = work / "old.json"
    old_config.write_text(
        json.dumps({
            **here,
            "version": OLD,
            "build": {"frontendDist": str(page)},
            "bundle": {"createUpdaterArtifacts": False},
        }),
        encoding="utf-8",
    )

    say("\n[1/4] the new version, signed")
    made = bundle(new_config, {
        "TAURI_SIGNING_PRIVATE_KEY": key.read_text(encoding="utf-8"),
        "TAURI_SIGNING_PRIVATE_KEY_PASSWORD": password,
    })
    release = work / "release"
    shutil.rmtree(release, ignore_errors=True)
    release.mkdir()
    artifact = shutil.copy2(one("*.app.tar.gz" if MAC else "*-setup.exe", made), release)
    artifact = pathlib.Path(artifact)
    signature = one("*.app.tar.gz.sig" if MAC else "*-setup.exe.sig", made).read_text(encoding="utf-8").strip()

    say("\n[2/4] the old version")
    made = bundle(old_config)
    installed = Installed(work, args.into if MAC else None)
    installed.stop()
    installed.install(made / "spoonstill.app" if MAC else one(f"*{OLD}*-setup.exe", made))
    if installed.version() != OLD:
        fail(f"the old build says it is {installed.version()!r}, not {OLD}")

    say("\n[3/4] two updates that must be refused")
    served = work / "served"
    server = serve(served, port)
    try:
        publish(served, port, artifact, signature, new, spoil=True)
        refused(installed, "tampered", "The signature verification failed")
        publish(served, port, artifact, signature, "9.9.9", spoil=False)
        refused(installed, "rollback", "announced version 9.9.9")

        say("\n[4/4] and the one that must install")
        publish(served, port, artifact, signature, new, spoil=False)
        installs(installed, new)
    finally:
        installed.stop()
        installed.remove()
        server.shutdown()
        # Not left in `target/`. What the second build put there is a 0.0.1
        # that asks this machine for its updates and trusts a key that is about
        # to stop existing, beside an archive signed with it. Build output, so
        # nothing is lost — and nobody opens it by mistake next month.
        shutil.rmtree(made, ignore_errors=True)
        if not args.keep and args.work is None:
            shutil.rmtree(work, ignore_errors=True)

    say(f"\nPASSED: {OLD} refused a tampered download and a rollback, then updated itself to {new}")


if __name__ == "__main__":
    main()
