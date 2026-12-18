//! What the providers that run on this computer share (D-220, D-232).
//!
//! Kokoro and Piper each keep a private Python environment beside `runs.csv`,
//! made by pressing Install. Finding a Python to make one from, naming the
//! programs inside one, and reading the one line of a failure worth showing
//! are the same job for both, so they are written once, here, rather than
//! once per provider and then a little differently (D-111).

use std::path::{Path, PathBuf};

use spoonstill_media::tools::locate;

/// The Pythons Install tries, best first: the versions the speech libraries
/// publish builds for, then whatever `python3` is.
pub(crate) fn pythons() -> Vec<(PathBuf, Vec<&'static str>)> {
    const VERSIONS: [&str; 5] = ["3.12", "3.13", "3.11", "3.14", "3.10"];
    let mut out: Vec<(PathBuf, Vec<&'static str>)> = Vec::new();
    if cfg!(windows) {
        for version in VERSIONS {
            out.push((
                locate("py"),
                vec![match version {
                    "3.12" => "-3.12",
                    "3.13" => "-3.13",
                    "3.11" => "-3.11",
                    "3.14" => "-3.14",
                    _ => "-3.10",
                }],
            ));
        }
        out.push((locate("python"), Vec::new()));
        return out;
    }
    for version in VERSIONS {
        for dir in ["/opt/homebrew/bin", "/usr/local/bin"] {
            let path = Path::new(dir).join(format!("python{version}"));
            if path.is_file() {
                out.push((path, Vec::new()));
            }
        }
        let framework = PathBuf::from(format!(
            "/Library/Frameworks/Python.framework/Versions/{version}/bin/python3"
        ));
        if framework.is_file() {
            out.push((framework, Vec::new()));
        }
        let located = locate(&format!("python{version}"));
        if located.is_absolute() && located.is_file() && !out.iter().any(|(p, _)| *p == located) {
            out.push((located, Vec::new()));
        }
    }
    out.push((locate("python3"), Vec::new()));
    out
}

/// A program inside a virtual environment, spelled the way the platform lays
/// one out.
pub(crate) fn in_venv(root: &Path, program: &str) -> PathBuf {
    if cfg!(windows) {
        root.join("Scripts").join(format!("{program}.exe"))
    } else {
        root.join("bin").join(program)
    }
}

/// The last line of a failure worth showing an operator: not blank, and not
/// a warning printed on the way to the real error.
pub(crate) fn last_line(stderr: &str) -> String {
    stderr
        .lines()
        .rev()
        .map(str::trim)
        .find(|line| !line.is_empty() && !line.contains("[warning]"))
        .unwrap_or("no output")
        .to_owned()
}

/// A number no other call in this process has had, for temporary names.
pub(crate) fn sequence() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_last_line_skips_blanks_and_warnings() {
        assert_eq!(
            last_line("Traceback\n  boom: it broke\n\n[warning] late\n"),
            "boom: it broke"
        );
        assert_eq!(last_line(""), "no output");
    }

    #[test]
    fn a_venv_program_is_where_the_platform_puts_it() {
        let path = in_venv(Path::new("v"), "python");
        if cfg!(windows) {
            assert_eq!(path, Path::new("v").join("Scripts").join("python.exe"));
        } else {
            assert_eq!(path, Path::new("v").join("bin").join("python"));
        }
    }

    #[test]
    fn every_sequence_number_is_new() {
        let a = sequence();
        let b = sequence();
        assert_ne!(a, b);
    }
}
