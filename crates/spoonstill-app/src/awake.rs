//! Telling the operating system that a render is work the operator asked for
//! (D-242).
//!
//! macOS slows a program whose windows cannot be seen (App Nap): its threads
//! are throttled and so is what it starts. A render in the window is exactly
//! that, because nobody watches a film being made for an hour. A living
//! picture is drawn inside this process (D-225), so it took the whole of it.
//! Measured on an M2 Pro, 24 of the author's scenes at 4K: 136 s with two
//! workers and the window in front, **259 s with three** and the window
//! hidden. The render that led here drew about five frames a second for two
//! hours.
//!
//! The same request keeps a Mac from going to sleep on its own part-way
//! through. The display may still turn off, and closing a laptop's lid still
//! sleeps it.

/// Held for as long as a render runs; the request ends when it is dropped.
#[must_use = "the request ends when this is dropped"]
pub struct Awake {
    /// Foundation's token. `NSProcessInfo.h`: "If the object is deallocated
    /// before the -endActivity: call, the activity will be automatically
    /// ended" — which is what lets this be a guard with no `unsafe` in it.
    #[cfg(target_os = "macos")]
    _activity:
        objc2::rc::Retained<objc2::runtime::ProtocolObject<dyn objc2_foundation::NSObjectProtocol>>,
}

impl Awake {
    /// Ask for the machine's full attention until the guard is dropped.
    ///
    /// Does nothing anywhere but macOS: Windows' equivalents have not been
    /// measured, and a call nobody has run is not a fix.
    pub fn for_render() -> Self {
        #[cfg(target_os = "macos")]
        {
            use objc2_foundation::{NSActivityOptions, NSProcessInfo, NSString};
            // The pool lets go of any reference Foundation left to be
            // released later. Without it, on a thread that has no pool of its
            // own, dropping ours would not be the last one.
            let activity = objc2::rc::autoreleasepool(|_| {
                NSProcessInfo::processInfo().beginActivityWithOptions_reason(
                    NSActivityOptions::UserInitiated,
                    &NSString::from_str("Rendering a film"),
                )
            });
            Awake {
                _activity: activity,
            }
        }
        #[cfg(not(target_os = "macos"))]
        Awake {}
    }
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::Awake;

    /// What `pmset` says this process is asking for.
    fn asked() -> bool {
        let listed = std::process::Command::new("/usr/bin/pmset")
            .args(["-g", "assertions"])
            .output()
            .expect("pmset is part of macOS");
        let me = format!("pid {}(", std::process::id());
        String::from_utf8_lossy(&listed.stdout)
            .lines()
            .any(|line| line.contains(&me) && line.contains("Rendering a film"))
    }

    /// D-242. Read from the system, not from our own guard: the request is
    /// there while the guard is held and gone once it is dropped. A guard
    /// that never let go would keep a Mac awake after the film was finished.
    #[test]
    fn the_request_lasts_exactly_as_long_as_the_guard() {
        assert!(!asked(), "nothing is asked for before a render");
        let awake = Awake::for_render();
        assert!(asked(), "macOS was not told a render is running");
        drop(awake);
        assert!(!asked(), "the request outlived the render");
    }
}
