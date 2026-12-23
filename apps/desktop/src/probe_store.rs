//! What `ffprobe` said about each picture and recording, kept between
//! sessions (D-233).
//!
//! The window already remembered every answer while it was open (D-194), so a
//! second read of a project probed only what had changed. It forgot them all
//! when it closed, and the first open of the day paid for every file again:
//! measured on the 720-scene project at 14 s with the machine busy, and that
//! first open is exactly when an operator, seeing nothing move, clicks again.
//!
//! An answer is kept under the same key the memo uses: the path, the role,
//! the size and the modification time. A file that changes in any of those is
//! a different file and is probed again. Only usable answers are in the memo
//! in the first place (D-194), so a picture that once failed is always looked
//! at again.
//!
//! One line per file, tab-separated (`→` below), the path last so a path
//! holding a tab is still read back whole:
//!
//! ```text
//! spoonstill probes 2
//! i→204816→1797626102→120000000→1376x768:1:1→C:\project\001.jpg
//! i→310442→1797626102→0→900x1600:1:1:turned→C:\project\002.jpg
//! a→88211→1797626102→0→-→C:\project\001.mp3
//! ```

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use spoonstill_core::SourceGeometry;

/// A file as the probe saw it: where, whether as a picture, how long, last
/// modified. A change to any of them is a different file to a probe.
pub type Key = (PathBuf, bool, u64, Option<SystemTime>);
/// Every answer the window has, by file.
pub type Memo = HashMap<Key, Option<SourceGeometry>>;

const FILE: &str = "probes.tsv";
/// The number goes up when the same file would be measured differently, so no
/// answer from before outlives the change. 2: a photograph turned by its EXIF
/// orientation is measured upright (D-240).
const HEADER: &str = "spoonstill probes 2";

/// The most answers kept. At about 90 bytes a line this is a 4.5 MB file —
/// seventy projects of 720 scenes — and reading it back takes a few tens of
/// milliseconds, against seconds of probing for any one project it spares.
pub const LIMIT: usize = 50_000;

/// Where the answers are kept: beside the activity log, in this machine's
/// spoonstill folder.
pub fn path() -> Option<PathBuf> {
    spoonstill_app::runs_index_path().and_then(|log| log.parent().map(|dir| dir.join(FILE)))
}

/// Every answer in `file`. A missing file, a file from another version and a
/// line that does not read are all simply nothing known: the cost of
/// forgetting is one probe, the cost of misreading is a wrong picture size.
pub fn read(file: &Path) -> Memo {
    let Ok(text) = std::fs::read_to_string(file) else {
        return Memo::new();
    };
    let mut lines = text.lines();
    if lines.next() != Some(HEADER) {
        return Memo::new();
    }
    lines.filter_map(parse).collect()
}

/// Write `memo` to `file`, replacing it whole.
///
/// Answers for files under `root` — the project just read — come first, and
/// any of them whose file has since changed or gone is dropped, so a project
/// edited all day does not fill the file with answers about versions of its
/// pictures that no longer exist. Other projects' answers are kept as they
/// are, up to [`LIMIT`]: checking them would mean touching every folder ever
/// opened, some of them on disks that are no longer there.
///
/// # Errors
///
/// When the folder cannot be made or the file cannot be written. The caller
/// ignores it: a store that cannot be written costs the next open its speed,
/// nothing else.
pub fn write(file: &Path, memo: &Memo, root: &Path) -> std::io::Result<()> {
    let mut text = String::with_capacity(memo.len().min(LIMIT) * 96 + HEADER.len() + 1);
    text.push_str(HEADER);
    text.push('\n');
    let (here, elsewhere): (Vec<_>, Vec<_>) =
        memo.iter().partition(|((p, ..), _)| p.starts_with(root));
    let current = here.into_iter().filter(|(key, _)| unchanged(key));
    for (key, answer) in current.chain(elsewhere).take(LIMIT) {
        if let Some(line) = line(key, *answer) {
            text.push_str(&line);
            text.push('\n');
        }
    }
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir)?;
    }
    // Written beside it and moved into place, so a window closed mid-write
    // leaves the old answers rather than half of the new ones. The process id
    // keeps two windows from writing into one another's partial file.
    let partial = file.with_extension(format!("tsv.{}.partial", std::process::id()));
    std::fs::write(&partial, text)?;
    std::fs::rename(&partial, file).inspect_err(|_| {
        let _ = std::fs::remove_file(&partial);
    })
}

/// Whether the file a key describes is still that file.
fn unchanged((path, _, len, modified): &Key) -> bool {
    std::fs::metadata(path)
        .is_ok_and(|meta| meta.len() == *len && meta.modified().ok() == *modified)
}

fn line((path, image, len, modified): &Key, answer: Option<SourceGeometry>) -> Option<String> {
    // A file with no modification time cannot be told apart from its next
    // version, and a path that is not text, or that holds a line break, cannot
    // be written as one line: those are probed every session, as before.
    let since = modified.as_ref()?.duration_since(UNIX_EPOCH).ok()?;
    let path = path.to_str().filter(|p| !p.contains(['\n', '\r']))?;
    let geometry = answer.map_or_else(
        || "-".to_owned(),
        |g| {
            let (num, den) = g.sar();
            let turned = if g.is_turned() { ":turned" } else { "" };
            format!("{}x{}:{num}:{den}{turned}", g.width(), g.height())
        },
    );
    Some(format!(
        "{}\t{len}\t{}\t{}\t{geometry}\t{path}",
        if *image { 'i' } else { 'a' },
        since.as_secs(),
        since.subsec_nanos()
    ))
}

fn parse(line: &str) -> Option<(Key, Option<SourceGeometry>)> {
    let mut fields = line.splitn(6, '\t');
    let image = match fields.next()? {
        "i" => true,
        "a" => false,
        _ => return None,
    };
    let len = fields.next()?.parse().ok()?;
    let secs = fields.next()?.parse().ok()?;
    let nanos = fields.next()?.parse().ok()?;
    let geometry = match fields.next()? {
        "-" => None,
        size => {
            let (wh, sar) = size.split_once(':')?;
            let (width, height) = wh.split_once('x')?;
            let (sar, turned) = sar
                .strip_suffix(":turned")
                .map_or((sar, false), |sar| (sar, true));
            let (num, den) = sar.split_once(':')?;
            let (width, height) = (width.parse().ok()?, height.parse().ok()?);
            let (num, den) = (num.parse().ok()?, den.parse().ok()?);
            Some(if turned {
                SourceGeometry::new(height, width, den, num).ok()?.turned()
            } else {
                SourceGeometry::new(width, height, num, den).ok()?
            })
        }
    };
    let path = fields.next().filter(|p| !p.is_empty())?;
    let modified = UNIX_EPOCH.checked_add(Duration::new(secs, nanos))?;
    Some(((PathBuf::from(path), image, len, Some(modified)), geometry))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A folder of its own for one test, gone when the test ends.
    struct Scratch(PathBuf);

    impl Scratch {
        fn new(name: &str) -> Self {
            let dir =
                std::env::temp_dir().join(format!("spoonstill-d233-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).expect("a scratch folder");
            Scratch(dir)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn key_of(path: &Path, image: bool) -> Key {
        let meta = std::fs::metadata(path).expect("the file was just written");
        (path.to_path_buf(), image, meta.len(), meta.modified().ok())
    }

    #[test]
    fn answers_come_back_exactly_as_they_were_kept() {
        let dir = Scratch::new("kept");
        let picture = dir.path().join("001.jpg");
        let recording = dir.path().join("002.mp3");
        std::fs::write(&picture, b"picture").expect("write");
        std::fs::write(&recording, b"recording").expect("write");
        let geometry = SourceGeometry::new(1376, 768, 4, 3).expect("a geometry");
        let mut memo = Memo::new();
        memo.insert(key_of(&picture, true), Some(geometry));
        memo.insert(key_of(&recording, false), None);
        let sideways = dir.path().join("003.jpg");
        std::fs::write(&sideways, b"a photograph on its side").expect("write");
        memo.insert(key_of(&sideways, true), Some(geometry.turned()));
        // A path with a tab in it — legal on a Mac — comes back whole. It is
        // another project's, so it is kept without being looked for.
        let tabbed = PathBuf::from("/Volumes/film/a\tb/003.jpg");
        memo.insert(
            (tabbed, true, 9, Some(UNIX_EPOCH + Duration::new(5, 7))),
            Some(geometry),
        );

        let file = dir.path().join("store").join(FILE);
        write(&file, &memo, dir.path()).expect("written");
        assert_eq!(read(&file), memo);
        // Nothing half-written is left beside it.
        let names: Vec<_> = std::fs::read_dir(file.parent().expect("a folder"))
            .expect("listed")
            .map(|e| e.expect("entry").file_name())
            .collect();
        assert_eq!(names, [FILE]);
    }

    #[test]
    fn a_file_that_changed_since_is_not_kept_for_the_project_just_read() {
        let dir = Scratch::new("changed");
        let picture = dir.path().join("001.jpg");
        std::fs::write(&picture, b"first version").expect("write");
        let old = key_of(&picture, true);
        std::fs::write(&picture, b"the second, longer version").expect("write");
        let new = key_of(&picture, true);
        let mut memo = Memo::new();
        memo.insert(old.clone(), None);
        memo.insert(new.clone(), None);
        // Another project's answer is kept unchecked, even though its file is
        // nowhere: its disk may simply not be plugged in.
        let away = (
            PathBuf::from("Z:/elsewhere/001.jpg"),
            true,
            5,
            Some(UNIX_EPOCH),
        );
        memo.insert(away.clone(), None);

        let file = dir.path().join(FILE);
        write(&file, &memo, dir.path()).expect("written");
        let back = read(&file);
        assert!(back.contains_key(&new));
        assert!(!back.contains_key(&old));
        assert!(back.contains_key(&away));
    }

    #[test]
    fn anything_unreadable_is_nothing_known() {
        let dir = Scratch::new("unreadable");
        let file = dir.path().join(FILE);
        assert!(read(&file).is_empty(), "no file");
        std::fs::write(&file, "spoonstill probes 0\ni\t1\t2\t3\t-\tC:/a.jpg\n").expect("write");
        assert!(read(&file).is_empty(), "another version's file");
        std::fs::write(&file, "spoonstill probes 1\ni\t1\t2\t3\t-\tC:/a.jpg\n").expect("write");
        assert!(read(&file).is_empty(), "sizes from before D-240");
        std::fs::write(
            &file,
            HEADER.to_owned()
                + "\n\
             x\t1\t2\t3\t-\tC:/role.jpg\n\
             i\tlong\t2\t3\t-\tC:/len.jpg\n\
             i\t1\t2\t3\t0x768:1:1\tC:/zero-width.jpg\n\
             i\t1\t2\t3\t-\t\n\
             i\t1\t2\t3\t10x10:1:1\n\
             i\t1\t2\t3\t10x10:1:1\tC:/good.jpg\n",
        )
        .expect("write");
        let back = read(&file);
        assert_eq!(back.len(), 1, "only the one good line: {back:?}");
        assert!(back.keys().all(|(p, ..)| p == Path::new("C:/good.jpg")));
    }

    #[test]
    fn the_store_stops_growing_at_its_limit_keeping_the_project_just_read() {
        let dir = Scratch::new("limit");
        let picture = dir.path().join("001.jpg");
        std::fs::write(&picture, b"picture").expect("write");
        let mut memo = Memo::new();
        memo.insert(key_of(&picture, true), None);
        for n in 0..LIMIT + 10 {
            memo.insert(
                (
                    PathBuf::from(format!("Z:/old/{n}.jpg")),
                    true,
                    1,
                    Some(UNIX_EPOCH),
                ),
                None,
            );
        }
        let file = dir.path().join(FILE);
        write(&file, &memo, dir.path()).expect("written");
        let back = read(&file);
        assert_eq!(back.len(), LIMIT);
        assert!(back.contains_key(&key_of(&picture, true)));
    }
}
