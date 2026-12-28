<div align="center">

<img src="assets/brand/icon.svg" width="88" alt="spoonstill logo">

# spoonstill

Turn a folder of pictures and narration into one finished MP4.

[![ci](https://github.com/VijaysinghPuwar/spoonstill/actions/workflows/ci.yml/badge.svg)](https://github.com/VijaysinghPuwar/spoonstill/actions/workflows/ci.yml)
[![release](https://img.shields.io/github/v/release/VijaysinghPuwar/spoonstill?include_prereleases&label=release)](https://github.com/VijaysinghPuwar/spoonstill/releases/latest)
[![platforms](https://img.shields.io/badge/platform-macOS%20%7C%20Windows-lightgrey)](#install)

<img src="assets/demo/render.avif" width="720" alt="Six illustrated scenes of a boy building a raft and sailing into a storm, the camera going to a face, to a thought and out to the whole picture, some scenes flowing into the next, the spoken word highlighted in the subtitle">

<sub>A real render of the six scenes in <a href="assets/demo/scenes"><code>assets/demo/scenes</code></a>: recap camera, a Kokoro voice,
<code>follow</code> subtitles. Shown here without sound. Rebuilt with <code>make demo</code>.</sub>

</div>

---

spoonstill shows each picture for exactly as long as its narration lasts, moves
a camera over it, and joins the scenes into one film. It is made for narrated
story videos of hundreds of scenes: comic and manhwa recaps, explainers,
audiobook-style films. It comes as a desktop app for macOS and Windows and as a
command-line tool, `still`. Both run the same engine.

- **Narration**: your own recordings, text read by a neural voice (online or
  offline), or silence. Mix them in one film.
- **Camera**: classic Ken Burns, or a recap camera that films each picture as a
  scene: from a face to what they are thinking, from one person to another, out
  to the whole room, with depth. A page of comic panels is read panel by panel,
  and a small picture set into a corner of a drawing is gone into. Or a story
  camera that comes slowly closer and does more only when the story does.
- **Subtitles**: 29 styles, 11 of them timed word by word and 6 that pop or
  fade in and out, and an optional `.srt`.
- **Output**: H.264 and AAC in MP4, at 16:9, 9:16 or 1:1, from 720p to 4K.
- **Caching**: scenes render in parallel and are cached by content, so a
  second render only encodes what changed.

It is a batch renderer, not an editor. There is no timeline; a project is a
folder.

[Install](#install) · [Quick start](#quick-start) · [Projects](#projects) ·
[Voices](#voices) · [Subtitles](#subtitles) · [Camera](#camera) ·
[Size and shape](#size-and-shape) · [Speed and caching](#speed-and-caching) ·
[Commands](#commands) · [Configuration](#configuration) ·
[Troubleshooting](#troubleshooting) · [Known limits](#known-limits) ·
[How it works](#how-it-works) · [Development](#development) ·
[Licence](#licence)

## Install

Download from the [latest release](https://github.com/VijaysinghPuwar/spoonstill/releases/latest):

| | Desktop app | Command line |
|---|---|---|
| macOS (Apple Silicon or Intel) | `spoonstill-macOS.dmg` | `still-macOS-AppleSilicon.tar.gz` or `still-macOS-Intel.tar.gz` |
| Windows 10 or 11, 64-bit | `spoonstill-Windows-Installer.exe` | `still-Windows.zip` |

Or use the install script. It verifies the download against the release's
SHA-256 sums, installs FFmpeg through Homebrew or winget if it is missing, and
needs no admin rights. On macOS it installs `still` into `~/.local/bin` (and
tells you the line to add if that is not on your `PATH`) and the app into
Applications. On Windows it installs `still` and adds it to your `PATH`; the
app comes from the installer above.

```bash
# macOS
curl -fsSL https://raw.githubusercontent.com/VijaysinghPuwar/spoonstill/master/scripts/install.sh | bash
```

```powershell
# Windows (PowerShell)
irm https://raw.githubusercontent.com/VijaysinghPuwar/spoonstill/master/scripts/install.ps1 | iex
```

### Requirements

- **FFmpeg** does the encoding and is not bundled. `still doctor` shows what is
  missing and `still doctor --install` fetches it. The app has the same
  button, **Install it for me**. By hand: `brew install ffmpeg` or
  `winget install Gyan.FFmpeg`.
- **Python 3** is needed only to install a voice, and the offline voices need
  3.10 to 3.14. Each provider goes into its own private environment.

### Unsigned builds

The builds are not code-signed yet, so a browser download shows a warning. On
macOS the install script avoids it. Otherwise:

- macOS: click **Done**, then **System Settings › Privacy & Security › Open
  Anyway**. Or run `xattr -dr com.apple.quarantine /Applications/spoonstill.app`.
- Windows: on the SmartScreen dialog, **More info › Run anyway**.

### Updates

The app checks for a new version when it opens and every six hours, verifies
its signature, and never installs over a running render. Self-update arrived in
0.1.32; replace an older copy by hand once. To update `still`, run the install
script again.

## Quick start

```bash
still new holiday trip          # a new project from the pictures, recordings and text in trip/
still validate holiday          # every problem, before anything is encoded
still render holiday            # writes holiday/out.mp4
```

`still new` copies the files in as `001`, `002`, … and pairs each picture with
a recording or a `.txt`, by name first and then by order. Your originals are
never moved or changed. Pass a folder or a list of files; in PowerShell pass a
folder, because `still` does not expand `*.jpg` itself.

In the app: open a folder, bring in pictures, text and audio, then go through
the steps on the left: **Scenes**, **Voice**, **Subtitles**, **Output**,
**Render**.

## Projects

A project is a folder. A folder of images is already a valid project;
everything else is optional.

```text
holiday/
├── project.yaml     settings (a render never writes to it)
├── scenes.csv       an explicit scene list; if present, the folder is not scanned
├── 001.jpg
├── 001.m4a          narration for 001.jpg
├── 002.jpg
├── 002.txt          text to be read aloud over 002.jpg
├── removed/         scenes you took out; nothing is ever deleted
└── .spoonstill/     cache, logs and the render lock; safe to delete
```

Files with the same name apart from the extension, such as `001.jpg` and
`001.m4a`, make one scene. Scenes play in name order, with numbers compared as
numbers.

| | Extensions |
|---|---|
| Pictures | `jpg` `jpeg` `png` `webp` `tif` `tiff` `bmp`, and `heic` if your FFmpeg can decode it |
| Audio | `mp3` `m4a` `wav` `aac` `flac` `ogg` `opus` `wma` |
| Text | `txt`, and `md` when its name matches a picture |

What sits next to a picture decides what you hear and how long the scene lasts:

| Next to the picture | Result |
|---|---|
| A recording | It plays. The scene is as long as the recording. |
| A `.txt` | A voice reads it. The scene is as long as the speech. |
| Both | The recording plays and the text becomes its subtitle. |
| Nothing | Silent, for `defaults.duration` seconds (4). |

Scene length is measured from the final audio, never estimated from the text.
Each narration gets one fixed gain aimed at −16 LUFS, held back if its true
peak would pass −1.5 dBTP, so a phone recording and a synthetic voice play at
the same level. Only synthesized speech has its leading and trailing silence
trimmed.

To change the scene list:

```bash
still add     holiday more/           # add files, numbered and paired
still move    holiday 8 1             # move scene 8 to the front
still remove  holiday 12 4            # take scenes 12 and 4 out
still picture holiday 5 new.jpg       # replace scene 5's picture
still import-chapter holiday chapter.txt --apply   # split a chapter into text scenes, pictures to come
```

Removed scenes and replaced pictures go to `removed/`. A numbered picture goes
onto the scene with that number (`17.jpg` onto `0017.txt`), and a folder dropped
twice adds only what is new. If that scene already has another picture, yours is
not added until you say so: press *Replace* in the window, or use `still add
--replace`. Audio goes onto the scene its name gives (`017.mp3` onto scene 017),
or else onto the next scene that has no narration.

## Voices

| Provider | Voices | Needs |
|---|---|---|
| `edge` (default) | About 310 Microsoft neural voices | Internet; set up with `still voices --install` |
| `kokoro` | 15 offline: 9 English, 6 Hindi | A one-time download of about 850 MB |
| `piper` | 12 offline: English, Spanish, French, German, Italian, Portuguese, Russian, Arabic | A one-time download of about 820 MB |

```bash
still voices en-GB                         # search the catalogue
still voices --use en-GB-OliverNeural      # default voice for this machine
still render holiday --voice en-GB-OliverNeural --speed 1.1

still voices --provider kokoro --install
still render holiday --provider kokoro --voice Atlas
```

`--voice`, `--provider` and `--speed` (0.5 to 2) apply to one run and never
edit `project.yaml`.

With no voice set, each line is read by a voice for its script. On `edge` that
is English for Latin text and a native voice for 21 other languages, such as
Hindi, Arabic and Japanese. The script is the one most of the letters are in,
so one Greek letter in an English sentence does not switch the voice.

Hindi is more than a voice: chapters are cut at Hindi's own pace and phrases,
subtitles break where Hindi does, the offline voices read `80/100`, `+5` and an
English word the way Hindi says them, and cuts and camera take their cues from
Hindi words as they do from English ones.

- **edge** talks to Microsoft's free online service through `edge-tts`, which
  `still voices --install` sets up. The service cuts a machine off after a few
  hundred requests, so a render sends up to eight neighbouring lines in one and
  cuts the answer apart in the silence between them. When the service stops
  answering, the render waits for it while it encodes what is already spoken,
  and a line that keeps failing is retried after the others. Stopping loses
  nothing. Keep `edge-tts` at 7.4 or newer (**Update voice tool** in
  Settings).
- **kokoro** also brings the models the recap camera uses to read pictures and
  the one that times word-by-word subtitles to the frame.
- **piper** voices are all public domain, CC0 or CC BY. The three CC BY voices
  (`en_GB-cori-medium`, `fr_FR-siwis-medium`, `ar_JO-clartts-medium`) need a
  credit where you publish. Automatic choice goes by script and would read
  Spanish with the English voice, so set `--voice` for a Spanish, French,
  German, Italian or Portuguese project. Piper itself (GPL-3.0) runs as a
  separate program and is not part of spoonstill.

## Subtitles

Off by default, because burned-in text can only be removed by rendering again.

```bash
still subtitles                                  # list the styles
still render holiday --subtitles episode
still render holiday --subtitles boxed --subtitle-position top
still render holiday --no-subtitles --srt        # clean picture, .srt beside the film
```

| | Styles |
|---|---|
| Static | `classic` (default), `episode`, `dialogue`, `boxed`, `band`, `card`, `punch`, `minimal`, `recap`, `bold`, `glow`, `pill`, `stranger`, `system` |
| A few words at a time | `storyglow` |
| Word by word | `follow`, `karaoke`, `pop`, `reveal`, `wordbox`, `storybook`, `cinematic`, `lyric` |
| Pop in and out | `bounce`, `wordpop`, `comic`, `bubble`, `slam`, `float` (fades) |

`still subtitles` describes each one. `episode` and `follow` are made for long
narrated films: a whole phrase at a time on one or two lines, in quiet white
that does not move. In `follow` the word being said turns pale gold. When a
picture has a sign or a status window where they would be, both sit just above
it, so that neither covers the other.

`dialogue` shows who is talking. What is in quotation marks in your script comes
up white and the telling comes up yellow, one still line of capitals at a time,
and a line never has both in it. A quotation that runs on over several scenes
stays white to its end. A quoted nickname and a thought (*"Not again," he
thought*) are part of the telling. A script with no quotation marks is yellow
throughout.

The six that pop spring up as the words are said and are gone just before the
next ones come: `bounce` hops each word in yellow, `wordpop` brings up one word
at a time, `comic` is slanted comic lettering for manga and manhwa, `bubble` is
a speech balloon, `slam` is a huge word or two at a time, and `float` is the
quiet one, for long films. They keep off writing in the picture too. In the
window, the Subtitles screen plays the look you choose.

- The words come from the scene's text: the `.txt` it speaks, a `.txt` beside
  a recording, or the `caption` column. Recordings are not transcribed.
- Lines break at punctuation and between phrases, and keep names, amounts and
  "the ferry" together when they fit. They change on the pauses in the audio,
  so your recordings are timed the same way as synthesized speech. With the
  Kokoro install, word-by-word styles are timed to the frame each word is
  heard; without it, words are placed from the pauses, usually within a tenth
  of a second.
- Sizes are fractions of the frame, so a style looks the same at 720p, at 4K
  and in a vertical film.
- spoonstill draws the text itself, so FFmpeg needs no `libass` or
  `libfreetype`. Latin, Greek, Cyrillic and Devanagari are supported. Other
  scripts (Arabic, Chinese, Bengali, Tamil, emoji) are not drawn yet; with
  subtitles on, `still validate` names the characters it cannot draw.

## Camera

**`classic`** (default) is Ken Burns: six moves (zoom in, zoom out, pan left,
right, up, down) and nine anchor points (centre, the four edges, the four
corners). The move is derived from the scene itself, so it varies across the
film and stays the same on every re-render. To choose one yourself, set
`zoom_direction` and `zoom_anchor` in `scenes.csv`.

**`recap`** (`--camera recap`) is for story recaps. It films each picture as a
scene: it goes to a face and on to what they are thinking, from one person to
another, up a figure, along what is written, or from a detail out to the whole
picture. It leaves and arrives where the line pauses, it is never in a hurry,
and it holds still on a picture that is mostly writing. The same kind of shot hardly
ever comes twice in a row, faces stay in the frame, and nearly nine scenes in
ten also show the whole picture, so that a viewer knows where they are.

About seven cuts in ten are plain. The others have a reason: a slow dissolve
where time passes, two pictures going by as one where the camera was already
moving that way, the next scene opening out of a thought. The log says which
scenes and why, and `--transitions off` makes every cut a plain one.

With the Kokoro install it also reads the pictures: it finds the people and
their thought bubbles, and a depth model lets near and far parts slide against
each other (`--living off` turns that off). Speech balloons, signs and status
windows are found without it. In a wide film a tall picture is shown whole.

**`story`** (`--camera story`) tells it plainly, the way long manhwa recaps on
YouTube do. Every picture comes slowly closer. A tall one is shown from the feet
up to the face, a page of panels slides from one to the next, and when a picture
stays up for two scenes the camera carries on from where it was. Pictures that
are not the film's shape sit on a soft copy of themselves that does not move.

Cuts are plain. The picture does more only when the story does: it slides
sideways when the story is somewhere else, fades through black after a long
time, flashes white at an explosion, shakes at a heavy blow, and lands with a
small jolt when somebody freezes. That is a few scenes in a hundred, never two
close together, and the log says which and why. `--transitions off` leaves all of
it out.

```bash
still render holiday --camera story --subtitles dialogue
```

### Comic pages

A picture that is a page of panels is told panel by panel. The camera is at the
next one as its words begin, the panel being told is lit and the others go dim,
and it cuts to the next row instead of sliding across the page. A line too short
for every panel gets the rows, or the whole page. Faces, balloons and pictures
laid over a panel are not cut off, and the gaps between panels stay out of the
captions' way.

A drawing with one smaller picture in a corner of it, such as a hand, a face or
the thing being talked about, is shown whole first. Then the camera goes into the
small picture where the line pauses, and after a long line comes out again.

Both planned cameras read pages. Say what your pictures are with `--artwork`, with `artwork:` in `project.yaml`, or
under Output in the window:

| `--artwork` | For | What it does |
|---|---|---|
| `auto` (default) | a mix, or when in doubt | pages it is certain of are read left to right; every other picture is one scene |
| `landscape` | illustrations, photos | every picture is one scene, and nothing in a corner is gone into |
| `manhwa` | manhwa, webtoons, western comics | pages are read left to right, also where the gap between two panels is hard to see |
| `manga` | Japanese manga | the same, read right to left |

Nothing in a picture says which way a page is read, so `auto` never guesses
right to left: say `manga` for manga. The log lists the panels of every page and
the second the camera is at each one. When two panels say the same thing in one
breath, it cannot know which words belong to which.

## Size and shape

```bash
still render holiday --resolution 4k
still render holiday --aspect shorts --resolution 1080p
```

| | 16:9 | 9:16 | 1:1 |
|---|---|---|---|
| `720p` | 1280×720 | 720×1280 | 720×720 |
| `1080p` (default) | 1920×1080 | 1080×1920 | 1080×1080 |
| `1440p` / `2k` | 2560×1440 | 1440×2560 | 1440×1440 |
| `2160p` / `4k` | 3840×2160 | 2160×3840 | 2160×2160 |

`--aspect` also takes `shorts`, `reel`, `tiktok`, `story` (all 9:16),
`landscape`, `portrait` and `square`. The size names the short edge, and 4K is
the maximum.

A picture within 2% of the frame's shape fills it. Any other picture, such as a
tall manga panel in a 16:9 film, is shown whole on a blurred, darker copy of
itself. `--fit crop` fills the frame with those too, and cuts off what does not
fit; under `--camera recap`, what stays is the part with the people in it. A
comic page needs `blur`, which is the default: cropped, it can lose a panel. If
your pictures are smaller than the frame, `validate` and `render` say
so and suggest a `--short-edge` that avoids upscaling.

## Speed and caching

- Scenes render in parallel: one worker per two CPU cores, up to 4 (up to 8
  when a graphics card encodes), and fewer if free memory is short. The number
  follows the memory while the film is made: more when some is freed, fewer
  when it runs short. `--jobs` fixes it. A scene starts encoding as soon as its narration is ready.
  With the processor encoding, `--jobs 1` and `--jobs 4` give byte-identical
  files.
- Every narration and every finished scene is cached under a hash of its
  inputs. An unchanged project encodes nothing, a stopped render resumes, and
  changing one line in a 500-scene film re-encodes one scene, and with the recap
  camera also a few near it, whose shots were chosen to go with it. The cache also
  keeps the scenes of your last two different renders, so switching a style or
  voice and back is free (`--keep-cache` keeps everything).
- A damaged cached scene is found when the film is joined, and drawn again in the
  same render.
- When a hardware encoder (VideoToolbox on macOS; NVENC, AMF or Quick Sync on
  Windows) passes a one-frame test, renders use it. Frames are still drawn on the CPU; the card only encodes.
  Windows Media Foundation is never picked on its own, because it measured
  slower than the CPU. Hardware encoders band slightly on smooth gradients:
  `--encoder off` uses libx264 for one run, `still doctor --graphics off` for
  every run.

Measured: 500 classic scenes at 1080p in about 2.5 minutes on Apple Silicon,
encoding on the processor. A 50-minute recap film of 572 scenes at 1080p in 14
minutes on an M2 Pro, its narration already recorded, and 27 s when nothing has
changed. 30 recap scenes at 1440p in 54 s with an RTX 3060, against 98 s on the
Ryzen 7 7700X's CPU alone. The numbers, and the commands that reproduce them, are
in [`ffmpeg-findings.md`](ffmpeg-findings.md) and [`decisions.md`](decisions.md).

## Commands

Every command takes `--help`.

| Command | |
|---|---|
| `still new DIR [FILE…]` | Make a project, optionally filled from files or folders. |
| `still add DIR FILE…` | Copy pictures, audio and text in, numbered and paired. |
| `still import-chapter DIR CHAPTER` | Split a chapter into scenes. Shows the cuts; `--apply` writes them. `--by time` cuts every 3 to 5 s, `--by 1`, `2` or `3` by sentences. |
| `still picture DIR SCENE [FILE]` | Set a scene's picture. `--remove` takes it off, `--to SCENE` moves it. |
| `still move DIR SCENE POSITION` | Move a scene. |
| `still remove DIR SCENE…` | Take scenes out, keeping their files in `removed/`. |
| `still validate [DIR]` | Report every problem. `--list` shows all scenes, `--no-probe` skips the file checks. |
| `still render [DIR]` | Render the project (flags below). |
| `still render-scene` | Render one `--image` and `--audio` to one segment at `--out`. |
| `still voices [FILTER]` | List voices. `--provider`, `--install`, `--use VOICE`, `--forget`. |
| `still subtitles` | List the subtitle styles. |
| `still resolutions` | List the sizes and shapes. |
| `still doctor` | Check FFmpeg, the voices and the hardware encoders. `--install`, `--graphics on\|off`. |
| `still diagnostics export` | Write one file describing what happened, credentials removed, to attach to a bug report. |
| `still diagnostics where` | Show where the logs are. |
| `still licences` | Licences of everything built into the binary. |

`still render` flags. Each one applies to that run only:

| Flag | |
|---|---|
| `--out PATH` | Where the film goes. Defaults to `output` in `project.yaml`, `out.mp4` in the project. |
| `-j, --jobs N` · `--audio-jobs N` | Scenes encoded at once, narrations prepared at once. |
| `--provider NAME` · `--voice VOICE` · `--speed X` | Voice. |
| `--subtitles [STYLE]` · `--no-subtitles` | Burn subtitles in, or not. |
| `--subtitle-position top\|bottom` | Which edge they sit on. |
| `--srt` · `--no-srt` | Write a `.srt` beside the film, or not. |
| `--camera classic\|recap\|story` | Camera. |
| `--artwork auto\|landscape\|manhwa\|manga` | What the pictures are, under `recap` and `story`: [comic pages](#comic-pages) are shown panel by panel. |
| `--living on\|off` | Depth parallax, under `recap`. |
| `--transitions on\|off` | Cuts that are more than a cut, under `recap`, and the effects of `story`. |
| `--aspect RATIO` | `16:9`, `9:16`, `1:1`, or a name such as `shorts`. |
| `--resolution SIZE` · `--short-edge PIXELS` | Output size, one or the other. |
| `--fit blur\|crop` | A picture of another shape: whole on a blurred background, or cropped. |
| `--fps N` | Frame rate. |
| `--encoder auto\|off\|NAME` | Hardware encoder, libx264, or a named encoder. |
| `--keep-cache` | Keep every old cached scene. |

## Configuration

### `project.yaml`

The file and every key in it are optional. An unknown key is an error. These
are the defaults, except `motion_seed`, which `still new` writes (with
`tts.voice`, if this machine has a default voice):

```yaml
output: out.mp4
aspect: 16:9            # 16:9 · 9:16 · 1:1
resolution: 1080p       # 720p · 1080p · 1440p · 2160p  (or short_edge: 1080)
fps: 30
fit: blur               # or crop: how a picture of another shape is shown
camera: classic         # classic · recap · story
artwork: auto           # under recap and story: auto · landscape · manhwa · manga
# manifest: shots.csv   # a scene list under another name; scenes.csv is found without this
motion_seed: v2         # v2 ties each move to its picture, so reordering re-encodes nothing

defaults:
  duration: 4.0         # seconds a silent picture holds
  zoom_amount: 0.10

tts:
  provider: edge        # or kokoro, or piper
  voice: default        # default: each line's script picks the voice
  trim_head: 0.10       # silence kept before synthesized speech
  trim_tail: 0.25       # and after it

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

When present, this is the whole scene list. Each row has an `image` and exactly
one of `text`, `audio_file` or `duration`. `caption` is separate, since it is
not a source of sound.

```csv
image,text,audio_file,voice,duration,zoom_direction,zoom_anchor,caption
img/001.jpg,,audio/001.m4a,,,zoom-in,center,"What the viewer reads"
img/002.jpg,A line to be spoken.,,en-GB-OliverNeural,,pan-left,,
img/003.jpg,,,,6.0,,,
```

`zoom_direction` is one of `zoom-in`, `zoom-out`, `pan-left`, `pan-right`,
`pan-up`, `pan-down`. `zoom_anchor` is `center`, `top`, `bottom`, `left`,
`right`, `top-left`, `top-right`, `bottom-left` or `bottom-right`. Paths are
resolved inside the project folder; a path that leads outside it, through a
symlink or otherwise, is refused.

### Output format

H.264 (`yuv420p`, BT.709, limited range) and AAC-LC (192 kbps, 48 kHz,
stereo) in MP4. On the processor, libx264 runs at `-preset medium -crf 18` by
default. Every scene
and the finished film are checked against this profile before they are
accepted, because FFmpeg's concat joins mismatched segments without a warning.

## Troubleshooting

```bash
still doctor                 # is everything installed?
still validate holiday       # every problem in the project
still diagnostics export --project holiday --out report.txt
```

| Message | What to do |
|---|---|
| *no scenes* | The folder has no pictures, or `scenes.csv` has no rows. |
| *2 files claim to be this scene's image* | Two files with one number do the same job, such as `001.jpg` and `001.png`. Rename or remove one. |
| *2 audio sources* | A `scenes.csv` row fills in more than one of `text`, `audio_file` and `duration`. Keep one. |
| *N files are part-way through a rename* | A move or remove was interrupted. Any `still move` or `still remove` on the project puts the files back. |
| *characters no bundled font can draw* | The subtitle uses a script that is not drawn yet. |
| *edge does not offer a voice called …* | `still voices --use` was given a voice Microsoft's list no longer has. Pick one from `still voices`. |
| *the film is missing scene N* | The scene drawn just now cannot be read back, or its damaged file could not be deleted. The message names the file and what to do. If it comes back, the disk is failing. |

A failed or stopped render never leaves a broken film: the output is written to
a temporary file and moved into place only after it passes its checks.

Render to a local disk. Network drives are the one setup known to produce
damaged segments; copy the film across afterwards.

Logs are kept per project in `.spoonstill/` and for the machine in `runs.csv`
(**Settings › Activity log** in the app, or `still diagnostics where`). Attach
the `diagnostics export` file when you open an
[issue](https://github.com/VijaysinghPuwar/spoonstill/issues).

## Known limits

- macOS and Windows only; there is no Linux build.
- Builds are not code-signed, and FFmpeg is installed separately.
- Subtitles draw Latin, Greek, Cyrillic and Devanagari only.
- The online voices are a free service with usage limits and a 24 kHz ceiling.
- One long recording is one scene; it is not split on silence yet.

## How it works

```mermaid
flowchart TD
    A["import and validate"] --> B["lock the project"]
    B --> C["audio pool: speak, normalize, measure"]
    C -->|"each scene as its audio lands"| D["render pool: draw, encode, check profile"]
    D --> E["join the pictures by stream copy, encode the sound as one track"]
    E --> F["check the film's length and profile"]
```

Each scene renders to its own segment, and a recap transition is drawn at the
start of the scene it opens, from both pictures, which both go on moving. That is
what lets scenes render in parallel, be cached one by one, and be joined without
encoding a picture twice. The narrations become one continuous track, so the
sound does not drift from the picture over a long film.

| Crate | Role |
|---|---|
| `spoonstill-core` | Domain model: motion, geometry, timing, scenes, caption layout, validation. Depends on no other crate here. |
| `spoonstill-media` | The only crate that starts processes: probing, scene rendering, audio normalization, the join, caption and depth drawing. |
| `spoonstill-tts` | Voice providers: Edge online, Kokoro and Piper offline. |
| `spoonstill-state` | Event log, the machine-wide `runs.csv`, the diagnostics report. |
| `spoonstill-app` | Import, caches, worker pools, capacity planning, the film. |
| `spoonstill-cli` | `still`: parses arguments and calls `spoonstill-app`. |
| `apps/desktop` | The Tauri 2 app: the window and its self-updater. Every project and render action calls `spoonstill-app`. |

Rules the code keeps, each enforced by a test:

- FFmpeg gets an argument vector, never a shell string, and every program is
  run by full path.
- A scene's length is the measured length of its normalized audio.
- A render never writes to `project.yaml`.
- A segment gets its final name only after it passes the profile check.
- `unsafe` is forbidden in the whole workspace.

## Development

Needs [Rust](https://rustup.rs) 1.94 (pinned in `rust-toolchain.toml`), FFmpeg
on `PATH`, and for the app the [Tauri prerequisites](https://tauri.app/start/prerequisites/)
of your system.

```bash
git clone https://github.com/VijaysinghPuwar/spoonstill.git
cd spoonstill
cargo build --release -p spoonstill-cli       # target/release/still
cargo run   --release -p spoonstill-desktop   # the app
```

The `make` targets run on macOS, or on Windows from Git Bash with GNU make:

```bash
make test       # every test in the workspace
make lint       # clippy with warnings denied, rustfmt, workflows, scripts, the app's JS
make gates      # end-to-end checks on real renders
make fixtures   # regenerate the test media
make demo       # rebuild the animation at the top of this page
```

`make gates` renders real media and checks properties of the result.
It runs 42 checks and prints pass or fail for each. Before pushing a change,
run `make lint && make test && make gates`.

CI runs on every push to `master` and on pull requests: a dependency audit;
format, clippy and the full test suite on macOS and on Windows; both install
scripts; the app updating itself on both systems; and, on macOS, the
42 `make gates` checks.

| | |
|---|---|
| Rust | **~107,800 lines** across 6 crates and the Tauri app |
| UI | ~6,600 lines of hand-written HTML, CSS and JS; no framework, no build step |
| Tests | **1432 `#[test]` functions** and 29 integration suites |

| Document | |
|---|---|
| [`decisions.md`](decisions.md) | 226 numbered decisions, each with the evidence behind it. Read it before proposing a design change. |
| [`plan.md`](plan.md) | Milestones and their exit gates. |
| [`ffmpeg-findings.md`](ffmpeg-findings.md) | Benchmarks, with commands to reproduce them. |
| [`PROCESS.md`](PROCESS.md) | How changes are made and proven. |
| [`findings.md`](findings.md) | Open defects. |

## Licence

No licence has been chosen for spoonstill's own code yet. Until one is, all
rights are reserved by the author.

The fonts built into the binary (Inter, Noto Sans Devanagari, Montserrat,
Fraunces, Bebas Neue, Orbitron, Bangers, Noto Sans) are under the SIL Open Font License. Their
notices ship with every release in
[`THIRD-PARTY-NOTICES.md`](THIRD-PARTY-NOTICES.md), and `still licences`
prints them.

<div align="center">
<br>
<sub>Built by <a href="https://github.com/VijaysinghPuwar">Vijay Puwar</a>.</sub>
</div>
