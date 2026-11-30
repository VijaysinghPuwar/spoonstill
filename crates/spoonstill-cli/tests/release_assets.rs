//! The release's asset names are a contract between three files (D-125).
//!
//! `release.yml` builds and names them, the publish gate asserts the exact set
//! before undrafting, and `install.sh` / `install.ps1` construct the same names
//! to download. D-098 already recorded what happens when one of the three
//! changes alone: every installer 404s on a release that looks complete.
//!
//! Nothing in a YAML file or a shell script is type-checked, so this is the
//! only thing that can hold them together.

use std::path::{Path, PathBuf};

/// Every asset a finished release carries, without `SHA256SUMS.txt`.
///
/// Five, not six: the `.msi` was the same Windows app as the `.exe` and asked
/// the person downloading to choose between two things that install the same
/// program (D-133).
const ASSETS: [&str; 5] = [
    "still-macOS-AppleSilicon.tar.gz",
    "still-macOS-Intel.tar.gz",
    "still-Windows.zip",
    "spoonstill-macOS.dmg",
    "spoonstill-Windows-Installer.exe",
];

/// The one file that carries every checksum (D-133).
const SUMS: &str = "SHA256SUMS.txt";

/// What an installed copy on a Mac updates from (D-218). Not in [`ASSETS`],
/// because that list is the five things a person downloads and this is not
/// one of them — it is named for what reads it.
const UPDATE_ARCHIVE: &str = "updater-macOS.app.tar.gz";

/// The file every installed copy asks for to find a release (D-218).
const UPDATE_MANIFEST: &str = "updater.json";

/// The files an installed copy installs, each of which must arrive signed.
/// On Windows the update *is* the installer.
const SIGNED: [&str; 2] = [UPDATE_ARCHIVE, "spoonstill-Windows-Installer.exe"];

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("the workspace root")
        .to_path_buf()
}

/// A file in the tree, **with its line endings as the repository stores
/// them**.
///
/// A Windows checkout writes every text file but the shell scripts with CRLF
/// (D-189 pinned only those), so the same `Cargo.lock` reads
/// `"\r\nname = \"tauri\"\r\n"` there. D-218's first push matched across a
/// line break in two tests — `"\nname = \"tauri\"\n"`, `"\n  update:\n"` —
/// which passed on the Mac that wrote them and failed the Windows leg on a
/// tree with nothing wrong in it. Reproduced before it was changed: a
/// `core.autocrlf=true` clone on that same Mac fails exactly those two.
///
/// Nothing here asserts a line ending, so nothing is lost by reading every
/// file one way; a test that did would have to read the bytes itself.
fn read(relative: &str) -> String {
    std::fs::read_to_string(root().join(relative))
        .unwrap_or_else(|e| panic!("{relative}: {e}"))
        .replace("\r\n", "\n")
}

/// The publish gate lists the exact set, so every asset — and every checksum
/// beside it — has to appear in it.
///
/// The gate's list is what the **build jobs upload**, which is still one
/// `.sha256` per asset: they are computed by the job that built each binary and
/// verified here, and only then folded into one file (D-133).
#[test]
fn the_publish_gate_lists_every_asset_and_its_checksum() {
    let workflow = read(".github/workflows/release.yml");
    let gate = workflow
        .split("NAMES")
        .nth(1)
        .expect("the publish gate's heredoc");

    for asset in ASSETS.into_iter().chain([UPDATE_ARCHIVE]) {
        assert!(
            gate.contains(asset),
            "{asset} is built but the publish gate does not require it, so a \
             release missing it would still be undrafted"
        );
        assert!(
            gate.contains(&format!("{asset}.sha256")),
            "{asset} has no checksum in the publish gate — the installers \
             verify before they install, so a missing one fails there instead"
        );
    }
    // D-218: and a signature for each file an installed copy installs. A
    // release that publishes without one looks complete on the page and is
    // one no copy in the field will accept.
    for asset in SIGNED {
        assert!(
            gate.lines()
                .any(|line| line.trim() == format!("{asset}.sig")),
            "{asset}.sig is not in the publish gate, so a release whose update \
             was never signed would still be undrafted"
        );
    }
}

/// And every asset the gate demands is one something actually produces.
#[test]
fn the_publish_gate_demands_nothing_that_is_never_built() {
    let workflow = read(".github/workflows/release.yml");
    let gate = workflow
        .split("NAMES")
        .nth(1)
        .expect("the publish gate's heredoc");

    for line in gate.lines().map(str::trim).filter(|l| !l.is_empty()) {
        let Some(name) = line
            .strip_suffix(".sha256")
            .or_else(|| line.strip_suffix(".sig"))
            .or(Some(line))
        else {
            continue;
        };
        if !name.contains('.') || name.starts_with(')') {
            continue;
        }
        assert!(
            ASSETS.contains(&name) || name == UPDATE_ARCHIVE,
            "the gate requires {name}, which this test does not know how to \
             build — one of the two lists is out of date"
        );
    }
}

/// The installers download by name. A rename that reaches only the workflow
/// produces a release that publishes and cannot be installed (D-098).
#[test]
fn the_installers_ask_for_the_names_the_release_publishes() {
    let unix = read("scripts/install.sh");
    for asset in [
        "still-macOS-AppleSilicon.tar.gz",
        "still-macOS-Intel.tar.gz",
        "spoonstill-macOS.dmg",
    ] {
        assert!(
            unix.contains(asset),
            "install.sh does not mention {asset}, so it is asking for something \
             the release does not have"
        );
    }

    let windows = read("scripts/install.ps1");
    assert!(
        windows.contains("still-Windows.zip"),
        "install.ps1 does not mention still-Windows.zip"
    );
}

/// D-133. The finished release page is five downloads and one list.
///
/// The build jobs still write a `.sha256` per asset and the publish gate still
/// verifies every one of them — that check is what catches a corrupted upload,
/// and it happens before anybody can download anything. What changed is the
/// *page*: the five twins are folded into `SHA256SUMS.txt` and then deleted, so
/// someone choosing a file to click reads five names instead of eleven.
///
/// Three ways this breaks silently, one assertion each: the gate stops making
/// the file (installers 404), it stops deleting the twins (the page is noisy
/// again and nobody notices, because everything still works), or an installer
/// keeps asking for the per-asset name that no longer exists.
#[test]
fn the_release_publishes_one_checksum_file_and_deletes_the_twins() {
    let workflow = read(".github/workflows/release.yml");

    assert!(
        workflow.contains(&format!("> {SUMS}"))
            && workflow.contains(&format!("upload \"$TAG\" {SUMS}")),
        "{SUMS} is never built or never uploaded, so both installers download a \
         404 and refuse to install anything"
    );
    assert!(
        workflow.contains("gh release delete-asset"),
        "the per-asset .sha256 files are uploaded and never removed, so the \
         release page is back to a checksum twin after every download"
    );

    // Both installers read the one file, and neither constructs the old name.
    for installer in ["scripts/install.sh", "scripts/install.ps1"] {
        let text = read(installer);
        assert!(
            text.contains(SUMS),
            "{installer} does not download {SUMS}, so it has nothing to verify \
             against"
        );
        assert!(
            !text.contains("$Asset.sha256") && !text.contains("$ASSET.sha256"),
            "{installer} still asks for a per-asset checksum, which the release \
             no longer publishes — it would 404 and refuse to install"
        );
    }
}

/// The `.msi` is gone, and nothing may quietly ask for it again (D-133).
///
/// It bundled the same Windows application as the `.exe`. Two installers for
/// one program is a question put to the person downloading that they have no
/// way to answer, and `tauri.conf.json` producing one that the workflow never
/// collects would be a silent build cost.
#[test]
fn nothing_still_builds_or_expects_the_windows_msi() {
    for file in [
        ".github/workflows/release.yml",
        "apps/desktop/tauri.conf.json",
        "scripts/install.sh",
        "scripts/install.ps1",
        "README.md",
    ] {
        let text = read(file);
        assert!(
            !text.contains(".msi"),
            "{file} still refers to a .msi, which is no longer built — either \
             the reference is dead or the bundle target came back"
        );
    }
}

/// The publish step leaves the checkout, so it names the repository (D-133).
///
/// `gh` resolves which repository it means by asking `git`, and the step
/// verifies checksums inside `mktemp -d` on purpose — a downloaded asset must
/// not be confusable with a built one. From there `git` has nothing to answer
/// with and every `gh` call dies with "not a git repository".
///
/// This is not hypothetical: D-125 added the download-and-verify block and it
/// had never executed, because v0.1.4 was built before it existed and the gate
/// it replaced counted assets without fetching any. The first tag that reached
/// it — v0.1.5 — built all six binaries and then failed to publish them.
///
/// Asserted rather than trusted because the failure is invisible until a tag
/// is cut, which is the most expensive moment to discover it.
#[test]
fn the_publish_step_names_the_repository_because_it_leaves_the_checkout() {
    let workflow = read(".github/workflows/release.yml");
    let undraft = workflow
        .split("- name: Undraft")
        .nth(1)
        .expect("the publish job's Undraft step");

    // Everything before the script body is the step's own env block.
    let env = undraft.split("run: |").next().unwrap_or_default();
    assert!(
        env.contains("GH_REPO:"),
        "the Undraft step does not set GH_REPO, and it runs `gh` from a temp \
         directory — every call there fails with \"not a git repository\""
    );

    // And it really does leave the checkout, or the assertion above is guarding
    // nothing and should be reconsidered rather than kept as decoration.
    assert!(
        undraft.contains("mktemp -d"),
        "the Undraft step no longer works in a temp directory — if the \
         verification moved back into the checkout, GH_REPO is no longer what \
         makes this work and this test is now lying about why"
    );
}

/// Folding the checksums cannot weld two rows together (D-133).
///
/// v0.1.5 published a `SHA256SUMS.txt` with four lines for five assets:
///
/// ```text
/// fe227e6b…  still-Windows.zip2e5aade4…  still-macOS-AppleSilicon.tar.gz
/// ```
///
/// The Windows packaging step wrote its `.sha256` with `-NoNewline`, so `cat`
/// ran the next asset's row onto the end of it. `still-Windows.zip` stopped
/// being findable and `install.ps1` refused to install at all;
/// `still-macOS-AppleSilicon.tar.gz` matched a three-field line and failed its
/// checksum. Both binaries were perfectly good — only the manifest was wrong.
///
/// It survived the publish job's own verification because that loop checks
/// each `.sha256` **individually**, and each one is valid on its own. Only the
/// concatenation is broken, which is why the fold now has a check of its own.
///
/// Three defences, because the producer is a PowerShell step nobody re-reads:
/// it writes an explicit newline, the fold re-terminates every record, and the
/// result is counted before it is uploaded.
#[test]
fn the_checksum_fold_cannot_weld_two_assets_into_one_line() {
    let workflow = read(".github/workflows/release.yml");

    assert!(
        !workflow.contains("cat *.sha256"),
        "the sums are folded with `cat`, so a file without a trailing newline \
         welds onto the next one and that asset becomes unfindable"
    );
    assert!(
        workflow.contains("awk 1 *.sha256"),
        "the fold no longer re-terminates each record"
    );

    // The producer, which is where the missing newline actually came from.
    assert!(
        workflow.contains(r#""$hash  $name`n""#),
        "the Windows packaging step no longer writes a newline after its \
         checksum line — `-NoNewline` without an explicit `n is what broke \
         v0.1.5"
    );

    // And the result is verified before anyone can download it.
    assert!(
        workflow.contains("rows have been welded together"),
        "nothing counts the lines in SHA256SUMS.txt, so a welded file would \
         publish again exactly as it did before"
    );
}

/// D-128. The Windows installer cannot be run from here, so what can be
/// checked is checked.
///
/// There is no PowerShell on the machine this project is developed on, and
/// D-071 still puts Windows in scope. These are the two shapes that were wrong
/// and would be invisible until an operator hit them.
#[test]
fn the_windows_installer_compares_path_entries_rather_than_substrings() {
    let ps1 = read("scripts/install.ps1");

    assert!(
        !ps1.contains("-notlike \"*$InstallDir*\""),
        "the substring PATH test is back: an unrelated `…\\spoonstill\\bin-old` \
         entry counts as this one, so the real folder is never added and \
         `still` is not found after installing"
    );
    assert!(
        ps1.contains("$userPath.Split(';')"),
        "PATH is a list and has to be compared as one"
    );

    // Beside, then over — the same rule as D-119 and D-120.
    assert!(
        ps1.contains("still.exe.new") && ps1.contains("Move-Item"),
        "the installer copies straight onto the live still.exe, so a copy that \
         fails part-way leaves neither the old build nor the new one"
    );
}

/// The same replacement rule on the Unix side, which *can* be run — and was.
#[test]
fn the_unix_installer_stages_before_it_replaces() {
    let sh = read("scripts/install.sh");
    assert!(
        sh.contains("still.new") && sh.contains("mv -f"),
        "install.sh writes over the live binary in place"
    );
}

/// D-129. The advisory ignore list is a record of somebody having looked, and
/// it goes stale.
///
/// Every entry names the advisory it silences, and the file carries a review
/// date. This asserts the shape rather than the contents — the contents are
/// checked by `cargo audit` itself in CI, which fails on anything not listed.
#[test]
fn the_advisory_ignore_list_says_why_and_when_it_was_last_read() {
    let audit = read(".cargo/audit.toml");

    assert!(
        audit.contains("Reviewed 2026-08-30"),
        "the ignore list has no review date, so nobody can tell whether it \
         describes today's dependencies or last year's"
    );
    assert!(
        audit.contains("Review again by"),
        "the ignore list is not time-bounded"
    );

    // Every ignored advisory is annotated. An unexplained RUSTSEC id in this
    // file is exactly the thing the file exists to prevent.
    for line in audit.lines() {
        let line = line.trim();
        if line.starts_with("\"RUSTSEC-") {
            assert!(
                line.contains('#'),
                "an advisory is silenced with no reason beside it: {line}"
            );
        }
    }

    // And CI actually runs it, or the list is decoration.
    let ci = read(".github/workflows/ci.yml");
    assert!(
        ci.contains("cargo audit --deny warnings"),
        "nothing runs the audit, so a new advisory would never be noticed"
    );
}

// ---------------------------------------------------------------- D-218 ----
//
// The window updates itself. Everything below is the part of that which lives
// in a YAML file, a JSON file and a Python script — none of it type-checked,
// most of it executed only when a tag is cut, and all of it trusted by every
// installed copy.

fn config() -> serde_json::Value {
    serde_json::from_str(&read("apps/desktop/tauri.conf.json")).expect("tauri.conf.json is JSON")
}

/// What an installed copy is compiled to ask, and whom it is compiled to
/// believe.
///
/// Each line here is a way the updater could be made to install something it
/// should not, or to install nothing ever again — and none of them would fail
/// a build.
#[test]
fn an_installed_copy_asks_this_projects_releases_and_believes_only_its_key() {
    let config = config();
    let updater = &config["plugins"]["updater"];

    // One address, on this project's own releases, over TLS, ending in the
    // name the publish job uploads. `latest` is what makes a published
    // release reach anyone: the workflow moves that word (D-138).
    let endpoints: Vec<&str> = updater["endpoints"]
        .as_array()
        .expect("the updater has endpoints")
        .iter()
        .filter_map(serde_json::Value::as_str)
        .collect();
    assert_eq!(
        endpoints,
        [format!(
            "https://github.com/VijaysinghPuwar/spoonstill/releases/latest/download/{UPDATE_MANIFEST}"
        )],
        "an installed copy asks somewhere other than this project's latest release"
    );

    // The signature names its version, so a list that announces a new number
    // over an old, genuinely signed installer is refused. Off, the version
    // comparison is the only thing between an operator and a rollback, and the
    // list it compares against is not signed.
    assert_eq!(
        updater["requireSignedVersion"],
        serde_json::Value::Bool(true),
        "requireSignedVersion is off: a tampered list can walk an installation backwards"
    );

    // Nothing with `dangerous` in its name, anywhere — plain HTTP, certificates
    // that do not verify. `update-e2e.py` sets one through `--config` for a
    // server on the runner itself; the file that ships must not.
    let text = read("apps/desktop/tauri.conf.json");
    assert!(
        !text.to_lowercase().contains("dangerous") && !text.contains("allowDowngrades"),
        "the shipped configuration relaxes a check the updater makes"
    );

    // The key is a *public* key. Its base64 is a two-line minisign file, and
    // the first line says which half it is.
    let key = updater["pubkey"].as_str().expect("the updater has a key");
    assert!(
        key.starts_with("dW50cnVzdGVkIGNvbW1lbnQ6IG1pbmlzaWduIHB1YmxpYyBrZXk6"),
        "pubkey is not a minisign public key (it should begin with the base64 of \
         `untrusted comment: minisign public key:`)"
    );

    // And the bundler is told to make what the updater installs.
    assert_eq!(
        config["bundle"]["createUpdaterArtifacts"],
        serde_json::Value::Bool(true),
        "nothing builds the archive an installed Mac updates from, or signs anything"
    );
}

/// The private half of the key is in two repository secrets and nowhere in
/// the tree.
///
/// A secret key committed once is a key that has to be replaced, and every
/// installed copy trusts the old one: they could never be updated again
/// without being reinstalled by hand.
#[test]
fn the_signing_key_is_not_in_the_tree() {
    // Spelled in two halves so this file is not the one place it appears.
    let marker = ["encrypted ", "secret key"].concat();
    // The base64 the Tauri CLI wraps that same line in, as it opens a key file.
    let wrapped = [
        "dW50cnVzdGVkIGNvbW1lbnQ6IHJzaWdu",
        "IGVuY3J5cHRlZCBzZWNyZXQga2V5",
    ]
    .concat();

    let mut stack = vec![root()];
    let mut scanned = 0;
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().into_owned();
            if path.is_dir() {
                // Build output and checkouts of other people's code.
                if !matches!(name.as_str(), "target" | ".git" | "plan" | "node_modules") {
                    stack.push(path);
                }
                continue;
            }
            let Ok(text) = std::fs::read_to_string(&path) else {
                continue; // not text
            };
            scanned += 1;
            assert!(
                !text.contains(&marker) && !text.contains(&wrapped),
                "{} holds a signing key's private half",
                path.display()
            );
        }
    }
    assert!(scanned > 100, "only {scanned} files were looked at");
}

/// Every update is signed by one step, and verified before anyone is offered
/// it.
///
/// Four things, and each is a release that publishes cleanly and that no
/// installed copy can use — or, for the second, a key that every step of
/// every job could read.
#[test]
fn every_update_is_signed_in_one_place_and_verified_before_it_is_published() {
    let workflow = read(".github/workflows/release.yml");

    // The key reaches exactly one step: the bundler's. Named twice there — the
    // key and its password — and nowhere else in any workflow.
    assert_eq!(
        workflow
            .matches("secrets.TAURI_SIGNING_PRIVATE_KEY")
            .count(),
        2,
        "the signing key is handed to more than the one step that signs"
    );
    let bundle = workflow
        .split("- name: Bundle")
        .nth(1)
        .and_then(|rest| rest.split("- name:").next())
        .expect("the Bundle step");
    assert!(
        bundle.contains("secrets.TAURI_SIGNING_PRIVATE_KEY }}")
            && bundle.contains("secrets.TAURI_SIGNING_PRIVATE_KEY_PASSWORD }}"),
        "the Bundle step is not given the key it signs with"
    );
    assert!(
        !read(".github/workflows/ci.yml").contains("TAURI_SIGNING_PRIVATE_KEY"),
        "ci.yml reaches for the release key — it runs on every push and has no use for it"
    );

    // `app` is asked for by name on the Mac: the archive is made from the
    // `.app`, and not when the `.app` is only a step towards the disk image.
    assert!(
        workflow.contains("bundles: app,dmg"),
        "the macOS leg no longer asks for the `.app`, so no update archive is made"
    );

    let undraft = workflow
        .split("- name: Undraft")
        .nth(1)
        .expect("the publish job's Undraft step");
    let published = undraft
        .find("--draft=false")
        .expect("the step that publishes");

    // Verified with the key in the tree, against the version in the tag, by a
    // second implementation — and before the release is public.
    let verified = undraft
        .find("minisign -V")
        .expect("nothing verifies an update's signature before it is published");
    assert!(
        verified < published,
        "the signatures are verified after the release is already public"
    );
    assert!(
        undraft.contains("is signed for version") && undraft.contains("${TAG#v}"),
        "nothing checks that a signature names the version being released"
    );

    // And the list an installed copy reads is up before the word `latest`
    // moves onto this release, or there is a moment when every copy asks for
    // a file that is not there.
    let listed = undraft
        .find(&format!("upload \"$TAG\" {UPDATE_MANIFEST}"))
        .expect("the list an installed copy reads is never uploaded");
    assert!(
        listed < published,
        "{UPDATE_MANIFEST} is uploaded after the release is public"
    );
    assert!(
        undraft.contains("scripts/updater-manifest.py"),
        "the list is no longer written by the script the tests run"
    );
}

/// The bundler that signs is the one the dependencies were tested with.
///
/// `release.yml` and `ci.yml` each install the Tauri CLI at an exact version
/// (D-125), and `Cargo.lock` pins the `tauri` crate. A CLI from another minor
/// line bundles a crate it was not released with — v0.1.18's macOS leg failed
/// an hour after v0.1.17's built for exactly that kind of drift (D-197) — and
/// D-218 added a second reason: a CLI before 2.12 writes signatures that do
/// not name their version, which every installed copy now refuses.
#[test]
fn the_bundler_is_pinned_to_the_line_the_lockfile_was_tested_with() {
    let lock = read("Cargo.lock");
    let tauri = lock
        .split("[[package]]")
        .find(|package| package.contains("\nname = \"tauri\"\n"))
        .and_then(|package| package.split("version = \"").nth(1))
        .and_then(|rest| rest.split('"').next())
        .expect("Cargo.lock pins tauri");
    // `2.12.7` and `2.12.6` are one line; `2.11.4` is another.
    let line = |version: &str| {
        version
            .rsplit_once('.')
            .map_or(version, |(line, _patch)| line)
            .to_owned()
    };

    for file in [".github/workflows/release.yml", ".github/workflows/ci.yml"] {
        let text = read(file);
        let pinned = text
            .split("tauri-cli --version '=")
            .nth(1)
            .and_then(|rest| rest.split('\'').next())
            .unwrap_or_else(|| panic!("{file} does not install an exact tauri-cli"));
        assert_eq!(
            line(pinned),
            line(tauri),
            "{file} bundles with tauri-cli {pinned}, and Cargo.lock builds tauri {tauri}"
        );
        assert_eq!(
            text.matches("tauri-cli --version '=").count(),
            1,
            "{file} installs the Tauri CLI in more than one place"
        );
    }
}

/// The update is executed, on both systems, on every push.
#[test]
fn the_update_is_run_for_real_on_both_systems() {
    let ci = read(".github/workflows/ci.yml");
    let job = ci
        .split("\n  update:\n")
        .nth(1)
        .and_then(|rest| rest.split("\n  gates:\n").next())
        .expect("ci.yml has an `update` job");
    for needed in ["macos-15", "windows-2022", "scripts/update-e2e.py"] {
        assert!(
            job.contains(needed),
            "the update job no longer mentions {needed} — the updater would \
             reach an operator on a system where it has never been run"
        );
    }

    // And what it runs still tries the two things that must be refused. A
    // check that has only been seen to say yes has not been seen to work.
    let script = read("scripts/update-e2e.py");
    for case in ["tampered", "rollback", "genuine"] {
        assert!(
            script.contains(&format!("\"{case}\"")) || script.contains(&format!("{case}:")),
            "update-e2e.py no longer runs the {case} case"
        );
    }
}

/// A python to run the manifest script with, or `None` on a machine without
/// one — which is said, and is not a pass.
fn python() -> Option<&'static str> {
    ["python3", "python"].into_iter().find(|name| {
        std::process::Command::new(name)
            .arg("--version")
            .output()
            .is_ok_and(|out| out.status.success())
    })
}

/// A signature file as the bundler writes it: a minisign signature, base64'd,
/// whose trusted comment names a version. The two signature lines are not
/// real — the script reads what a signature *claims* and the publish job's
/// `minisign -V` is what proves it.
fn fake_signature(version: Option<&str>) -> String {
    let named = version.map_or_else(String::new, |v| format!("\tversion:{v}"));
    let text = format!(
        "untrusted comment: signature from tauri secret key\nUlVUZmFrZQ==\n\
         trusted comment: timestamp:1\tfile:x{named}\nZmFrZQ==\n"
    );
    // Base64, by hand: this crate has no encoder and the alphabet is short.
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in text.as_bytes().chunks(3) {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        for (i, shift) in [18, 12, 6, 0].into_iter().enumerate() {
            if i <= chunk.len() {
                out.push(ALPHABET[((n >> shift) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// A made-up release in a scratch folder, and the script run over it.
fn manifest_for(tag: &str, prepare: impl Fn(&Path)) -> std::process::Output {
    static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let dir = std::env::temp_dir().join(format!(
        "spoonstill-manifest-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("scratch");
    for asset in SIGNED {
        std::fs::write(dir.join(asset), b"an installer").expect("scratch");
        std::fs::write(
            dir.join(format!("{asset}.sig")),
            fake_signature(Some("1.2.3")),
        )
        .expect("scratch");
    }
    std::fs::write(dir.join("notes.txt"), "What is new.\n\nSecond paragraph.\n").expect("scratch");
    prepare(&dir);

    let python = python().expect(
        "no python on this machine — release.yml runs scripts/updater-manifest.py with \
         one, and this test runs the same file",
    );
    let out = std::process::Command::new(python)
        .arg(root().join("scripts/updater-manifest.py"))
        .args([
            "--tag",
            tag,
            "--repo",
            "someone/film",
            "--date",
            "2026-01-02T03:04:05Z",
        ])
        .arg("--notes")
        .arg(dir.join("notes.txt"))
        .arg("--assets")
        .arg(&dir)
        .output()
        .expect("the script runs");
    let _ = std::fs::remove_dir_all(&dir);
    out
}

/// The list every installed copy reads is the list the plugin expects, and
/// points at files the release really has.
///
/// The script is run, not read: `release.yml` executes it for the first time
/// when a tag is cut, and what it gets wrong then is every "Update now" on
/// every machine.
#[test]
fn the_list_an_installed_copy_reads_points_at_the_files_the_release_has() {
    let out = manifest_for("v1.2.3", |_| {});
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let list: serde_json::Value = serde_json::from_slice(&out.stdout).expect("it writes JSON");

    assert_eq!(list["version"], "1.2.3", "the tag without its v");
    assert_eq!(list["notes"], "What is new.\n\nSecond paragraph.");
    assert_eq!(list["pub_date"], "2026-01-02T03:04:05Z");

    // The three names the plugin looks a machine up as. One archive serves
    // both Macs — the `.app` in it is universal.
    let platforms = list["platforms"].as_object().expect("platforms");
    let mut names: Vec<&String> = platforms.keys().collect();
    names.sort();
    assert_eq!(names, ["darwin-aarch64", "darwin-x86_64", "windows-x86_64"]);

    let gate = read(".github/workflows/release.yml");
    for (platform, entry) in platforms {
        let url = entry["url"].as_str().expect("a url");
        let file = url.rsplit('/').next().expect("a file name");
        assert_eq!(
            url,
            format!("https://github.com/someone/film/releases/download/v1.2.3/{file}"),
            "{platform} is sent somewhere other than this release's own assets"
        );
        // The name is one the publish gate requires, with a signature — so a
        // rename that reaches only one of the two files fails here.
        assert!(
            SIGNED.contains(&file) && gate.contains(&format!("{file}.sig")),
            "{platform} is pointed at {file}, which the release does not sign"
        );
        assert_eq!(entry["signature"], fake_signature(Some("1.2.3")));
    }
    assert_eq!(platforms["darwin-aarch64"], platforms["darwin-x86_64"]);
}

/// And it refuses, rather than write a list that would be refused later by
/// every copy that reads it.
#[test]
fn a_list_is_not_written_for_a_release_no_copy_would_accept() {
    let refused = |what: &str, tag: &str, prepare: &dyn Fn(&Path)| {
        let out = manifest_for(tag, prepare);
        assert!(
            !out.status.success() && out.stdout.is_empty(),
            "a list was written for a release with {what}"
        );
        String::from_utf8_lossy(&out.stderr).into_owned()
    };

    let why = refused("no signature", "v1.2.3", &|dir| {
        std::fs::remove_file(dir.join(format!("{UPDATE_ARCHIVE}.sig"))).expect("scratch");
    });
    assert!(why.contains("no signature"), "{why}");

    let why = refused("a signature for another version", "v1.2.4", &|_| {});
    assert!(why.contains("signed for version 1.2.3"), "{why}");

    let why = refused("a signature that names no version", "v1.2.3", &|dir| {
        std::fs::write(
            dir.join(format!("{UPDATE_ARCHIVE}.sig")),
            fake_signature(None),
        )
        .expect("scratch");
    });
    assert!(why.contains("does not say which version"), "{why}");

    let why = refused("no installer", "v1.2.3", &|dir| {
        std::fs::remove_file(dir.join("spoonstill-Windows-Installer.exe")).expect("scratch");
    });
    assert!(why.contains("not among the release's assets"), "{why}");

    let why = refused("a tag that is not a version", "latest", &|_| {});
    assert!(why.contains("not a release tag"), "{why}");
}
