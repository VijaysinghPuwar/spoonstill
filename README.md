<div align="center">

<img src="assets/brand/icon.svg" width="96" alt="spoonstill">

# spoonstill

**Turn a folder of photos and narration into one finished MP4.**

Ken Burns motion on every still, cut on the narration's own boundaries.
Drop in your files, press Render, walk away.

[![ci](https://github.com/VijaysinghPuwar/spoonstill/actions/workflows/ci.yml/badge.svg)](https://github.com/VijaysinghPuwar/spoonstill/actions/workflows/ci.yml)
[![release](https://img.shields.io/github/v/release/VijaysinghPuwar/spoonstill?include_prereleases&label=download)](https://github.com/VijaysinghPuwar/spoonstill/releases/latest)
[![platforms](https://img.shields.io/badge/macOS-%C2%B7%20Windows-black)](#install)
[![rust](https://img.shields.io/badge/rust-1.94%20·%20edition%202024-b7410e)](rust-toolchain.toml)
[![unsafe forbidden](https://img.shields.io/badge/unsafe-forbidden-success)](Cargo.toml)

<br>

<img src="assets/demo/render.gif" width="640" alt="Four stills, each panning slowly, cut on the narration spoken over it, with the words burned into the frame">

<sub>Four scenes, 15 seconds, rendered by `still render --subtitles boxed`.
Narration spoken by a neural voice from the text beside each photo; the motion,
the cuts and the captions are all the renderer's. Rebuild it with `make demo`.</sub>

</div>

---

## Contents

**Using it** — [What it is](#what-it-is) · [Install](#install) · [Quickstart](#quickstart) ·
[The user guide](#the-user-guide) · [Command reference](#command-reference) ·
[Configuration reference](#configuration-reference) · [Troubleshooting](#troubleshooting)

**Reading it** — [How it works](#how-it-works) · [Engineering notes](#engineering-notes) ·
[Project status](#project-status) · [Build from source](#build-from-source) ·
[The documents](#the-documents) · [Licence](#licence)

---

## What it is

You have 40 photographs and something to say over each one. spoonstill pairs
them up, gives each still a slow zoom or pan, makes each scene **exactly as
long as its narration**, and joins the lot into one MP4.

Narration can be a recording you made, a line of text spoken by a neural voice,
or nothing at all — the still just holds for a few seconds. You can mix all
three in one film.

It is **a batch renderer, not a video editor**. There is no timeline and no
scrubber, on purpose. The unit of work is a folder, and the design point is
**500 scenes, not five** — every choice in here was evaluated at that size.

|  | |
|---|---|
| **Good for** | narrated photo essays, chapter-by-chapter audiobooks with artwork, lecture slides with a voiceover, product walkthroughs, Shorts/Reels cut from a photo set, anything where the picture holds still and the voice carries it |
| **Not for** | editing video clips, trimming footage, transitions and effects, anything with a moving source. spoonstill's input is a **still image**. |

Two ways to drive it, and they are the same program:

- **`still`** — the command line. It is the permanent, complete control
  surface: *if the CLI cannot do it, it does not exist.*
- **spoonstill** — a desktop window (macOS and Windows). Three screens — make
  or open a project, fill it, review and render. It owns no logic of its own;
  every button is one of the commands below.

---

## Install

### 1. Get spoonstill

Grab the build for your machine from the
**[latest release](https://github.com/VijaysinghPuwar/spoonstill/releases/latest)**:

| Your machine | Desktop app | Command line |
|---|---|---|
| **macOS** — Apple Silicon *or* Intel | `spoonstill-macOS.dmg` | `still-macOS-AppleSilicon.tar.gz`<br>`still-macOS-Intel.tar.gz` |
| **Windows 10/11, 64-bit** | `spoonstill-Windows-Installer.exe` | `still-Windows.zip` |

The Mac app is one universal build, so you do not have to know which processor
you have. The one-line installer works that out for the command line too:

**macOS**

```bash
curl -fsSL https://raw.githubusercontent.com/VijaysinghPuwar/spoonstill/master/scripts/install.sh | bash
```

**Windows** (PowerShell)

```powershell
irm https://raw.githubusercontent.com/VijaysinghPuwar/spoonstill/master/scripts/install.ps1 | iex
```

Either script **verifies the SHA-256 checksum before it installs**, puts the
`still` command on your PATH, installs the window, and then offers to fetch
FFmpeg through Homebrew or winget if it is missing. Nothing runs as
administrator and nothing is written outside your own user folder. On macOS the
installer also clears the quarantine attribute itself, so the app just opens
(see [unsigned builds](#unsigned-builds) below for why that matters).

**After that, the app updates itself** ([D-218](decisions.md)). From 0.1.30 it
looks for a newer version when it opens and every few hours while it is open,
and offers it: **Update now** or **Later**. **Settings › Updates** shows the
version you have and has **Check for updates** whenever you want to ask. Each
update is checked against this project's signature before anything is
installed, an update is never installed over a running render, and your
projects are not touched.

Two things it does not do. A copy older than 0.1.30 has no updater in it, so
that one install is still by hand. And it updates the **app** — the `still`
command is a separate file, and re-running the one-line installer above is
still how that moves.

### 2. One thing to install first

spoonstill does the thinking; **FFmpeg** does the pixels. It is not bundled yet
(see [D-062](decisions.md) — a shipped binary needs its own LGPL build first),
so it has to be on your machine.

**You do not have to do this by hand.** In the window, go to **Settings** and
press **Install it for me** under *Video engine* — and under *Voice service*
too, if you want written lines read aloud.

From a terminal, one command checks everything and offers to fetch what is
missing:

```bash
still doctor                  # what is here, what is not
still doctor --install        # fetch whatever is missing
still doctor --graphics off   # render on the processor instead of the graphics card
```

```
  ok       ffmpeg — turning your photos into video
           9.0.1-full_build-www.gyan.dev
  ok       edge — reading your written lines aloud

  graphics — hardware encoders this machine can run
    usable               NVIDIA (NVENC) (h264_nvenc)
    usable               AMD (AMF) (h264_amf)
    no                   Intel (Quick Sync) (h264_qsv)
    usable               Windows (Media Foundation) (h264_mf)

    Renders use the graphics card, NVIDIA (NVENC) unless told otherwise.
```

Or install them yourself, once:

```bash
brew install ffmpeg          # macOS
winget install Gyan.FFmpeg   # Windows

still voices --install       # a neural voice, or: pipx install edge-tts
```

Skip the voice if you are only using recordings you made yourself.

> **A note on voice quality.** Edge TTS is Microsoft's free endpoint and it
> returns 24 kHz mono 48 kbps MP3 — that format is fixed inside `edge-tts`
> itself, because its word-timing arithmetic divides by exactly that bitrate.
> spoonstill does not degrade it further (the working artifact is lossless PCM
> and the film's audio is 192 kbps AAC), but a free service's ceiling is a free
> service's ceiling. A higher-fidelity provider is on the roadmap.

### If you are on Windows, please read this

Windows is a supported target and it is not an afterthought. Every push runs the
full suite on a Windows runner — formatting, clippy with warnings denied, and
`cargo test --workspace`, which renders real media through real FFmpeg — the
installer is executed end to end on a Windows runner on every push, so is the
app updating itself ([D-218](decisions.md)), and the code is additionally
cross-compiled for `x86_64-pc-windows-msvc` before a tag is cut
([D-132](decisions.md)). A session has now been run on real Windows hardware:
`ffmpeg-findings.md` §13 is the first set of numbers in this project that is not
macOS.

The **40 `make gates` checks are written to run on Windows too**
([D-176](decisions.md)): M2 was 23/23 there under Git Bash when that was
measured. The one added since — a caption changing on its narration's pauses,
[D-214](decisions.md) — has been run on macOS only, and says nothing about
Windows until somebody runs it there. One M1 gate is the exception and says so when
it skips — cancellation is a console event on Windows and the harness has no way
to send one, so that assertion stays macOS's. If you are the first person to hit something,
an [issue](https://github.com/VijaysinghPuwar/spoonstill/issues) with
`still doctor` output is genuinely useful.

### Unsigned builds

These builds are **not code-signed yet** — signing certificates are M5 work. The
operating system is telling you it cannot identify the publisher, which is true,
and not that anything is wrong with the file.

**The one-line installer above avoids this entirely.** If you downloaded the
`.dmg` or `.exe` through a browser instead:

- **macOS** — press **Done** on that dialog, never *Move to Trash*. Then either
  **System Settings › Privacy & Security**, scroll down, **Open Anyway** — or,
  once:
  ```bash
  xattr -dr com.apple.quarantine /Applications/spoonstill.app
  ```
  Right-click › Open is the advice everywhere on the internet and **Apple
  removed it in macOS 15**; on 15 or later it does nothing.
- **Windows** — on the SmartScreen dialog, click **More info** › **Run anyway**.

If that trade is not one you want to make, [build from
source](#build-from-source) instead: it is two commands.

---

## Quickstart

```bash
# 1. Make a project out of whatever you have. Nothing gets renamed or moved.
still new ~/holiday ~/Pictures/trip/*.jpg ~/Voice\ Memos/*.m4a

# 2. See what it made of them, before anything is encoded.
still validate ~/holiday

# 3. Render.
still render ~/holiday --out ~/holiday.mp4
```

`still new` copies your photos in as `001`, `002`, … in natural order and pairs
each one with a recording — **by matching name first, then by position**. It
never touches your originals, never overwrites anything, and never renames a
file you did not give it.

Prefer the window? Launch **spoonstill**, choose a folder, drop your files on it,
and press Render.

That is the whole loop. Everything below is detail you can reach for when you
need it.

---

## The user guide

### How a project folder works

A project is just a folder. Everything in it is optional, including
`project.yaml` — **a folder of images is already a valid project**.

```
holiday/
├── project.yaml     ← settings. Never scenes. spoonstill never writes to it.
├── scenes.csv       ← optional. When present, it is the complete scene list.
├── img/
│   ├── 001.jpg
│   └── 002.jpg
├── audio/
│   ├── 001.m4a      ← paired to 001.jpg by name
│   └── 002.txt      ← a line to be spoken over 002.jpg
├── removed/         ← scenes you took out. Nothing here is ever deleted.
└── .spoonstill/     ← cache, logs, render lock. Holds no authority — delete it any time.
```

**How files become scenes.** A scene is every file sharing a numeric stem, so
the numbers *are* the running order. `still new` and `still add` do the
numbering for you; you can also number things yourself. Pairing is by **stem
first, then by position** — so `beach.jpg` + `beach.m4a` pair by name whatever
order you list them in, and unnamed leftovers are paired in natural sort order.

**Narration can come later.** A recording or a `.txt` added after its picture
goes onto the scene already there, by the same rule: `017.mp3` (or `17.mp3` —
a number is compared as a number) onto scene 017, and a file whose name is not
a scene's onto the next scene that has none. A scene that already has a
recording keeps it; the newcomer is reported and not copied.

**What it accepts:**

| | Extensions |
|---|---|
| **Stills** | `jpg` `jpeg` `png` `webp` `tif` `tiff` `bmp` `heic` |
| **Recordings** | `mp3` `m4a` `wav` `aac` `flac` `ogg` `opus` `wma` |
| **Written lines** | `txt` — and `md`, but only when its name matches a still |

Extensions are a *hint*, never evidence: every file is probed with `ffprobe`
before a render, so a truncated JPEG or a zero-byte MP3 is caught by
`still validate` rather than four minutes into an encode.

> A `.md` in a folder of photographs is overwhelmingly a `README`, and the one
> thing worse than not speaking it is speaking it — so a `.md` is read only when
> its name matches a still, never guessed into position ([D-152](decisions.md)).

### Narration: recordings, written lines, or silence

Each scene gets **exactly one** source of audio. In a folder, spoonstill works
out which file is doing which job; where that is genuinely ambiguous — two
recordings for one still, or a manifest row declaring two — it says so and stops
rather than guessing:

| What you put beside the photo | What happens |
|---|---|
| A recording (`001.m4a`) | It is the narration. The scene is exactly as long as it. |
| A line of text (`001.txt`) | A neural voice reads it. The scene is as long as the speech. |
| Both | The **recording** is the narration and the **text becomes the caption** for it — so your own voiceover can be subtitled without typing anything twice. In the window, that caption is the scene's line: click it to write or correct it ([D-219](decisions.md)). |
| Nothing | The still holds for `defaults.duration` seconds (4.0 by default), in silence. |

**Length always comes from the audio**, measured with `ffprobe` on the
normalized file — never estimated from the text, never trusted from a container
header. That is why a 500-scene film lands within one frame of its expected
length across 500 joins.

**Everything is levelled to the same loudness** — −16 LUFS (EBU R128), by one
measured linear gain — so a phone recording and a synthetic voice sit together
in one film without you riding a fader. Synthesized speech is trimmed of its
provider's leading and trailing padding; **your own recording is never trimmed**,
because your padding is a decision and a provider's is an artifact.

### Voices and languages

```bash
still voices                                        # everything the provider has
still voices en-GB                                  # filter by name or locale
still voices --use en-GB-OliverNeural                 # and use it for every project here
still voices --forget                               # stop doing that
still render ~/holiday --out ~/film.mp4 --voice en-GB-OliverNeural
```

`--voice` is an override for one run. It never edits `project.yaml`; nothing in
spoonstill writes to that file.

**Write in Hindi and a Hindi voice reads it.** When you have not named a voice,
the script is read off your own words and a voice that can speak it is chosen —
21 languages are covered by name. Name a voice yourself and yours is always
obeyed, whatever the line says. If the voice you chose cannot read the script,
you get a sentence saying so and the voice to use instead — not an empty file.

A line goes to the voice for the script **most of its letters are in**. One
Greek letter in an English sentence — *"the Ω symbol glowed"* — or a borrowed
name in Chinese characters used to hand the whole line to a Greek or a Chinese
voice, in a film every other scene of which was read in English
([D-216](decisions.md)). Now it costs that one word, not the sentence.

**The voice service has bad minutes, and a render outlasts them.** It answers
some requests with no audio at all — measured at one in four on a bad evening,
eight in a row at worst — and now and then stops part-way through a line. A
line answered like that is asked for again, on its own clock, while the rest
carry on; a take that stops before its own line does is never kept
([D-215](decisions.md)).

**Voices on this computer.** Microsoft's voices need the internet; the
Recap Forge voices do not. Atlas, Kai, Nova and twelve more — the Hindi six
among them — are Kokoro-82M with Recap Forge's own blends and per-sentence
mood, and Atlas here is sample for sample the Atlas Recap Forge makes
([D-220](decisions.md)). One install, about 850 MB, fetches the voice models,
the small Whisper model that times karaoke subtitles by ear, and the two image
models the Recap camera reads pictures with. The window offers it in a dialog
the first time the Voice screen opens on a computer without it
([D-226](decisions.md)).

```bash
still voices --provider kokoro --install            # once
still render ~/chapter --provider kokoro --voice Atlas
```

In the window it is the **Voice** screen's first switch: *Online* or *On this
computer (Kokoro)*. Beside it, **Speed** reads every line faster or slower,
0.75× to 1.5× (`--speed 1.1` on the command line, 0.5 to 2); the preview plays
at the same pace ([D-226](decisions.md)).

In the window, the **Voice** screen lists the provider's whole catalogue with a
language filter, a gender filter and a search box, and **auditions any row on
click** — through the same cache a real scene uses, so it costs nothing the
second time.

### Subtitles

Off unless you ask, because text burned into pixels cannot be taken out again
without re-rendering.

```bash
still subtitles                                     # nineteen looks, and what each is for
still render ~/holiday --out ~/film.mp4 --subtitles boxed
still render ~/holiday --out ~/film.mp4 --subtitle-position top
still render ~/holiday --out ~/film.mp4 --no-subtitles
still render ~/holiday --out ~/film.mp4 --subtitles recap --srt   # and film.srt beside it
```

| Theme | What it is for |
|---|---|
| `classic` | White with a black edge and a soft shadow. No box — covers the least image. *(default)* |
| `boxed` | White on a rounded translucent black plate. The most legible over a busy still. |
| `band` | White on a black bar across the full width. Documentary. |
| `card` | Near-black on a warm off-white card. The one light theme; reads as print. |
| `punch` | Heavy yellow with a thick black edge. For social video watched muted. |
| `minimal` | Small, light, shadow only, close to the edge. Understated. |
| `recap` | Heavy white with a thin crimson edge, a few words at a time. Manhwa recap style. |
| `bold` | Heavy white, thick black edge, hard shadow, one line. Loud short-form video. |
| `glow` | Heavy white with a soft cyan neon halo. Night scenes and sci-fi. |
| `pill` | Heavy dark text on a white rounded tag, a few words at a time. Phone-editor look. |
| `karaoke` | White capitals, three words at a time; the word being said turns yellow and grows. |
| `pop` | One to three big words at a time, popping in; the word being said is yellow. |
| `reveal` | One line that builds word by word as it is said; the newest word is yellow. |
| `wordbox` | White capitals; the word being said sits on a bright purple box. CapCut look. |
| `storyglow` | White capitals with a dark-blue edge and a soft blue glow, one line. Story recaps. |
| `stranger` | Heavy serif capitals in warm ivory with a crimson edge. Dark fantasy and thriller. |
| `storybook` | Warm serif in cream with an espresso edge; the spoken word lights in gold. |
| `cinematic` | Tall condensed capitals with wide tracking; the spoken word lights in crimson. |
| `system` | Squared tech capitals on a navy HUD plate with a cyan border. LitRPG system panels. |

Seven of them (`karaoke`, `pop`, `reveal`, `wordbox`, `storyglow`, `storybook`,
`cinematic`) are **timed by the word** ([D-220](decisions.md),
[D-222](decisions.md), [D-227](decisions.md)), cut and drawn with Recap Forge's own numbers. When
the voices on this computer are installed, each word lights on the frame it is
said — heard, not guessed; without them it is placed by the pauses, usually
within a tenth of a second, and the render says so.

Every measurement in a theme is a **fraction of the frame**, so one theme is one
design at 720p and at 4K.

**A caption changes when the voice does.** A scene's words are shown a sentence
at a time — a long sentence at its commas — and each change is put on the pause
the narration makes there, found by listening to the narration itself. So it
works for a recording you made exactly as it does for a line spoken for you:
nobody is asked for word timings. Measured on a 280-scene film, the changes of
the default theme that fall inside a pause in the speech went from 59% to 98%
([D-214](decisions.md)). A scene with nothing in it to hear is timed by the
length of its words, as before.

**A subtitle file, as well or instead.** `--srt` saves the same lines at the
same times as `film.srt` beside `film.mp4` — the file an upload form asks for.
It does not depend on burning them in: `--no-subtitles --srt` is a clean picture
and a file, and adding the file to a film already rendered re-encodes nothing.
It replaces a `.srt` of that name, as the film replaces the film; without the
flag, none is ever written.

If your pictures already have words drawn into them — captions in the artwork, a
logo along the bottom — put the subtitles at the **top**. A theme with a plate
behind it (`boxed`, `band`, `card`, `pill`) also covers that lettering, where `classic`
and `minimal` let it show through between the lines.

In the window there is a **Subtitles** screen whose preview is **drawn by the
renderer itself**, not imitated in CSS, at the shape you are actually rendering
— so a vertical film is previewed vertically, where the same sentence wraps to
four lines instead of two.

**Languages.** Latin, Greek, Cyrillic and **Devanagari** are drawn properly —
Hindi included, with its conjuncts and its matras, which needs real text shaping
and not one glyph per character. You do not tell it which; the script is read off
your words. Another script — Bengali, Tamil, Arabic, Chinese, emoji — still comes
out as empty boxes, and `still validate` **names the characters it cannot draw
before you render**, rather than after.

The text is drawn by spoonstill and composited by FFmpeg's `overlay`, so this
works on the plain `ffmpeg` you already installed — no `libass`, no
`libfreetype`, nothing else to download. (Homebrew's `ffmpeg` has neither, which
is exactly why.)

### Size and shape

```bash
still resolutions                                   # every size, in every shape
still render ~/holiday --out ~/film.mp4 --resolution 4k
still render ~/holiday --out ~/short.mp4 --aspect shorts --resolution 1080p
```

| | 16:9 | 9:16 | 1:1 |
|---|---|---|---|
| `720p` | 1280×720 | 720×1280 | 720×720 |
| `1080p` *(default)* | 1920×1080 | 1080×1920 | 1080×1080 |
| `1440p` — also `2k` | 2560×1440 | 1440×2560 | 1440×1440 |
| `2160p` — also `4k` | 3840×2160 | 2160×3840 | 2160×2160 |

**A YouTube Short, an Instagram Reel, a TikTok and a Story are all 9:16**, so
`--aspect shorts`, `reel`, `tiktok` and `story` all mean that frame. You do not
have to know the ratio to ask for the thing.

The number is the **short edge**, which is why 4K vertical is 2160×3840 rather
than 3840×2160 — the same "4K" gives you the same detail whichever way up the
film is.

4K is the ceiling. Past it the file would have to claim an H.264 level no player
honours, so it is refused rather than written ([D-114](decisions.md)).

**If your photographs are smaller than the frame, it tells you** — with the
number to use:

```
2 of 3 stills are smaller than the 1920x1080 frame and will be enlarged to
fill it — the smallest is scene 001 at 1376x768; `--short-edge 756` renders
every scene at its own detail
```

### Motion

Six moves — `zoom-in`, `zoom-out`, `pan-left`, `pan-right`, `pan-up`,
`pan-down` — and nine anchors (`center`, `north`, `south-east`, …) for where a
zoom pushes toward.

You do not have to choose. Each scene's move is **derived from its own
identity**, so it is stable across re-renders (a re-render is byte-identical),
varied across the film, and the same photograph used twice does not move
identically both times. Set `zoom_direction` and `zoom_anchor` in a manifest row
when you want to take the wheel.

The move is a real optical Ken Burns: the still is cover-fit onto a canvas 3× the
output in each axis *before* the motion filter runs, so the window is
structurally incapable of walking off the image and the zoom never loses
resolution. Reference implementations get this wrong in three different ways;
`ffmpeg-findings.md` §1–§3 documents exactly how.

**The Recap camera** (`camera: recap`, `--camera recap`, or *Camera* on the
Output screen) is the recap-channel look, after Recap Forge
([D-220](decisions.md), [D-221](decisions.md)). The same moves on an eased
clock; most cuts land with a **zoom punch** (112% settling to 100% in about six
frames), some **whip** across under a motion blur or **dissolve**, and a line
that says time has passed **dips to black**. The film opens out of black. Every
shot moves the way Recap Forge's camera does — a push, pull, pan, tilt, travel,
reveal or drift aimed at the picture's points of interest, measured against the
author's reference film shot by shot ([D-224](decisions.md)) — under its grade
and its vignette, with the image model and the line's own energy steering
action panels toward crisp pushes and punches and quieter scenes toward drifts
and dissolves ([D-227](decisions.md)). In a picture with a **thought bubble**, a push zooms into it
and a travel slides across to it ([D-223](decisions.md)) — found by the same
image model Recap Forge uses, which the voices-on-this-computer install
fetches, and only where it is sure. Each
cut is drawn inside the scene it opens, so scenes still render in parallel and
a re-render still reuses them. The plain camera is unchanged, to the byte.

**Living pictures** ([D-225](decisions.md)), on by default under the Recap
camera: Recap Forge's depth parallax. Depth Anything V2 reads how far away each
part of the picture is, and as the camera moves, near parts slide a little
against far ones, with a slow breath and, on one shot in four, a tilt under a
degree. Each frame is drawn in Rust (about 6 ms at 1080p) and piped to FFmpeg;
the depth maps are cached. `--living off`, or the box under *Camera*, turns it
off.

### Reordering and removing scenes

```bash
still move   ~/holiday 8 1        # move scene 008 to the front
still remove ~/holiday 12 4       # take scenes out, highest first
```

```
003 → 001   moved from 3 to 1 of 3
```

**Nothing is ever deleted.** A removed scene's files go to `removed/`, which the
folder scan never looks at. The whole scene moves together — a still is never
silently unpaired from its narration — and an interrupted renumber is finished or
undone on the next command, never left half-way. A move renames only the scenes
whose numbers change, so swapping two neighbours in a 431-scene project is four
renames rather than 862, and hidden files beside your photos — a Mac's `._001.jpg`
on a shared drive, or a copy that was cut off — never stop a move.

The window's Scenes grid has ↑ ↓ and Remove on every row.

> **Worth knowing:** a project written by an older build re-encodes every scene
> after a reorder, because its motion seed included the scene's position. Put
> `motion_seed: v2` in `project.yaml` and a reorder becomes free — every segment
> is reused. Films already made are untouched either way, deliberately
> ([D-153](decisions.md)).

### Speed, memory, and how many scenes render at once

Scenes render several at a time. The default is derived, not guessed: one worker
per two cores capped at 4 — the speedup curve flattens at three because x264
already threads internally — **and then capped again by how much memory a frame
of this size actually costs**.

| Output | Peak RSS, one worker | 8 scenes at `--jobs 4` |
|---|---|---|
| 720p | 369 MB | — |
| **1080p** | **768 MB** | **2.9 GB** |
| 1440p | 1219 MB | — |
| **4K** | **2630 MB** | **6.6 GB** |

The cost tracks the **prescale canvas**, not the output frame — 4K's is
11520×6480. So on an 8 GB machine, 1080p still gets four workers and 4K drops to
two, and spoonstill says when memory rather than your CPU chose the number.

You can override it, and it will do as it is told — with a warning first, naming
a number that fits:

```bash
still render ~/holiday --out ~/film.mp4 --resolution 4k --jobs 1
```

Two pools, not one: `--jobs` sizes the encoders and `--audio-jobs` sizes the
narration queue, because one is CPU-and-memory and the other is a network call.
They **overlap** — a scene's segment starts the moment that scene's narration is
measured, which is worth 35% on a cold render.

**Concurrency changes the timing and nothing else.** `--jobs 1` and `--jobs 8`
produce byte-identical films, and that is an exit gate, not a comment.

<details>
<summary><b>Measured, at real sizes</b></summary>

100 scenes, 1080p, macOS arm64 (`ffmpeg-findings.md` §11): import 0.06 s,
validate 5.7 s, cold render **59 s**; film 340.021 s against 340.000 expected —
inside one frame across a hundred joins. Captioned: `--jobs 1` 2m02,
`--jobs 8` 1m02, byte-identical.

500 scenes, 1080p (D-154): one clean run **161 / 151 / 154 s**, peak RSS
**2873 MB**, 30 000 frames, 1000.021 s against 1000.000. Three cold runs, all
byte-identical.

Windows 11, 16 cores, RTX 3060 (`ffmpeg-findings.md` §13): 32 scenes at 1080p —
`--jobs` 1 47.2 s, 2 27.4, 3 22.2, **4 19.9**, 6 18.6, 8 18.2, 12 19.8. Same
shape as the macOS curve on a machine with 60% more cores: it flattens after four
and *regresses* at twelve.

</details>

### Re-rendering is cheap, and a killed run resumes

Every narration and every finished segment is stored **by the hash of what went
into it**. So:

- Render twice and the second run **encodes nothing** — about a seventh of the
  time.
- Kill a render half-way and start it again: it picks up where it stopped.
  Measured at 500 scenes — killed at 60 s with 167 done, the resume reused
  exactly 167 and produced a film identical to a clean run.
- Change one narration in a 500-scene project and **499 segments are reused**.
- A cached segment that turns out to be **damaged** — copied in half-finished,
  or written to a network volume whose close failed — is caught when the film
  is joined, named by scene, and thrown away. Render again and that one scene
  is rebuilt. It cannot leave a project permanently unrenderable.
- Change the subtitle theme, or the voice, or the resolution — and change it
  back — and both answers are still there. The cache keeps the live set plus
  **two spare generations**, so flipping between two looks is free while the
  folder stays bounded at three times the film. `--keep-cache` turns the sweep
  off.

This works because the cache is content-addressed, not because anything
remembers: `.spoonstill/` holds **no authority** and is safe to delete at any
moment. Two renders of one project are refused by an OS-level lock; two renders
of different projects share nothing and run freely.

---

## Troubleshooting

```bash
still doctor                    # is everything this needs actually installed?
still validate ~/holiday        # every problem in the folder, all at once
still diagnostics where         # where the logs are
still diagnostics export --project ~/holiday --out ~/bundle.txt
```

**Start with `doctor`.** A folder of good photographs opening as **no scenes**,
or a Voice screen with no voices on it, is almost always one missing program
rather than anything wrong with your files — and `doctor --install` fetches it.

**`validate` reports everything in one pass** rather than stopping at the first
bad row. It names the file, the scene and what to do:

| What it tells you | What to do |
|---|---|
| *no scenes — no manifest rows and no image/narration pairs found* | No stills were found, or nothing paired. Check the folder you pointed at — and run `still doctor`, because a missing FFmpeg makes every photograph fail its check. |
| *2 files claim to be this scene's image (001.jpg, 001.png) — remove or rename all but one* | Two files competing for one slot. It will not guess which you meant. |
| *2 audio sources (text, audio_file) — give exactly one* | Two ways to narrate one scene. Pick one. |
| *`image` "001.jpg": …* | The file exists and is not the media its extension claims. The cause is spelled out, with the probe's own output indented below it. |
| *N files are part-way through a rename that did not finish* | A `move`/`remove` was killed. Run `still remove` or `still move` on that project and it puts them back. |
| *…characters no bundled font can draw…* | The caption would render as empty boxes. Bengali, Tamil, Arabic, Chinese and emoji are not drawn yet. |
| *`edge-tts` is not on this machine…* | `still doctor --install`, or press **Install it for me** in the window. |
| *Microsoft's voice service has stopped answering for now…* | A **warning** during a render, not a failure. The free voice service stops answering after a few hundred new lines; the render waits for it (up to an hour) and keeps encoding every scene already spoken. Nothing is lost if you stop — every spoken line is kept, and the next render asks only for the rest. |
| *the voice service answered with silence for this line several times in a row…* · *…kept stopping part-way through this line…* | The service took the request and did not say the line. Each such line has already been asked for fifteen times, with a minute and a half of waiting between the requests. Render again: every line already spoken is kept, and only these are asked for. |
| *2 of 3 stills are smaller than the 1920x1080 frame…* | A **warning**, not an error — the film renders. It names a `--short-edge` that shows every scene at its own detail. |

**If a render fails, nothing is left behind and nothing is hidden.** The film
is written to a temporary beside its destination and moved into place only once
it has been checked, so a failed or killed render leaves the folder as it found
it. It used to leave that temporary — dot-prefixed, so invisible in Finder —
which read as *"the export is hidden and I have to do it again to see it"*. It
was not hidden; the export had failed and a later one succeeded. Litter from an
older build is swept the next time you render to that folder.

**If a render says the film is missing a scene**, it names which one:

```
still: the film is missing scene 23 of 50 and everything after it: FFmpeg
       joined 4244 frames of 10522 and exited 0 without a warning (D-041).
  Scene 23's cached segment is damaged — an intact header over a picture that
  stops early, which is what a copy interrupted part way, or a write to a
  network volume that failed to close, leaves behind.
  It has been discarded: …/.spoonstill/segments/seg-9c1d8ae0f0e62406.mp4
  Render again and that one scene is rebuilt.
```

**Render to a local disk.** Rendering onto a network share — SMB, a NAS, a
mounted volume — is the one setup known to produce that damaged segment, and it
is also where every `ffprobe` timeout in the author's own logs came from: nine
of ten were spoonstill reading a file back immediately after writing it to the
share. Those are retried now, and a damaged segment repairs itself, but the
share is still the slowest and least reliable place to put `.spoonstill/`.
Render locally and copy the finished film across.

**Every command writes down what it did.** There are two logs: the project's own
JSON Lines under `.spoonstill/`, and one machine-wide `runs.csv` covering every
command from every project — the file to open when the question is *"what went
wrong just now"* rather than *"what went wrong in this project"*. Reachable from
**Settings › Activity log** in the window.

`still diagnostics export` packages all of it into **one text file with
credentials redacted**, which is the thing to attach to an issue.

**In the window you never need any of this**: wherever spoonstill notices that
something it needs is missing — the Voice screen, the Render screen, Settings —
it says so in one sentence and puts an **Install it for me** button next to it.
Press it and the screen you are already on repairs itself.

---

## Command reference

Every command takes `--help`. `DIR` defaults to the current directory where it
makes sense.

| Command | What it does |
|---|---|
| `still new DIR [FILE…]` | Make a project folder and, optionally, fill it in one go. Folders are accepted as readily as files. |
| `still add DIR FILE…` | Copy more photos, recordings and scripts in, numbered and paired. Recordings and scripts added on their own go onto the scenes already there. Never moves or overwrites an original. |
| `still import-chapter DIR CHAPTER [--apply] [--by time\|1\|2\|3]` | Cut a chapter into scenes — about 3–5 seconds each where the story allows a cut, or 1, 2 or 3 whole sentences each — and add them as scenes waiting for pictures. Shows the cuts; writes only with `--apply`. |
| `still picture DIR SCENE FILE` · `--remove` · `--to SCENE` | Put a picture on one scene, take it off, or move it to another (two pictures swap). Nothing is deleted: a replaced or removed picture goes to `removed/`. |
| `still remove DIR SCENE…` | Take scenes out, keeping their files in `removed/`. Several ids, highest first. |
| `still move DIR SCENE POSITION` | Move a scene to another position in the film. |
| `still validate DIR` | Check everything and print every problem at once. `--list` to see all scenes, `--no-probe` to skip the file checks. |
| `still render DIR` | Render the whole project to one film. The main command — flags below. |
| `still render-scene` | Render one `--image` + `--audio` pair to one segment. Useful for trying a `--motion` or a `--preset`. |
| `still voices [FILTER]` | List a provider's voices. `--install` fetches the provider's tooling first. `--use VOICE` makes one the fallback for every project on this machine, `--forget` clears it. |
| `still subtitles` | The nineteen themes and what each is for. |
| `still resolutions` | Every size in every shape, with pixel dimensions. Alias: `formats`. |
| `still doctor` | Every external program this needs, plus the hardware encoders this machine can actually run and which one renders use. `--install` fetches what is missing; `--graphics on\|off` chooses the graphics card or the processor. |
| `still licences` | The licences of everything built into the binary. Alias: `licenses`. |
| `still diagnostics export` | One sendable file describing what happened, credentials redacted. |
| `still diagnostics where` | Where the logs are being written. |

**`still render` flags**

| Flag | |
|---|---|
| `--out PATH` | Where the film goes. Defaults to the project's `output` setting. |
| `-j, --jobs N` | Scenes encoded at once. Derived from cores *and* memory when omitted. |
| `--audio-jobs N` | Narrations resolved at once. |
| `--voice VOICE` · `--provider NAME` | Speak this run in a named voice or provider. |
| `--subtitles [THEME]` · `--no-subtitles` | Burn captions in, or refuse to, for this run. |
| `--subtitle-position top\|bottom` | Which edge they sit against. |
| `--srt` · `--no-srt` | Also save the subtitles as a `.srt` beside the film, or refuse to. Needs no `--subtitles`. |
| `--aspect RATIO` | `16:9`, `9:16`, `1:1` — or `shorts`, `reel`, `tiktok`, `story`, `landscape`, `portrait`, `square`. |
| `--resolution SIZE` | `720p`, `1080p`, `1440p`/`2k`, `2160p`/`4k`. |
| `--short-edge PIXELS` | The same, as a number. Conflicts with `--resolution` on purpose. |
| `--fps N` | Frame rate for this run. |
| `--encoder auto\|off\|NAME` | Which encoder makes the video, for this run. Left off, the graphics card when this machine has one that works — see below. |
| `--keep-cache` | Keep every superseded segment instead of sweeping the oldest. |
| `--force` | Kept for scripts. It cannot override a lock a *running* render holds. |

Every one of these is **an override for one run**. `project.yaml` is an input;
the renderer never writes to it.

#### The graphics card, and when to turn it off

**Renders use the graphics card by default** when this machine has one that
works, and say so on their first line (`encoded on the graphics card, NVIDIA
(NVENC)`). "Works" is proved, not assumed: `still doctor` **encodes a frame**
with every candidate, because `ffmpeg -encoders` lists encoders that do not
work here. A machine without one renders on the processor with libx264, and so
does any single scene the card refuses — a driver limit or a game holding the
card costs that scene some speed, never the film.

Turn it off in the window's **Settings → Graphics card**, or with
`still doctor --graphics off`; `--encoder off` does it for one run, and
`--encoder h264_nvenc` (or `h264_amf`, `h264_qsv`, `h264_videotoolbox`) asks
for one by name. What it is worth, measured:

- **Speed: about 1.2x on a desktop GPU, 1.67x on a slow laptop.** On an RTX
  3060, one 4K segment: the filter graph alone is 4.53 s, `libx264 -preset
  medium` 5.86 s, `h264_nvenc` 4.78 s. Most of a render is the Ken Burns filter
  chain, which runs on the processor either way — so the card helps most where
  the processor is slow.
- **Memory: no saving.** The memory is the prescale canvas — 11520×6480 at 4K —
  held in the processor's filter graph, not on the card.
- **Quality: slightly lower.** Hardware H.264 bands a little on slow pans across
  large smooth gradients (SSIM 0.985 against libx264). If a film is for the
  big screen, `off` is the sharper picture.

Switching never loses work: each encoder keys its own segments, so switching
back reuses every segment the other one made. The first render of a project
made before v0.1.20 re-encodes its video once; its narration is reused.

If a render feels slow, the far bigger lever is usually **rendering at the size
your photographs actually are**. `still validate` and `still render` both say so
when they see it, and name the number to use.

Choosing it never invalidates work already done: a hardware render keys its own
segments, and switching back reuses every one of the originals.

---

## Configuration reference

### `project.yaml`

Entirely optional, and every key in it is optional too. Unknown keys are a
loud error rather than a silent no-op.

```yaml
output: film.mp4        # where the film goes, relative to the project

aspect: 16:9            # 16:9 · 9:16 (shorts/reels/tiktok/story) · 1:1
resolution: 1080p       # 720p · 1080p · 1440p (2k) · 2160p (4k)
# short_edge: 1080      # the same setting in pixels — set one, not both
fps: 30

manifest: scenes.csv    # use a CSV scene list instead of scanning the folder

motion_seed: v2         # v2 makes a reorder free. Absent means v1, forever.
camera: classic         # or recap: eased moves, punch and whip cuts

defaults:
  duration: 4.0         # how long an unpaired still holds, in seconds
  zoom_amount: 0.10     # a 10% push

tts:
  provider: edge        # or kokoro: the voices on this computer (D-220)
  voice: default        # `default` means "let the script choose"
  trim_head: 0.10       # provider padding trimmed from synthesized speech only
  trim_tail: 0.25

encode:
  preset: medium        # x264 preset
  crf: 18

subtitles:
  enabled: false        # burned into the picture when true
  theme: classic        # any of the nineteen in `still subtitles` — karaoke, storybook, cinematic, system…
  position: bottom      # or top
  srt: false            # also save the lines as film.srt beside the film
```

### `scenes.csv`

When a manifest is present it is **the complete scene list** — the folder is not
scanned. Only `image` is required.

```csv
image,text,audio_file,voice,duration,zoom_direction,zoom_anchor,caption
img/001.jpg,,audio/001.m4a,,,zoom-in,center,"What the viewer reads"
img/002.jpg,A line to be spoken.,,en-GB-OliverNeural,,pan-left,,
img/003.jpg,,,,6.0,,,
```

Row one is a recording with a caption written over it, row two is a line spoken
in a named voice, row three is a still that holds for six seconds in silence.


Exactly one of `text`, `audio_file` or `duration` per row — `caption` sits
outside that rule, because it is not a source of audio. Every path is resolved
**inside the project root**; a path that escapes is refused, symlinks included.

### Output profile

Every segment, and the finished film, is asserted against this before it is
accepted — because **FFmpeg does not validate concat**: a mismatched segment
joins with exit 0 and no warning.

| | |
|---|---|
| Container / codec | MP4 · H.264 (libx264), `-preset medium -crf 18` |
| Pixel format / colour | `yuv420p`, `tv` range, BT.709 primaries, transfer and matrix, `setsar=1` |
| Audio | AAC-LC, 192 kbps, 48 kHz, stereo — normalized to −16 LUFS before encode |
| Time base | 90 kHz |
| Level | derived from the frame size, capped at 5.2 (4K) |

---

## How it works

### The pipeline

```mermaid
flowchart TD
    A["still render DIR"] --> B["import<br/>settings · rows · path safety"]
    B --> C{"any errors?"}
    C -->|yes| X["every problem at once,<br/>nothing encoded"]
    C -->|no| D["lock<br/>one render per project, OS-level"]
    D --> E["audio pool<br/>speak · normalize · measure"]
    E -->|"as each scene's<br/>narration lands"| F["render pool<br/>filter graph · encode · assert profile"]
    F --> G["concat<br/>stream copy"]
    G --> H["assert the film's own<br/>profile and length"]
    H --> I["sweep superseded segments"]
    I --> J["film.mp4"]
```

Every stage is bounded, cancellable, and content-addressed. A run that fails at
scene 147 leaves 146 valid segments on disk and the next run reuses them — a
segment only earns its name **after** it passes the profile assertion, so a
half-written file can never be mistaken for a finished one.

### The filter chain

One still, no `-loop`, an exact frame count derived from the measured audio:

```
scale=<3·OUT_W>:<3·OUT_H>:force_original_aspect_ratio=increase:out_range=tv,
crop=<3·OUT_W>:<3·OUT_H>,
zoompan=z='<f(on)>':x='<expr>':y='<expr>':d=<N>:s=<OUT_W>x<OUT_H>:fps=<FPS>,
setparams=range=tv:color_primaries=bt709:color_trc=bt709:colorspace=bt709,
setsar=1,
format=yuv420p
```

Every position in it removes a failure mode that was reproduced first:

- **Cover-fit before `zoompan`** — the canvas is already at or above the output
  aspect in both axes, so the motion window is *structurally* incapable of
  walking off the image. Stronger than clamping the pan expressions afterwards.
- **`setsar=1` last, before `format`** — a 1999×1001 source produces SAR
  30007:30000 without it, and a `setsar` placed earlier does not survive the
  motion filters.
- **The frame count is structural**, not a duration — `d=N` plus `-frames:v N`.
  The unbounded `-loop 1` form is the five-hour "hang".
- **`setparams` and `out_range=tv`** — a JPEG is full-range and that flag
  survives `format=yuv420p` all the way into the encoder, which then writes
  `yuvj420p`. Two segments from differently-ranged sources concat with exit 0
  and visibly different colour.

The exact emitted string is pinned by a test.

### The crates

```mermaid
flowchart LR
    CLI["spoonstill-cli<br/>the still command"] --> APP
    GUI["apps/desktop<br/>Tauri 2 window"] --> APP
    APP["spoonstill-app<br/>import · ingest · pools · film"] --> MEDIA & TTS & STATE & CORE
    TTS["spoonstill-tts"] --> MEDIA["spoonstill-media"]
    MEDIA --> CORE["spoonstill-core<br/>zero dependencies"]
    STATE["spoonstill-state"] --> CORE
```

| Crate | Lines | What lives there |
|---|---:|---|
| **spoonstill-core** | 6,321 | The domain model, and **nothing concrete**. Motion and the filter graph (pure), geometry, timing, hashing, the project and scene model with every validation rule that needs no disk, path containment, caption layout, script detection, diagnostics. **Zero dependencies, and that is enforced by a test against the resolved graph, not by convention.** |
| **spoonstill-media** | 9,906 | The one process boundary. `command` (the only place a process is spawned), timed and typed probing, the segment profile and its assertion, scene render → validate → atomic move, audio normalization, the concat join, the caption rasterizer, hardware encoder detection. |
| **spoonstill-tts** | 3,709 | The provider trait and the Edge implementation — which *spawns the `edge-tts` tool through `spoonstill-media`* rather than growing a second process boundary. Retry classification, long-form splitting, the script→voice table. |
| **spoonstill-state** | 1,239 | The JSON Lines event log, the machine-wide `runs.csv`, and the diagnostics bundle. |
| **spoonstill-app** | 11,623 | Everything above the domain: settings and manifest parsing, drop-in ingest, the audio and segment caches, the bounded worker pools, capacity planning, the film, arrange, tooling detection. Owns `serde`/`csv` so the domain model never learns what a file format is. |
| **spoonstill-cli** | 2,364 | `still`. A thin translation between arguments and `spoonstill-app`. |
| **apps/desktop** | 2,553 + 3,636 | The Tauri 2 window. **Owns no business logic** — every IPC command is a call into `spoonstill-app`, and the webview cannot join a path, compute a pixel dimension, or decide whether a render can start. |

### Rules that hold everywhere

These are the invariants the whole codebase is built on. Each is enforced
somewhere that fails a build, not by discipline:

- **Argument vectors, never shell strings.** Every FFmpeg invocation. A test
  scans the source for the constructs that quietly become one.
- **Audio duration is authoritative**, measured on the normalized artifact —
  never estimated from text, never trusted from a container header.
- **`project.yaml` is an input.** The renderer never writes to it.
- **A binary is located, never named.** `Command::new` is never handed a bare
  name: a Mac app launched from Finder gets launchd's PATH, which has no
  Homebrew on it, and every photograph then fails to probe.
- **Every failure is written down as it happens**, and one command packages it.
- **`spoonstill-core` depends on nothing concrete.** Enforced in CI.
- **`unsafe` is forbidden** at the workspace level.
- **n=500 is the design point.** Evaluate every choice there, not at n=5.

---

## Engineering notes

*This section is for anyone reading the repository rather than using the
program.*

The interesting thing about this codebase is not the Rust. It is the method: a
**numbered decision log** that outranks every other document, exit gates that are
runnable commands rather than checkboxes, and a standing rule that a defect is
**reproduced before it is believed and the test is run against the unfixed code
before it is called a test**.

### By the numbers

| | |
|---|---|
| Rust | **~69,100 lines** across 6 crates + a Tauri app · edition 2024, pinned to 1.94 |
| UI | ~6,100 lines of hand-written HTML/CSS/JS — no framework, no build step |
| Tests | **998 `#[test]` functions** — 58 unit-test modules, 23 integration suites |
| Exit gates | **39** shell gates that render real media and assert real properties |
| Decisions | **196 numbered decisions** in `decisions.md`, each Accepted / Open / Superseded |
| Direct dependencies | **13 third-party crates** at runtime (plus one build-time, one dev-only) — and `spoonstill-core` has **none** |
| `unsafe` | forbidden at the workspace root |
| CI jobs per push | 8 — advisories, macOS, Windows, both installers executed, the update executed on both systems, and the gates |

### Measured, not guessed

`ffmpeg-findings.md` is 13 sections of benchmarks taken on real hardware, each
with the command that reproduces it. It sits *below* the decision log as policy
and *above* every claim in every reference implementation, because it was
measured here. A sample of what is in it, and what each number changed:

| Question | Answer | What it decided |
|---|---|---|
| Is the encoder the bottleneck? | At 4K it is **14%** of the work on macOS, **22.7%** on Windows, ~40% on a 15 W laptop | The graphics card is the default since v0.1.20 and worth 1.2–1.67x, but saves **zero** memory — the memory is the CPU prescale canvas. |
| Why do some lines fail after a few hundred? | The voice service cut off at **335–390 lines** whether asked at 100 a minute or 20 | It is a count, not a rate. Renders wait it out (up to an hour) instead of failing. |
| How many workers? | The curve flattens at 3, regresses at 12, on both platforms | The pool caps at 4 — and then again at what RAM affords. |
| What does a worker cost? | 768 MB at 1080p, **2630 MB at 4K** | A 4K render on 8 GB drops to two workers instead of freezing the machine. |
| Does concat validate anything? | **No.** A mismatched segment joins with exit 0 | We assert the full segment profile ourselves, per field. |
| Is a 4K caption cheap to draw? | It was **604 ms** per cue — cost grew with the *fourth* power of resolution | Rewrote dilate as a sliding-window max and blur with a running sum: **62 ms**, byte-identical output. |
| Why do probes time out on a NAS? | **9 of 10** were a read-after-write on the share, and 3 were files of a few hundred KB | Scaling the ceiling by size fixes none of them; the probe is retried once instead. |
| Does polling cost anything? | A flat 20 ms poll made `still validate` on 200 scenes take 11.82 s | Proportional backoff plus concurrent probes: **1.31 s — 9× faster**. |

### Tests that guard the rules

Beyond ordinary unit tests, a number of suites exist to make a *rule* fail a
build rather than a review:

| Suite | What it refuses to let happen |
|---|---|
| `architecture.rs` | The dependency direction, read from the real manifests. A violation is a build break, not a style note. |
| `no_shell_strings.rs` | Any code path that builds a command from a formatted string. |
| `motion_matrix.rs` | The filter graph across durations × frame rates × aspects × source shapes × hostile paths. |
| `segment_integrity.rs` | The SAR regression, hostile filenames (`$(pwd)`, backticks, trailing spaces), and clean cancellation. |
| `subtitles.rs` | That drawn pixels reach the encoded segment **without disturbing the profile** — FFmpeg will accept an `overlay` that drops the SAR and exit 0 about it. |
| `narration_pauses.rs` | That a pause put into a narration is the pause read back out of what FFmpeg's normalization really wrote — the subtitles are timed on it. |
| `caption_hostile_text.rs` | A 256 KiB script cannot produce a 119,420-pixel caption band on a 1080p frame. |
| `hardware_report.rs` | Every encoder reported usable really encodes here, **and** every one reported unusable really fails — checked in both directions. |
| `ui_contract.rs` | Every `el("id")` exists in the markup and every `invoke("cmd")` is registered. Both fail *silently* in a webview. |
| `release_assets.rs` | The release's asset names agree across the workflow, the publish gate and **both** installers. |
| `cited_decisions.rs` | Every `D-nnn` cited in the source is a decision that exists — after a wrong number printed in `still --help`. |
| `readme_claims.rs` | **This file.** Its gate counts are derived from the scripts, so a gate added anywhere fails the build until the README says so. |
| `edge_retry.rs` | The retry loop through a real process boundary, with a stand-in tool that fails the way the service fails. |

### Continuous integration

Every push runs eight jobs:

| Job | |
|---|---|
| **advisories** | `cargo audit --deny warnings` against a triaged list. The one check that can fail without our code changing — deliberately. |
| **macOS** | fmt · clippy `-D warnings` · `cargo test --workspace` · the architecture boundary asserted against the resolved dependency graph |
| **Windows** | the same, on `windows-2022`, rendering real media through real FFmpeg |
| **installer · macOS** | runs `install.sh` for real, checks the installed binary is the released version, and asserts the `.app` carries **no quarantine attribute** |
| **installer · Windows** | runs `install.ps1` for real and asserts its folder reached the user PATH |
| **update · macOS**<br>**update · Windows** | builds the tree twice — as itself, signed with a key made for the run, and as version 0.0.1 — installs the old one the way an operator has it, and has it update itself through the app's own button. A download with one byte changed and a newer version number over a build signed for another **must be refused**; then the real one must install, start again by itself and find nothing newer ([D-218](decisions.md)). |
| **exit gates** | `make gates` on a machine that is not the author's — deliberately *without* the voice service installed, so the gate exercises the half a developer machine cannot: a written line with no provider must **fail and name the missing tool**, never quietly substitute silence. |

### A few defects worth reading about

Each of these is written up in `decisions.md` with its reproduction, why the
obvious fix was wrong, and the test that fails without it.

- **The cache key that did not hold the narration.** Frame count is derived from
  the audio's *duration*, so duration was standing in for identity — and two
  takes of the same length are not the same film. Re-recording a line reused the
  old segment and the operator got their previous take, in a film that reported
  success. *(D-107)*
- **The interrupted renumber that hid 433 photographs.** A killed `still remove`
  left files parked under dotfile names the scanner ignores, and `validate` then
  reported *"1566 scenes — no problems"* over a project that had 2000. The
  journal is now the filename, so recovery is decidable from the disk alone.
  *(D-121)*
- **The removal that kept half a scene.** Killed between parking a scene's
  photograph and its narration, `still remove` finished what it had parked: the
  photograph went to `removed/` and the narration stayed behind as a scene
  waiting for a picture, which `validate` reported as ordinary. Recovery now
  takes whatever still wears that scene's number with it. *(D-203)*
- **A file lock that had never once worked.** `File::lock` on Windows needs a
  handle opened for read or write-data; `.create(true).append(true)` gives
  neither, so the lock returned `Err` on **every Windows write this program ever
  made** — and because a failed lock is survivable by design, a permanent
  failure produced no signal for five releases. *(D-135)*
- **The window that could not open the project it had just made.** Creating a
  project returned a path and told the session nothing, so the drop that followed
  was refused by the very screen whose job is to receive it. Read as flaky; was
  not. *(D-156)*
- **Hindi as a row of boxes.** Not a rendering fault — Inter's `.notdef` glyph,
  drawn once per character. Coverage was the smaller half: a font with the glyphs
  still draws Hindi wrong laid out one character at a time. Fixed with a real
  shaper, while proving three Latin captions render **byte-identically** before
  and after. *(D-157)*
- **The export that was "hidden in the folder".** It was not hidden and it was
  not an export: four renders in twelve minutes had all failed, each leaving an
  invisible `.partial-` file, and a later successful one produced the visible
  `.mp4` — which read as the export finally revealing itself. Underneath was a
  segment written to a network share with an **intact header over an incomplete
  picture**: FFmpeg's concat demuxer stopped at it and exited 0, and the
  assertion that caught it named the *film*, the one file in the run that was
  not at fault. The frame counts say where it stopped. *(D-178)*
- **A probe timeout that scaling by file size would not have fixed.** Ten
  `ffprobe` calls ran out of time on one volume; three were files of a few
  hundred kilobytes, and nine of the ten were a read-after-write on a share.
  The obvious fix — a bigger, size-proportional ceiling — addresses none of
  them. *(D-179)*
- **A test that passed by finding nothing to check.** More than one, in fact —
  a resume gate that ran with a warm cache and killed a process that had already
  exited; a gate that reported PASS while running no command at all for three
  sessions. *A gate count is not evidence that every gate ran.* *(D-154, D-153)*

---

## Project status

| Milestone | | Gates |
|---|---|---|
| **M0** — toolchain, workspace, architecture boundary | ✅ complete | 8/8 gates |
| **M1** — one scene, end to end | ✅ complete | 8/8 gates |
| **M2** — whole projects: import, validation, speech, subtitles, parallel render | ✅ complete | 24/24 gates |
| **M3** — state database and reporting index | goal met, deliverables owed — *resume already works, and not by a database* | — |
| **M4** — the desktop window | shell exists, ahead of schedule | — |
| **M5** — signing, notarization, bundled FFmpeg, auto-update | auto-update shipped ([D-218](decisions.md)); the other three not started | — |

So: it renders real films today, at 500 scenes, and the releases here are
**unsigned preview builds** that use the FFmpeg already on your machine. Treat
them accordingly.

**On the roadmap**, in rough order of value:

1. **Splitting one long recording on silence.** Recording one continuous
   voiceover is as common as one clip per scene; today that becomes scene 1 and
   nothing else. This is the single biggest remaining saving in the tool.
2. **A higher-fidelity voice provider** (ElevenLabs, bring-your-own-key). The
   trait and the cache are already shaped for it.
3. **Transitions.** Everything is a hard cut until `xfade` is measured at n=500.
4. **`state.db`** as a reporting index — explicitly *not* load-bearing for
   correctness, because resume already works without one.

---

## Build from source

You need [Rust](https://rustup.rs) (1.94+, pinned by `rust-toolchain.toml`) and
FFmpeg on `PATH`.

```bash
git clone https://github.com/VijaysinghPuwar/spoonstill.git
cd spoonstill

cargo build --release -p spoonstill-cli     # -> target/release/still
cargo run   --release -p spoonstill-desktop # the window
```

Working on it:

```bash
make help       # every entry point
make test       # the whole workspace
make lint       # clippy denied, a format check, the workflows, the scripts, and app.js
make fixtures   # synthesize the test media
make gates      # every milestone's exit gates — the real state of the build
make demo       # rebuild the GIF at the top, from a real render
make tts-live   # exercise the voice provider against the real service
make brand      # regenerate every logo asset from its one description
make clean      # remove build output and the generated fixtures
```

`make gates` is the honest answer to *"does this work?"*. It runs 40 checks
across the three completed milestones and prints pass/fail for each. If all
three are green, everything in this file is accurate.

**A word on disk.** These gates render real media and the workspace builds six
crates plus a Tauri app, so `target/` grows: **37 GB** on this machine, of which
32 GB is `target/debug`, 2.6 GB `target/release`, and 1.0 GB the Windows
cross-check (D-132). `make clean` takes all of it, and the generated fixtures
with it — `make fixtures` puts those back in seconds.

To see one render for yourself, which is faster than reading about it:

```bash
make fixtures
cargo build --release -p spoonstill-cli

./target/release/still render fixtures/projects/renderable/ --out /tmp/film.mp4 --jobs 4
./target/release/still render fixtures/projects/renderable/ --out /tmp/film.mp4 --jobs 4
#                                                    ^ run it twice: the second
#                                                      encodes nothing
```

Before opening a pull request: `make lint && make test && make gates`, and read
`decisions.md` for anything you are about to change. Most of it is settled, and
the reasoning is written down.

---

## The documents

This project keeps its reasoning in the repository rather than in anyone's head.
Read in this order; later files never override earlier ones.

| File | What it is |
|---|---|
| [`decisions.md`](decisions.md) | **Single source of truth.** 196 numbered decisions, each with the evidence that produced it. |
| [`plan.md`](plan.md) | Milestones M0–M5, each with entry conditions, deliverables, and exit gates that are runnable commands. |
| [`ffmpeg-findings.md`](ffmpeg-findings.md) | Benchmarks measured on real hardware, with reproduction commands. Evidence, not policy. |
| [`PROCESS.md`](PROCESS.md) | How the work is actually done — reproduce, fix, prove the test fails without the fix. |
| [`findings.md`](findings.md) | The open defect list, and what has been read out of production logs. |

If you are about to propose a design, read `decisions.md` first.

---

## Licence

Not yet chosen **for spoonstill's own code** — see [D-062](decisions.md) for the
licence boundaries that already constrain it. Until then, all rights reserved by
the author. The reference checkouts under `plan/` are **not** part of this
repository.

**Third-party material is a separate question, and it is answered.** Three
weights of Inter, three weights of Noto Sans Devanagari, one of Montserrat,
two of Fraunces, one of Bebas Neue and one of Orbitron
are compiled into the binary to draw subtitles, under the SIL Open Font License — which asks that each
copy carry its notice. Every release archive contains
[`THIRD-PARTY-NOTICES.md`](THIRD-PARTY-NOTICES.md), the window bundles it, and
every binary can print it:

```bash
still licences
```

<div align="center">
<br>
<sub>Built by <a href="https://github.com/VijaysinghPuwar">Vijay Puwar</a>.
If you render something with it, I would like to see it.</sub>
</div>
