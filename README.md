<div align="center">

<img src="assets/brand/icon.svg" width="96" alt="spoonstill">

# spoonstill

**Turn a folder of pictures and narration into one finished MP4.**

[![ci](https://github.com/VijaysinghPuwar/spoonstill/actions/workflows/ci.yml/badge.svg)](https://github.com/VijaysinghPuwar/spoonstill/actions/workflows/ci.yml)
[![release](https://img.shields.io/github/v/release/VijaysinghPuwar/spoonstill?include_prereleases&label=download)](https://github.com/VijaysinghPuwar/spoonstill/releases/latest)
[![platforms](https://img.shields.io/badge/macOS-%C2%B7%20Windows-black)](#install)
[![rust](https://img.shields.io/badge/rust-1.94%20·%20edition%202024-b7410e)](rust-toolchain.toml)
[![unsafe forbidden](https://img.shields.io/badge/unsafe-forbidden-success)](Cargo.toml)

<br>

<img src="assets/demo/render.gif" width="640" alt="Four stills, each moving slowly, cut on the narration spoken over it, with the words burned into the frame">

<sub>Four scenes, rendered by `still render --subtitles boxed`. Rebuild it with `make demo`.</sub>

</div>

---

spoonstill pairs each picture with its narration, moves a camera over the
picture for exactly as long as the narration lasts, and joins the scenes into
one film. Scenes render in parallel and are cached by content, so a second
render encodes only what changed.

- **Narration** from your own recordings, from text read by a neural voice
  (online, or fully on your computer), or none. Mixed freely in one film.
- **Camera**: classic Ken Burns, or the Recap camera with eased moves, punch,
  whip and dissolve cuts, and depth parallax.
- **Subtitles**: nineteen looks, seven of them timed word by word, and an
  `.srt` beside the film if you want one.
- **Output**: 16:9, 9:16 or 1:1, from 720p to 4K, H.264 and AAC in MP4.
- **Two front ends, one engine**: the `still` command line and a desktop app
  for macOS and Windows.

It is a batch renderer, not an editor. There is no timeline; the unit of work
is a folder, and it is built for projects of hundreds of scenes. The input is
still images, so it is not the tool for cutting video footage.

**Contents** · [Install](#install) · [Quick start](#quick-start) ·
[Guide](#guide) · [Command reference](#command-reference) ·
[Configuration](#configuration) · [Troubleshooting](#troubleshooting) ·
[How it works](#how-it-works) · [Development](#development) ·
[Status](#status) · [Licence](#licence)

---

## Install

Download from the
**[latest release](https://github.com/VijaysinghPuwar/spoonstill/releases/latest)**:

| Machine | Desktop app | Command line |
|---|---|---|
| macOS, Apple Silicon or Intel | `spoonstill-macOS.dmg` | `still-macOS-AppleSilicon.tar.gz`<br>`still-macOS-Intel.tar.gz` |
| Windows 10 or 11, 64-bit | `spoonstill-Windows-Installer.exe` | `still-Windows.zip` |

Or use the installer script, which does both and picks the right build:

```bash
# macOS
curl -fsSL https://raw.githubusercontent.com/VijaysinghPuwar/spoonstill/master/scripts/install.sh | bash
```

```powershell
# Windows (PowerShell)
irm https://raw.githubusercontent.com/VijaysinghPuwar/spoonstill/master/scripts/install.ps1 | iex
```

The script verifies the SHA-256 checksum, puts `still` on your PATH, installs
the app, and offers to fetch FFmpeg if it is missing. It needs no administrator
rights and writes only inside your user folder.

### Requirements

**FFmpeg** does the encoding and is not bundled. Install it from the app
(**Settings › Install it for me**) or from a terminal:

```bash
still doctor              # what is installed, what is missing, which encoders work
still doctor --install    # fetch what is missing
```

By hand: `brew install ffmpeg` on macOS, `winget install Gyan.FFmpeg` on
Windows.

A **voice** is needed only if you want written lines read aloud. There are three
providers, covered under [Voices](#voices).

### Updates

The app checks for a newer version when it opens and every six hours, and
offers it. Every update is verified against this project's signature before it
is installed, and never installed over a running render. This starts with
0.1.32; an older copy has no updater and is replaced by hand once. The `still`
command is a separate file: re-run the installer script to update it.

### Unsigned builds

The builds are not code-signed yet, so the operating system warns that it
cannot identify the publisher. The installer script avoids the warning. If you
downloaded through a browser:

- **macOS**: press **Done** on the dialog, then **System Settings › Privacy &
  Security › Open Anyway**, or run
  `xattr -dr com.apple.quarantine /Applications/spoonstill.app` once.
  Right-click › Open no longer works on macOS 15 and later.
- **Windows**: on the SmartScreen dialog, **More info › Run anyway**.

Or [build from source](#development).

---

## Quick start

```bash
still new ~/holiday ~/Pictures/trip/*.jpg ~/Voice\ Memos/*.m4a   # make a project
still validate ~/holiday                                         # check it before encoding anything
still render ~/holiday --out ~/holiday.mp4                       # render
```

`still new` copies your files in as `001`, `002`, … and pairs each picture
with a recording, by matching name first and by position second. Your originals
are never moved, renamed or overwritten.

In the app: choose a folder, add pictures, text and audio with the three import
buttons, then walk the five steps on the left: **Scenes**, **Voice**,
**Subtitles**, **Output**, **Render**.

---

## Guide

### The project folder

A project is a folder. Everything in it is optional, including `project.yaml`:
a folder of images is already a valid project.

```
holiday/
├── project.yaml     settings; a render never writes to it
├── scenes.csv       optional; when present it is the whole scene list
├── 001.jpg
├── 001.m4a          narration for 001.jpg, paired by name
├── 002.jpg
├── 002.txt          a line to be spoken over 002.jpg
├── removed/         scenes you took out; nothing is ever deleted
└── .spoonstill/     cache, logs and the render lock; safe to delete
```

A scene is every file that shares a numeric stem, so the numbers are the
running order. Narration can be added later with `still add`: `017.mp3` goes
onto scene 017, and a file with any other name goes onto the next scene that
has none.

| | Extensions |
|---|---|
| Pictures | `jpg` `jpeg` `png` `webp` `tif` `tiff` `bmp` `heic` |
| Recordings | `mp3` `m4a` `wav` `aac` `flac` `ogg` `opus` `wma` |
| Written lines | `txt`, and `md` only when its name matches a picture |

Extensions are a hint. Every file is probed before a render, so a truncated
JPEG is reported by `still validate` and not four minutes into an encode.

### Narration

Each scene has exactly one source of sound:

| Beside the picture | Result |
|---|---|
| A recording | It is the narration. The scene is as long as the recording. |
| A text file | A voice reads it. The scene is as long as the speech. |
| Both | The recording is the narration and the text is its caption. |
| Nothing | The picture holds for `defaults.duration` seconds (4.0), silent. |

Scene length always comes from the audio, measured after normalization, never
estimated from the text. A 500-scene film lands within one frame of the sum of
its scenes.

Every narration is brought toward −16 LUFS with a single linear gain, limited
by a −1.5 dBTP peak ceiling, so a phone recording and a synthetic voice sit
together. There is no compression. Synthesized speech has its leading and
trailing padding trimmed; your own recordings are never trimmed.

### Voices

| Provider | What it is | Needs |
|---|---|---|
| `edge` (default) | Microsoft's online neural voices, about 310 of them | Internet; `still voices --install` |
| `kokoro` | 15 voices that run on this computer: nine English, six Hindi | A one-time download of about 850 MB |
| `piper` | 12 voices that run on this computer, in English, Spanish, French, German, Italian, Portuguese, Russian and Arabic | A one-time download of about 820 MB |

```bash
still voices                              # the catalogue
still voices en-GB                        # filter by name or locale
still voices --use en-GB-OliverNeural     # the fallback voice for every project on this machine
still render ~/holiday --voice en-GB-OliverNeural --speed 1.1

still voices --provider kokoro --install
still render ~/holiday --provider kokoro --voice Atlas

still voices --provider piper --install
still render ~/holiday --provider piper --voice es_ES-davefx-medium
```

`--voice`, `--provider` and `--speed` (0.5 to 2) apply to one run and never
edit `project.yaml`.

When no voice is named, the script of each line picks one that can read it; 21
languages are covered. A line goes to the voice for the script most of its
letters are in, so one Greek letter in an English sentence does not switch the
voice.

The Kokoro install also fetches the models the renderer uses to time
word-by-word subtitles by ear and to read pictures for the Recap camera. The
app offers it the first time the Voice screen opens without it.

Piper is for narration offline in a language Kokoro does not read. Its voices
were chosen for licences that allow a published film: their recordings are
public domain, CC0 or CC BY. The three CC BY voices (`en_GB-cori-medium`,
`fr_FR-siwis-medium`, `ar_JO-clartts-medium`) say so in `still voices`, and
want a credit where you publish. With no voice named, a line in Cyrillic or
Arabic script gets the Russian or Arabic voice; a line in Latin letters gets
`en_US-john-medium`, because the script cannot tell Spanish from English, so
name the voice for a Spanish, French, German, Italian or Portuguese project.
Piper itself (GPL-3.0) is installed from PyPI into its own folder and run as a
separate program; spoonstill does not include it.

The online service is free and has limits: it sometimes answers with silence,
and it stops answering after a few hundred new lines. A render retries the
first and waits out the second (up to an hour) while encoding everything already
spoken. A line still silent after its retries is asked for again once every
other line has had its turn, so one stubborn line no longer stops the film.
Stopping loses nothing; the next render asks only for the lines still missing.
Keep `edge-tts` at 7.4 or newer (**Update voice tool** in Settings): from 7.4
it asks again by itself when the service drops a line before any audio, which
older copies report as silence. A render says so when it finds an older one.

### Subtitles

Off unless asked for, because text burned into the picture cannot be removed
without rendering again.

```bash
still subtitles                                   # list the looks
still render ~/holiday --subtitles karaoke
still render ~/holiday --subtitles boxed --subtitle-position top
still render ~/holiday --no-subtitles --srt       # clean picture, a .srt beside the film
```

| Look | |
|---|---|
| `classic` | White with a black edge and soft shadow, no box. The default. |
| `boxed` | White on a rounded translucent black plate. Most legible over a busy picture. |
| `band` | White on a black bar across the full width. |
| `card` | Near-black on a warm off-white card. |
| `punch` | Heavy yellow with a thick black edge. |
| `minimal` | Small and light, shadow only. |
| `recap` | Heavy white with a thin crimson edge, a few words at a time. |
| `bold` | Heavy white, thick black edge, hard shadow, one line. |
| `glow` | Heavy white with a soft cyan halo. |
| `pill` | Dark text on a white rounded tag, a few words at a time. |
| `karaoke` ◆ | White capitals, three words at a time; the spoken word turns yellow and grows. |
| `pop` ◆ | One to three big words popping in; the spoken word is yellow. |
| `reveal` ◆ | One line that builds as it is said; the newest word is yellow. |
| `wordbox` ◆ | White capitals; the spoken word sits on a purple box. |
| `storyglow` ◆ | White capitals with a dark-blue edge and blue glow. |
| `stranger` | Heavy serif capitals in ivory with a crimson edge. |
| `storybook` ◆ | Warm serif in cream; the spoken word lights in gold. |
| `cinematic` ◆ | Tall condensed capitals, wide tracking; the spoken word lights in crimson. |
| `system` | Squared capitals on a navy plate with a cyan border. |

◆ timed by the word. With the on-computer install, each word lights on the
frame it is heard. Without it, words are placed by the pauses in the narration,
usually within a tenth of a second.

Captions change on the narration's own pauses, found by listening to the audio,
so a recording you made is timed the same way as synthesized speech.

Every measurement in a look is a fraction of the frame, so it is the same
design at 720p, at 4K and in a vertical film. The app's preview is drawn by the
renderer at the shape you are rendering.

Latin, Greek, Cyrillic and Devanagari are shaped and drawn correctly. Other
scripts (Bengali, Tamil, Arabic, Chinese, emoji) are not drawn yet, and
`still validate` names the characters it cannot draw before you render.

The text is drawn by spoonstill and composited with FFmpeg's `overlay`, so no
`libass` or `libfreetype` build of FFmpeg is needed.

### Size and shape

```bash
still resolutions
still render ~/holiday --resolution 4k
still render ~/holiday --aspect shorts --resolution 1080p
```

| | 16:9 | 9:16 | 1:1 |
|---|---|---|---|
| `720p` | 1280×720 | 720×1280 | 720×720 |
| `1080p` (default) | 1920×1080 | 1080×1920 | 1080×1080 |
| `1440p` / `2k` | 2560×1440 | 1440×2560 | 1440×1440 |
| `2160p` / `4k` | 3840×2160 | 2160×3840 | 2160×2160 |

`--aspect` also takes `shorts`, `reel`, `tiktok` and `story` (all 9:16),
`landscape`, `portrait` and `square`. The size names the short edge, so 4K
vertical is 2160×3840. 4K is the ceiling.

If your pictures are smaller than the frame, `validate` and `render` say so and
name the `--short-edge` that shows every scene at its own detail.

### Camera

**Classic** (the default) is Ken Burns: six moves (`zoom-in`, `zoom-out`,
`pan-left`, `pan-right`, `pan-up`, `pan-down`) and nine anchors. Each scene's
move is derived from the scene itself, so it varies across the film and is
identical on every re-render. Set `zoom_direction` and `zoom_anchor` in
`scenes.csv` to choose one yourself. The picture is cover-fitted onto a canvas
three times the output size before the move runs, so the frame cannot leave
the image and a zoom does not lose resolution.

**Recap** (`--camera recap`, or `camera: recap`) is the recap-channel look:

- Pushes, pulls, pans, tilts and drifts on an eased clock, with a grade and a
  vignette.
- Most cuts land with a short zoom punch. Some whip across under motion blur or
  dissolve. A line that says time has passed dips to black.

With the [on-computer install](#voices) it also reads the pictures:

- The move aims at each picture's points of interest, a push goes into a
  thought bubble when there is one, and action panels get crisper cuts than
  quiet ones.
- **Living pictures**: a depth model separates near from far, and they slide a
  little against each other as the camera moves. On by default under this
  camera; `--living off` turns it off.

Each cut is drawn inside the scene it opens, so scenes still render in parallel
and are still cached one by one.

### Editing the scene list

```bash
still add     ~/holiday more/*.jpg   # copy more files in, numbered and paired
still move    ~/holiday 8 1          # scene 008 to the front
still remove  ~/holiday 12 4         # take scenes out
still picture ~/holiday 5 new.jpg    # replace one scene's picture
still import-chapter ~/book chapter.txt --apply   # cut a chapter into scenes awaiting pictures
```

Nothing is deleted. Removed scenes and replaced pictures go to `removed/`. A
scene's files move together, and an interrupted renumber is finished or undone
by the next command.

### Performance and the cache

Scenes render several at a time. The default is one worker per two cores, at
most four, and then fewer if memory requires it:

| Output | Peak memory per worker |
|---|---|
| 720p | 369 MB |
| 1080p | 768 MB |
| 1440p | 1219 MB |
| 4K | 2630 MB |

`--jobs` sets the encoders and `--audio-jobs` the narration queue. The two
overlap: a scene starts encoding as soon as its own narration is ready.
The number of jobs changes the timing and nothing else: `--jobs 1` and
`--jobs 4` produce byte-identical films, and a gate checks it on every push.

Every narration and every finished segment is stored under the hash of what
went into it:

- A second render of an unchanged project encodes nothing.
- A killed render resumes where it stopped.
- Changing one narration in a 500-scene project re-renders one scene.
- Switching a look, a voice or a size and switching back is free: the cache
  keeps two earlier generations. `--keep-cache` keeps everything.
- A damaged cached segment is detected at the join, named, discarded and
  rebuilt on the next render.

`.spoonstill/` holds no authority and can be deleted at any time. Two renders
of the same project are refused by an OS-level lock.

Measured on Apple Silicon at 1080p: 500 classic scenes (a 1000-second film) in
about 2.5 minutes cold; 280 Recap scenes with living pictures, an on-computer
voice and word-timed subtitles (a 22-minute film) in under 10 minutes cold.
The measurements are in `ffmpeg-findings.md` and `decisions.md`, with the
commands that reproduce them.

**Graphics card.** Renders use a hardware encoder when `still doctor` has
proved one works by encoding a frame with it. The card encodes; the picture is
still drawn on the processor, so a card also lets more scenes run at once — up
to 8 instead of 4, as many as the memory free at the start allows once an
on-computer voice has its share. Measured on a Ryzen 7 7700X with an RTX 3060,
30 scenes at 1440p: 54 s against 98 s on the processor. Windows' Media
Foundation encoder is never chosen on its own, because it measured slower
than the processor. The card bands slightly on smooth gradients;
`--encoder off` (one run) or `still doctor --graphics off` (always) renders
with libx264. Each encoder keys its own segments, so switching loses no
work.

---

## Command reference

Every command takes `--help`.

| Command | |
|---|---|
| `still new DIR [FILE…]` | Make a project and optionally fill it. |
| `still add DIR FILE…` | Copy pictures, recordings and text in, numbered and paired. |
| `still import-chapter DIR CHAPTER` | Cut a chapter into scenes. Shows the cuts; `--apply` writes them. `--by time\|1\|2\|3`. |
| `still picture DIR SCENE FILE` | Set a scene's picture. `--remove` takes it off, `--to SCENE` moves it. |
| `still move DIR SCENE POSITION` | Move a scene. |
| `still remove DIR SCENE…` | Take scenes out, keeping their files in `removed/`. |
| `still validate DIR` | Report every problem at once. `--list` shows all scenes, `--no-probe` skips the file checks. |
| `still render DIR` | Render the project. Flags below. |
| `still render-scene` | Render one `--image` and `--audio` to one segment at `--out`. |
| `still voices [FILTER]` | List voices. `--provider`, `--install`, `--use VOICE`, `--forget`. |
| `still subtitles` | List the subtitle looks. |
| `still resolutions` | List sizes and shapes. |
| `still doctor` | Check required programs and hardware encoders. `--install`, `--graphics on\|off`. |
| `still diagnostics export` | One text file describing what happened, credentials redacted. |
| `still diagnostics where` | Where the logs are. |
| `still licences` | Licences of everything built into the binary. |

**`still render`**

| Flag | |
|---|---|
| `--out PATH` | Where the film goes. Defaults to the project's `output`. |
| `-j, --jobs N` | Scenes encoded at once. |
| `--audio-jobs N` | Narrations resolved at once. |
| `--provider NAME` · `--voice VOICE` · `--speed X` | Voice for this run. |
| `--subtitles [LOOK]` · `--no-subtitles` | Burn subtitles in, or not. |
| `--subtitle-position top\|bottom` | Which edge they sit against. |
| `--srt` · `--no-srt` | Save a `.srt` beside the film, or not. |
| `--camera classic\|recap` | Camera for this run. |
| `--living on\|off` | Depth parallax under the Recap camera. |
| `--aspect RATIO` | `16:9`, `9:16`, `1:1`, or a name such as `shorts`. |
| `--resolution SIZE` · `--short-edge PIXELS` | Output size. One or the other. |
| `--fps N` | Frame rate. |
| `--encoder auto\|off\|NAME` | Hardware encoder, libx264, or one by name. |
| `--keep-cache` | Do not sweep superseded segments. |
| `--force` | Kept for older scripts. It does not override a running render's lock. |

Every flag is an override for one run. A render never writes to
`project.yaml`.

---

## Configuration

### `project.yaml`

Optional, and so is every key. An unknown key is an error, not ignored. The
values below are the defaults, except `motion_seed`, which `still new` writes.

```yaml
output: out.mp4
aspect: 16:9            # 16:9 · 9:16 · 1:1
resolution: 1080p       # 720p · 1080p · 1440p · 2160p  (or short_edge: 1080)
fps: 30
camera: classic         # or recap
manifest: scenes.csv    # a scene list to use instead of scanning the folder
motion_seed: v2         # a reorder then re-encodes nothing

defaults:
  duration: 4.0         # seconds a silent picture holds
  zoom_amount: 0.10

tts:
  provider: edge        # or kokoro, or piper
  voice: default        # default lets each line's script choose
  trim_head: 0.10       # padding kept on synthesized speech
  trim_tail: 0.25

encode:
  preset: medium
  crf: 18

subtitles:
  enabled: false
  theme: classic
  position: bottom      # or top
  srt: false
```

### `scenes.csv`

When present it is the complete scene list and the folder is not scanned.
Each row gives an `image` and exactly one of `text`, `audio_file` or
`duration`; `caption` is separate, because it is not a source of sound.

```csv
image,text,audio_file,voice,duration,zoom_direction,zoom_anchor,caption
img/001.jpg,,audio/001.m4a,,,zoom-in,center,"What the viewer reads"
img/002.jpg,A line to be spoken.,,en-GB-OliverNeural,,pan-left,,
img/003.jpg,,,,6.0,,,
```

Paths are resolved inside the project folder; one that escapes it is refused,
symlinks included.

### Output

| | |
|---|---|
| Video | H.264 in MP4, `yuv420p`, BT.709, limited range, square pixels |
| Audio | AAC-LC, 192 kbps, 48 kHz, stereo |
| Encode | `-preset medium -crf 18` by default |
| Time base | 90 kHz |

Every segment and the finished film are checked against this profile before
they are accepted, because FFmpeg's concat joins mismatched segments without a
warning.

---

## Troubleshooting

```bash
still doctor                 # is everything it needs installed?
still validate ~/holiday     # every problem in the project, at once
still diagnostics export --project ~/holiday --out ~/bundle.txt
```

| Message | Meaning |
|---|---|
| *no scenes* | No pictures were found, or FFmpeg is missing and every picture failed its check. Run `still doctor`. |
| *2 files claim to be this scene's image* | Two pictures share a number. Remove or rename one. |
| *2 audio sources* | A scene has two ways to be narrated. Keep one. |
| *N files are part-way through a rename* | A move or remove was interrupted. Run it again and it recovers. |
| *characters no bundled font can draw* | The caption uses a script that is not drawn yet. |
| *edge does not offer a voice called …* | Microsoft's list changes. `still voices` shows what exists now. |
| *the voice service has stopped answering for now* | A warning. The render waits and continues. |
| *stills are smaller than the frame* | A warning. It names a `--short-edge` that avoids enlarging them. |
| *the film is missing scene N* | A cached segment was damaged and has been discarded. Render again. |

A failed or stopped render leaves the output folder as it found it: the film is
written to a temporary file and moved into place only after it has been
checked.

Render to a local disk. Network shares are the one setup known to produce
damaged segments and probe timeouts. Copy the finished film across afterwards.

Every command is logged: per project under `.spoonstill/`, and machine-wide in
`runs.csv` (**Settings › Activity log**, or `still diagnostics where`). Attach
the `diagnostics export` file to an
[issue](https://github.com/VijaysinghPuwar/spoonstill/issues).

---

## How it works

```mermaid
flowchart TD
    A["still render DIR"] --> B["import and validate"]
    B -->|errors| X["report all of them, encode nothing"]
    B --> D["lock the project"]
    D --> E["audio pool: speak, normalize, measure"]
    E -->|"as each narration lands"| F["render pool: filter graph, encode, check profile"]
    F --> G["concat by stream copy"]
    G --> H["check the film's profile and length"]
    H --> J["the film"]
```

| Crate | |
|---|---|
| `spoonstill-core` | The domain model: motion, geometry, timing, scenes, caption layout, validation rules. No dependencies. |
| `spoonstill-media` | The process boundary. The only place a process is spawned; probing, scene rendering, audio normalization, the join, the caption and depth drawers. |
| `spoonstill-tts` | Voice providers: Edge online; Kokoro and Piper on this computer, each with its helper. |
| `spoonstill-state` | The event log, the machine-wide `runs.csv`, the diagnostics bundle. |
| `spoonstill-app` | Import, caches, worker pools, capacity planning, the film. |
| `spoonstill-cli` | `still`: arguments in, `spoonstill-app` calls out. |
| `apps/desktop` | The Tauri 2 window. No logic of its own; each control calls `spoonstill-app`. |

Rules the code holds, each enforced by a test:

- FFmpeg is always given an argument vector, never a shell string.
- A scene's length is the measured length of its normalized audio.
- The renderer never writes to `project.yaml`.
- Programs are located by full path, never run by bare name.
- A segment gets its final name only after it passes the profile check.
- `spoonstill-core` depends on nothing concrete.
- `unsafe` is forbidden across the workspace.

---

## Development

Needs [Rust](https://rustup.rs) 1.94 (pinned in `rust-toolchain.toml`) and
FFmpeg on `PATH`.

```bash
git clone https://github.com/VijaysinghPuwar/spoonstill.git
cd spoonstill
cargo build --release -p spoonstill-cli       # target/release/still
cargo run   --release -p spoonstill-desktop   # the app
```

```bash
make test       # the workspace's tests
make lint       # clippy with warnings denied, formatting, workflows, scripts, app.js
make fixtures   # synthesize the test media
make gates      # the exit gates
make demo       # rebuild the GIF above from a real render
```

`make gates` renders real media and checks real properties of the result.
It runs 40 checks and prints pass or fail for each. Before a pull request:
`make lint && make test && make gates`.

| | |
|---|---|
| Rust | **~71,900 lines** across 6 crates and a Tauri app |
| UI | ~6,100 lines of hand-written HTML, CSS and JS; no framework, no build step |
| Tests | **1035 `#[test]` functions**, 23 integration suites |
| Exit gates | 40, in three scripts |
| Decisions | 201 numbered decisions in `decisions.md` |

**CI** runs eight jobs on every push: the dependency audit, format, clippy and
the full test suite on macOS and on Windows, both installer scripts executed
for real, the app updating itself on both systems, and the exit gates.
The 40 `make gates` checks are written to run under Git Bash on Windows as
well; the cancellation gate is skipped there.

**Documents**, in order of authority:

| | |
|---|---|
| [`decisions.md`](decisions.md) | 201 numbered decisions, each with the evidence behind it. Read it before proposing a design change. |
| [`plan.md`](plan.md) | Milestones, each with exit gates that are runnable commands. |
| [`ffmpeg-findings.md`](ffmpeg-findings.md) | Benchmarks on real hardware, with reproduction commands. |
| [`PROCESS.md`](PROCESS.md) | How work is done here: reproduce, fix, prove the test fails without the fix. |
| [`findings.md`](findings.md) | Open defects. |

---

## Status

| Milestone | | |
|---|---|---|
| **M0** toolchain, workspace, architecture boundary | complete | 8/8 gates |
| **M1** one scene, end to end | complete | 8/8 gates |
| **M2** whole projects: import, validation, speech, subtitles, parallel render | complete | 24/24 gates |
| **M3** state database and reporting | resume works without it; the reporting index is not built | |
| **M4** desktop app | shipping | |
| **M5** distribution | self-update shipped; code signing, notarization and a bundled FFmpeg are not | |

Known limits:

- Builds are unsigned, and FFmpeg must be installed separately.
- Subtitles draw Latin, Greek, Cyrillic and Devanagari only.
- The online voices are a free service with a 24 kHz ceiling and usage limits.
- One long recording is one scene; it is not split on silence yet.

---

## Licence

No licence has been chosen for spoonstill's own code yet; until one is, all
rights are reserved by the author.

The fonts compiled into the binary (Inter, Noto Sans Devanagari, Montserrat,
Fraunces, Bebas Neue, Orbitron) are under the SIL Open Font License. Their
notices ship in every release as
[`THIRD-PARTY-NOTICES.md`](THIRD-PARTY-NOTICES.md), and `still licences` prints
them.

<div align="center">
<br>
<sub>Built by <a href="https://github.com/VijaysinghPuwar">Vijay Puwar</a>.</sub>
</div>
