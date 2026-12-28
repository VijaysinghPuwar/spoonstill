# decisions.md — single source of truth for `spoonstill`

**Status:** active. This file wins over every other document in the repo.
**Last updated:** 2026-08-26 (M2 slice 4 and the shell: D-080 how a project is
made and filled, D-081 where the TTS provider sits, D-082 the default provider
and the voice override, D-083 the window, D-084 loudness and trim; then D-087,
how a build reaches someone who is not the author, and D-089, the folder
whose name ends in a space).

`plan/PROJECT_BRIEF.md` and `plan/BRIEF_RECONCILIATION.md` both carry a
"superseded by `decisions.md`" banner. Until now that file did not exist, so
those banners pointed at nothing. This is that file.

## How to use this file

Each entry is a decision with a stable ID. Cite the ID in code comments, commit
messages, and PR descriptions (`// D-007: prescale is 3x output height`).

- **Accepted** — build to this. Do not re-litigate without changing this file.
- **Open** — needs the author. Do not guess; do not let an assumption leak into
  code. If you must proceed, pick the recorded default and say so in the PR.
- **Superseded** — kept for the audit trail.

Precedence when documents disagree:

```
decisions.md  >  plan.md  >  refergit.md  >  ffmpeg-findings.md (evidence, not policy)
              >  plan/BRIEF_RECONCILIATION.md (retired)
              >  plan/PROJECT_BRIEF.md (retired)
              >  plan/REFERENCES.md (retired)
```

`ffmpeg-findings.md` ranks below policy but **above every claim in the retired
docs and in the reference repos**, because it is measured on this machine.

---

## Product

### D-001 — `spoonstill` is a batch renderer, not an editor · Accepted

Input is `(still image + narration)` pairs. Output is one MP4 with Ken Burns
motion per still, cut on narration boundaries. No timeline, no scrubber, no
drag-to-arrange.

The rule that follows and overrides convenience everywhere: **if a feature
requires the operator to manually align a visual with a sound, it is the wrong
feature. Alignment is computed, never dragged.**

Source: `plan/PROJECT_BRIEF.md` §1, preserved by reconciliation §3.

### D-002 — n=500 is the design point · Accepted

Every design decision is evaluated at 500 scenes, not 5. A construct that is
fine at n=5 and quadratic at n=500 is a defect, not a future optimization.

### D-003 — Non-goals, closed list · Accepted

Rejected for V1, and a PR that adds one is wrong even if it works: timeline UI;
video clips as scene sources (stills only); image generation; script writing;
multi-track mixing beyond one music bed; collaborative/cloud features; mobile;
a server-side render tier.

---

## Architecture

### D-010 — CLI-first Rust workspace; Tauri is a late, thin shell · Accepted

```
crates/
  spoonstill-core     # domain: project, scene, audio source, motion, cache keys.
                 # Depends on nothing concrete. No Tauri, no React, no SDKs.
  spoonstill-media    # ffmpeg/ffprobe process boundary, segment profile, probing
  spoonstill-tts      # provider trait + ElevenLabs/Edge implementations
  spoonstill-state    # SQLite render state, checkpoints, cache index
  spoonstill-app      # application services: import, audio queue, render queue
  spoonstill-cli      # permanent, complete control surface. Ships first.
apps/
  desktop/       # Tauri 2 shell (M4+). Commands + channels only.
```

Required dependency direction — a violation is a build break, not a style note:

```
React -> Tauri adapter -> spoonstill-app -> spoonstill-core
CLI ------------------------^        -> infrastructure traits
```

Rationale: a headless CLI over 500 scenes is testable in CI; a webview is not.
The UI must never own the render queue. Resolves reconciliation §1.3 in favour
of the author's kenburns-batch brief over `plan/REFERENCES.md`.

### D-011 — FFmpeg over the CLI, not C-API bindings · Accepted

`Rust -> ffmpeg/ffprobe child process -> argument vector`. Never a shell string.
Rejected: `zmwangx/rust-ffmpeg` (maintenance-mode, painful cross-platform
builds), `ffmpeg.wasm` (order of magnitude slower, ~4 GB ceiling, no hardware
encode).

Study `plan/ffmpeg-sidecar` (v2.5.2) for the process boundary. It is **blocking
by design** — see D-012.

### D-012 — `ffmpeg-sidecar` is a pattern, not necessarily a dependency · Accepted

Adopt its shape: `FfmpegCommand` builder over `OsStr` args, a retained
`FfmpegChild` exposing `quit()` / `kill()` / `wait()` separately, and typed
events alongside retained raw stderr.

Do not adopt its runtime auto-download (`src/download.rs`) — a commercial
desktop app ships pinned, checksum-verified binaries. Its synchronous iterator
model needs a dedicated blocking worker boundary before it meets an async queue.

Whether to depend on the crate or reimplement ~600 lines is deferred to M1; the
call is cheap either way because the boundary is one module.

> **Resolved at M1, 2026-08-26: reimplement.** `crates/spoonstill-media/src/command.rs`
> is the whole of it — a builder over `OsString`, a retained child with
> `quit()`/`kill()`/`wait()`/`cancel()`, and two retention threads. Three
> reasons, in order of weight:
>
> 1. The auto-download is a default feature and is already rejected above, so
>    the dependency would have to be taken with `default-features = false` and
>    audited to stay that way.
> 2. It has no timeout-bounded `ffprobe`. plan.md M1 names probe hangs on
>    hostile media as a risk and requires a timeout **from the first call**;
>    that is not a wrapper around the crate, it is the part we needed most.
> 3. Its value-add is typed stderr events, and plan.md already rules that a
>    parser-classified log level is not a substitute for exit status plus output
>    validation. We retain raw stderr regardless, so we would be paying for a
>    parser we are not allowed to trust.
>
> The estimate of ~600 lines was fair; the actual boundary came to rather less,
> because the download, the version detection and the event taxonomy were the
> bulk of it and none are wanted.

### D-013 — Two artifacts: human manifest, machine state · Accepted

- `project.yaml` — human-owned. Hand-editable, diffable, copyable to another
  machine. **Never written by the renderer.**
- `.spoonstill/state.db` — SQLite. Machine-owned, disposable, rebuildable from the
  manifest plus cache. Per-scene status, cache keys, resolved durations,
  segment paths, attempt counts, failure detail.

One transaction per state transition. Deleting `.spoonstill/` must lose progress and
nothing else.

> Naming note: settled by D-073. Reconciliation §4.1 says `.kenburns/state.db`,
> after a brief that does not exist on this machine (D-074). The name is
> `.spoonstill/`, and it lives in exactly one constant so it stays cheap to
> change.

### D-014 — Credentials in `keyring-rs`, not Tauri Stronghold · Accepted

Stronghold is a Tauri plugin; the CLI could not reach keys stored there without
dragging in the desktop layer, which contradicts D-010. Behind a trait so the
store is swappable. `plugins-workspace` stays useful for `store` (UI prefs
only), `updater`, and `dialog`.

Resolves reconciliation §1.2. Supersedes `plan/REFERENCES.md`.

### D-015 — Global prefs are separate from project data · Accepted

A project folder copied to another machine must still render. API keys, window
state, and UI preferences are machine-scoped and live outside the project.

### D-016 — Diagnostics are written as they happen, and exported as one file · Accepted

Asked for by the author 2026-08-26: *"if anything fails on any machine ... I can
simply download the logs from the user machine and upload here on the developer
machine to know the exact reason for the failure."*

The constraint that shapes it: by the time a user says "it failed", the FFmpeg
stderr that explained it is gone, and the developer has neither the media nor
the environment. Recording only on failure does not solve this either — the
interesting failures are the ones where the render *succeeded* and the output
is wrong.

So:

- **Every run appends**, whether or not anything goes wrong, to JSON Lines under
  `.spoonstill/logs/`. Append-only and one self-contained record per line, so a
  crash mid-write loses the last line rather than corrupting the file that
  explains the crash.
- **What is recorded is what answers questions**: the exact command executed in
  paste-ready form (the lossless-cut `LastCommands` pattern), the resolved
  measurements, every profile mismatch field by field, and retained raw stderr.
- **`still diagnostics export` writes one text file.** One file, not an archive:
  the operator has to attach it to an email, and "one text file" has the fewest
  ways to go wrong. It carries the environment — OS, arch, FFmpeg version *and
  build configuration* — because "works for us, fails for them" is usually a
  build difference and no log line shows it.
- **Credentials never reach it.** With BYOK (D-014, D-023) the machine holds an
  API key. `spoonstill_core::diagnostics::redact` runs over every value on the
  way in, keyed on both field name and value shape, and is a pure tested
  function rather than a discipline anyone has to remember.
- **The bundle says what it contains**, in plain words, at the top: that it holds
  file paths from this machine, and that it holds no keys and no media. A person
  about to send a diagnostics file is entitled to know what is in it.

Logging never fails a render: a write error is retained and reported once, and
the sink then stops trying rather than turning one full disk into thousands of
errors.

---

## Audio

### D-020 — Exactly one of `text` | `audio` | `duration` per scene · Accepted

```rust
enum AudioSource {
    Tts   { text: String, provider: ProviderId, voice: VoiceId, settings: TtsSettings },
    File  { original_path: PathBuf },
    Silent{ duration: Duration },
}
```

Every variant resolves to `(normalized_audio_path, authoritative_duration)`.
Everything downstream — duration math, motion, segment render, concat —
consumes only that pair and never branches on origin. Adding a fourth source
must not touch the renderer.

Zero sources is a validation error. Two is a validation error. `Silent` exists
because title cards and breathing room are real; it also makes reconciliation
§4.2's objection moot at zero cost.

Rejected: MoneyPrinterTurbo's magic voice-name sentinel for silence
(`is_no_voice()`), which infers a silent track from an estimated text length.

### D-021 — Audio duration is authoritative, and it is measured · Accepted

Duration comes from `ffprobe` on the **resolved, normalized** artifact. Never
from the text length, never from a container header alone.

VBR MP3 headers lie. Normalize on ingest to a known profile (48 kHz stereo),
keep the operator's original file untouched, and probe the normalized copy.
Reject zero/NaN/absurd durations with the scene ID attached.

### D-022 — Narration is padded up to the frame grid, never trimmed · Accepted

`frames = ceil((duration + head_pad + tail_pad) * fps)`; the segment's audio is
`apad`-ed to `frames / fps`. Verified: a 3.717 s narration at 30 fps yields a
112-frame / 3.733333 s segment with audio padded to match, no drift.
See `ffmpeg-findings.md` §5.

Head/tail silence padding is part of the scene's duration, not a post-step.

### D-023 — TTS default differs by distribution · Accepted

Same provider trait, different configured default:

| Build | Default | Why |
|---|---|---|
| Internal team | Edge TTS | Free, and it emits word-boundary events that ElevenLabs does not — needed later for karaoke captions. |
| Sold | ElevenLabs (BYOK) | Edge TTS is a reverse-engineered, undocumented Microsoft endpoint. **No reverse-engineered endpoint may be load-bearing in a shipped product.** |

Resolves reconciliation §1.1. Providers get a per-provider concurrency cap,
retry with backoff, and rate-limit handling — ElevenLabs limits concurrency by
tier, in the low single digits on cheap plans.

No proxying through any server the project operates. Keys never leave the
machine.

---

---

## Motion and encoding

> These four decisions were speculative in every prior document. They are now
> measured on this machine. Evidence and reproduction commands:
> `ffmpeg-findings.md`.

### D-030 — `zoompan` on a single non-looped still input · Accepted

```
-i <image>
-vf "…fit into prescale canvas…,
     zoompan=z='…f(on)…':x='…':y='…':d=<N>:s=<W>x<H>:fps=<FPS>,
     setsar=1,format=yuv420p"
-frames:v <N>
```

`d` is **output frames per input frame**. With one still and no `-loop`,
`d=N` yields exactly N frames and the segment needs no `-t`.

Measured failure modes (`ffmpeg-findings.md` §2):

| Form | Result |
|---|---|
| still, no `-loop`, `d=N` | correct: N frames, exact duration |
| `-loop 1` + `d=N` + `-t` | also correct — `-t` is what bounds it |
| `-loop 1` + `d=N`, **no `-t`** | **runs forever.** 8,400 frames / 312 MB in 25 s and still going. This is the "5-hour hang" `Automated-Video-Generator` documents as BUG W5-2. |
| still, `d=1` | 1 frame, 0.033 s |

Use the first form. It cannot hang, because the frame count is structural.

### D-031 — `zoompan` beats time-based `scale`+`crop`; the reverse claim is wrong · Accepted

Reconciliation §4.4 suggested benchmarking `scale`+`crop` with `t`-expressions
as a likely win. Measured at 1920×1080 / 30 fps / 4 s from a 4000×3000 source:

| Approach | Wall | Peak RSS |
|---|---:|---:|
| `zoompan`, 3× prescale | **1.08 s** | **757 MB** |
| `scale`+`crop`, `eval=frame` | 8.32 s | 1,501 MB |

`scale` with `eval=frame` re-runs a lanczos resample of the full prescaled
image every frame. `zoompan` resamples only the crop window. 7.7× slower and
2× the memory, for the same 120 frames and the same 4.000 s output.

`Automated-Video-Generator` switched to `scale`+`crop` to escape a `zoompan`
**hang**, not because it was faster — and the hang was the unbounded `-loop 1`
form (D-030), which we do not use. Adopt their SAR lesson (D-033), not their
filter.

Keep `scale`+`crop` as the documented fallback if a future FFmpeg regresses
`zoompan`. Re-run the benchmark before switching.

### D-032 — Prescale is 3× output height. `scale=8000:-1` is superseded · Accepted

Measured, 10 s / 10 % zoom at 1080p30 — the worst case for `zoompan`'s per-frame
zoom quantization. Unique frames out of 300 (duplicates = visible stepping):

| Prescale | Unique frames | Peak RSS | Wall (300 f) |
|---|---:|---:|---:|
| 1× (none) | 188 / 300 | 744 MB | 1.22 s |
| 2× | 280 / 300 | 749 MB | — |
| **3×** | **300 / 300** | **761 MB** | **1.96 s** |
| 4× | 300 / 300 | 772 MB | — |
| 6× | 300 / 300 | 805 MB | 4.73 s |

Three conclusions, all against the prior documents:

1. **3× output height is the floor and the ceiling.** Below it, motion steps;
   above it, nothing improves.
2. **Prescale is a CPU cost, not a memory cost.** 1× → 6× moves peak RSS by
   61 MB (8 %) and wall time by 3.9× (288 %). Reconciliation §4.3's "108 MB per
   frame buffer × N workers" memory trap **did not reproduce**; `zoompan` on a
   non-looped still holds one input frame, not `d` of them.
3. `scale=8000:-1` is ~7.4× for 1080p and ~4.2× for 1080×1920 — the same fixed
   number meaning different things per aspect. Derive it: `3 * output_height`.

For reference, a plain static 300-frame encode of the same still peaked at
**1,418 MB** — nearly double every `zoompan` variant. Size the worker pool from
the encoder, not from the motion filter.

### D-033 — `setsar=1` is the last filter, unconditionally · Accepted

Reproduced: a 1999×1001 source (odd dimensions are normal in user photos)
through `scale` + `zoompan` with no trailing `setsar` produces
**SAR 30007:30000**, DAR 30007:16875 instead of 16:9. This is exactly the
`SAR 12160:12159` class of bug `Automated-Video-Generator` records as BUG W2-1.

`setsar=1` placed *before* the motion filters does not survive them. It goes
last, immediately before `format=yuv420p`.

### D-034 — Aspect fit happens **into the prescale canvas, before** `zoompan` · Accepted

```
scale=<3*OUT_W>:<3*OUT_H>:force_original_aspect_ratio=increase,
crop=<3*OUT_W>:<3*OUT_H>,
zoompan=…:s=<OUT_W>x<OUT_H>
```

Cover-fitting first means `zoompan`'s centred `x`/`y` expressions are
structurally incapable of walking off the image, so no black edge can enter.
Verified on a landscape 4000×3000 source rendered to 1080×1920: first, middle,
and last frame top-edge luma minima were 24 / 17 / 22 — never 0.

This is stronger than clamping the pan expressions after the fact, because it
removes the failure mode rather than bounding it.

> **Amended by D-240:** a picture more than 2% off the frame's shape is no longer
> cropped to it unless the run says `crop`. What reaches `zoompan` is still a
> canvas of the frame's shape with no empty pixel, so the argument above stands.

### D-035 — Motion selection is deterministically seeded · Accepted

Seed from stable project + scene identity (project id, scene index, source
content hash) so a re-render is byte-identical and the cache is stable.
Unseeded `random.choice()` — as in `ffmpeg-ai` — breaks resume and caching.

`zoom: alternate` and every pan anchor obey this.

### D-036 — x264 `-preset medium -crf 18` is the default; hardware encode is opt-in draft · Accepted

VideoToolbox and NVENC band visibly on exactly this content — slow pans across
large smooth gradients. This render is filter-bound, not encoder-bound, so the
hardware path buys less than it appears to. Probe availability at runtime,
expose it as an explicit "fast draft" mode, and always fall back to libx264.

Resolves reconciliation §4.5.

### D-037 — Colour range and matrix are pinned in the filter chain · Accepted

Measured 2026-08-26 while building M1, and **not** previously recorded anywhere.

A JPEG is full-range. That range flag survives `format=yuv420p` all the way into
libx264, which signals it in the bitstream — so `ffprobe` reports the segment's
pixel format as **`yuvj420p`, not `yuv420p`**, from the documented D-030/D-034
chain. Reproduced on `land.jpg` at 1920x1080.

That is a segment-profile mismatch of exactly the D-041 kind: two scenes whose
sources differ in range produce segments that differ in pixel format and in
rendered colour, and the concat demuxer joins them with exit 0 and no warning.
It would surface as "some scenes look washed out", months later, in a finished
render.

So the chain pins colour explicitly, in two places:

```
scale=<3*OUT_W>:<3*OUT_H>:force_original_aspect_ratio=increase:out_range=tv,
crop=<3*OUT_W>:<3*OUT_H>,
zoompan=...,
setparams=range=tv:color_primaries=bt709:color_trc=bt709:colorspace=bt709,
setsar=1,
format=yuv420p
```

`out_range=tv` on the prescale, where the full-range source first meets a
scaler; `setparams` immediately before `setsar=1`, because `-color_range` and
`-color_primaries` as **encoder** options did not survive — measured: the
matrix reached the output, the primaries and transfer did not.

Two consequences worth stating plainly:

- This adds one filter beyond the chain plan.md M1 specifies. plan.md says "in
  this order and no other", and this changes that order, which is why it is a
  decision rather than an implementation detail.
- `setparams` sets metadata only and does not touch SAR, so D-033 still holds
  literally: `setsar=1` remains the last filter before `format=yuv420p`.

`color_range`, `color_space`, `color_primaries` and `color_transfer` are all
pinned fields of the segment profile (D-040) and asserted per segment.

---

## Segments, concat, and state

### D-040 — One segment per scene; concat only after all are valid · Accepted

> **Amended by D-251:** the picture is joined with a stream copy; the sound of the
> finished film is one track, encoded once, not the segments' own packets.

Pin the canonical segment profile in **one** constant and assert it before
concat: codec / profile / level, pixel format, width, height, SAR, frame rate,
time base, audio codec, sample format, sample rate, channel count and layout,
container and stream order, timestamp policy.

Hard cuts: concat demuxer + stream copy. Crossfades: a separate, explicitly
slower mode, because `xfade` forces a composed filter graph and re-encode whose
cost grows with clip count — unsuitable as the 500-scene default.

### D-041 — FFmpeg will not warn you about a mismatched segment. We must · Accepted

Measured: concatenating a SAR 30007:30000 segment between two SAR 1:1 segments
with `-c copy` produced **exit code 0, no error, no warning**, and an output
declaring SAR 1:1 for the whole file. The middle 60 frames render with the
wrong geometry, silently.

Therefore the uniformity assertion of D-040 is a hard gate in our code, run
against `ffprobe` output for every segment, before the concat list is written.
"FFmpeg didn't complain" is not evidence of a valid join.

### D-042 — Checkpoint only after the segment passes `ffprobe` · Accepted

Order: render → `ffprobe` validate (readable, exact duration, expected streams,
dimensions, codec, pixel format, SAR) → atomic move into the final segment path
→ commit the state transaction. A crash at any point leaves either a complete
valid segment or nothing that looks valid.

Failing at scene 147 of 200 must never discard the first 146.

### D-043 — Cache keys hash content plus every output-affecting setting · Accepted

- audio: `hash(text + provider + voice + settings)` for TTS;
  `hash(file bytes + normalization profile)` for supplied files.
- segment: `hash(image bytes + resolved duration + motion params + seed +
  segment profile + prescale + encoder settings)`.

Never key on a path or URL alone — the mistake in
`Automated-Video-Generator/src/agentic/operations/asset-cache.ts`. With BYOK,
a cache miss costs the operator money, so this is a correctness requirement.

Fixing a typo in scene 47 re-bills and re-renders exactly scene 47 plus the
final concat.

### D-044 — Bounded pools everywhere; two separate queues · Accepted

Unbounded `join_all` / `Promise.all` / `asyncio.gather` over 500 scenes is a
defect. The TTS queue and the render queue are separate, with independent
caps — TTS is network- and rate-limit-bound, rendering is CPU- and RAM-bound.

Render capacity derives from measured available RAM and the segment profile,
not from core count alone. Per D-032 the encoder, not the motion filter,
dominates: budget ~1.5 GB per concurrent segment worker until measured
otherwise on the target machine.

> **Amended by D-076 (M2 slice 3).** The per-worker budget is now measured
> rather than guessed — 780 MB, not 1.5 GB — and the shipped default is derived
> from core count after all, because the speedup curve flattens long before
> memory becomes the binding constraint. RAM-derived capacity remains this
> decision's requirement and lands at M3, where n=500 is the milestone's
> subject. The rest of D-044 stands unchanged: two pools, independent caps,
> nothing unbounded.

### D-045 — Cancellation is graceful, then forced, then clean · Accepted

Stop admitting new work → ask each active FFmpeg child to quit gracefully →
force-kill after a deadline → delete or mark partial outputs → persist a
resumable state. Supervise only children owned by the current job.

Explicitly rejected: `Automated-Video-Generator`'s `wave-scheduler.ts`
Windows process enumeration that kills unrelated "RAM-hogging" processes.

---

## Execution — added at M2 slice 3

### D-075 — Normalized audio is 48 kHz stereo PCM in a content-named directory · Accepted

D-021 requires ingest normalization to "a known profile (48 kHz stereo)" and a
duration measured on the normalized copy. This fixes the rest of it.

**The artifact is `pcm_s16le` in a WAV container**, not compressed. The segment
encodes AAC anyway, so a compressed intermediate would put two lossy
generations between the operator's recording and the film. The cost is disk:
192 KB/s, so a 500-scene project averaging 30 s a scene holds about 2.9 GB of
normalized audio. That is acceptable because the cache is disposable and
rebuildable, and because the alternative degrades the product for every
operator to save space for some of them.

**The cache is a directory of content-named files, with no index**, under
`.spoonstill/cache/audio/`. `<kind>-<16 hex>.wav`, keyed per D-043 on the
source bytes plus the profile string — never on a path. The profile string is
versioned (`pcm_s16le/48000/2/v1`), so changing the profile misses the cache
rather than reusing artifacts made under the old one.

No database: `.spoonstill/state.db` is M3's deliverable, and a cache that needs
one to be readable cannot be inspected with `ls` when something goes wrong. The
directory is enough for M2's guarantee, which is that a re-run of an unchanged
project re-encodes nothing.

**A hit is measured, not trusted.** Every run probes the artifact and asserts
the normalization profile before using it, so a truncated or hand-edited entry
is regenerated instead of silently producing a scene of the wrong length. That
is D-021 applied to the cache rather than only to the ingest.

**Silence is generated, not simulated.** `AudioSource::Silent` writes a real
PCM track of an exact sample count (`atrim=end_sample=`, never `-t seconds`),
so a title card takes the same path through the renderer as a narrated scene.
D-020's test — "adding a fourth source must not touch the renderer" — is the
reason.

### D-076 — The render pool defaults to one worker per two cores, capped at four · Accepted

Requested by the author 2026-08-26: *"make it like that i can make multiple
render at the same time"*, left to this session to size. Measured before
deciding, on this machine (10 cores, 24 GB), twelve 1080p scenes:

| `--jobs` | wall clock | speedup | memory |
|---|---|---|---|
| 1 | 13.23 s | 1.00x | ~780 MB |
| 2 | 8.56 s | 1.55x | ~1.6 GB |
| 3 | 7.24 s | 1.83x | ~2.3 GB |
| 4 | 7.17 s | 1.85x | ~3.1 GB |
| 8 | 6.90 s | 1.92x | ~6.2 GB |

Reproduction and caveats: `ffmpeg-findings.md` §10.

**The curve flattens at three, and memory does not.** x264 at `medium` already
threads internally — at `--jobs 1` the encoder was using 2.7 cores on its own —
so additional workers mostly compete with the threads of the ones already
running. Going from four to eight buys 4% of wall clock for about 3 GB of
resident memory, on a machine the operator is also using.

So: **`available_parallelism() / 2`, clamped to `[1, 4]`**, and `--jobs` is not
capped in either direction — an operator who knows their machine can ask for
sixteen, and it is then a decision about memory rather than about cores.

**Two pools, per D-044.** The audio pool defaults to twice the render pool
because ingest is short and I/O-bound. At slice 4 that number stops being about
this machine at all and becomes the TTS provider's concurrency limit (D-023),
which is the reason the two were never one number.

Not decided here: RAM-derived capacity. It stays D-044's requirement and lands
at M3 with n=500 behind it. What M2 ships is a measured default and a flag.

### D-077 — Concurrency changes the timing and nothing else; one render per project · Accepted

Two guarantees that a parallel renderer has to make explicitly, because both
are easy to lose and neither fails loudly.

**A render is deterministic under any `--jobs`.** Measured: `--jobs 1` and
`--jobs 4` produce byte-identical films, and so does a third run that reuses
every cached artifact. It holds by construction, not by luck:

- every scene's move is seeded from stable identity **before** the pool starts
  (D-035), so no worker's choice depends on which worker it is;
- each worker writes to its own content-addressed segment path, so two workers
  can never target one file;
- results are collected **by input index**, so the concat list is in scene
  order however the workers finished.

This is an exit gate, not a comment. If a future change makes a worker's output
depend on scheduling, the gate fails.

**One render per project at a time**, enforced by `.spoonstill/render.lock`.
Every individual write is already safe — temporary file, then rename — but the
*film* is not: two runs with different settings would interleave segments from
both into one output. The lock names the process holding it, and `--force`
exists because a machine that lost power leaves one behind and an operator
should not have to know where it lives.

Deliberately **not** locked: two renders of *different* projects at the same
time. Nothing is shared between them — separate caches, separate segment
directories, separate outputs — so the only cost is memory, and that is what
`--jobs` is for.

### D-078 — The film is asserted on its video stream, not its container duration · Accepted

> **Amended by D-251:** still true of the picture. The sound is now asserted as
> well: the film must hold exactly the packets its track was written with.

plan.md §M2's gate is "the film's duration equals the sum of the resolved scene
durations, within one frame". Measured while building it, that gate as stated
is against the wrong number.

An MP4's container duration is its longest track's, and an AAC track carries
priming samples the video does not. A six-scene film measured 18.054667 s in
the container and **18.033333 s in the video stream** — the video figure being
exactly `541 / 30`, frame-perfect, and the difference being exactly 1024
samples, one AAC frame (`ffmpeg-findings.md` §10c).

So the assertion after the join is, in order:

1. the segment profile, because a stream copy can still write a header that
   disagrees with its input (D-041);
2. the video stream's **declared** frame count against the sum of the segments'
   asserted counts — for MP4 this comes from the sample table the copy just
   wrote, and it is off by a whole segment the moment one is dropped;
3. the video stream's duration, within one frame;
4. the container's duration, within one frame **plus one AAC frame**.

Frames are not re-counted by decoding here, unlike a segment (D-030). Decoding
a 500-scene film to re-derive a number every segment already asserted
individually would cost minutes per run, and the failure it would catch —
a segment that is internally wrong — is caught at the segment.

The offset was constant across two, four and six segments rather than
accumulating per join. That is measured at small n only; if it ever
accumulates, check 4 fails first and loudly, which is the right place for that
surprise to appear.

---

## Brand — added at M2

### D-079 — The mark is three stacked stills, generated from one description · Accepted

The author chose this mark on 2026-08-26 and called it final. It is three
still frames stacked on a diagonal, the front one carrying the image — the
product's own sentence, drawn: many stills become one film.

**There is no wordmark.** The mark stands alone; `spoonstill` is set as ordinary
text beside it when a lockup is needed. Nothing in the identity is a typeface.

**The delivered file is not the asset.** What arrived was a 2048×2048 JPEG:
lossy, no alpha, ringing on every edge, and the black baked in. It is the
*reference*. The asset is vector, rebuilt from measurements taken off that
reference — a 51-unit stroke, a 721×819 still, stills at (0,0), (151,154) and
(303,307), a tight box of exactly 1024×1126, and an inner image inset two
stroke widths from the top and right and flush to the left and bottom. The
delivered steps are (151,154) then (152,153); that one-pixel irregularity is
kept rather than regularised, because forcing a uniform step would move the
artwork off the thing the author approved.

**One ink, three opacities — not three greys.** The ink is `#EFE9E0`. The front
still is 100%, the middle 86%, the back 72%. Each still is an opaque black
plate *under* a translucent stroke, and the plate covers only that still's
cavity, never its own stroke. That is what makes the two rear strokes brighten
to `#E5E1D8` where they cross, and it is the whole reason the stack reads as
depth. Anyone redrawing this with three flat greys will lose the crossing and
not know why it looks dead.

**The mark is defined on black and is not background-agnostic.** Those black
plates are load-bearing, so on any surface that is not near-black they show as
black rectangles. Every square use therefore carries its own black tile. This
is a constraint of the design the author picked, recorded here so nobody
"fixes" it by deleting the plates.

**Generated, not maintained by hand.** `scripts/gen-brand.py` holds the
geometry once and emits every SVG and every raster — `make brand`. Stdlib only,
no Pillow, no ImageMagick, no librsvg: the artwork is axis-aligned rectangles,
so coverage is computed analytically and the 16 px icon is exactly antialiased
rather than downsampled. Outputs are committed, so no build needs Python.
`.icns` needs macOS `iconutil` and is skipped elsewhere rather than failing.

Verified against the reference before anything was wired up: of the ~3.0M
colour channels further than 3 px from any edge, **exactly one** differs by
more than 6/255. All remaining error sits on edges and is the JPEG's ringing,
not ours.

The window palette follows the same construction (`apps/desktop/ui/styles.css`):
the ground is `#000000`, `--paper` is the ink at 100%, and `--grey` / `--dim`
continue the ink's own series at 68% and 46% instead of being separately
invented colours. The stylesheet previously named `#f2ede8 / #a29b94 / #6e6862`
as "the frames" — eyeballed, and describing a three-grey mark that does not
exist.

**Not done, deliberately:** the icon is a full-bleed black square. macOS Big Sur
icons want a rounded mask with padding and Windows wants full bleed, and
`bundle.active` is `false`, so the platform-specific masking is deferred to
whenever bundling is switched on. Revisit this entry then.

---

## Input and UX

### D-050 — Mis-pairing is structurally impossible, not operator-verified · Accepted

**Convention mode** — filename stem is the join key:

```
001.png  001.txt   -> image + text  -> TTS
002.png  002.mp3   -> image + supplied audio
003.png            -> image only    -> silent, default duration
```

**Manifest mode** — one CSV, one row per scene:
`image, text, audio_file, voice, duration, zoom_direction, zoom_anchor`.
The manifest wins where both exist.

Bulk import of supplied audio must be exactly as frictionless as text. Mixed
projects are the normal case: scene 3 ElevenLabs, scene 4 a client's recording,
scene 5 a silent title card.

### D-051 — The UI is a review grid, and it stays one · Accepted

Read-only by default: resolved scenes, thumbnails, durations, audio-source
badges, loud warnings for unresolved rows. The operator eyeballs it and hits
Render; the default path edits zero rows. Per-scene overrides exist but every
one of them is a step toward the timeline this project exists to avoid — D-001
is the test.

### D-052 — Hostile input is the normal case · Accepted

Design against, and keep a fixture for each: spaces, Unicode, and emoji in
paths; very long paths; case-insensitive-but-case-preserving volumes; Windows
vs macOS path semantics; truncated images; CMYK JPEGs; EXIF-rotated images;
zero-byte audio; odd frame rates; VBR audio whose header duration lies;
odd-dimension images (D-033).

Surface FFmpeg's actual stderr, mapped to a human cause, against the specific
scene ID. Never build a command line by string concatenation.

### D-053 — Single-scene low-res preview, same recipe · Accepted

The preview uses the same filter graph at reduced scale and cannot mutate final
render state. Never make the operator render 500 scenes to check one.

### D-054 — Project paths are contained, and out-of-bounds answers one thing · Accepted

Decided 2026-08-26, at the start of M2, implemented in
`spoonstill_core::path_safety`.

Every path in a manifest is untrusted (D-052). One function decides what any of
them means:

1. **Containment is judged on canonical paths, component-wise.** Canonicalize
   first — that is what folds symlinks, `..`, duplicate separators and the
   case a volume actually stores into one comparable form — then test
   containment with `Path::starts_with`, which compares components. A string
   prefix test passes `/work/proj-evil` for root `/work/proj`, and there is a
   test named for that.
2. **The project root is the boundary.** A relative cell joins onto the
   canonical root; an absolute cell is held to the same rule. There is no
   trusted-caller escape hatch.
3. **Out of bounds is one answer whether or not the file exists.** A path
   inside the project that is missing says so precisely; anything outside says
   only "outside", for both a file that is there and one that is not. The
   difference between two error messages is otherwise a working existence
   oracle for the whole host filesystem, queried one manifest row at a time.
4. **A missing path is resolved from the deepest ancestor that exists**, then
   finished lexically. Not for ergonomics: finishing lexically from the top
   lets `project/link-to-etc/nope` answer "missing inside the project" while
   its neighbour `project/link-to-etc/passwd` answers "outside" — which is
   rule 3's oracle rebuilt out of the missing-file case. Every component past
   the anchor is known not to exist, so no symlink can be hiding in it.

Prior art, per plan.md §M2: `plan/MoneyPrinterTurbo/app/utils/file_security.py`
`resolve_path_within_directory()` and `app/services/task.py:359`. **Adopt**
realpath-then-contain and the generic out-of-bounds error, which their comment
states outright. **Modify** `commonpath` to `starts_with`, and their
existence-tolerant `realpath` to the ancestor walk above, since Rust's
`canonicalize` requires the path to exist. **Reject** `allow_server_file_input`,
the flag that lets a trusted caller resolve outside the boundary: there is no
second trust level here to spend it on. If a shared media library outside the
project is ever needed, that is a new decision with an explicit list of roots,
not a boolean.

Canonicalization itself is the one fact the domain cannot derive, so it enters
through the `RealPath` trait (D-010). Everything else is pure, which is why the
tests run identically on macOS and Windows with no fixtures (D-071).

### D-055 — Validation reports everything, and guesses nothing · Accepted

Decided 2026-08-26, implemented in `spoonstill_core::project`.

plan.md §M2 asks for every problem at once. Three rules make that real, and
each of them is a place where the obvious shortcut is wrong at n=500 (D-002):

- **Nothing short-circuits.** `validate_drafts` returns the scenes that passed
  *and* every problem found, in input order. An operator with a 500-row
  manifest cannot fix one typo per run.
- **Present-but-wrong is not the same as absent.** A blank `text` cell is its
  own error, not a silent silent-scene. An unparseable `zoom_direction` is an
  error, not a fall back to the seeded default (D-035) — quietly substituting
  for a cell the operator did fill in is how 500 scenes come out wrong in a way
  nobody notices until delivery.
- **Two sources are never resolved by precedence.** D-020 already says two is
  an error; the message names every cell that was filled in rather than
  picking a winner.

A declared `duration` above `MAX_SCENE_SECONDS` (3600 s) is refused as absurd,
which is D-021's "reject absurd values" made concrete. It is a sanity bound,
not a product limit: a cell reading `36000` is a typo for `3.6` far more often
than it is an hour-long title card.

Scene IDs are validated rather than being plain strings, because an ID names
the segment file on disk: blank, `.`/`..`, path separators and control
characters are refused. Spaces, Unicode and emoji are **not** — D-052 says
those are the normal case, and every command is an argument vector (D-011).

### D-056 — What a project folder is, and which file wins · Accepted

Decided 2026-08-26, during M2 slice 2, implemented in
`spoonstill_app::import`.

D-050 fixes the two input modes and says "the manifest wins where both exist".
That sentence admits two readings at n=500, and they render different films, so
it is settled here rather than in code:

- **`project.yaml` holds settings, never scenes.** Rows come from the CSV
  manifest or from the folder — never from three places. 500 rows in YAML is
  not a file anyone hand-edits, and a third source of rows is a third set of
  precedence rules.
- **Everything is optional, including `project.yaml` itself.** A folder of
  images is a valid project. This is what makes D-050's convention mode real
  rather than a documented courtesy.
- **A manifest, when present, is the complete list of scenes.** Not a set of
  per-stem overrides merged onto a folder scan. The rejected reading — merge,
  manifest wins per stem — turns a 3-row manifest in a 500-image folder into a
  500-scene render, which is never what the operator meant by writing three
  rows. Images the manifest does not mention produce a **warning** (D-055's
  severity split), because only the operator knows whether an unlisted image is
  a source asset or a row they forgot.
- **A manifest named explicitly in `project.yaml` must exist.** Falling back to
  convention mode after the operator named a file would render a different film
  from the one they described, silently. The *default* manifest name being
  absent is not an error: that is simply convention mode.
- **Scene order is manifest order, or natural-sorted stems.** Order is the
  film's order, the `scene_index` that seeds motion (D-035) and part of the
  cache key (D-043) — so an unstable order re-rolls every move and misses every
  cache entry. Natural, so `scene2` precedes `scene10`; numbers before text, so
  `001.jpg` precedes `intro.jpg`.
- **The scene ID is the image's file stem in both modes**, so a project can move
  between modes without every scene changing identity.
- **An unpaired image holds for `defaults.duration`, four seconds by default.**
  D-050 says "default duration" without fixing a number; this is the number.

Strictness, following D-055: unknown keys in `project.yaml` and unknown columns
in the CSV are **errors**, not ignored. `apsect: 9:16` would otherwise render
500 scenes at 16:9 with nothing on screen to say why, and `zoom_ancor` would
give every scene the seeded anchor instead of the specified one.

Dependencies, per the licence gate in plan.md: `serde_yaml_ng` 0.10 (MIT) —
`serde_yaml` itself is deprecated and archived, and this is the maintained fork
with the same API; `csv` 1 (Unlicense/MIT). Both sit in `spoonstill-app`, never
in `spoonstill-core`, which still depends on nothing (D-010): the domain model
does not know what a file format is.

Two things abort a load rather than joining the problem list — a `project.yaml`
that will not parse, and a manifest that will not parse — because after either
there is nothing left to validate against. Everything else, from every stage,
lands in one list, ordered project-first and then scene by scene in render
order, so an operator fixes a project row by row rather than stage by stage.

### D-057 — The transition is a setting, and it overlaps silence only · Accepted

Requested by the author 2026-08-26: *"there should be an option to change the
transition effect — the hard cut might not be good, or distracting for the
eye"*, left to this session to decide the shape. D-040 already allowed a
crossfade mode; this decides how an operator reaches it and what it costs.

**One project-level setting, plus a per-scene override.** `transition` and
`transition_duration` in `project.yaml`, and the same two as optional manifest
columns — exactly how `zoom_direction` and `zoom_anchor` already work (D-050),
so there is one pattern to learn rather than two. The per-scene form describes
the join *into* that scene.

**A small closed set**, not a menu: `cut`, `fade` (through black), `dissolve`
(a straight crossfade). `xfade` offers dozens; shipping dozens is the editor
D-001 exists to refuse, and a wipe-hexagonal is a worse default than a good
dissolve. The set can grow when someone names a film that needed one.

**The default stays `cut` until the cost is measured.** Not taste — arithmetic.
A cut is the concat demuxer plus a stream copy; anything else forces a composed
filter graph and a **re-encode of both sides of every join**, and
`ffmpeg-findings.md` §8 lists that curve as asserted and unmeasured. At n=500
(D-002) an unmeasured multiplier is not a default. M3 measures it; if a
0.4 s dissolve costs little, the default is revisited then, with numbers. The
author's point stands either way: a cut is not always the right look, and the
setting is what makes that the operator's call rather than ours.

**The transition overlaps silence, never narration.** This is the part that has
to be decided before any of it is built, because it is the one that quietly
produces a broken film:

- A transition of length `d` between scenes overlaps their video by `d`. If the
  audio overlapped too, two narrations would talk over each other at every
  join — 500 times.
- So the overlap is taken from the **tail pad** of the outgoing scene and the
  **head pad** of the incoming one (D-022's padding, which is silence by
  construction).
- Where the pads are shorter than `d`, they are **extended** rather than the
  narration being cut into. D-022 already says narration is padded up and never
  trimmed; this is the same rule at the join. The scene holds a little longer,
  the film stays frame-exact, and nobody's last syllable is crossfaded away.

Consequence for the duration maths: a scene's frame count is still derived from
its own measured narration (D-021), and the film's total is the sum of the
scenes minus `d` per join — computed, asserted, and not left to `xfade` to
imply. The transition never changes what a scene *says*, only how long it is
held.

Not decided here: whether `dissolve` re-encodes the whole timeline or only the
segments either side of each join. That is an M3 implementation question with a
measurement attached, and it does not change anything an operator sees.

---

## Distribution — added after M2

### D-087 — Preview builds ship from a tag; FFmpeg stays the operator's · Accepted

Decided 2026-08-26, implemented in `.github/workflows/release.yml`,
`scripts/install.sh`, `scripts/install.ps1` and `README.md`.

M2 renders real films. M5 — signing, notarization, a bundled LGPL FFmpeg,
auto-update — is two milestones away. In between, the only person who can run
this tool is someone with a Rust toolchain and this repository, which makes
every milestone until M5 unverifiable by an actual operator. That is the
bottleneck this decision removes, and it removes it without taking one item off
M5's list.

- **A tag publishes a release.** `git tag v0.1.0 && git push origin v0.1.0`
  builds the CLI for `aarch64-apple-darwin`, `x86_64-apple-darwin` and
  `x86_64-pc-windows-msvc`, and the window for the same three, and attaches
  them to one GitHub release. Every leg is a **native** build on its own
  runner, not a cross-compilation: a target whose test suite cannot run there
  is a target we have not tested.
- **Every asset carries a SHA-256 sidecar, and the installers verify before
  they install.** An installer piped from `curl` into `bash` that does not
  check what it just downloaded is a supply chain with no gate in it. A
  mismatch installs nothing and says so.
- **The release is drafted first and published last.** Assets appear one leg at
  a time; a half-uploaded set is never a thing an operator can download.
- **FFmpeg is not in the release, and the app never fetches it.** The installer
  asks Homebrew or winget for it, once, before anything renders. This keeps
  both existing rules intact rather than bending either: D-012 forbids *the
  renderer* downloading a binary at runtime, and it still never does; D-062
  forbids redistributing the GPL build, and we redistribute nothing. What the
  operator installs is the platform's own package, from the platform's own
  package manager, on their own instruction.
- **Unsigned is stated, not hidden.** These builds trip Gatekeeper and
  SmartScreen because they are genuinely unidentified, and the README says
  exactly that, gives the two-click path through each dialog, and offers
  building from source as the alternative for anyone who would rather not.
  Signing certificates cost money and lead time and belong to M5.

Rejected, with reasons:

- **Bundling the Homebrew FFmpeg.** It is built `--enable-gpl
  --enable-version3`. D-062 already settled this; convenience does not reopen
  it.
- **Downloading FFmpeg from the app on first run.** This is precisely
  `ffmpeg-sidecar`'s behaviour, rejected in D-012 for a reason that has not
  changed: a renderer that quietly fetches a build produces output that cannot
  be reproduced. An installer the operator ran on purpose, before any project
  exists, is a different act from a render that fetches its own encoder.
- **Waiting for M5.** It costs two milestones of not knowing whether the thing
  works on a machine that is not this one.

**What this is not:** M5. No notarization, no code signing, no auto-update, no
third-party licence manifest, no pinned checksum-verified bundled FFmpeg. Every
one of those is still in `plan.md` §M5 and none of them is discharged here.

> **Amended 2026-11-30 by D-218:** the window updates itself from 0.1.30, with
> updates signed by this project's own key. That is the one item on the list
> above that has been discharged; the other four stand.
`README.md` is the front door this creates, and it is the one document written
for someone who has never read `decisions.md`.

---

## The window, continued

### D-088 — The title strip drags the window, and that costs one permission · Accepted

Decided 2026-08-26, implemented in `apps/desktop/ui/index.html`,
`apps/desktop/ui/styles.css` and `apps/desktop/capabilities/default.json`.

The window could not be moved. `titleBarStyle: "Overlay"` puts the web content
under the system title bar, so the strip the operator reaches for is the
webview, and the webview said nothing about dragging. The CSS claimed it did —
`-webkit-app-region: drag` on `.titlebar`, `no-drag` on its controls, and a
comment stating "dragging the window works anywhere on this strip". That is
Electron's property. WKWebView **ignores it silently**, which is the whole
reason it survived M4: there is no warning, no console message and no visual
difference between a bar that drags and a bar that is inert.

- **`data-tauri-drag-region="deep"` on the strip.** Tauri's own attribute,
  handled by a script it injects. `deep` means every descendant drags; the
  script blocks `A`, `BUTTON`, `INPUT`, `SELECT`, `TEXTAREA`, `LABEL`,
  `SUMMARY`, anything `contenteditable`, anything with a real `tabindex`, and
  anything carrying an interactive `role`. So the mark and the theme toggle
  keep working, and a control added to that bar later needs no rule written for
  it. The alternative — a `mousedown` handler calling `startDragging()`
  ourselves — is the same behaviour with our own list of what counts as
  clickable, and it loses double-click-to-zoom, which the same script gives us
  free.
- **`core:window:allow-start-dragging` is added to the capability.** It is
  **not** in `core:default` — the default window set is read-only accessors
  plus `internal-toggle-maximize` — so the attribute alone would have invoked a
  command the ACL denies, and the bar would have stayed inert with a message
  only in the console. The permission moves this window. It cannot resize,
  close, position or address any other window, and `windows: ["main"]` still
  scopes it to the one that exists.
- **The dead CSS is deleted, not left as documentation.** Two rules that do
  nothing plus a comment asserting they do is worse than nothing: it is what
  made this take four screens of source to find. The comment that replaces it
  says where the behaviour actually lives.

Not changed here: `resizable` was already `true` and the window resizes from
its edges; nothing in this decision touches size, and the 900×600 minimum
stands.

**The general form, worth more than the fix:** a platform that ignores an
unknown CSS property, and an ACL that denies a command quietly, will together
let a control surface *look* implemented indefinitely. Anything in the window
that cannot be asserted by a test has to be clicked before it is called done.

---

### D-089 — A path is never trimmed, and a disabled button says why · Accepted

Decided 2026-08-26, from a real project that could not be rendered:
`~/Downloads/RANDOM vidoe ` — five valid scenes, zero problems, five lines of
narration ready to speak, and a Render button greyed out with no explanation
anywhere on screen.

The folder's name ends in a space. Finder makes such a folder without comment
and macOS keeps it. `resolve_output` did `PathBuf::from(dir.trim())`, which
named a folder that does not exist, so `is_dir()` was false, so the command
returned an error, so Render was disabled.

Two rules come out of it, and the second matters more than the first:

- **A path is never trimmed.** Whitespace at either end of a path is part of
  the name, not formatting around it. The only `.trim()` in the workspace that
  had ever touched a path was this one — every other one trims a scene ID, a
  voice, a probe value or a line of text, all of which are typed or parsed
  content. A *file name* the operator types into a box is still trimmed, and
  that is the deliberate exception: a trailing space there is a slip, and the
  box is the only place a person types one. The folder comes from the picker or
  from the project root and is used verbatim.
- **A disabled control explains itself where it is.** The reason existed — the
  Output screen would have shown `... is not a folder`. But nothing on Scenes
  said so, and Render is on Scenes. One function now decides whether a render
  can start and the same function writes the reason next to the button, so the
  three copies of `has_errors || outError` cannot drift and cannot go quiet.
  A control that refuses without saying why is indistinguishable from a broken
  program, which is what this one looked like.

A third, smaller one: **a path in an error message is quoted**, so
`"…/RANDOM vidoe " is not a folder` shows the operator the space. Unquoted, it
reads like a sentence that should have worked.

The regression test creates folders named `RANDOM vidoe `, ` leading` and
`  both  ` and resolves a film into each. It was run against the old code
first and fails there — a test for a hazard that has never failed is a test of
nothing (`ffmpeg-findings.md` §8b).

---

### D-090 — A hostile name is only hostile where it is legal · Accepted

Decided 2026-08-26, after the Windows CI job — running on a push for the first
time — refused two of D-052's hostile fixture names outright.

`semi;colon &and& pipe|` and `trailing space ` are ordinary names on macOS.
On Windows `|` is a reserved character and a directory whose name ends in a
space is `InvalidFilename`, error 123: `create_dir_all` fails before any
spoonstill code is reached. A test cannot assert that we survive a name the
operating system will not create.

So the hostile set is split by what each platform can actually make. The
shapes those two names stand for — a shell metacharacter, and awkward
surrounding whitespace — are represented on every platform by
`semi;colon &and& ampersand` and ` leading space`, which are legal everywhere
(Win32 reserves a *trailing* space and period, not a leading one). The two
POSIX-only names still run on POSIX, so **the macOS coverage is unchanged**;
Windows gains the coverage it can hold rather than a test it cannot pass.

This is the mirror of D-089. There, a trailing space in a folder name was a
legitimate thing macOS allowed and our code wrongly trimmed away. Here, the
same trailing space is a thing Windows genuinely forbids. Both follow from one
fact worth stating plainly: **the set of legal names is the platform's to
decide, not ours** — we may neither trim it down nor assume it is the same
everywhere. D-071 said the code targets both platforms; this is the first
concrete place where "both" means "differently".

---

### D-091 — Progress is shown in the film's order, and a selection says the word · Accepted

Decided 2026-08-26, from two screens the author could not read.

**The live panel.** `still render` renders several scenes at once (D-076) and
logged each one as it finished, newest first. On an eleven-scene project that
produced `011, 010, 009, 008, 007, 006, 003, 005, 002, 004, 001` — which reads
as a film assembled in the wrong order. It is not: `pool::run` writes each
result into `results[index]`, so what comes back is input order whatever order
the workers finished in, and `results_come_back_in_input_order` pins that with
a reverse-sleep so completion order is the *opposite* of input order. The film
was right and the screen was wrong.

So the panel is now the film's own order: every scene present from the moment
the render starts, each row updating in place from `waiting` to
`narration ready` to `rendered`. A pool that finishes 003 before 002 can no
longer read as a film that plays them that way, and the panel gained something
the log never had — you can see at a glance which scenes have *not* been done.
The subtitle says it in words too, because a correct picture that needs
explaining is only half a fix.

**The voice list.** A row was highlighted when its ID matched the *effective*
voice — which is the operator's override if they made one, and `project.yaml`'s
voice if they did not. Those are different facts and they looked identical, so
a voice appeared selected before anything had been selected, and clicking a row
changed nothing an operator could see. Each row now says which it is in a word,
`✓ Selected` or `Project default`, the header carries the same distinction as a
tag, clicking sets the status line to
`Andrew Multilingual will read every written line.`, and the current row is
scrolled into view rather than hunted for. The subtitle says that clicking
chooses, which nothing on the screen had ever said.

The rule behind both: **a screen that shows a true thing in a misleading order,
or marks a state without naming it, is a defect of the same kind as a wrong
number.** D-089 is the same rule applied to a disabled button.

---

### D-092 — Settings is where you act, not where you are told what to do · Accepted

Decided 2026-08-26, from an operator reading the Settings screen and finding
nothing on it that did anything.

- **A provider installs itself.** Printing `pip install edge-tts` and leaving
  the operator to find a terminal is the program declining the thing it has
  just asked for. `Provider::install()` is part of the trait; Edge tries
  `pipx`, then `brew`, then a `--user` pip, in that order, because the plain
  `pip install` we used to print is the one that fails on a modern Homebrew
  Python with `error: externally-managed-environment`. **Success is not "the
  installer exited zero"** — it is `availability()` returning Ready
  afterwards, checked before anything is reported, because a `--user` install
  can land somewhere that is not on `PATH`.

  This is not D-012's forbidden runtime download. That rule is about the
  *renderer* quietly fetching an encoder mid-run and producing output nobody
  can reproduce. This runs when a button that says install is pressed, before
  any project is rendered, and it fetches through the platform's own package
  manager rather than pulling a binary from us — the same reasoning D-087
  applies to FFmpeg.

- **The machine gets a fallback voice, and it is a fallback.** Precedence, and
  it is worth writing down because there are now three answers: this run's
  Voice-screen override, then the project's own `tts.voice`, then the
  machine's fallback, then the provider's own. Nothing at any level writes to
  `project.yaml` (D-013).

- **A project is a card.** As rows the only thing between one project and the
  next was a hairline, and a long path made the whole screen one grey block.
  The path now wraps rather than trailing off, because on a card there is room
  and the folder is how an operator tells two projects of the same name apart.

- **Prose that restates the screen is deleted.** A control that needs a
  paragraph is a control that is wrong; a control that has one anyway is a
  screen nobody reads. Gone from Settings, Output and the Voice card: what
  `project.yaml` is, what Edge TTS is, what an MP4 is, that the destination is
  for the next render — all of it either visible in the control beside it or
  written in `decisions.md` where it belongs. What is left is a state line, a
  control, and at most one short line where a control genuinely needs one.

- **The Runs tab is gone.** It showed one project's log inside that project,
  which is the question an operator does not have — they have "something went
  wrong", and the folder is often the thing they are trying to establish.
  D-093's CSV answers that from Settings, and the per-project JSON Lines is
  still on disk and still in the diagnostics bundle, so nothing was lost except
  a screen that could only answer a question you had already answered. The two
  window commands that fed it went with it.

Also recorded here because it was found in the same pass: **the release builds
one universal `.dmg`** rather than one per architecture, and the Intel CLI
cross-compiles from the arm64 runner. GitHub no longer serves `macos-13` — two
release runs sat queued fifteen minutes and never started. D-087 said native
builds only, on the grounds that a target whose tests cannot run there is a
target we have not tested; that reasoning still holds, so the cross-compiled
leg **says so** rather than pretending otherwise: it is checked with `file` for
the architecture it claims, and it is not smoke-tested, because the arm64
runner has no Rosetta to run it with.

---

### D-093 — One CSV of everything, beside the operator's other machine state · Accepted

Decided 2026-08-26, asked for directly: *"all the logs of all the folders
should be inside the CSV file which I can see from the location from the
settings"*.

D-016 puts every event in the project it belongs to, and that stays true — the
diagnostics bundle needs it, and a project that moves takes its own history
with it. What that arrangement cannot answer is **"what went wrong just now"**,
because the answer is spread across every folder the operator has ever used and
the folder is frequently the very thing they are trying to work out.

So every event is *also* appended to one CSV in the machine's config directory,
beside the recent-projects list and for the same reason (D-086): which projects
this person has used is not a fact about any one of them.

- **Every event, not one row per render.** A render summary would have answered
  "what have I made" and not "why did that one sound wrong". Each row carries
  the FFmpeg command line, the filter string, the probe result — the same
  detail the JSON Lines log holds, in a file a spreadsheet sorts.
- **It is a convenience over authority that lives elsewhere**, so every failure
  in that module is silent: a render must never fail because a spreadsheet
  could not be written. `Tee` composes the two sinks rather than folding the
  CSV into `FileLog`, so the per-project log still works on a machine that has
  no config directory. **(Superseded by D-148: `Tee` is replaced by `Journal`,
  which owns the two `Option`s instead of composing two sinks that both exist.
  The reasoning above is unchanged; the shape is what stopped every surface but
  one from using it.)**
- **Every field is quoted, always.** A project folder is the operator's to name
  and routinely holds a comma; captured FFmpeg stderr holds commas, quotes and
  newlines together. An unquoted field is a row that silently gains a column
  (D-052 — hostile input is the normal case).
- **The column order is a contract** with a spreadsheet the operator may
  already have open and filtered. New columns go at the end; a test pins it.
- **It rolls at 16 MB**, keeping one previous file, so a diagnostic convenience
  cannot fill a disk.

Reachable from Settings — path, Open, and Show in Finder, all resolved in Rust
so the webview names neither a directory nor a file — and from
`still diagnostics where`, because the CLI can do everything the window can
(D-010).

### D-094 — The one network call is classified, retried, and asked about first · Accepted

Decided 2026-08-26 while hardening the Edge provider. Everything else this
program does is local, deterministic and repeatable. Speaking a line is not: it
crosses a network to a reverse-engineered endpoint (D-023), it is the step most
likely to fail while nobody is watching, and at n=500 it is the step that will
fail *sometimes*. Three rules follow, and they are all in
`spoonstill_tts::edge`.

**1. A failure is classified before it is reported.** `edge-tts` puts a Python
exception on the last line of stderr and exits non-zero — every time, for every
failure mode, verified against 7.2.8 on this machine. That line is matched on
the exception's *class name*, never on its prose, because the sentence after
the colon is written for a human and changes:

| stderr says | verdict | what the operator reads |
|---|---|---|
| `NoAudioReceived` | permanent | the row, and that a line of pure punctuation does this |
| `ValueError: Invalid voice` | permanent | the voice, and `still voices` |
| `aiohttp.*`, `WebSocketError`, `429`, a timeout | transient | nothing — it is tried again |
| anything unrecognised | **permanent** | the last line, verbatim |

Unrecognised defaults to permanent on purpose. An unknown failure is far more
often a wrong argument than a flaky socket, and retrying every unknown failure
three times with backoff turns one bad project into a batch that takes half an
hour to say so.

**2. A transient failure is retried three times with a growing pause**
(0.5 s, then 1.5 s), and a permanent one is attempted exactly once. Three
rather than five: a dropped websocket and a rate limit clear in seconds or not
at all. The backoff is **not jittered** — deterministic keeps the slowest
failing render reproducible, and the pool here is four workers, not four
hundred. The loop is a free function over a closure with the sleep injected, so
it is tested without a network and without waiting; that matters because retry
logic that can only be exercised by unplugging a cable is retry logic nobody
tests.

**3. The service is asked whether it works before the pool starts** — D-002's
oldest rule, which the render path was not actually following. `edge-tts`
missing was discovered by the first scene needing speech, so a project whose
spoken scenes come late paid for the whole run first. `check_voice_service` in
`spoonstill_app::film` now asks once, names the provider, the fix and how many
scenes were about to fail, and refuses before anything is rendered. It asks
**only about work that is actually left**: a line already in the speech cache
needs no service, so a finished project still re-renders on a machine that has
since lost the tool. `crate::audio::speech_key` is shared with `resolve` rather
than reimplemented, because a pre-flight check with its own copy of a cache key
is a second cache with its own bugs.

Three smaller things settled at the same time, each with a test:

- **The ceiling on one line is derived from the line.** Measured here: a short
  line takes 0.6 s and 5 980 characters took 37.6 s — about 6.3 ms/char. The
  old fixed 90 s therefore refused a long paragraph on a slow link while
  calling it "the network is gone". It is now 60 s plus 30 ms/char, capped at
  15 minutes.
- **A voice id is not always `xx-YY-Name`.** Six of the catalogue's 322 are not:
  `iu-Cans-CA-SiqiniqNeural` carries a script subtag that belongs to the locale,
  and `zh-CN-liaoning-XiaobeiNeural` carries a dialect that is not a BCP-47
  subtag at all. Taking the first two segments produced `iu-Cans` — a tag
  D-086's `Intl.DisplayNames` cannot name, listing those voices under no
  language. The segments are now read positionally: language, optional
  four-letter script, optional region, and anything else ends the tag.
- **An empty voice list is an error, not an empty list.** If `--list-voices`
  prints something this build cannot parse, the window would otherwise draw
  three hundred voices as none, with nothing wrong on screen and nothing in the
  log. It now says so and quotes the line it could not read. The real 322-row
  table is checked in at
  `crates/spoonstill-tts/fixtures/edge-list-voices-7.2.8.txt` and every row of
  it is parsed by a test.

**Two test suites, and the split is deliberate.** `tests/edge_retry.rs` fakes
`edge-tts` with a shell script that fails on cue, so the real spawn → classify
→ retry path runs offline, in half a second, inside `make test` (Unix only — a
`.sh` is not a program on Windows, and faking one there would be testing the
fake). `tests/edge_live.rs` provokes each failure against the real tool and the
real service, and is `#[ignore]`d behind `make tts-live`, because `make test`
must give the same answer on a plane as in CI. The live suite exists for one
reason: the classifier is built on recorded stderr, and recorded stderr goes
stale the moment `edge-tts` is upgraded. When it fails, the fixtures are what
is out of date.

One fact worth keeping, measured while doing this: **speaking the same line
twice does not produce the same bytes** — two runs gave files of identical
length differing in 5 916 bytes. Nothing downstream depends on it, since
duration is measured and not assumed (D-021), but it is why D-084's raw speech
cache is load-bearing rather than an optimization.

### D-095 — Long form is split into requests, and a line too long for a scene is refused · Accepted

Decided 2026-08-26, after measuring what this provider actually does with
long-form narration. Three numbers, all from this machine against
`edge-tts 7.2.8`:

| text | one request takes | audio produced |
|---|---|---|
| 5 980 chars | 37.6 s | ~5.8 min |
| 20 000 chars | 128.3 s | 19.2 min |
| 62 000 chars | **245 s** | 59.6 min — a full scene |

**One request works and is still the wrong shape.** A 62 000-character
narration is a four-minute all-or-nothing bet against a reverse-engineered
endpoint: a dropped socket at 3:59 throws away all of it, and the retry of
D-094 then throws away four more minutes. So a line is **split at 9 000
characters** — roughly 520 s of speech and about a minute of generation, a unit
of work worth retrying on its own.

Nine thousand is not ours. The author's own `setuptts` speaks to this same
service in production and settled on 9 200–10 500 after real use; this is the
conservative end of that range. The rest of that program's design was read and
deliberately *not* copied: it splits because it drives the Python library
directly and must respect a websocket payload limit, while we drive the CLI,
which does its own payload splitting and knows the real ceiling better than we
do. **Our limit exists to bound what one failure costs, not to satisfy a
protocol.**

- **The seam goes where a reader would pause** — paragraph, then sentence, then
  word, and a hard cut only for a single word longer than a chunk. Each piece
  is a separate request, so the seam between two pieces is audible.
- **Then the pieces are packed.** Cutting at every sentence is correct and
  useless: an hour of narration is fourteen hundred sentences, and fourteen
  hundred requests is worse than the one request this exists to avoid.
- **The join is byte concatenation**, because MPEG audio is a stream of
  self-describing frames with no container to fix up. No FFmpeg process, no
  transcode. Each piece after the first contributes its encoder's info frame,
  about 26 ms of silence at each seam — a breath, and cheaper than re-encoding
  an hour of speech to remove it. Nothing downstream is misled, because the
  duration that reaches the renderer is measured on the normalized artifact and
  never added up from parts (D-021).
- **Sequentially, not in parallel.** The audio pool already runs several scenes
  at once (D-044); speaking one line's pieces concurrently would multiply the
  request rate against a service that rate-limits, to save time the pool is
  already saving.

**It is also faster.** Measured: 27 000 characters split into three requests
took 66 s — 2.4 ms/char against 6.4 ms/char unsplit, a 2.6× speed-up. That was
not the goal and it is not the reason; it is why there is no trade-off to weigh.

**A line no scene could hold is refused before the first request.** At the
fastest speaking rate observed here — 17.3 characters per second — a scene's
hour is about 62 000 characters.

The rate is not a constant, and the spread matters: 20 000 characters of
flowing prose read at 17.3 chars/s, while **25 000 characters of short
sentences read at 11.9** (measured against the author's own project, whose
narration is clipped: every full stop is a pause). So the limit is built on the
*fast* end deliberately — it then refuses only what could not fit at **any**
rate. Built on the slow end it would refuse lines that would have fitted, which
is a wrong answer given confidently, and worse than the seven wasted minutes it
saves. Anything under the limit that still overruns is caught downstream on its
measured duration, which is the number that governs (D-021). Today a 100 000-character script is spoken for eleven minutes,
normalized by two FFmpeg passes, and *then* refused for its measured duration
of 1.6 hours. The limit is derived from `MAX_SCENE_SECONDS` rather than typed in
beside it, and it is deliberately generous — a line slowed with `--rate -50%`
can still pass here and be caught downstream on what it actually measures. This
is for the line nobody could have meant.

**One correction to D-094, from the same source.** `NoAudioReceived` was
classified as always permanent. `setuptts` retries it at full size once before
re-splitting, which is production evidence that the service also returns it when
a payload does not suit it. So it is permanent for a line of **200 characters or
fewer** — a caption an operator can read at a glance, where "there are no words
in this" is verifiable — and transient above that. A row of punctuation is still
attempted exactly once.

Tested three ways: the splitter's contract (no piece over the limit, no word
lost or invented, cuts at sentence ends) as pure unit tests; the join and the
"one part fails, nothing is left behind" path offline through a fake `edge-tts`
in `edge_retry.rs`; and a real three-request narration against the live service
in `edge_live.rs`, where `ffprobe` has to read the joined file as one continuous
track of the expected length — a join that dropped or repeated a part misses
that by a whole part.

### D-096 — A probe that decodes is timed by what it decodes · Accepted

Found 2026-08-26 by rendering a six-hour film, which is the only way this was
ever going to be found. Six scenes of an hour each, `--jobs 4`. Every one of
the first four failed, at the same moment, with:

```
FAILED 004: no response after 30.0s
  ffprobe … -count_frames -i …/.seg-0003-….mp4.partial
```

Nothing was wrong with the segments. They were correct, complete, and about to
be thrown away by **their own verification**.

`probe_counting_frames` is D-041's gate: a container's frame count is a claim,
so we make `ffprobe` decode the file and report what is actually in it. That is
right, and it means the call's cost is *the length of the video*, not the size
of its header — while the timeout it was given, `DEFAULT_PROBE_TIMEOUT`, is the
one shared with probes that read a header and return.

Measured here: **18 000 frames took 15.4 s**, or 0.85 ms per frame. So a flat
30 s covers about 35 000 frames — nineteen minutes of 30 fps video — and an
hour-long scene needs 92 s on an idle machine. With four workers decoding at
once it needs several times that, which is why all four failed together rather
than one at a time.

So the ceiling is derived from the frames the call is about to read: **30 s plus
5 ms per frame**, capped at twenty minutes. Six times the measured rate, and the
multiple is contention, not padding — `--jobs 4` is the default shape of a
render, and four of these decodes share the same cores. A four-second segment
gains 600 ms it never uses; nothing else about the normal case changes.

Two things worth keeping from how this was found:

- **`scene.rs` is the only place that counts frames.** The film's own assertion
  (`concat.rs`) and the reuse check (`film.rs`) both read headers, so they are
  as fast on a six-hour film as on a four-second one. One call site, one fix —
  worth confirming rather than assuming, because a second one would have failed
  the same way and only at the same scale.
- **A timeout that is a constant is a guess about the input.** The same mistake
  had already been made in the voice provider, where a flat 90 s refused a long
  paragraph (D-094), and it was made here independently. Where a call's cost
  scales with something we know, the ceiling should be computed from that
  something.

**n=500 is the design point, and this is the other axis.** Every gate and every
benchmark in this project so far measures many short scenes; nothing measured
one long one. A six-hour film is six scenes, and it failed at the first.

### D-097 — A pinned toolchain owns the targets, not the action that installed one · Accepted

Found 2026-08-27, cutting the first release. `.github/workflows/release.yml`
does the obvious correct thing:

```yaml
- uses: dtolnay/rust-toolchain@stable
  with:
    targets: ${{ matrix.target }}
```

and it does not work, because `rust-toolchain.toml` pins `1.94.0` (M0: "Rust
stable via rustup. Pin it."). **The pin wins.** The action installs `stable` and
adds the target to *that*; `cargo build` then runs the pinned 1.94.0, which has
only the host's standard library. The failure is:

```
error[E0463]: can't find crate for `std`
error: could not compile `serde_core` (lib)
```

**It is invisible on every native leg and fatal on the one cross-compiled leg.**
`aarch64-apple-darwin` on an arm64 runner and `x86_64-pc-windows-msvc` on a
Windows runner both build fine, because a toolchain always has its own host
target. Only `x86_64-apple-darwin` on an arm64 runner needs a target added, and
that is the only one that failed — three green legs and one red, from one
missing step.

So each job adds the target to whichever toolchain is *actually active*:

```yaml
- run: rustup target add ${{ matrix.target }}
```

The desktop job needs it twice over: a universal `.dmg` is both Mac slices
lipo'd together, so one of them is a cross compile however you look at it.

**This is why the first release never published.** D-087's `publish` job refuses
to undraft below twelve assets, on the grounds that the installers verify a
checksum before they install and a half-populated release would fail on a live
download. That gate did its job perfectly: ten assets, no publish, a draft
nobody could install from. The gate was right and the diagnosis went to the
wrong place — the first run was read as "cancelled", which it was, and the
underlying failure was only visible when the same leg failed again on a run
nobody cancelled.

Two things to keep:

- **A matrix where only one leg cross-compiles is a matrix that tests one leg.**
  The rest are testing that a toolchain has its own host target.
- **`--clobber` on every upload is what made this cheap to fix.** The draft is
  reused and re-run, so a failed leg is re-run into the same release rather than
  needing the tag deleted and re-cut.

### D-098 — A release asset is named for the person downloading it · Accepted

Decided 2026-08-27, comparing this project's first release page against the
author's own `setuptts`. Theirs offers `SetupTTS-macOS.dmg` and
`SetupTTS-Windows-Installer.exe`. Ours offered
`spoonstill_0.1.0_universal.dmg` and
`still-v0.1.0-aarch64-apple-darwin.tar.gz`.

Both are accurate. Only one is answerable by someone standing in front of it:
the person choosing has a Mac, not a triple, and `aarch64-apple-darwin`
requires knowing what Apple called its own processors. The version is in the
tag, the page title and the app itself, so putting it in the filename three
more times buys nothing and costs the reader a scan.

So the CLI matrix carries a `pretty` name and Tauri's bundles are renamed on
the way out: `spoonstill-macOS.dmg`, `spoonstill-Windows-Installer.exe`,
`still-macOS-AppleSilicon.tar.gz`, `still-macOS-Intel.tar.gz`,
`still-Windows.zip`. `scripts/install.sh` and `install.ps1` follow, which is
the part that must not be forgotten — an installer that constructs the old name
404s against the new release.

**And the notes lead with the download.** They used to open with a
`curl | bash`, which is the right first line for a developer and the wrong one
for the person who came to the page because they wanted an app. The one-liner
is still there, under the thing that gets clicked.

### D-099 — Gatekeeper is a dialog whose brightest button deletes your download · Accepted

Found 2026-08-27, the first time the published `.dmg` was opened on the
author's own machine:

> **"spoonstill" Not Opened** — Apple could not verify "spoonstill" is free of
> malware that may harm your Mac or compromise your privacy.
> **[Move to Trash]** [Done]

The default, highlighted, blue button **deletes the thing that was just
downloaded**. That is what an unsigned app looks like on macOS now, and two
things about it are worth writing down.

**The advice everyone gives is wrong.** "Right-click the app > Open" is in our
README, in our release notes, and in every StackOverflow answer — and **Apple
removed it in macOS 15**. On 15 or later it does nothing at all. The path now is
System Settings > Privacy & Security > Open Anyway, or `xattr -dr
com.apple.quarantine`. Our own documentation was confidently telling operators
to do something that has not worked for two releases of the operating system.

**And the installer can simply prevent it.** Quarantine is an extended
attribute applied by the *downloading* program. A shell script the operator ran
deliberately can remove it, and then the app opens like any other. So
`scripts/install.sh` now installs the window as well as the CLI — verify the
checksum, mount the dmg, copy to `/Applications` (or `~/Applications` when that
needs no sudo), clear the attribute, detach. `SPOONSTILL_SKIP_APP=1` opts out.

This is not a way around code signing, and it does not pretend to be: it is the
operator's own machine, their own command, and their own decision, which is
precisely what Gatekeeper's dialog is asking for and doing badly. Signing and
notarization (M5) remove the question entirely.

### D-100 — A scene can be removed and moved, and nothing is ever deleted · Accepted

Decided 2026-08-27, from the author's own use: *"there is no option to delete
and move the scene from one place to another"*. The window could make a project
and fill it, and then do nothing to it but render. A photo imported twice
stayed twice. A scene that belonged third stayed eleventh.

Both are one gesture in every tool anyone has used, and the answer here was to
open Finder and rename eleven files by hand — the same twenty minutes D-080 was
written to delete, reappearing one step later in the workflow.

**The order is the numbers.** Under D-050's convention a scene is every file
sharing a numeric stem, and render order is the natural order of those numbers.
There is nowhere to record "this one is third now": the name *is* the position,
so moving a scene means renaming files. A `position:` column would be a second
source of truth for order, and a second thing to disagree with the folder.

Four rules, each with a test:

- **Only where the convention holds.** A project whose stills are `opening.jpg`
  has an order the operator arranged by hand; renumbering it would be rewriting
  something we did not write. It is refused, and the refusal says how to make
  the project editable. A manifest's order is its CSV's, and that file is the
  operator's (D-050).
- **Nothing is deleted, ever.** A removed scene's files move to `removed/`
  inside the project — which the folder scan never sees, because it reads one
  level and takes only files. The operator drags them back if it was a mistake.
  This program frequently holds the only copy of a photograph, and "delete" has
  to be a promise it can keep. Removing twice after a renumber can produce two
  different photographs both called `003.jpeg`; the second is kept beside the
  first rather than replacing it.
- **Renaming is two passes.** Renumbering in place means writing `001` while the
  old `001` is still there — which silently destroys a file on Unix and fails
  with an error on Windows (D-071 again: the platforms disagree and neither
  outcome is acceptable). Everything moves to a staging name first.
- **The whole scene moves together.** The still, its script and its recording
  share a stem and are renamed as a set. Renaming the image alone would
  unpair the narration and produce a scene that still renders, with the wrong
  voice on it — a wrong answer that looks like a right one.

`still remove DIR SCENE...` and `still move DIR SCENE POSITION` come first,
because the CLI is the complete control surface (D-010) and a window verb with
no command behind it does not exist. `remove` takes several scenes and applies
them **highest-numbered first**, since removing 002 renumbers everything after
it — otherwise `still remove p 002 005` would take 002 and then whatever landed
on 005, which is scene 6.

In the window the controls are quiet until the row is hovered, and Remove arms
before it fires: a modal `confirm()` blocks a webview outright, and one click
that renumbers a whole film is a click nobody meant. The arrows move by the
scene's position **in the film**, not its row in a filtered view — "move up"
while a filter hides the scene above would otherwise move it somewhere the
operator cannot see.

### D-101 — Every column is on screen at every window size · Accepted

Decided 2026-08-27, from the author's own screenshots: the scenes grid ran off
the right edge of the window, narration was cut mid-word with no ellipsis, and
*"you can not see the remove and all of the button at very end so the new user
will find difficulty in navigating around it"*. Reproduced in a browser
harness at the shipped default of 1180x820 — the table was 1458px wide inside a
1318px pane, which put Audio, Resolved and the entire arrange column outside the
window.

**The cause was `table-layout: auto`.** The browser sizes an auto table's
columns from their content, and one line of narration is content three thousand
pixels wide. The table grew, `.grid-wrap` scrolled sideways to accommodate it,
and everything past the narration left the screen. Nothing was broken in a way a
test could see: the DOM was complete, the data was right, the columns simply
were not where the operator was looking. `table-layout: fixed` makes the
declared widths the whole truth, and the sum is always the window.

The consequence to keep in mind when touching that grid: **a fixed table clips
nothing on its own.** Every cell now either ellipsizes or wraps, and one that
does neither will silently run under its neighbour — which is exactly how
`4.000 declared` ended up printed across the arrange buttons before the column
was measured against its own widest string.

What follows from "one screen", in the order things are given up as the window
narrows — and nothing in that order is a control:

| below | what goes |
|---|---|
| 1280px | the voice list's freeform note |
| 1180px | the path in the title bar |
| 1080px | the voice id; Remove becomes ✕, keeping the word as its tooltip and its accessible name |
| 1040px | the still's filename beside each line |
| 980px | tighter audio and resolved columns |
| 820px | the thumbnail; the voice list's gender and selection mark |

The floor is the window's own: `tauri.conf.json` says 900x600, and the
stylesheet said 1100x700 — a whole band of legal sizes nobody had looked at.
Verified with a layout audit (nothing clipped without an ellipsis, nothing past
the viewport, no unintended sideways scroller) across every screen at nine sizes
from 760x560 to 2560x1400, in both themes.

**Three things this changed that are not about width.**

The arrange controls were `opacity: 0` until the row was hovered (D-100). That
is why the author could not find them: you cannot hover a control you do not
know exists. They sit at 0.42 at rest and full ink under the pointer — still
quiet, now discoverable. D-100's reasoning was about not shouting, and this
keeps that; it was the invisibility that was wrong.

Narration is edited in a **textarea that grows to fit**, not a one-line input.
The grid shows one elided line because it is a review grid at 500 rows (D-051) —
but the moment the operator opens a line to read or change it, showing them two
thirds of their own sentence is the same defect as clipping it, and D-095 exists
precisely because a scene can hold an hour of narration.

The render pane had **two scroll regions**: the pane scrolled and the live list
capped itself at 340px inside it. The progress bar left the screen the moment
you looked at a scene, and the list showed eight rows of a five-hundred-scene
film. The card now fills the window and scrolls once.

Two smaller repairs found while measuring. `.row-actions` was a class in the
markup and in nothing else, so Settings' controls were inline-block elements in
normal flow with a select capped at 260px cutting its own voice name in half.
And a path is never trimmed (D-089), but a *heading* built from a folder name
now wraps rather than running off the centred screen.

---

### D-102 — The tag is the version, and a release carries no co-author · Accepted

Two defects of the same shape, both found 2026-08-27 by looking at the
repository the way a stranger sees it rather than the way the author builds it.

**The number was only ever in the tag.** `git tag v0.1.1` and `v0.1.2` both
published twelve assets built from a workspace whose `[workspace.package]`
version had said `0.1.0` since M0. So `still --version` answered `0.1.0` on
every release, and Tauri named its Windows bundle `spoonstill_0.1.0_x64_en-US`
before D-098's rename took the number back off the filename. Nothing failed;
the release simply lied about which build it was, which is the worst kind of
version bug because it surfaces in a bug report months later.

The rule: **the tag, `Cargo.toml` and `apps/desktop/tauri.conf.json` state one
version, and the release workflow refuses the job if they disagree.** The check
is the first step of the `draft` job — before the draft exists and before any
of the four build legs start — because failing at asset eleven of twelve is
D-097's failure mode again. Bumping a version is therefore a commit, and the
tag goes on that commit; a tag is never the first place a number appears.

**A tag can hold a commit the branch does not.** `v0.1.2` pointed at `4bce8ec`,
which carried a `Co-Authored-By: Claude` trailer. `master` carried `33e9408` —
the identical tree, re-committed without the trailer — so `git log` on the
branch was clean while GitHub's contributor list, which reads every commit the
repo can reach including through tags, showed two people. Re-committing does
not remove the old commit; only moving or deleting the ref that keeps it alive
does. The tag was moved onto `33e9408` (identical tree, verified by
`git rev-parse <c>^{tree}` on both) and force-pushed, orphaning the trailer.

The rule that follows: **`git log` on the branch is not the repository.**
Anything reachable from any ref is public — tags, and any branch pushed once
and forgotten. When a commit is rewritten to remove something, check what still
points at the original.

Recording the author's standing preference, which this file is the only place
that survives: **commits in this project carry no co-author or session
trailer.** The author is the only contributor and intends the history to say so.

---

### D-103 — The window looks for FFmpeg where the operator installed it · Accepted

Decided 2026-08-29, from a bug report of the plainest possible kind: *"I open
the application and open the project and it's not opening."*

The application opened. The project opened. `recent-projects.json` recorded the
folder, which only happens after `validate_project` has **succeeded**. What
came back was a project with zero scenes, so the window showed "Choose
photos…" — over a folder holding six photographs.

**The cause is that a macOS app launched from Finder does not get the
operator's `PATH`.** launchd hands a GUI process
`/usr/bin:/bin:/usr/sbin:/sbin`, and Homebrew is on none of it. `Tools::from_env`
returned the bare name `"ffprobe"`, the spawn found nothing, and every still
failed the D-052 probe. The same folder, validated in a terminal one second
later, reported six scenes and no problems — which is the signature of this
whole class of bug and the reason it survived every test we have: the test
suite runs under `cargo`, in a shell, and a shell has Homebrew on its `PATH`.

Three things were wrong, and all three are fixed.

**One — the search.** `Tools::from_env` now resolves each program to an
absolute path: `PATH` first, then the install prefixes of the package managers
the README already tells the operator to use — `/opt/homebrew/bin`,
`/usr/local/bin`, `/opt/local/bin` on macOS, winget's and Chocolatey's and
Scoop's shim directories on Windows. That list is short on purpose. It is not a
hunt for any FFmpeg on the disk; it is the set of directories a GUI process is
missing.

This is not the thing D-012 refuses. D-012 refuses *downloading* a build nobody
chose, because a render made against an unknown binary is not reproducible.
Finding the build the operator did choose is the opposite: resolving to an
absolute path is **more** reproducible than a bare name handed to whatever
`PATH` the process inherited, and the located path is what the diagnostics
bundle now records. When nothing is found the bare name is returned unchanged,
so `MediaError::BinaryMissing` still names what was tried.

**Two — a missing tool is one fact about the machine.** The probe is asked
`ready()` once, before any file is looked at, and a machine with no FFmpeg
produces one project-level `ToolingMissing` problem naming `brew install
ffmpeg`. Before, it produced one error per photograph, each apparently about a
different photograph and none about the thing the operator had to do. The rows
still resolve, so the window shows the film they have been building alongside
the one sentence that explains why it cannot render yet. D-002: a sentence now,
not a failure forty minutes in.

**Three — "Choose photos…" is for a folder with no photos.** The window chose
that screen from `scenes.length === 0`, which is also true of a project whose
every image failed to load — so it offered to add photos to a folder that was
full of them, and discarded the problem list that said why. `ProjectView` now
carries `empty`, decided in Rust (D-010): no scenes, **and** nothing wrong
beyond having none yet. Anything else goes to the grid, where the problems
panel is.

The general lesson, which is the one worth keeping: **a GUI process and a
terminal process are different environments, and every test we own runs in the
second one.** Anything reached by name rather than by path works in `cargo
test` and can fail in the shipped `.app`. Reach for binaries by absolute path.

---

### D-104 — Every binary this program spawns is located, not named · Accepted

Decided 2026-08-29, the same day as D-103 and for the same reason, because
D-103 fixed one binary and the window spawns three kinds.

D-103's closing line is *"reach for binaries by absolute path"*, and it was
applied to `ffmpeg` and `ffprobe` only. `Edge::from_env` still returned the
bare name `"edge-tts"`, and `Provider::install` still spawned bare `pipx`,
`brew` and `python3`. Under launchd's `/usr/bin:/bin:/usr/sbin:/sbin` that is
the identical failure one screen to the left:

- **The voice service reported itself missing on a machine that had it.**
  Measured here: `edge-tts` is at `/opt/homebrew/bin/edge-tts`, and
  `command -v edge-tts` under a launchd `PATH` finds nothing. The window's
  Voice screen showed "not installed" over a working installation, and D-094's
  pre-flight refused the render before the pool started — correctly, on a false
  premise.
- **The Install button that exists to fix that could not.** D-092 added it so
  the window would not print `pip install edge-tts` and send the operator to a
  terminal. Its three candidates were spawned by bare name, so all three
  failed to start and it reported *"`pipx` is not on this machine"* about a
  machine with pipx, brew and python3 on it. The one recovery path in the GUI
  was broken by the same cause as the problem it recovers from.
- **And an install that did work would still have been called a failure.**
  `install()` re-checks `self.availability()` afterwards, using the path
  resolved when the provider was built — which is stale by exactly the amount
  that matters, because the binary did not exist yet when `from_env` looked.

So: `Edge::from_env` uses `spoonstill_media::tools::locate`, every installer is
located before it is spawned, and after a successful install the tool is
**located again** before success is claimed.

**`locate` also searches the per-user prefixes now**, which is the other half.
`brew` writes to `/opt/homebrew/bin`; `pipx` and `pip --user` write under the
home directory — `~/.local/bin`, and `~/Library/Python/3.14/bin`, whose number
changes with Python and is therefore read from the disk rather than spelled
out (`subdirectories`). On Windows the same two are `~\.local\bin` and
`%APPDATA%\Python\Python3xx\Scripts`. This stays inside D-103's rule that
the list is short and is not a hunt: these are the directories the README and
the Install button themselves write to. A GUI process keeps `HOME` /
`USERPROFILE` even when it loses `PATH`, which is what makes them reachable.

**The bundle now records what the process could reach and why.** `edge tooling`
is the provider's own `availability()`, and **`PATH`** is the raw value this
process was handed. That one line settles every report of this shape: a window
launched from Finder shows four directories there and a terminal shows twenty,
and the difference *is* the bug. It is the field that would have answered
D-103 in one reading instead of a bug report saying "it's not opening".

The rule, stated so it covers the next one: **`Command::new` is never given a
bare name in this codebase.** `spoonstill_media::tools::locate` is the only
way a program name becomes something to spawn, and a name that resolves to
nothing is handed back unchanged so the error still says what was looked for.

### D-105 — A missing tool is something to press, not a sentence to read · Accepted

Decided 2026-08-29, from a screenshot of the Voice screen. It is the third
decision in three days about the same class of failure, and the first one about
what the operator is *shown* rather than about what the code looks up.

D-103 and D-104 fixed the finding. This fixes the telling. The report that
prompted it was a photograph of this line, in grey, on an otherwise empty
screen:

```
`edge-tts` is not on this machine. Install it with `pip install edge-tts`
(or `brew install edge-tts`), press Install in Settings, or point
SPOONSTILL_EDGE_TTS at it.
```

Four instructions. Three need a terminal. One is an environment variable. The
fourth — the only one an operator could act on — pointed at a button one level
up, under Settings, on a different screen. Below it, a language filter, a
gender filter and a search box over nothing. **The screen reported a problem it
could have ended.**

That the machine in the screenshot *had* `edge-tts`, at
`/opt/homebrew/bin/edge-tts`, is D-103's bug and was already fixed in the tree —
the installed application was v0.1.0, built before either fix. Both facts
matter and they are different: **the fix existed and had not shipped**, which
is why D-102's version gate and a release are part of this decision rather than
a follow-up.

**A missing tool is now three fields, not one string.**
`spoonstill_core::Remedy` carries:

| field | who reads it | rule |
|---|---|---|
| `need` | the operator | one plain sentence, no paths, no flags, no backticks |
| `install` | the window | a tool id, when this program can fetch it |
| `detail` | the bundle, a disclosure | the path tried, the exit code, the last line of stderr |

`Display` still prints all of it, so a terminal loses nothing — it only loses
the *button*, and a terminal never had one. Nothing is deleted by this change:
`SPOONSTILL_EDGE_TTS` and the exact path moved from the operator's sentence
into `detail`, which is the half nobody has to read.

**The fix lives where the problem is shown.** `drawFix` in `app.js` is the one
component that draws a `Remedy`, and it appears on every screen that can report
a missing tool: the Voice screen, the Render screen, and both Settings cards.
It draws the sentence, an Install button, a Check again button, and the
technical half behind a disclosure — and on success it awaits a caller-supplied
reload, so **the screen the operator is already looking at becomes the screen
that works**. They never navigate anywhere to apply a fix.

**FFmpeg gets the button the voice service already had.** This is the part that
was plainly wrong before: `edge-tts` had an Install button since D-092, while
FFmpeg — which *every* render needs, and whose absence D-103 shows can present
as six broken photographs — offered the string `brew install ffmpeg` and no way
to run it. The screen reporting the more serious problem was the one that could
do less about it. `spoonstill_media::tools::install` mirrors
`Provider::install` exactly, D-104's re-location after a successful install
included.

**It is asked before it can fail, not after.** `ffmpeg_status` runs at project
open and its answer reaches `renderBlocker()`, so a machine without FFmpeg
shows a disabled Render button that explains itself next to the fix — D-089's
rule, applied to the one dependency every render has. A check that cannot run
is deliberately not a blocker: the render itself is still the authority.

**Where it lives, and why.** `spoonstill_app::tooling` owns "which programs
exist, how to check them, how to install them", because D-010 forbids the
window from reaching `spoonstill-media` at all and a webview should not know
which subsystem owns which binary. `still doctor` and `still doctor --install`
are the CLI half, written the same day, because *if the CLI cannot do it, it
does not exist.*

**This does not reopen D-012.** D-012 refuses downloading a build nobody chose,
silently, at render time. Every install here is the platform's own package
manager — Homebrew, MacPorts, winget, Chocolatey, Scoop, pipx, pip — run
because somebody pressed a button that said install. Nothing is fetched from
us, and a test asserts no installer in either table reaches for a URL.

**And the window's two silent failure modes are now tests.**
`apps/desktop/tests/ui_contract.rs` asserts that every `el("id")` the frontend
reaches for exists in the markup, and that every `invoke("cmd")` is registered
in `main.rs`. Both fail invisibly in a webview: a listener attached to `null`
throws and takes every listener declared after it, and the window opens looking
correct with half its controls dead. This change alone deleted two buttons and
renamed one command, so it created three chances to ship exactly that. It is
D-088's rule — *anything in the window a test cannot assert has to be clicked* —
paying for itself by making two more things assertable.

### D-106 — Subtitles are burned in, drawn by us, and chosen from six themes · Accepted

Decided 2026-08-29, asked for by the author: *an option to add subtitles or
not, in the project configuration, with multiple themes to select from.*

**This supersedes D-072's recorded default.** D-072 filed captions as
*"SRT in V1.1"* and reasoned that a sidecar file is nearly free because the
text is already present. That is still true and still worth doing one day. It
is not what was asked for: a sidecar `.srt` is a second file that most places a
film gets posted will ignore. What is on screen has to be *in the picture*.
D-072 stays Open for word-level karaoke, which still depends on provider word
boundaries and is unchanged by this.

#### Why we rasterize the text ourselves

FFmpeg burns subtitles two ways and **this machine's FFmpeg can do neither.**
Measured here on 2026-08-29 against ffmpeg 8.0.1:

```
$ ffmpeg -filters | grep -cE 'subtitles|drawtext'
0
$ ffmpeg -vf "drawtext=text=hi" ...
[AVFilterGraph] No such filter: 'drawtext'
```

Homebrew core split the formula. `brew install ffmpeg` — which is what
`README.md`, `scripts/install.sh`, `still doctor --install` and D-105's Install
button all reach for — now installs the **slim** build. Its own caveat says so:
*"ffmpeg-full includes additional tools and libraries that are not included in
the regular ffmpeg formula."* No `libass`, no `libfreetype`; therefore no
`subtitles` filter and no `drawtext` filter.

So a subtitle feature built on either one would be unavailable to every macOS
operator who followed our own installation instructions, and its remedy would
be *"install a second, much larger FFmpeg"*. Against that, the alternative is:

- **We draw the pixels and FFmpeg composites them with `overlay`**, which is a
  core filter present in every build there has ever been. `spoonstill-core`'s
  `captions` module owns the pure part — themes, cue splitting, timing — and
  `spoonstill_media::caption` owns the rasterizer: wrapping by real glyph
  metrics, outline by disc dilation, shadow by three box blurs, backdrop by a
  signed-distance rounded rectangle, composited source-over.
- **One new dependency, `fontdue`** — pure Rust, no `std` requirement, no
  `parallel` feature (a nested rayon pool would fight the D-076 worker budget
  for the cores that budget exists to ration). It rasterizes a glyph;
  everything above that is ours.
- **Three font weights are bundled**, Inter Regular / SemiBold / Bold, SIL Open
  Font License 1.1, in `crates/spoonstill-media/assets/fonts/`. Bundled rather
  than found on the machine, because a system font makes a theme mean something
  different on macOS than on Windows and makes the film depend on what the
  operator happens to have installed — the opposite of every other thing here,
  where the output is a function of the inputs (D-077).

The cost is a rasterizer we maintain and no complex-script shaping. The benefit
is that **subtitles work on the FFmpeg the operator already has**, which is the
difference between a feature and a feature request.

#### Where it goes in the filter graph

After the motion chain's own tail, untouched:

```
[0:v]<build_filter output>[vbase];
[vbase][2:v]overlay=x=0:y=<y>:enable='gte(t,S)*lt(t,E)'[vcap0];
[vcap0][3:v]overlay=...[v];
```

D-033's `setsar=1` is still the last filter before `format=yuv420p` and D-037's
colour pinning is still where it was. `overlay` inherits SAR and colour and
changes neither — **asserted, not assumed**: the segment still has to pass
`assert_matches_profile` before it is moved into place (D-041), so a subtitled
segment that drifted in pixel format, range, primaries, SAR or timescale never
reaches the concat. That existing gate is why this change needed no new
profile check.

Three details that are each a defect avoided:

- **The window is `gte(t,S)*lt(t,E)`, not `between(t,S,E)`.** `between` is
  closed at both ends, so two consecutive cues are both enabled on the frame
  they share — and since their bands differ in height, the earlier one shows
  under the later one for exactly one frame. Half-open windows tile.
- **A cue is one `rawvideo` input and one `overlay`, not one frame per frame.**
  `overlay`'s default `repeatlast` holds a single-frame overlay for as long as
  its `enable` window says. `MAX_CUES` bounds a scene at 60 so that D-095's
  hour-in-one-row cannot turn one scene into a thousand inputs; past that the
  text is cut into fewer, longer cues rather than truncated.
- **No path ever enters the filter graph.** The bands arrive as *inputs*, via
  the argument vector, and the graph carries only input indices and numbers. A
  filter graph is one string FFmpeg parses itself, where `:` separates options
  and `\` escapes — so `C:\Users\a b\x.rgba` is not a path it can be made to
  read, it is a syntax error with a drive letter in it. This is the tax every
  tool that burns ASS subtitles pays, and `subtitles=filename=` is exactly
  where it is paid. We do not pay it, and
  `no_path_ever_enters_the_filter_graph` is what keeps it that way. **This is
  the main reason the design is the same design on Windows and macOS** (D-071).

#### Where the words come from

A scene is captioned when it has words, and there are three ways it can:

1. an explicit `caption` — a new manifest column, and a new `SceneSpec` field;
2. failing that, the script it speaks (`AudioSource::Tts`'s own text), because
   requiring the operator to type the same sentence twice is the clerical work
   D-080 exists to refuse;
3. and nothing otherwise.

**A `.txt` beside a recording is now the caption, not a conflict.** In
convention mode `001.jpg` + `001.wav` + `001.txt` used to be D-020's
two-source case and was reported as an error. It is not one: the recording is
the narration and the writing beside it is *what the narration says*. D-020
still holds — the recording is still the only audio source — and nothing is
guessed. Without this, an operator who records their own voiceover could never
have subtitles at all, which is most of the author's own work. It turns an
error into a working scene, so no project that renders today can break.

`caption` is deliberately **outside** D-020's exactly-one rule, because it is
not a source of audio; it is what the viewer reads while the audio plays.

#### Two rules that came from rendering a real project

Both found on 2026-08-29 against the author's own ten-scene film, which is
narrated art with **words already drawn into the pictures**.

**A cue never ends on a dangling function word.** The character budget put a
break here: *"Those born with poor aptitude could pour twenty-four hours a day
into training and"* / *"still fall short…"* — leaving the viewer holding an
unfinished phrase across a cut. `carry_weak_endings` moves a trailing
conjunction, preposition or article onto the next cue. One word, never the only
word in a cue, and never a word carrying punctuation, because a word with a
comma after it is ending something rather than dangling. `WEAK_ENDINGS` is a
short closed list of function words on purpose: anything longer starts making
judgements about content, and anything cleverer needs a parser.

**Placement is an override, on both surfaces.** Whether a caption lands on
lettering that is already in the photograph is a fact about *those* pictures,
and the answer changes between batches — so it cannot only live in
`project.yaml`. Two things were wrong when a real project was pointed at this:
the window's position box drove **only the preview**, so an operator could move
the caption off their artwork, render, and get it back exactly where it was
(the D-091 defect, one screen along); and the command line had no override at
all, which breaks *if the CLI cannot do it, it does not exist*. Now
`--subtitle-position top` exists and the window sends what its box says.

On that film the difference is decisive: `boxed` at the top clears the
artwork's own lettering completely, while `classic` at the bottom is the worst
of the six, because with no plate the drawn-in text reads *through* the gaps
between the caption's lines.

#### The six themes, and "no subtitles" as one of the choices

`classic` (white, black edge, soft shadow, no box), `boxed` (rounded
translucent plate), `band` (full-width bar, flush to the edge), `card` (the one
light theme — near-black on warm off-white), `punch` (heavy yellow, thick edge,
for muted social video), `minimal` (small, light, shadow only). Six because
they span the actual decision, which is *how much of the photograph the caption
is allowed to cover*.

Every length in a theme is a **fraction of the frame**, never a pixel, so one
theme is one design at 720p, at 4K and in all three of D-070's aspects. A test
asserts every theme is legible by construction: no theme may have plain fill
with no outline, no shadow and no backdrop, because such a theme is unreadable
over some sky in some scene.

**Off is the default, and off is a row in the list.** Burning text into the
picture is irreversible — it is in the pixels, and an operator who did not want
it re-renders the whole film — while the reverse mistake costs one flag. So
`subtitles.enabled` defaults to `false`. And on the window's Subtitles screen
*"No subtitles"* is the first row of the same list the themes are in, not a
switch beside it: off is a real choice, and on this screen it is the usual one.

Surfaces, all of them overrides for one run — `project.yaml` is an input and
nothing writes to it (D-013):

```yaml
subtitles:
  enabled: true
  theme: boxed      # or classic, band, card, punch, minimal
  position: bottom  # or top
```

```
still subtitles                              # the themes, and what each is for
still render DIR --subtitles boxed           # on, this run, with this look
still render DIR --subtitle-position top     # off the artwork's own lettering
still render DIR --no-subtitles              # off, this run
```

The window's chooser previews a theme by calling the **renderer**
(`spoonstill_app::subtitles::preview`) and painting its RGBA into a canvas — not
by imitating it in CSS. A preview drawn a second way can be wrong about the one
thing it is for, which is legibility. The response is eight bytes of
little-endian width and height followed by straight RGBA, so the picture and its
shape cannot disagree.

#### The cache key, and what it costs

The subtitle spec joins the segment cache key (D-043): theme, placement, and
every cue's text and timing to the millisecond. Measured on the 100-scene
project: changing the theme misses every captioned scene and **hits every scene
that has no words**, because for those the bytes really are the same. A scene
with no cues emits no overlay chain at all, so its graph is byte-identical to
the one it had before this feature existed.

Cues are timed against the **narration** duration, not the padded segment
duration, so the caption leaves the screen when the speaking stops and D-022's
padding is silent in both senses. Time is shared out by character count, which
is the honest approximation available without word boundaries.

Cost, measured here 2026-08-29, cold cache, `--jobs 4`:

| project | without | with (`boxed`) | memory |
|---|---|---|---|
| 100 scenes, 960x540 | 21.6 s | 25.6 s | +6 MB |
| 40 scenes, 1920x1080 | 24.0 s | 25.2 s | +1 MB |

**About 5% at 1080p**, because x264 dominates and the caption is drawn once per
cue rather than once per frame. The first measurement was 3x worse until two
things were fixed: the font was being re-parsed for every cue, and `balance()`
re-measured the same glyphs a few hundred times per caption. Both are cached
now — `OnceLock` per weight, and a `(char, px)` advance map per call.

#### Found on the way, and fixed: a race in the atomic move

Rendering a hundred scenes that shared one recording failed with *"replacing
the existing file at …/cache/audio/file-….wav: No such file or directory"*.
`move_into_place` did `if to.exists() { remove_file(to)? }`, and two workers
that resolve to one cache entry both see it and both remove it; the loser fails
the whole render about a file it had just been told was there. `NotFound` on
that remove is now success, because what the call wants is for the destination
to be gone.

This is not a subtitle bug and it predates this change. It is recorded here
because of how it was found and because of who it hits: **five hundred scenes
narrated from one long recording is the ordinary case at the design point**,
not a contrived one, and no test in the suite ran enough identical scenes at
once to open the window.

### D-107 — A segment's cache key holds the narration it contains · Accepted

Found 2026-08-29 by audit and reproduced end to end before it was believed.

`segment_key` in `spoonstill_app::film` held the image content, the frame
count, the move, the geometry, the encoder settings and the subtitles — and
**not the narration**. The frame count is derived from the narration's
*duration*, so duration was standing in for identity. It is not identity: two
recordings of the same length are two different films.

The reproduction, which is now gate 4b of `scripts/m2-gates.sh`:

```
render 001.jpg + a 1.000s 440 Hz tone   -> film A
replace 001.wav with a 1.000s 880 Hz tone
render again                            -> "1 segment reused", film A byte for byte
```

The audio cache did its job perfectly — the new recording was hashed,
normalized and stored under a new key. The segment cache then ignored all of
it, because the only thing it took from the audio was a number that had not
changed. **The operator re-recorded a line, the tool reported success, and the
film contained the previous take.** Nothing warned, because from the renderer's
point of view nothing was wrong.

The fix is one field. `ResolvedAudio` now carries the `key` it was already
stored under — the content hash of the narration and its normalization profile,
computed in `audio::resolve` and previously thrown away — and `segment_key`
hashes it with everything else.

Three things worth keeping:

- **The identity was already computed.** The audio cache had the right answer
  the whole time; the segment cache simply never asked for it. A content-
  addressed cache that keys on a *derivative* of the content (a duration, a
  size, a modification time) is not content-addressed, and the failure is
  silent by construction — a hit is a hit.
- **The cache still works, and that is half the gate.** Putting the original
  recording back reuses the segment and reproduces the first film byte for
  byte. A fix that made every render a miss would pass "different audio,
  different film" and be a worse bug at n=500 than the one it replaced.
- **Gate 4 could not have caught this and gate 4b was written to fail first.**
  Gate 4 renders an unchanged project twice and asserts everything is reused,
  so it only ever exercised the hit. The new gate was run against the
  unfixed key and observed to fail before the fix was restored — per this
  file's own rule that a fixture encoding a hazard must be shown to encode it.

D-043 said "never key on a path". The other half, now written down: **key on
everything the artifact contains.** A segment contains its narration.

### D-108 — Work for one cache key is done once, not once per worker · Accepted

Found 2026-08-29 by audit, and measured before it was believed. Sixteen scenes
sharing one line, `--audio-jobs 8`, cold cache:

```
unique narrations needed:   1
times edge-tts was called:  8
```

`resolve` looked at the cache with `path.exists()`, found nothing, and did the
whole job. Eight workers ran that at once, all eight saw an empty cache, and
all eight spoke the same line to the same provider. Today that is eight times
the network. Once a metered provider lands (D-014) **it is eight times the
bill**, and the bill is the entire reason D-043 says never to key on a path.

This is not an exotic case. **Many scenes resolving to one cache entry is the
ordinary case at the design point** — one recording used throughout, a repeated
line, a folder of stills with no narration at all. It is also the same shape as
the `move_into_place` race found while building D-106.

The fix is a keyed single-flight: one `Mutex` per cache key, and the work is
done under it after a **second** look at the cache. Three details worth
keeping:

- **The fast path takes no lock.** The overwhelmingly common case is a hit, and
  a hit answers before the lock is ever reached. Measured at the design point:
  200 scenes with 200 distinct keys cold-render in 433 s against a 459 s
  baseline, at an identical 795 MB peak. Distinct keys never contend, so
  single-flight costs nothing where there is nothing to share.
- **Only the locked look evicts.** An artifact that will not probe may be one
  another worker is *mid-write*; deleting it there would be the check causing
  the corruption it exists to detect. Unlocked: report a miss. Locked: nobody
  else is writing, so a bad entry is genuinely bad and is removed.
- **In-process is the correct scope.** An `AudioCache` lives under one
  project's `.spoonstill/`, and two renders of one project are already refused
  by `render.lock`. The only writers that can collide are threads of this
  process, so an OS lock would be answering a question nothing asks.

The gate is offline and needs no voice service: stills with no script and no
recording all resolve to the same silence, which provokes the identical
collision with no network. It discriminates exactly — **8 narrations from
cache without the lock, 15 with it**, out of 16 — and was run against the
unlocked build and seen to fail first.

A note recorded because it surprised us while testing this: re-rendering a
200-scene project after deleting the audio cache produces a **byte-identical
video stream and a different audio stream**. D-077's determinism holds over
everything we compute; `edge-tts` does not return identical bytes for identical
text. The film is reproducible because the narration is *cached*, not because
the provider is deterministic — which is one more reason the cache is a
correctness feature and not an optimisation.

### D-109 — The segment cache keeps three generations, not all of them · Accepted

Found 2026-08-29 while testing D-107 against the author's own project folder,
and it is the kind of defect only real data shows. Nothing ever removed a
superseded segment, so a project accumulated **one dead generation per render,
forever**. Measured in `~/Downloads/RANDOM vidoe `:

```
source media          1.6 MB
.spoonstill/          159 MB
  segments            134 MB   52 files, 10 scenes — at most 10 can be live
  cache/audio          25 MB
```

Roughly 108 MB of that is files nothing will ever read again. The ratio is the
point: **the derived data is a hundred times the input**, and at the design
point of 500 scenes the same five generations are several gigabytes inside a
folder the operator thinks contains their photographs.

#### Why not simply keep what the film used

Because that punishes the loop this tool exists for. Choosing a subtitle theme
means rendering A, then B, then A again; so does choosing between two voices.
Keeping only the live set makes every flip a full re-encode — at 200 scenes,
seven and a half minutes to see a theme that was rendered five minutes ago.

So the rule keeps the live set **plus two spare generations**
(`SPARE_GENERATIONS`), evicted oldest-first by mtime. Both halves are asserted
together in gate 4d, because each is trivial to satisfy alone and worthless
without the other: bounded alone is "delete everything", free-to-flip alone is
"keep everything". Measured on the author's folder: 52 files and 127 MB became
30 files and 73 MB, and it stays at 30 through any number of themes.

The bound is a **count that scales with the project** rather than a byte
budget, because there is no honest number of megabytes to write down — three
times the film is a sentence an operator can check, and it is the same sentence
at four scenes and at five hundred.

#### The rules the sweep obeys

- **Only after the join succeeds.** A failed or cancelled render leaves the
  whole cache untouched, so the next attempt is as fast as this one would have
  been. Verified: a project with a corrupt still sweeps nothing.
- **Only files we wrote.** `is_our_segment` matches exactly the name
  `render_segments` emits — `seg-`, four digits, sixteen hex, `.mp4` — because
  a cache is not a licence to delete a stranger's file. A `holiday.mp4` an
  operator dropped in that folder survives, and there is a test listing nine
  near-misses that must not match.
- **Never fails a render.** The film is already made and already asserted. A
  cache that cannot be tidied is not a reason to withhold it, so every error in
  the sweep is logged and stepped over.
- **`--keep-cache` is the way out**, for an operator who would rather spend the
  disk than ever re-encode. The window inherits the sweeping default through
  `..defaults`, which is right: it is the surface where a project is iterated on
  hardest.

**Audio is deliberately not swept.** A segment is pure CPU to rebuild; a
narration is a network call and, under D-014, money. The asymmetry that makes
D-108 worth doing is the same one that makes sweeping audio a bad trade — and
at 25 MB against 134 MB it is not where the disk goes anyway.

This does not contradict D-100's "nothing is ever deleted". That rule is about
the **operator's own files**, which move to `removed/` and are never destroyed.
A segment is derived data this program wrote, reproducible from the still, the
narration and the settings. The distinction is worth keeping sharp: we delete
only what we can rebuild.

### D-110 — A segment is reused only at the length the plan asked for · Accepted

Found 2026-08-29 by audit. The reuse check in `render_one` probed the cached
file and asserted its `SegmentProfile` — which pins container, codec, profile,
level, pixel format, colour, geometry, frame rate and time base, and **says
nothing about length**. So a file carrying a segment's name and a segment's
shape was reused at any duration, and the frame count reported for it was
`plan.frames`: the planned number, which nothing had checked against the file.

Reproduced by putting a 60-frame segment under a 240-frame segment's cache
name — every profile field identical, four times the wrong length.

#### The consequence was not a wrong film, and was worse to live with

The audit that found this predicted a wrong-length film. It is not what
happens: D-041's assertion on the joined film compares the total against the
sum of the planned frame counts, so the short film is caught and the render
refuses. **No wrong film reaches an operator, and that half of the design
worked exactly as written.**

What happens instead is that the project becomes **permanently unrenderable**:

```
[  1/2] 002   240 frames  8.000s  (reused)     <- a number nothing verified
still: /tmp/.film.mp4.partial-17757-1.mp4 does not match the segment profile
  nb_frames: expected "300", found "120"
```

Every subsequent render repeats it. The progress line claims the bad scene
succeeded at its planned length, the failure blames a temporary file that no
longer exists, no scene is named, and the offending cache entry is left in
place because the profile assertion — the only thing that removes a bad
entry — passed. The one way out is deleting a folder the operator does not
know exists.

So this is filed as a defect of **reporting a number we did not check**, and
the fix restores the property that makes the cache recoverable: an entry that
cannot be shown to be right is removed and re-made.

#### The check is free, and deliberately reads the header

`is_the_planned_length` compares the video stream's declared `nb_frames` with
the plan. That value is **already in the probe the reuse check performs** — it
was being discarded. Measured at the design point: a fully cached 200-scene
re-render takes 12.35 s against a 12.2 s baseline.

It must stay a header read. D-096 is explicit that the reuse check has to be as
fast on six hours as on four seconds, and counting frames means decoding: at
200 scenes a decoding probe per scene would cost far more than the re-encode it
saves. The header is the right evidence for the same reason the film's own
assertion trusts it — this file was written by our muxer, and it only ever
*got* this name by passing the counted assertion in `scene.rs` (D-042).

Three cases, all tested: a declared count must match exactly, since the join
asserts an exact total and one frame out is out; with no declared count the
duration must be within one frame; with neither, the file is not reusable,
because re-rendering costs one scene and trusting it costs a wrong film.

Gate 4e asserts the **recovery**, not the refusal — the bad entry is dropped,
that one scene re-renders, the good one is still reused, and the film decodes
to exactly 300 frames. Run against the unguarded build first, where it fails.

### D-111 — The folder scan sorts, folds case, and refuses to guess · Accepted

Found 2026-08-29 by audit; both halves reproduced before either was changed.
`from_convention` keyed its groups on `(natural_key(stem), stem)` — the **raw**
spelling — and filled each slot with `get_or_insert_with` over an unsorted
`read_dir`. Three defects came out of those two lines.

#### A stem is one scene whatever its case

```
Shot.jpg + shot.wav
  ->  1 scene — 0 narrated, 0 supplied, 1 silent
      warn: "shot.wav" pairs with no image
```

The operator recorded a voiceover and got a **silent film** and a warning.
`natural_key` already lowercases, so the two stems sorted adjacently and then
became separate entries anyway, purely because the raw stem was also in the key.

The decisive evidence that folding is the intended rule is that the other half
of this convention already did it: `ingest::stem_of` lowercases, and its doc
comment says "folded for comparison". So `still add` paired these two files and
the folder scan did not — **one convention, implemented twice, disagreeing.**

#### Two files claiming one job is reported, not resolved quietly

```
001.jpg + 001.png + 001.wav + 001.mp3
  ->  1 scene, built from 001.png and 001.wav
      no problems
```

`get_or_insert_with` keeps the first and discards the rest in silence. "No
problems" is printed over a scene assembled from a still the operator never
chose. `ProblemKind::DuplicateId` had documented this exact case since M2 —
*"In convention mode this is `001.png` and `001.jpg`"* — but convention mode
collapses the group before validation can ever see two of anything, so the
problem it was written for could not be produced.

New `ProblemKind::AmbiguousScene { slot, candidates }`, at `Error`, named
against the scene:

```
error scene 001: 2 files claim to be this scene's image (001.jpg, 001.png)
                 — remove or rename all but one
```

An error rather than a warning, for the reason `ConflictingAudioSources`
already gives: guessing which one the operator meant is how a project renders
500 scenes of the wrong thing. Naming the candidates is the point — the
operator has to know *which file to delete*, not that something is wrong.

#### The choice must not depend on the filesystem

`read_dir` order is unspecified by std and differs between APFS, ext4 and NTFS,
and this loop decided which of two files a scene got. Honesty about what was
measured: on APFS here the winner was stable across creation orders — `001.png`
beat `001.jpg` either way — so **run-to-run nondeterminism was not observed on
this machine**, and the audit's claim of it is not confirmed. What is true is
that the order is arbitrary and unowned: nobody decided png beats jpg, and
D-071 says this code targets Windows too. The scan now sorts the folder before
pairing, so the choice is `001.jpg` — alphabetical, stable, and nameable in a
decision.

#### Cost

The scan reads the folder into a `Vec` and sorts it before pairing, rather than
streaming `read_dir`. At the design point that is 1 500 short strings for 500
scenes; the probes that follow dominate it entirely.

Three tests, each run against the unfixed code and seen to fail first: a folded
stem pairs, two candidates are reported by name with the scene attached and at
`Error`, and the file chosen does not depend on the order it was written.

### D-112 — The film's destination is contained by the same code as its inputs · Accepted

Found 2026-08-29 by audit and reproduced. `destination` tested the `output:`
setting **lexically** — reject an absolute path, reject any `..` component —
and then joined it onto the project root. A symlink is neither of those things:

```
project/escape -> /tmp/outside
project.yaml:  output: escape/film.mp4

  -> render succeeds, film written to /tmp/outside/film.mp4
```

This is a defect against the project's own stated rule, not a new requirement.
`CLAUDE.md` already says the `output:` setting "is *manifest data* and is held
to D-054 like every other path in the file — a project that renders itself into
`../../etc` is the thing containment exists to prevent." The rule was written;
only a weaker check was implemented.

`path_safety` has done this correctly since M2 — canonical, component-wise,
symlink-following, with `deepest_real_ancestor` closing the existence-oracle
leak. The reason `destination` did not use it is real rather than careless:
`resolve_within` answers for an **input**, so a path that does not exist is
`PathError::Missing`, and a destination normally does not exist.

So the containment decision is factored into `resolve_contained`, which returns
the resolved path *and* whether it exists. `resolve_within` keeps its meaning
(absent is an error); the new `resolve_destination_within` returns the path
either way. **Reading a file and writing one now cannot drift into two ideas of
what "inside the project" means** — the rule is one function, and the only
thing the callers disagree about is whether absence is a failure.

Four behaviours held fixed, each tested:

- **`--out` is still honoured wherever it points.** It is an argument the
  operator typed for this run; the setting is data in a file that may have come
  from somewhere else. That asymmetry is the whole of D-054.
- **A symlink that stays inside resolves to where it really points.** The
  output is reported as `project/real/film.mp4`, not `project/here/film.mp4`,
  because the operator's spelling is a request and not an address.
- **A nested destination that does not exist yet still works**
  (`renders/2026/film.mp4`), which is the case `resolve_within` could not have
  served.
- **D-089 survives.** A project folder whose name ends in a space renders, and
  the path is not trimmed anywhere in the new route.

One behaviour deliberately changed: `destination` now requires the project root
to **exist**, because containment is decided on canonical paths and a root that
is not there contains nothing. A test had been passing an invented
`/projects/demo`; it now uses a real folder. That test was not wrong about the
old code — it was checking a string join, which is what the old code did.

### D-113 — The render lock is the operating system's, not the file's · Accepted

Found 2026-08-29 by audit, reproduced end to end 2026-08-30. The lock was a
file whose *existence* was the lock: `create_new` to take it, `remove_file` on
`Drop` to release it, and `--force` to overwrite it. Every one of those three
is wrong, and they compound.

Demonstrated with two real renders of one 24-scene project:

```
A: still render …               -> takes the lock, pid 43746
B: still render … --force       -> takes it anyway, while A is running
   both alive at once, writing the same segment paths
B finishes, its Drop removes the shared file
   -> the project is now UNLOCKED with A still rendering
C: still render …               -> not refused. three renders, one project.
```

`--force` could not tell the case it existed for — "a machine that lost power
leaves a lock behind" — from the case the lock exists to prevent. And release
was unlinking a *shared path*, so whichever run finished first unlocked the
other.

#### The fix is to stop inventing a lock

`std::fs::File::try_lock` is stable as of Rust 1.89 and this workspace pins
1.94, so the kernel's own advisory lock is available with no dependency and no
`unsafe`. `render.lock` is opened and locked; **the file's existence carries no
authority and it is never deleted.**

Both defects disappear rather than being patched:

- **A lock cannot go stale.** The operating system releases it when the holding
  process dies — crash, `kill`, or power loss. Verified: kill the holder, and
  the next render succeeds *with the lock file still on disk and no flag*.
- **One run cannot unlock another.** Releasing is closing a handle, not
  unlinking a path two runs share.

#### `--force` is kept and no longer overrides

There is nothing left for it to rescue: the crashed-run case is now automatic,
and a refusal from the kernel means a live process is holding the lock. So
`--force` is accepted, does not override, and says why:

```
another render is working on this project (pid 45241)
--force cannot take a lock a running render holds. Wait for it, or stop it.
```

Kept rather than removed so scripts do not break, and answered with a sentence
rather than silence so an operator who reaches for it learns what changed. The
flag's help text says the same. **This is strictly better in both directions:
safer against the case that corrupts a film, and more convenient in the case
the flag was invented for.**

#### Two tests had encoded the bug

Worth recording, because it is the second time in this audit that the thing
asserting correctness was asserting the defect:

- `a_second_render_of_one_project_is_refused_until_the_first_finishes` ended
  with `Lock::take(&root, true).expect("forced")` — **`--force` taking a lock a
  live run held, asserted as correct.**
- Gate 5 wrote `pid 999999` into the file and required a refusal. Under the new
  design that file is not a lock, and requiring a refusal was requiring the tool
  to stay stuck after a run the machine lost.

Gate 5 now holds a **real** lock — a render running in the background, waited
for rather than slept past — and asserts both that a second render is refused
and that `--force` is refused too. Run against a build where `--force` still
overrode, it fails.

### D-114 — Output geometry has a ceiling, and it is derived from the level table · Accepted

Found 2026-08-30 by audit. `OutputSpec::new` had no upper bound and unchecked
arithmetic, and it is reachable from three places that all take operator input:
`project.yaml`'s `short_edge`, `still render-scene --short-edge`, and the
window's `subtitle_preview` IPC command, whose `short_edge: u32` arrives
straight from the webview.

Measured, in both profiles:

```
debug    short_edge 4294967292 -> panic: attempt to multiply with overflow
release  short_edge 4294967292 -> 3340530112x4294967292, "no problems"
release  short_edge 1431655776 -> prescale canvas 3340530176x32
release  short_edge 90000      -> 160000x90000, a 57 GB RGBA frame
```

Three different failures from one missing bound. The middle one is the nastiest:
both output dimensions look plausible while the **prescale height has wrapped to
32**, so the filter graph gets a canvas that is not remotely the shape the rest
of the pipeline assumes. And `still validate` reported *no problems* for all
three, which is the part that matters — the whole promise of `validate` is that
it says everything that is wrong before anything is rendered.

#### The ceiling is 36 864 macroblocks, and it was not chosen

`spoonstill_media::profile::LEVELS` tops out at H.264 level 5.2, `MaxFS`
36 864 — and past the table `h264_level` returns 52 **regardless**. So a larger
frame is not merely big: it gets *labelled* level 5.2 while being something no
5.2 decoder can play, and D-041's assertion then cheerfully confirms the label
we wrote ourselves. The segment profile has to be a true description of the
file, so the ceiling is the largest frame that description stays true for.

4K UHD is 32 400 macroblocks and renders. 8K is 129 600 and is refused. That is
a real restriction and it is the honest one: we cannot currently label 8K.

`MAX_MACROBLOCKS` lives in `spoonstill-core`, which depends on nothing and so
cannot import the level table it comes from. A test in `spoonstill-media`
asserts the two still agree, because the drift would be silent in exactly the
way described above. The table moved to module scope so that test reads the
same array the function does rather than a copy of it.

With the cap in place the prescale multiply cannot overflow — an accepted edge
is far below `u32::MAX / 3` — so `prescale_width`/`prescale_height` keep their
plain multiplication and document the invariant, with a test that walks down to
the largest frame each aspect admits and checks it there. **The invariant
belongs to the constructor, which is why the constructor exists.**

#### A message that was already wrong, made visible

`ProblemKind::UnusableSetting` renders `` `field`: "value" is not {expected} ``,
and `settings.rs` was handing it the whole `GeometryError` `Display` — itself a
complete sentence. With the old short reasons that read badly; with a longer one
it read as nonsense:

```
`short_edge`: "4294967292 at 16:9, 30 fps" is not short edge 4294967292 is not a size this renders …
```

Fixed rather than left, since this change is what exposed it. Every `reason` is
now a **noun phrase**, so it reads correctly both alone ("short edge 1081 is not
even — H.264 4:2:0 cannot represent odd dimensions") and after a caller's own
subject; `GeometryError::reason()` hands over the phrase without the subject.
That also removed a `Box::leak` per malformed setting.

### D-115 — The window supervises its own render, and a killed run leaves no litter · Accepted

Found 2026-08-30 by audit. Three separate claims, and testing them changed what
the fix should be — one of the three does not happen.

#### What does not happen: FFmpeg is not orphaned

The audit predicted that killing the parent leaves FFmpeg running. Measured on
a four-worker render, SIGKILL on the parent:

```
ffmpeg processes before kill: 4
2s after:                     0
```

`command::spawn` gives every child piped stdin, stdout **and** stderr, so when
the parent dies the pipes close and FFmpeg exits on its own. That is incidental
rather than designed, but it is real, and it is the difference between "the
window leaks CPU forever" and "the window leaves some files behind". Recorded
because the next person to read the audit will otherwise go looking for a
process leak that is not there.

#### What does happen: temporaries with nobody to rename them

The same kill left **four** `.seg-….partial-66085-N.mp4` files. `atomic` writes
beside-then-renames (D-042), so a run that dies mid-encode leaves one temporary
per scene in flight, and **nothing ever removed them** — not even D-109's
sweep, which deliberately matches only names a segment earned.

They are safe to remove at the sweep, and the reason is D-113: the render lock
is exclusive per project and held for the whole run, so no other render can own
a temporary in that folder, and this run's own have been renamed away by the
time the film is joined. Anything still called `.partial-` is litter from a run
that is gone. A stranger's dotfile is not touched — `.notes.txt` survives, and
there is a test listing five near-misses.

#### The slot the window could never release

`render_project` claimed the window's one render slot, then released it with a
statement placed **after** `handle.await…?`. A panic in the render thread makes
that join return `Err`, the `?` returns past the release, and the slot stays
claimed: every later render is refused with "a render is already running in this
window" until the application is restarted. It is now an `ActiveRender` guard,
which an early return cannot skip and which runs while a panic unwinds.

#### Closing the window now asks the render to stop

There was no `on_window_event` and no `RunEvent` handling at all: the CLI has
had a signal ladder since D-045 and the window had nothing, so closing it
mid-encode simply ended the process. `CloseRequested` now calls `cancel.request()`
on the active slot — the same thing the Cancel button does.

The close is deliberately **not** prevented. A window that refuses to shut is a
worse failure than a scene that has to be re-encoded, every artifact is written
beside-then-renamed so there is nothing half-written to find, and the lock
releases itself now (D-113). What the operator gets is an orderly stop instead
of an abrupt one, and — with the sweep above — no litter from it either.

**Honesty about coverage.** The guard and the cancel-through-the-slot mechanism
are unit tested, and both tests were run against the unfixed code and fail
there. The handler *firing on a real close during a real render* is not: that
needs GUI automation this project does not have. What was checked by hand is
that the window still opens and closes cleanly with the handler registered.
`ui_contract.rs` cannot help here — it asserts ids and commands, and this is
neither.

### D-116 — No cue is a flicker, and the count was never the guarantee · Accepted

Found 2026-08-30 by audit, which named one defect. Reproducing it found a
second, and the second is the real one.

**What the audit found.** The tail join was
`pieces.split_off(allowed.saturating_sub(1).max(1))`, and with `allowed == 1`
that `.max(1)` kept one piece *and* appended the joined rest — two cues where
one was allowed:

```
"one two three four five six seven. eight" in 1.0s  ->  0.872s + 0.128s
```

Also at 1.5s, which the audit did not try: `floor(1.5 / 0.9)` is still 1, so it
produced a **0.192s** cue — six frames at 30fps.

**What it missed, and it is the general case.** Capping the *count* was never a
guarantee about *duration*. Time is shared out by character count, with no
floor, so a perfectly legal number of cues can still contain a sliver:

```
"aaaa…(40) bbbb…(30). c" in 3.0s  ->  3 cues (allowed 3), the last 0.042s
```

One frame. The count was legal; the arithmetic that turned it into times was
not bounded at all.

So the fix is not the off-by-one. After the pieces are chosen, the worst
offender is merged into the neighbour it reads with — the one following it,
except at the end — and that repeats until every cue clears
[`MIN_CUE_SECONDS`] or only one remains. Each pass strictly reduces the count,
so it terminates. **A scene shorter than one readable cue still gets one cue of
the whole scene**, because that is the floor rather than a violation of it.

Honestly: the `.max(1)` removal is kept but is **not** what fixes this. Tested
by restoring each defect separately — with the off-by-one back and the merge
loop present, every test still passes, because merging subsumes it. It stays
because the tail join should honour `allowed` on its own terms rather than
leaving a contract violation for a later stage to clean up.

#### Why the existing test did not catch either

`a_short_scene_never_produces_a_flicker` asserts exactly the right property —
`cue.duration() >= MIN_CUE_SECONDS` — on a 2.0s scene whose text splits into
pieces of similar length. `allowed` is 2 there, so the off-by-one cannot fire,
and the pieces are balanced, so the missing floor cannot either. **A test that
checks the right thing on an input that cannot exhibit the bug is not
coverage**, and this is the third time in this audit that a test has quietly
been that.

Its replacement sweeps: six texts against 120 durations from 0.25s to 30s
across three budgets, asserting the minimum on every cue, that a sub-minimum
scene collapses to exactly one, and that the cues still tile the narration
exactly. That is the shape of test that finds the *next* one.

### D-117 — A shadow fits inside the canvas it is drawn on · Accepted

Found 2026-08-30 by audit, and the arithmetic it reported is exactly right:
`Mask::shadow` runs **three** box blurs, three passes of radius `r` spread
`3r`, and the band reserved `shadow_blur * 2`. The outermost ring of every soft
shadow was therefore cut off against the edge of its own canvas.

**Measured, because "can be clipped" and "is clipped" are different claims.**
Reading the maximum alpha on the outermost rows and columns of every theme:

```
1080p   classic  edges 0            band  edges 205  (its plate, blur = 0)
        card     bottom 2           boxed edges 172  (its plate, blur = 0)
        minimal  bottom 1           punch edges 0
```

So it is **real and it is small**: alpha 1–2 of 255 on one row. Nobody has ever
seen it. It is fixed anyway, for three reasons: the change is one constant, the
existing comment already claimed to reserve "the blur in every direction", and
the size of the error scales with `shadow_blur` — `card` is today's largest at
0.22 and a softer theme added later would clip visibly.

Two details worth keeping, because both explain the shape of the evidence:

- **Only the bottom edge ever clipped.** The shadow is offset down and to the
  right, so upward it needs `3r - offset` and downward `3r + offset`, while the
  margins reserve `outline + 2r` and `outline + offset + 2r`. Downward is
  therefore the binding direction, and it is short by exactly `r - outline` —
  which is why `classic` and `punch`, whose outlines are wide relative to their
  blur, showed nothing at all.
- **It clipped identically at 720p, 1080p and 4K.** That is not a coincidence,
  it is D-106's scale-invariance working: every length is a fraction of the
  frame, so the bug is a fraction too. The same property that makes one theme
  one design at every size makes one bug the same bug at every size.

The blur count is now `SHADOW_BLUR_PASSES`, used by both the blur loop and the
margin, because the disagreement between a `3` in one place and a `2` in the
other **is** this defect. Cost: `card`'s band grows 142 rows to 162 at 1080p,
about 150 KB per cue against the 780 MB per worker of §10.

The test asserts a property of the **output** rather than of the arithmetic —
*a theme that casts a shadow leaves the edge of its canvas transparent* —
because a test that recomputed the margin would agree with whatever the code
did. Themes with no shadow are excluded on purpose: `band` is full-frame-width
by design and `boxed` runs flush top and bottom, so their edges are *meant* to
carry ink. It runs at 720p and 1080p; 4K was measured during the investigation
and left out because a 3840-wide triple box blur is most of a minute in a debug
build.

### D-118 — A key that holds an operator's words is length-prefixed · Accepted

Found 2026-08-30 by audit. `segment_key` flattened the subtitle spec with
`key_fields().join("\u{1f}")` and handed the result to `fnv1a_fields`, which
separates its own fields with the byte `0x1f`.

**`fnv1a_fields` documented this as a precondition and was right to:**

> `0x1f` (ASCII unit separator) cannot occur in a path, a project id, or a hex
> digest, so it cannot be forged by the field contents.

That was **true when it was written**. Every caller then was a path, an id or a
digest. D-106 later began feeding it *subtitle text* — a `.txt` an operator
wrote — and nothing anywhere checks the precondition, so the violation is
silent and its symptom is a **cache hit**.

Constructed, not argued:

```
two cues:  ["alpha beta", "gamma"]
one cue:   ["alpha beta\u{1f}0.000>2.000:gamma"]

joined:    both "theme=classic\u{1f}place=bottom\u{1f}0.000>2.000:alpha beta\u{1f}0.000>2.000:gamma"
```

Two genuinely different films, one segment key, so one of them renders the
other's subtitles. And `0x1f` **is not whitespace** — measured:
`'\u{1f}'.is_whitespace()` is `false` — so `normalize` passes it through into
cue text untouched. A `.txt` exported from a tool that uses unit separators
carries it in.

The fix is `hash::fnv1a_prefixed`: every field preceded by its length, so a
boundary is *stated* rather than *looked for*, and no field content can imitate
one. `segment_key` uses it and passes each subtitle field separately rather
than pre-joining. Cost is eight bytes hashed per field.

#### What was deliberately not changed

`MotionSpec::seeded` also calls `fnv1a_fields`, and its `project_id` field is
the **folder's name** — operator text, so the documented precondition does not
hold there either. It is left alone, for a reason rather than by omission: a
collision there needs the field *after* the forged separator to line up, and
that field is a hex content digest, which cannot contain `0x1f`. So it is not
constructible. Against that, changing the seed would change **which Ken Burns
move every existing scene gets** — a visible change to films the author has
already made, to close a hole nobody can open. If motion's inputs ever stop
being a digest, this is the decision to revisit.

`fnv1a_fields` keeps its separator and gains a much louder doc comment: the
precondition is stated as a requirement, D-118 is named as what breaking it
looked like, and it points at the prefixed variant for any field that can hold
arbitrary bytes. Its test now asserts the collision *as a fact about the
function* — `fnv1a_fields(["a\x1fb"]) == fnv1a_fields(["a","b"])` — so the
limitation is pinned rather than remembered.

### D-119 — `move_into_place` is one rename, because Rust's already replaces · Accepted

Found 2026-08-30 by audit. `move_into_place` removed the destination and then
renamed over it, on a premise stated in its own doc comment:

> `fs::rename` replaces the destination silently on Unix but fails on Windows
> when it already exists, so the destination is removed first.

**The second half is not true of Rust.** It is true of the raw `MoveFile` API
and of several other languages, which is presumably where the belief came from.
Checked against the pinned toolchain's own source rather than from memory:
`std::fs::rename` is documented as *"Renames a file or directory to a new name,
replacing the original file if `to` already exists"*, and
`library/std/src/sys/fs/windows.rs` calls
`MoveFileExW(old, new, MOVEFILE_REPLACE_EXISTING)`. The only caveat in the
platform note concerns directories, and both sides here are files.

So the removal bought nothing on either platform, and cost two things:

- **A window with no artifact in it.** Between the unlink and the rename the
  destination did not exist. A crash there destroys the file that was already
  good — and this function moves the finished **film**, not only cache entries,
  so re-rendering over yesterday's film could lose yesterday's film.
- **A race that then had to be handled.** Two workers finish one cache entry
  whenever two scenes share a narration, which is the ordinary case at the
  design point. Both saw `exists()`, both unlinked, and the loser failed the
  whole render with "No such file or directory" about a file it had just been
  told was there. That was found and patched during D-106 — a patch for a
  problem the removal itself created.

Both disappear by deleting four lines. `rename` is last-writer-wins, so
concurrent finishers simply both succeed.

The test is the property rather than the implementation: one thread replaces a
file three hundred times while another asks nothing but *is it there*. Against
the old code it fails on the first replacement; there is no reasoning about
crash windows in it at all. The D-106 race test is **kept** with its rationale
rewritten — the race cannot arise now, but the two cases it exercises (moving
onto nothing, moving onto something) must both work either way.

Verified at the design point afterwards, because every artifact in the program
goes through this function: 200 scenes cold in 454 s at 795 MB peak, in line
with the 433-459 s of the runs before it.

### D-120 — A scene file is never seen holding part of a photograph · Accepted

Found 2026-08-30 by audit. `copy_in` opened the **real** destination with
`create_new` — the no-clobber check — and then filled it with `fs::copy`. So
the operator's own `001.jpg` existed, at its final name, holding incomplete
media for the whole of the copy.

**It is invisible on the machine this was written on.** `fs::copy` on APFS is a
copy-on-write clone and finishes in microseconds; a watcher polling from a shell
never caught it, and a `kill -9` after 250 ms was far too late. So the
reproduction was done on the filesystem the operator's media actually lives on —
a FAT32 volume, an external drive — where the same 400 MB copy takes 0.77 s:

```
still add … &  ; kill -9 after 0.3s
  ->  001.jpg   232783872 bytes   (the source is 419430400)
  still validate: source geometry 0x0 — the image is unreadable or truncated
```

A broken scene at a real scene name, a scene number consumed, and something for
the operator to find and delete. `validate` does catch it, which is the system
working; it is still a project the operator has to repair by hand after an
interruption they may not even have noticed.

The copy now goes to `atomic::partial_path` beside the destination, and the
name is claimed **after** it, then renamed over (D-119's rename replaces our own
empty claim atomically). Same kill, same volume, afterwards: no scene file at
all, one hidden `.partial`, and the retry takes `001` as if nothing had
happened.

#### What this does not achieve, stated plainly

The destination still exists as an **empty** file for the two syscalls between
the claim and the rename. Removing even that needs an atomic create-exclusive
rename, and the portable primitive for it is `hard_link` — which **FAT32 does
not support**: measured, `Operation not supported (os error 45)`, on the very
volume the defect matters on. So the choice is between refusing to overwrite and
appearing atomically, and refusing to overwrite is rule 2 of the module. An
empty file for two syscalls with no I/O between them is a different thing from
232 MB of a photograph for the length of a copy, and that is the honest claim.

#### Three tests that pass against the broken code

Worth recording, because it nearly went unnoticed. The obvious tests here —
complete content, no leftover temporary, an existing name still refused — all
pass **either way**, because they inspect the end state and the defect is a
window. That is exactly the trap D-116 named one decision earlier, walked into
while fixing something else.

The test that does distinguish watches: one thread copies 64 MB while another
asks only for the destination's *size*, and fails if it is ever between zero and
whole. Against the old order it catches 1 MB of 64 MB. It also had to be
written twice — the first version asserted the destination never *exists* during
the copy, which fails against the fix too, for the empty-claim reason above. The
assertion has to be the property the fix actually buys.

### D-121 — An interrupted renumber is finished or undone, never left · Accepted

Found 2026-08-30 by audit and reproduced end to end. `renumber` renames a
scene's files to `.arranging-…` and back in two passes, and every step is
`rename(..)?` — so an interruption returns early and leaves the files parked.
The parked names begin with a dot, and D-050's folder scan ignores dotfiles.

A 2000-scene project, `still remove` killed 120 ms in:

```
433 files parked, 434 scenes gone
still validate:  1566 scenes — no problems
```

**That last line is the defect.** Nothing was deleted, so D-100 held; but 434 of
the operator's photographs were invisible, `validate` said the project was
fine, and every arrange command then refused it — *"`.arranging-0002-jpg.jpg` is
not a numbered scene"* — so the one surface that could have repaired it was the
one that turned it away. There was no recovery command, and no message anywhere
said what had happened.

#### The journal is the filename

A parked file is now `.arranging-<from>-to-<wanted>.<ext>`, carrying both where
it came from and where it was going. That makes recovery decidable from the disk
alone, with no separate journal to keep in step:

- **Destination free → put it there.** After pass one every numbered name has
  been vacated, so this is always the branch for an interruption during pass
  two. It finishes the job.
- **Destination taken → put it back where it came from.** Its old name must be
  free, because pass one moved it away and pass two had not begun to fill
  anything in. That is the branch for pass one, and it is a rollback.
- **Neither free → leave it parked.** There is nothing safe to do, and leaving
  a file parked beats overwriting a photograph. `validate` still reports it.

`recover` runs at the top of `scenes`, so it happens **before the project is
read**, not merely before it is written — a folder is never *shown* to anyone
in the half-renamed state.

Names in the older format are recovered too. A folder damaged by the build that
shipped this bug has to be repairable by the build that fixes it; those names
carry only where the file came from, so the only safe reading is "put it back".
Verified on the actual damaged project from the reproduction: 433 files
restored, 1566 scenes back to 1999, `validate` clean, and all 2000 photographs
accounted for — 1999 in the project and one in `removed/`.

#### And `validate` no longer says nothing

`ProblemKind::InterruptedRename` is reported by the folder scan, counted
**before** the dotfile skip that made these invisible in the first place.
"1566 scenes — no problems" over a project that had 2000 is the most misleading
thing this program can say, and it is the same class as D-091: a screen showing
a true thing in a way that misleads is a defect of the same kind as a wrong
number.

The recovery tests build each state by hand rather than racing a kill — landing
the window took eight attempts at varying delays, and a test that reproduces one
run in eight is a test people learn to re-run.

### D-122 — The activity log is locked, and nothing in it can be run · Accepted

Found 2026-08-30 by audit. Two defects in `runs.csv`, the machine-wide activity
log — the file D-093 exists so that "what went wrong" can be answered without
knowing which folder it went wrong in.

#### It is written by several processes and had no lock

`append_line` rolled if large, asked `path.exists()` to decide whether to write
a header, then wrote the header, a newline, and the row as **three separate
writes**. Four concurrent `still render` processes into a fresh log:

```
when,level,scope,project,what happened,details,folder
when,level,scope,project,what happened,details,folder"2026-08-30T05:45:02.056Z","info",…
when,level,scope,project,what happened,details,folderwhen,level,scope,project,what happened,details,folder
```

Three headers, two of them welded onto other rows. Not a file any spreadsheet
can read, which is the one thing this file is for.

This is the case a per-project lock cannot cover: the writers are different
projects in different processes. Three changes, each removing one of the ways
that happened — the file's own lock held across deciding *and* writing;
"fresh" read from the **locked file's length** rather than `path.exists()`,
which was a check against one fact and an act on another; and one `write_all`
instead of three. Eight rounds of four concurrent renders afterwards: clean.

Still silent on failure, deliberately. A render must never fail because a
spreadsheet could not be written, so a lock that cannot be taken falls through
to the write rather than dropping the row.

#### RFC 4180 is about parsing, not about running

`field` quoted correctly and stopped there. Excel, LibreOffice and Numbers all
strip the quotes and *then* read a leading `=`, `+`, `-`, `@`, tab or carriage
return as the start of a formula — and this file exists to be opened in a
spreadsheet, from Settings > Activity log and `still diagnostics where`.

Reachable through the operator's own folder name, which is the `project`
column. Verified end to end: projects in folders called `=1+1`, `@SUM(A1:A9)`,
`-2+3` and `+1` put exactly that in the column. D-052 already says a name
someone chose is hostile input; a name someone *else* chose — a project folder
that arrived from elsewhere — more so.

A leading `'` now defuses those, and **numbers are left alone**: `-16.0` is a
loudness reading that belongs in the column as a number, and a value that parses
as `f64` cannot be a function call or a DDE payload. That is the test, not a
list of exceptions.

#### What the tests prove, and what they do not

The defusing test fails without the fix. The concurrency test fails against the
original `append_line` — but it does **not** isolate the lock: with only the
lock removed it still passes, because inside one process the length check and
the single write are enough. Recorded in the test itself. The lock is for the
case a unit test cannot reach, and the evidence for it is the eight-round
process-level reproduction, not the test.

### D-123 — An installer says why it failed, and a temporary cleans itself up · Accepted

Found 2026-08-30 by audit. Two small things, both in the "a missing tool is
something to press" territory D-105 opened.

#### Every failure was reported as an absence

`tools::install` matched `spawn().and_then(wait_until)` with
`Err(_) => "`{program}` is not on this machine"`. That expression can fail four
ways — `BinaryMissing`, `Spawn`, `Timeout`, `Cancelled` — and only the first one
means what the message says.

The realistic one is the timeout. `INSTALL_TIMEOUT` is 900 seconds and
`brew install ffmpeg` on a slow connection genuinely outlives it, so the
operator watched their package manager run for a quarter of an hour and was
then told it **was not on the machine** — a wrong diagnosis, not a vague one,
and one that sends them to install what they already have. D-105 exists because
a screen that reports a problem it could have ended is a defect; a screen that
reports the *wrong* problem is worse.

`describe_failure` now answers each case in its own terms, and the timeout's
answer says "it is installed" in as many words.

**Honesty about the reproduction.** The two reachable-in-a-test failures turn
out to be handled correctly already: a non-executable candidate is skipped by
`locate` (which is right), and an unexecutable one comes back through
`posix_spawn`'s shell fallback as `exited 126: cannot execute binary file`,
which the `Ok(finished)` arm reports accurately. The gap is `Timeout` and
`Cancelled`, and a 900-second timeout is not something a test waits for — so the
evidence is the code path plus a unit test over the four error values, not an
end-to-end run.

#### A cleanup loop is only reached on the paths somebody remembered

`Edge::speak` removed its part files in a loop placed **after**
`join_mp3(&parts, &audio)?`. A failed join returns past it, leaving every part
in the **audio cache** — which, unlike the segment directory, has nothing that
sweeps it (D-115). A failed `move_into_place` leaked the joined file the same
way. The in-loop failure path did clean up, which is what makes this the kind of
omission that survives review: the cleanup exists, it is just not on every exit.

It is a `Scratch` guard now, holding every temporary the call makes, removing
them all on `Drop`. The manual loops are gone rather than duplicated. The
finished audio is registered too: on success it has already been renamed away so
removing it is a no-op, and on a failed rename it is exactly what wants removing.

### D-124 — What is embedded in the binary is named in the binary · Accepted

Raised 2026-08-30 by audit. Three weights of Inter are compiled into every
build with `include_bytes!` — they exist because `brew install ffmpeg` ships
without `libass` and `libfreetype`, so spoonstill rasterizes subtitle text
itself (D-106). Their licence sat beside the `.ttf` files in the repository and
went **nowhere else**: the release archives were `tar -czf … still`, one file,
and `tauri.conf.json` declared no resources.

The SIL Open Font License is unusually direct about this, in condition 2:

> Original or Modified Versions of the Font Software may be bundled,
> redistributed and/or sold with any software, **provided that each copy
> contains the above copyright notice and this license.** These can be included
> either as stand-alone text files, human-readable headers or in the appropriate
> machine-readable metadata fields within text or binary files as long as those
> fields can be easily viewed by the user.

A published archive contained the font and not the licence. That is a plain
mismatch with a condition written in the licence's own words — not a legal
opinion, which this file is not the place for.

Three things now carry it, in increasing order of how hard they are to lose:

- `THIRD-PARTY-NOTICES.md` at the workspace root, in **both** release archives
  (staged beside the binary so an operator extracting into Downloads gets two
  files rather than a folder) and in the window's bundle resources.
- **`still licences`**, which prints the file `include_str!`'d into the binary.
  So every copy contains the notice *however it was obtained* — extracted,
  copied off another machine, or built here — which is the second form the OFL
  itself offers. The installers were left alone deliberately: they install only
  the binary, and the binary is now sufficient.
- A test that asserts the notices file contains the licence **read from the
  fonts' own `LICENSE-Inter.txt`**, rather than a copy of the words. Replace the
  fonts and it fails until the notice is updated. `include_bytes!` makes an
  obligation invisible at the call site; nothing else in this build would have
  noticed.

#### What is deliberately not claimed

The Rust dependencies are **not** reproduced. Most are MIT or Apache-2.0, both
of which ask for their notice on a binary distribution, and doing it honestly
means generating the roll-up from `Cargo.lock` at release time — `cargo-about`
is the usual tool — so that it cannot drift from what was actually linked.
Hand-writing it would produce a file that is wrong by the next `cargo update`.
The gap is written into `THIRD-PARTY-NOTICES.md` itself so the next person finds
it rather than assuming the file is complete.

`README.md`'s licence section said "Not yet chosen" and stopped, which read as
though nothing about licensing was settled. It now separates the two questions:
spoonstill's own code is still undecided (D-062), and the third-party material
inside it is answered.

### D-125 — A release is pinned, scoped, and checked by name · Accepted

Raised 2026-08-30 by audit, covering two things that both decide whether a
published release can be trusted.

#### Every action is a commit now

`actions/checkout@v4`, `dtolnay/rust-toolchain@stable`,
`Swatinem/rust-cache@v2` and — worst — `cargo-bins/cargo-binstall@**main**`.
A moving tag means the thing that builds and signs a release can change without
a commit here, and `@main` means it can change between two runs of the same
workflow. Every one is now a full commit SHA with the old ref beside it as a
comment. The SHAs were **resolved from GitHub**, not written from memory:

```
actions/checkout         11d5960a326750d5838078e36cf38b85af677262  # v4
Swatinem/rust-cache      6323deb102c322ba6fcbdcafc7e3dddab59af2b6  # v2
dtolnay/rust-toolchain   4360b52568e2003a75bf9bc1d59f33a8e3fc893c  # stable
cargo-bins/cargo-binstall 75b4bfae1b2c753a6806bbce6e6cb89b602de33c # v1.22.0
```

The Tauri CLI was `--version '^2'`, which resolves at release time, so two tags
cut a week apart could bundle with two different CLIs and nothing would record
which. It is `=2.11.4` now, matching the `tauri` 2.11.5 that `Cargo.lock` pins.
`cargo tauri build` gained `--locked` for the reason the CLI job already had it:
a release is built from the versions that were tested.

`permissions: contents: write` was declared once at the top and therefore
applied to every step in every job, including the ones that only compile. It is
`read` at the top now, and the four jobs that touch the release ask for `write`
themselves.

#### Twelve of the wrong files is still twelve

The publish gate was `[ "$count" -ge 12 ]`. That is satisfied by twelve assets
with the wrong names — a leg that uploaded a stale file from a re-run, or
exactly the rename D-098 warns about, where the release looks complete and every
installer 404s.

It asserts the **exact set** now, and then downloads every asset and verifies
every `.sha256` before undrafting. Finding a bad checksum here costs a re-run;
finding it in `install.sh` costs an operator a release that refuses to install.

The logic was run against four cases before being committed to a file nobody
can execute locally: the complete set publishes; a missing leg refuses; **twelve
files with one renamed refuses**, naming both the missing and the unexpected;
and an unexpected extra warns without withholding a release that is otherwise
complete.

#### The names are a contract, and nothing type-checked it

They live in three places — the workflow that builds them, the gate that
requires them, and the two installers that download them — and D-098 is the
record of what one-sided changes cost. `release_assets.rs` now asserts all
three agree, in both directions: every built asset is required by the gate with
its checksum, every name the gate requires is one that is built, and both
installers ask for names the release publishes. Verified by renaming an asset
in the workflow alone, where two of the three tests fail. It runs as its own CI
step, because a failure means the next tag publishes something that cannot be
installed.

### D-126 — A file is measured before it is read · Accepted

Raised 2026-08-30 by audit. Several reads pulled a whole file into memory with
no idea how big it was. The one that matters is the narration script, and it is
worth the number:

```
a 191 MB 001.txt
  still validate  ->  607 MB resident, and "no problems"
```

Three copies — the `Vec<u8>`, the `String`, and the trimmed clone — and the
verdict was that this is a **valid narrated scene**. D-095's refusal of a line
no scene could hold is real, but it lives in the provider and does not run until
render, so `validate` — whose entire promise is to say everything that is wrong
before anything is rendered — said nothing.

`MAX_SCRIPT_BYTES` is **derived, not chosen**, from limits that already exist:

```text
MAX_SCENE_SECONDS 3600 x SPEECH_CHARS_PER_SECOND 17.3 x 4 bytes/char = 249 120
```

rounded up to 256 KiB. A `.txt` past that is not a narration that happens to be
too long, it is a file that landed in the folder by mistake. It lives in
`spoonstill-core`, and the measurement it comes from lives in `spoonstill-tts`,
which core cannot see — so a test asserts the cap stays **above** every
speakable line and not absurdly above it. Same shape as D-114, and the same
reason: a drift here fails quietly in the worse direction, refusing a script the
provider would have spoken.

Afterwards the same folder validates in **14 MB** and names the problem.

`project.yaml` gained a plain 1 MiB ceiling, which is honestly labelled as a
round number rather than a derivation — a settings file has no natural length,
and the fixtures' are under 200 bytes.

#### And one function existed twice

`scene.rs` hashed a still with `std::fs::read` — the whole image — while
`film.rs` had already written a streaming loop for the same job. Two
implementations that must agree on a **cache key**: if they ever diverged,
`still render` and `still render-scene` would key the same scene differently and
neither would reuse the other's work. There is one now, in `spoonstill-media`,
and it streams. Verified afterwards that a real project still reuses all ten of
its segments and renders byte-identically.

#### Not done

The window's recent-projects and settings JSON are still read whole. They are
files this program writes itself, in its own config directory, so the hostile
input D-052 is about does not reach them the way it reaches a project folder.
Recorded rather than silently skipped.

### D-127 — The window's authority is the project it has open · Accepted

Raised 2026-08-30 by audit, which was careful to say this is **not exploitable
today** — the CSP is static, the frontend is local files, and there is no remote
content. It is defence in depth, and both halves are places where a rule this
codebase already wrote down was applied to some commands and not others.

#### The grant did not match its own comment

```rust
// Thumbnails are real files, so the webview has to be allowed to read
// them — and only them.
let _ = app.asset_protocol_scope().allow_directory(&root, false);
```

`allow_directory` is every recording, every script, `removed/` and
`.spoonstill/` besides — not "only them". It is now one `allow_file` per still
actually shown, which is what the sentence always claimed.

**The obvious fix is a trap, and it is worth writing down.** The audit suggested
revoking the previous project's scope. Tauri's scope keeps an allow list and a
*deny* list; `is_allowed` checks deny first and nothing removes from allow. So
`forbid_directory` on a project the operator navigated away from would block it
for the rest of the session, and reopening it would show a grid of broken
thumbnails. Checked in `tauri-2.11.5/src/scope/fs.rs` rather than assumed. What
is bounded instead is the *size* of each grant.

#### The rule was written for two commands and needed to cover six

`Session` carries this note, from D-086:

> the frontend must never hand a path to a command that opens something.
> `open_film` and `reveal_project` take no arguments at all.

Meanwhile `set_narration`, `add_media`, `remove_scene`, `move_scene` and
`preview_voice` took `root: String` straight from the webview — so the rule
covered the two commands that *open a file* and not the four that **rearrange
the operator's photographs**.

They go through `project_root` now, which returns the session's own root. The
page's value is **compared rather than ignored**, so a page that has drifted
onto a stale project is told so instead of quietly rearranging the one that
happens to be open. Canonical comparison, with a plain equality fallback, so
`./x` and `/tmp/x` are the same project.

#### Verification, and its limit

The `State` parameter is injected by Tauri, not sent from JavaScript, so
`app.js` needed no change — the pattern was already proven by `render_project`,
which mixes `State<Active>` with page arguments. The window was built and
launched on a real 10-scene project and opened clean with an empty log.

**Clicking Remove inside the window is still not covered**, and that needs the
GUI automation this project does not have. What replaces it is a contract test:
every one of the five commands must still be invoked *with* a `root`, because
Rust now compares it — and a page that stopped sending one would have every edit
refused, silently, which is the failure mode `ui_contract.rs` exists for. A
first attempt to check this with `grep` reported three of the five as broken;
they are invoked through an `arrange` helper, and the test reads the call site
properly.

### D-128 — Windows is a different shell and a different PATH · Accepted

Raised 2026-08-30 by audit. Two places where code written on macOS is wrong on
the other platform D-071 says is in scope — and which nothing has ever been run
on.

#### A paste-ready command that does not paste

`shell_quote` produced POSIX single quoting, `'...'` with `'\''` for an
embedded quote. The audit is right that the *invocation* is safe — it is an
argument vector, and `no_shell_strings.rs` enforces that structurally — this is
only the form shown to a human. But that form exists for one purpose: D-016's
"when a render fails at scene 147 the operator's first move is to run that exact
command in a terminal". A line that does not paste fails at exactly that moment.

PowerShell's single quotes are literal, which is right for a Windows path full
of backslashes, but an embedded quote is escaped by **doubling** it. So
`Dad's photos` — not an exotic filename — came out as `'Dad'\''s photos'`,
which PowerShell will not parse.

`posix_quote` and `windows_quote` now exist separately, selected by `cfg`, and
**both are compiled and tested on every platform**. That is the point rather
than a detail: a rule that only compiles on Windows is a rule nobody here
checks, and the test asserts among other things that the two never agree on
`Dad's photos`.

`cmd.exe` is deliberately not served. It has no single quoting at all, so no one
form can satisfy both shells; PowerShell is what the shipped installer is
written in and what a modern Windows terminal opens.

**The function had to be renamed.** `powershell_quote` tripped
`no_shell_strings.rs`, whose denylist contains that word. That guard is a blunt
source scan **on purpose** — its own header says so, because what it prevents is
somebody adding a second way to spawn a process years from now. The right
response to a false positive from a guard like that is to move, not to widen the
guard. It is `windows_quote`, and the doc comment names the shell freely because
`code_only` strips `//`-prefixed lines.

#### `-like "*$InstallDir*"` is not a PATH lookup

`install.ps1` decided whether its folder was already on PATH by substring. Two
failures, and the first one is silent:

```
PATH contains …\spoonstill\bin-old
InstallDir is  …\spoonstill\bin
  -> "already on PATH"  -> the real folder is never added
  -> `still` is not found after a successful install
```

And `-like` reads `[` and `]` in its pattern as a character class, so a user
folder containing either would never match itself. PATH is a list, and it is
split on `;`, trimmed, and compared entry by entry now.

`Copy-Item … -Force` straight onto the live `still.exe` also truncates it first,
so a copy that fails part-way leaves the operator with neither the build they
had nor the one they asked for. Both installers stage beside and then replace —
the same rule as D-119 and D-120.

#### What was run, and what was not

There is **no PowerShell on this machine**, so `install.ps1` is reviewed and not
executed. Said plainly rather than implied. What was run: the Unix installer's
staged replacement, where the old build keeps working while the new one is
staged and then swaps in one step; and the PATH comparison as a shell stand-in
for the same rule, which reproduces the `bin-old` false positive exactly. What
guards the rest is a test asserting the two wrong shapes have not come back —
the substring test and the in-place copy — because a file nothing can execute
here is a file that otherwise rots unwatched.

### D-129 — Eighteen warnings nobody read become one gate that fails · Accepted

Raised 2026-08-30 by audit. Its numbers reproduce exactly: 516 crates, **zero
vulnerabilities**, 18 warnings — 17 unmaintained and 1 unsound. The finding was
not that any of them is dangerous; it was that nothing in this repository
recorded having looked, and nothing would notice a nineteenth.

#### The triage, which is the actual work

The audit guessed "much of the GTK/glib group is Linux-only through Tauri". It
is, and here it is per target, from
`cargo tree --target <triple> -e normal -i <crate>`:

| | macOS | Windows | Linux |
|---|---|---|---|
| gtk, glib, atk, gdk\* (11 crates, incl. the one **unsound**) | absent | absent | present |
| proc-macro-error | absent | absent | present (build only) |
| unic-\* (5 crates) | present | present | present |
| ttf-parser | present | present | present |

Spoonstill ships macOS and Windows and no Linux build — five `target:` entries
in `release.yml`, none of them Linux. So **twelve of the eighteen, including the
only unsound advisory, are not in anything an operator can download.** That is
worth stating precisely rather than as a shrug: it is not that they do not
matter, it is that they do not reach a shipped binary *today*, and the day a
Linux target is added the file that says so is wrong until it is re-read.

Six do ship. Five `unic-*` reach the **window only**, through
`urlpattern -> tauri-utils`. The sixth is the one that describes a risk actually
carried: **`ttf-parser`, through `fontdue`, in the CLI and the window, on every
platform** — it draws every burned-in subtitle (D-106).

And there is nothing to upgrade to. crates.io's newest `ttf-parser` on
2026-08-30 is **0.25.1**, exactly what `Cargo.lock` holds: the crate is
unmaintained *at its latest release*. So the remediations are replacing
`fontdue` or vendoring, and neither is worth doing for an unmaintained flag with
no advisory behind it. What would change that — a vulnerability against it, or
`fontdue` itself going quiet — is what the review date exists to look for.

#### The list is only worth having if something reads it

`.cargo/audit.toml` carries the eighteen, each annotated with which shipped
target it reaches, and a review date. CI runs `cargo audit --deny warnings` in
its own job, because it is the one check here that can fail without a line of
our code changing — an advisory published this morning breaks it, which is the
point.

That inverts what the audit found: eighteen warnings nobody reads become
**zero** warnings and a build that stops on the nineteenth. Verified by removing
`ttf-parser`'s entry, where `--deny warnings` exits 1 and names it.

A test asserts the file keeps its shape — a review date, a bound, and a comment
beside every silenced id. An unexplained `RUSTSEC-` line in that file is exactly
what the file exists to prevent, and it also asserts CI still runs the thing,
because an ignore list nothing consults is decoration.

### D-130 — The caption rasterizer is measured, and then it is fast · Accepted

Raised 2026-08-30 by audit, which asked for benchmarks rather than asserting a
problem. The benchmark found one, and it is worse at 4K than anyone had guessed
— which matters now, because D-114 has just made 4K the largest size this
renders.

Milliseconds per cue, release build, one line of the author's own narration:

```
             1080p   4K
  classic     28.5   336.5
  boxed        1.3     4.6
  band         1.6     5.8
  card        33.9   238.1
  punch       41.3   604.3
  minimal     14.4   107.2
```

**Six hundred milliseconds for one cue.** The two themes that cost nothing —
`boxed` and `band` — are the two with no outline and no shadow, which names the
culprits exactly. And `punch` going 41 ms to 604 ms is 14.6x for a 4x area:
cost was growing with the **fourth power of the resolution**, because both hot
loops scale with the frame *and* with a radius that is itself a fraction of the
frame.

#### Both were the same shape of mistake

`Mask::dilate` built the disc as a list of ~pi*r^2 offsets and walked all of
them for every pixel: `O(area * r^2)`. But a disc is the union of its rows, and
each row is an interval — so dilating by a disc is the maximum over row offsets
of a **one-dimensional** dilation, and a 1-D dilation is `O(1)` per pixel with a
sliding-window maximum. `O(area * r)`.

`Mask::box_blur` was already separable but re-added all `2r+1` samples per
pixel. Consecutive windows differ by one sample at each end, so the sum carries
across: `O(area)` per pass.

Together:

```
             1080p          4K
  classic     28.5 ->  7.6   336.5 ->  47.3    7.1x
  card        33.9 ->  3.7   238.1 ->  19.1   12.5x
  punch       41.3 ->  9.7   604.3 ->  61.7    9.8x
  minimal     14.4 ->  1.8   107.2 ->   7.9   13.6x
```

At the design point — 500 scenes, two cues each, 4K, `punch` — that is ten
minutes of drawing text becoming one.

#### The output is identical, and that is the whole risk

An optimisation to a rasterizer is worthless if it changes a pixel, and nothing
about a shadow being one shade different would be noticed until two builds were
compared. So it is asserted three ways rather than reasoned about:

- The **original implementations are kept in the tests** as the definition of
  right, and the new ones are asserted equal to them across a dot, the four
  edges, a diagonal of greys, an empty band, and radii from 0 to 20 — including
  radii wider than the mask, where a window runs entirely off the data.
- The border rule is preserved deliberately: samples off the end count as zero
  and the divisor stays `2r+1`, so shadows fade into the border exactly as
  before. That is arguably not the *best* rule; changing it is a different
  decision from this one.
- End to end, a three-scene film rendered with `punch` — which uses both — is
  **byte-identical** before and after, with only those two functions swapped.

#### What the benchmark also settled

`CLAUDE.md` recorded the subtitle cost at 1080p as "about 5%". Re-measured on
the author's ten-scene project: `punch` 17.17 s against 16.79 s with subtitles
off, and `card` 16.36 s against 17.32 s — the heaviest theme came out *faster*
than none. **At 1080p the cost is now inside run-to-run noise**, and the honest
statement is that it cannot be measured end to end rather than that it is some
particular percentage. 4K is where the per-cue numbers still matter, and they
are recorded above.

`caption_bench.rs` is `#[ignore]`d, like the live TTS suite: it measures and
prints a table rather than asserting a threshold, because a timing assertion on
a shared CI runner is a test that fails for reasons that are not defects.

### D-131 — Coverage went where the defects were · Accepted

The last item of the 2026-08-30 audit, and the one that is a measurement rather
than a defect. Re-run after everything above, with `cargo llvm-cov`:

```
                                    audit    now
  TOTAL (lines)                    75.09%  77.35%
  crates/spoonstill-app/film.rs    42.91%  61.05%
  apps/desktop/src/main.rs         10.03%  18.10%
  crates/spoonstill-media/concat.rs 35.66%  35.66%
  crates/spoonstill-media/audio.rs  51.00%  51.00%
```

The shape of that is the point, and it is not a flattering-numbers exercise:
**the two files that moved are the two this work touched, and the two that did
not move are the two it never went near.** `film.rs` gained eighteen points
because D-107 through D-110, D-112 and D-115 all live there; the window gained
eight for the same reason. `concat.rs` and `media/audio.rs` are exactly where
they were, and saying so is more useful than an average.

`spoonstill-cli/main.rs` went **down**, 18.46% to 17.46%, because D-124 and
D-109 added surface — `still licences` and `--keep-cache` — whose printing paths
nothing exercises. A number that only moves upward is a number being managed.

#### The eight tests the audit asked for exist

It listed the cases that should have caught these defects in CI. All of them do
now, and each was run against the unfixed code first:

| asked for | where it lives |
|---|---|
| changed same-duration narration | gate 4b (D-107) |
| output symlink escape | `film.rs` (D-112) |
| duplicate convention files | `rows.rs` (D-111) |
| case-only stem pairing | `rows.rs` (D-111) |
| same cache key requested concurrently | gate 4c (D-108) |
| forced lock ownership | gate 5 (D-113) |
| close during render | `apps/desktop` (D-115) |
| filesystem failure during renumber | `arrange.rs` (D-121) |
| filesystem failure during copy | `ingest.rs` (D-120) |

#### What is deliberately still open

- **No coverage threshold in CI.** A number with a gate on it becomes a number
  people satisfy; the audit's own advice was to spend effort on orchestration,
  filesystem failure and shutdown rather than on more small pure-function tests,
  and a percentage gate pushes the other way.
- **The shell gates stay macOS-only.** Windows CI runs `cargo test --workspace`,
  which includes the integration suites that render real media through real
  FFmpeg — `segment_integrity`, `subtitles`, `motion_matrix`. What it does not
  run is `m1-gates.sh` and `m2-gates.sh`, which want `shasum`, `seq -w` and
  friends. That is the existing note in `ci.yml` — the Rust tests build their own
  fixtures "precisely so that this job does not need bash" — and it is still the
  right trade.
- **No GUI automation**, so D-115's close-during-render handler and D-127's
  bound commands are unit-tested at the seam and not clicked. Both decisions say
  so in their own text.

### D-132 — Windows is checked by compiling for Windows, not by reading the code · Accepted

Decided 2026-08-30, immediately after D-107..D-131, while checking that the
audit's own work was safe to publish. Two defects, both on the platform D-071
puts in scope and nothing here has ever run, and **both found the same way**:
by adding the target to the pinned toolchain and building against it.

```
rustup target add x86_64-pc-windows-msvc
RUSTFLAGS="-D warnings" cargo check --target x86_64-pc-windows-msvc --all-targets \
  -p spoonstill-core -p spoonstill-media -p spoonstill-state \
  -p spoonstill-tts -p spoonstill-app -p spoonstill-cli
```

That is thirty seconds of machine time and it is the check this project did not
have. `apps/desktop` is excluded because `tauri-winres` needs `llvm-rc` to
compile a Windows resource file and this machine has no such linker — a host
limitation, not a code one, and the reason the exclusion is by crate rather
than by silencing anything.

#### `posix_quote` was dead code on Windows, and CI denies warnings

D-128 split `shell_quote` into two dialects and put
`#[cfg_attr(not(windows), allow(dead_code))]` on `windows_quote` so the POSIX
machine everyone develops on would not warn about the half it never calls. The
symmetric exemption was never written. On Windows `shell_quote` never reaches
`posix_quote`, so the lib build has it as dead code — and `ci.yml` sets
`RUSTFLAGS: -D warnings` for every job.

**This had never failed because it had never been pushed**: `posix_quote` is
introduced by 82cae5e, which was still local. The next push would have failed
the Windows leg on a lint, in a commit whose own decision text says both
dialects are *"compiled and tested on every platform"* — true of the tests,
which name both functions directly, and false of the library.

The fix is one attribute and its reason. What makes it worth a decision is the
generalisation: **an exemption written for one platform makes a claim true on
one platform.** D-128 wanted both dialects compiled everywhere; that is now
what happens, and the command above is what says so.

#### `titleBarStyle: "Overlay"` is macOS-only, and 82px of the title bar knew it

`.titlebar` carried `padding: 0 12px 0 82px`, and the comment above it is
honest about why: *"the traffic lights are the system's, overlaid — hence the
82px."* Traffic lights are overlaid because `tauri.conf.json` asks for
`titleBarStyle: "Overlay"`.

Checked in the pinned runtime rather than assumed — `plan/tauri`, and
`tauri-runtime-wry/src/lib.rs:1123`:

```rust
  #[cfg(target_os = "macos")]
  fn title_bar_style(mut self, style: TitleBarStyle) -> Self {
```

So on Windows the setting is ignored **without a word**, the window keeps its
native title bar, and the 82px becomes an empty indent under a bar we did not
ask for, with the app mark floating in the middle of the strip. Exactly D-088's
shape: a macOS assumption that a webview accepts silently, on the one platform
nobody here can look at.

`app.js` now writes the platform onto the root element and the stylesheet gives
the padding back where there are no traffic lights to reserve it for. Three
things about that, each of which was a choice:

- **It is JavaScript, not an inline `<script>`.** The CSP is
  `script-src 'self'` (D-083), which forbids one. The cost is that the
  attribute is absent for the moment before the module runs.
- **The rule is written positively — `[data-os="windows"]`, not
  `:not([data-os="macos"])`.** The negated form matches during that moment, so
  every macOS launch would flash the mark under the traffic lights. **Absent
  means macOS**, which is what the file already assumed, so that machine is
  pixel-identical to before this decision.
- **Windows keeps its native title bar** rather than gaining a drawn one.
  Custom minimize/maximize/close buttons are a bigger change than the defect
  justifies, and a strip under a native title bar is an ordinary toolbar.

`ui_contract.rs` asserts all three — that `app.js` still sets the attribute,
that the stylesheet still has the Windows rule, and that the rule has not been
rewritten into its negated form. It fails against each of the three states it
forbids. It also needed `css_code_only`, a `/* … */` stripper, because the
first version of the test failed on the comment explaining which selector not
to use.

#### And a third, which only the Windows runner could find

The cross-compile above is a `cargo check`. It does not *run* anything, so it
caught both defects above and was blind to this one:
`display_quoting_survives_a_hostile_filename` asserted the POSIX escape
`'\''` against the output of `shell_quote`, which is the platform-dependent
one. On Windows that returns the doubled form and the test failed — on the
first Windows CI leg that ever executed it, because the dead-code lint above
had been failing the job before any test ran.

The dialects themselves were never the problem: D-128's own
`an_embedded_apostrophe_is_escaped_the_way_each_shell_reads_it` checks
`posix_quote` **and** `windows_quote` directly, on every platform, and it
passed throughout. What was missing is that a test going through the
*platform-dependent* function has to expect the platform's answer. It now
picks the escape with `cfg!(windows)` and asserts the whole quoted run rather
than the absence of a fragment — the old form would also have been satisfied by
a bug that simply dropped the dangerous text.

So the honest ordering is: **compiling for Windows catches lints and type
errors; only the Windows runner catches a wrong expectation.** Both are cheap,
and neither substitutes for the other.

#### The limit, stated

The title bar is still not *seen*. The compile is real, the contract test is
real, and the Windows job now runs the whole suite green — but what proves a
title bar is a Windows machine, and there is still not one, consistent with
D-071 and with D-131's note that GUI automation does not exist here. What has
changed is that compiling for Windows is written down as a pre-release step,
and that the Windows CI leg is known to have actually executed the test suite
rather than dying on a lint before it started.

### D-133 — The release page is five downloads and one list · Accepted

Decided 2026-08-30, from the author looking at the v0.1.4 release page and
saying that a lot of it *"might make a less technical person confuse"*.

Fourteen rows. Six of them were files nobody downloads:

```
spoonstill-macOS.dmg                    6.23 MB
spoonstill-macOS.dmg.sha256               87 B
spoonstill-Windows-Installer.exe        2.32 MB
spoonstill-Windows-Installer.exe.sha256   99 B
spoonstill-Windows-Installer.msi        3.47 MB
spoonstill-Windows-Installer.msi.sha256   99 B
…
```

A `.sha256` twin after every asset **doubles the list without answering the one
question the reader has**, which is *which file do I click*. And the `.msi` is
a second Windows installer for the same application — a question put to the
person downloading that they have no way to answer, and that D-098 says should
never have been theirs to answer.

Two changes, and one thing deliberately not changed.

#### One `SHA256SUMS.txt`, made where the verifying already happened

The build jobs still compute a `.sha256` per asset, and the publish gate still
verifies every one of them against the file it names before undrafting. **That
check is the one that catches a corrupted upload and it is untouched** — it
matters that the sum is computed by the job that built the binary rather than
by whatever last touched it. What changed is what survives: after verifying,
the gate concatenates the sums into `SHA256SUMS.txt`, uploads it, and deletes
the twins.

Order is load-bearing. The upload happens **before** the deletion, so a failure
between the two leaves a release with too many checksums rather than none.

Both installers read the one file and pick out their own line. A name that is
**not** in the list is a failure, not a skip — a check that passes by finding
nothing to check is not a check. `install.sh` greps the line and pipes it to
`shasum -c -`; `install.ps1` splits each line and compares the name exactly,
so `still-Windows.zip` cannot be satisfied by a longer name that ends in it.
Verified locally against a fake release: a good asset passes, a tampered one is
refused, and an unlisted one is refused.

#### The `.msi` is gone

Removed from `tauri.conf.json`'s bundle targets, from the workflow's collect
step, and from the release notes. NSIS's `.exe` installs the same application
and is the one a person double-clicks. An `.msi` is for deploying across an
estate, which is not this product — and building one nobody collects would be
a silent cost.

Result: **six rows instead of fourteen** — five downloads, one list, and the
two source archives GitHub attaches on its own and does not let anyone remove.

#### The publish job leaves the checkout, so it names the repository

Cutting v0.1.5 built all six binaries and then failed to publish them:

```
failed to run git: fatal: not a git repository (or any of the parent directories): .git
```

`gh` works out which repository it means by asking `git`, and the step
verifies checksums inside `mktemp -d` on purpose — a downloaded asset must not
be confusable with a built one. From that directory `git` has nothing to
answer with, and the first `gh release download` dies.

**The cause is older than this decision.** D-125 added the
download-and-verify block, and it had never executed: v0.1.4 was built from a
commit before it existed, and the gate it replaced counted assets without
fetching any. So the first tag that reached the new code was the first tag to
find the bug — with six green build legs above it, which is exactly the shape
that makes it look like the publish step is at fault rather than the working
directory.

`GH_REPO: ${{ github.repository }}` on the step is the fix: naming the
repository outright is what makes it independent of where it runs. A test
asserts both halves — that the step sets `GH_REPO`, **and** that it still uses
`mktemp -d`, because if the verification ever moves back into the checkout then
`GH_REPO` is no longer what makes this work and the test would otherwise sit
there claiming a reason that had stopped being true.

#### And the fold itself welded two assets together

v0.1.5 published, and its `SHA256SUMS.txt` had **four lines for five assets**:

```
fe227e6b…  still-Windows.zip2e5aade4…  still-macOS-AppleSilicon.tar.gz
```

The Windows packaging step wrote its checksum with `-NoNewline`, so the file
had no line terminator and `cat` ran the next asset's row onto the end of it.
Effect, with both binaries perfectly good and only the manifest wrong:
`still-Windows.zip` was no longer findable, so **`install.ps1` refused to
install at all**, and `still-macOS-AppleSilicon.tar.gz` matched a three-field
line and **failed its checksum** — the two most likely machines.

This is D-122's defect exactly — *"three header lines, two welded onto other
rows"* — in a different file, four decisions later. Writing a row without
terminating it is the same mistake whether the file is a log or a manifest.

It survived the publish job's own verification because that loop checks each
`.sha256` **individually**, and every one of them is valid alone. Only the
concatenation was broken, and nothing looked at the concatenation.

`-NoNewline` was not simply wrong, which is why it was there: dropping it makes
`Out-File` end the line with **CRLF**, and `shasum -c` on macOS would then hunt
for a filename ending in `\r`. The newline is written explicitly as `` `n ``.

Three defences, because the producer is a PowerShell step on a platform nobody
here runs: it writes an explicit newline; the fold uses `awk 1`, which
re-terminates every record, so a file arriving unterminated becomes its own
line rather than joining another; and the result is **counted and shaped** —
one line per asset, two fields each — before it is uploaded.

**Reproduced before fixing, and the reproduction needed the runner's locale.**
On macOS the glob folds case and `still-Windows.zip.sha256` sorts last, so
nothing follows it and the weld does not happen; under `LC_ALL=C`, which is the
Ubuntu runner, it sorts before `still-macOS-*` and the bug appears — four
lines, the same welded row. The fold produces five clean lines and the new
guard rejects the old output.

#### What did not change

The verification. It would have been easy to compute the sums in the publish
job from what it downloaded, which would have made this a smaller diff and
quietly deleted the property D-125 added: a checksum computed after the upload
proves the file matches itself. The sums are still made where the binary is.

`release_assets.rs` grew two tests, because all of this is spread across a
workflow, two shell scripts and a JSON file, none of which type-check against
each other. One asserts the gate still makes the file **and** still deletes the
twins — the second is the one that fails silently, since a release with the
extra files works perfectly and is merely the thing this decision removed. The
other asserts nothing anywhere mentions a `.msi`, in either direction: a dead
reference or a returning bundle target both fail it.

> **Amended 2026-11-30 by D-218:** five downloads, one list, **and two files
> the app reads** — `updater-macOS.app.tar.gz` and `updater.json`, named for
> what reads them and sorted below everything a person would click. The two
> signatures are folded into `updater.json` and deleted, as the checksums are
> folded into `SHA256SUMS.txt`.

### D-134 — The README opens with a real render, and it is generated · Accepted

Decided 2026-08-30, from an outside read of the repository as a portfolio
piece: the architecture and the testing are stronger than the *presentation*,
and the first thing missing is that **nothing on the page shows the program
working**. A renderer whose README has no render is asking to be taken on
trust.

So `assets/demo/render.gif` sits under the badges: four scenes, fifteen
seconds, motion, cuts on the spoken line, and captions burned in.

Three things about it, each of which was the decision:

- **It is a real render.** `make demo` runs `still render --subtitles boxed`
  through the same filter chain, the same caption rasterizer and the same
  concat every operator gets. It is not a mock-up, and it cannot drift from
  what the program does without the command that rebuilds it failing.
- **The stills are generated, not photographed.** `scripts/gen-demo.py`
  describes them — a graded ground, a ring off centre, a few rules — the same
  way `gen-brand.py` describes the logo (D-079). The author's own photographs
  are their work rather than this repository's, and stock photography would be
  showing off someone else's picture. These show what the program *does to* a
  picture, which is the thing being demonstrated.
- **640px, 10fps, 96 colours, 3.4 MB.** Measured against 720px (6.2 MB, too
  heavy to sit at the top of a page) and 560px (2.0 MB, where the burned
  caption starts to break down). The caption is the one detail that has to
  survive the palette, because it is the feature the frame is proving.

The demo is deliberately **not** in `make gates` and not in CI. It needs the
network for the voice service, and a gate that fails because a provider is
having an afternoon is a gate people learn to ignore (the reasoning D-094
already applies to `tts-live`).

#### The two neighbouring suggestions that were not taken

The same outside read asked for a licence and a desktop end-to-end test. Both
are refused **here** because both are already decided elsewhere, and this file
outranks a review:

- **A licence is D-062 and it is the author's to choose.** It is entangled with
  the FFmpeg question — an LGPL build has to exist before the shipped binary's
  terms can be stated — and picking one to make a page look finished is exactly
  the kind of decision this file exists to stop being made in passing.
  `THIRD-PARTY-NOTICES.md` and `still licences` already cover what ships inside
  the binary (D-124); what is undecided is spoonstill's own terms, and the
  README says so.
- **A desktop end-to-end test is D-131's stated omission**, not an oversight.
  There is no GUI automation in this project, D-115 and D-127 are tested at the
  seam and say so in their own text, and `ui_contract.rs` covers the two joints
  that fail silently. Adding a single clicked flow would be the least valuable
  test in the suite and the most fragile.

---

## Reference repositories

### D-080 — A project is made and filled by the program, not by the operator's file manager · Accepted

Decided 2026-08-26, implemented in `spoonstill_app::ingest`, reachable as
`still new` / `still add` and as the window's only two verbs.

**The problem this fixes was ours.** D-050 pairs `001.jpg` with `001.wav` by
stem, and D-056 makes a bare folder of images a valid project. Both are right.
But the operator's camera produces `IMG_2931.HEIC` and their recorder produces
`Voice 014.m4a`, so the price of those rules was that they renamed 120 files by
hand before anything would render — twenty to forty minutes for a sixty-scene
film. We deleted the timeline and handed back a filing job. Against a video
editor that is not a 2–3x saving, which is the bar the author set on the day
this was decided.

So the convention is ours to satisfy. The operator hands over whatever they
have, in any order, and the program names it:

1. **Photos sort naturally and become `001`, `002`, …** — natural, so `IMG_2`
   precedes `IMG_10`. Numbering continues from the highest already present, so
   a second drop appends.
2. **A recording or a script pairs by stem first, then by position.** If they
   wrote `IMG_2931.txt` next to `IMG_2931.HEIC` they have already stated the
   pairing, and guessing again could only get it wrong. Whatever is left over
   falls into the photos that matched nothing, in order.
3. **Copy, never move.** The sources are someone's photo library. A tool that
   empties it because they dropped the wrong folder is a tool they use once.
4. **Never overwrite.** There is no input to ingest that can destroy a file.
5. **Nothing unusable is fatal.** A `.DS_Store`, a README, a PDF: skipped and
   counted, because they dropped a folder, not a curated list.
6. **Nothing writes `project.yaml`.** An absent settings file is a valid
   project and every default works (D-056), so writing one would put a file in
   the folder the operator did not ask for and that the renderer is otherwise
   forbidden to touch (D-013).

A dropped *folder* contributes the media directly inside it and does not
recurse: a dropped home directory must not enumerate a hundred thousand files,
and a photo folder with `thumbnails/` must not import every thumbnail as a
scene.

**More recordings than photos is reported, not truncated.** It means the
operator is missing photos, and silently dropping the tail would produce a film
that ends early with no explanation.

The pairing is a guess, and D-051's grid is where a guess gets caught: every
row is on screen before a frame is encoded.

### D-081 — TTS sits above the process boundary, and Edge TTS is a subprocess · Accepted

Decided 2026-08-26, implemented in `spoonstill-tts`.

D-010's layering said `media`, `tts` and `state` were peers. That was wrong the
moment a provider needed to run a program: `spoonstill-tts` would have had to
grow its own spawn site, and `spoonstill_media::command` is *the one place a
process is spawned* (D-011) — argument vectors, timeouts, retained stderr, a
paste-ready command line for the bundle. Duplicating that to preserve a layer
diagram would have been the diagram winning over the rule it exists to serve.

So `spoonstill-tts` moves to its own layer above `media`, and
`spoonstill-cli/tests/architecture.rs` enforces the new direction:

```text
cli -> app -> tts -> {media, state} -> core
```

`app` still reaches `tts` only through its trait, and the CLI and the shell
reach it only through `spoonstill_app::tts` — neither may name the crate.

**Edge TTS is the `edge-tts` command line tool, not a Rust client.** D-023
already decided what Edge TTS *is* here: the internal and development
provider, never load-bearing in a sold build, because it speaks to a
reverse-engineered endpoint. That endpoint has an anti-abuse token derived from
a clock skew and a shared secret, and it moves. Reimplementing it in Rust means
owning a protocol whose specification is "whatever Edge does this month" and
shipping a build that stops working on a Tuesday. `edge-tts` tracks those
changes and is already installed on the machines that want this provider.

**The text goes in a file, never in an argument.** `--file`, never `--text`,
for three reasons in increasing order of importance: a paragraph can exceed the
argument length limit; arguments are visible to every process through `ps`; and
**the command line is logged** (D-016) and lands in the bundle the operator
sends us. Their script is their content. The only reliable way to keep it out of
our diagnostics is for it never to be an argument.

A provider that speaks HTTP itself, as ElevenLabs will, implements the same
trait and needs none of this.

**The provider's raw output is cached beside the normalized artifact.** The key
is `hash(text, provider, voice, settings, profile)` with every field
length-prefixed — without that, `voice="ab", text="c"` and `voice="a",
text="bc"` would hash alike and share one artifact. A normalization profile that
changes (D-075) must re-normalize every line; it must never re-speak one,
because with BYOK that is the operator's money.

### D-082 — The default provider is the one that works, and a chosen voice is an override · Accepted

Decided 2026-08-26.

D-023 makes the default differ by distribution — Edge internally, ElevenLabs in
a sold build. There is still no build flag, and `edge` is the only provider
that exists, so `DEFAULT_PROVIDER` is `edge`: a project that says nothing gets
the voice service this build can actually reach, rather than a name that fails
on its first spoken scene. When ElevenLabs lands, this constant is where the
distribution switch goes.

**A voice picked in the window is an override for that run.** `project.yaml` is
an input and the renderer never writes to it (D-013), so `--voice` /
`--provider` and the window's picker rewrite the loaded model before the cache
key is computed — switching voices is a cache miss, as it must be, and
switching back is a hit. An operator who wants it to stick writes it into
`project.yaml` themselves, which is also the only way it survives into someone
else's checkout.

### D-083 — The window is five tabs over one review grid, and it can write a scene's words · Accepted

Decided 2026-08-26, against the author's design brief and canvas
(`~/Downloads/Desktop application redesign`), implemented in `apps/desktop/ui`.

**Shape.** A native title bar with the project name; five tabs — Project,
Scenes, Render, Runs, Settings — and one primary action. Scenes is the app: a
dense grid with a sticky header, filter chips that are also counts, a search
box, and a status bar that never scrolls away. Density over whitespace, because
the operator is scanning 500 rows and not browsing six cards.

**A scene's narration is editable, in the grid.** This is the one thing the
window writes into the operator's folder, and it writes `NNN.txt` — their
words, in their file, because they typed them. It is not the renderer writing
state; that is what `.spoonstill/` is for (D-013). Emptying the cell removes
the file and the scene goes back to being silent, which is a real state and not
an error (D-050). **Manifest mode refuses the edit**: there the CSV is the
source of truth and a `.txt` written beside it would manufacture exactly the
two-sources-disagree conflict D-056 rejects.

Without this the window had no way to reach TTS at all — a spoken scene could
only exist if the operator had already made a `.txt` in a file manager, which
is the same filing job D-080 exists to delete.

**A duration is a dash until it is measured.** The grid shows a declared length
for a silent scene and nothing for the other two until the render resolves them
(D-021). A plausible estimate in that column would be the one number in the
window that was a guess.

**The palette is copied from the canvas, not interpreted from it.** The token
block at the top of `styles.css` is the canvas's own, cryptic names and all, so
that the next revision of the canvas is a paste rather than a translation;
every rule below it uses a semantic alias and never a raw `--1` or `--l`.

That block records an agreement reached twice independently. The canvas's first
version set a **blue** accent for the primary action and a blue-grey neutral
ramp (hue 255). This build shipped the mark's warm ink instead, because D-079
says the window carries no colour that is not a failure or a warning. The
author's updated canvas then removed the blue itself — `--a` now equals `--1`,
and the neutrals moved to hue 60–75, the mark's own grey. Colour in this window
means a failure, a warning, or money already spent, and nothing else.

**`spoonstill-desktop DIR` opens that folder.** A file manager's "Open With"
passes a path that way, and it means the window can be driven from a terminal
like every other part of this program — the useful converse of D-010's rule
that the CLI must be able to do everything the window can.

**Nothing in the webview names a path to open.** `open_film` and
`reveal_project` take no arguments and read the paths from Rust-side state. The
capability file therefore grants no filesystem scope and no opener scope at
all. This replaced a real bug: `opener:allow-open-path` enables the command
*without* a scope, so every path was denied and both buttons did nothing,
silently. Thumbnails work the same way — the asset protocol's scope is empty in
the config and granted to one directory when a project is opened.

**Not built yet, from the brief:** the scene detail panel with the motion-path
diagram and single-scene preview (D-053), the pre-render confirmation showing
cached-versus-billed counts, run history as *runs* rather than log lines
(M3 owns the state database that makes a run a record), recent projects on the
launch screen, and grid virtualization — 500 rows of DOM is fine, 5000 is not.

### D-084 — Every scene is levelled, and only a provider's padding is trimmed · Accepted

Decided 2026-08-26 from a full test of a two-scene Edge TTS film, implemented
in `spoonstill_media::audio`.

**Three defects, found by measuring the output rather than by watching it.**

**1. Nothing set the loudness.** `normalize` resampled to 48 kHz stereo and
stopped, so a film's level was whatever each source happened to be: the measured
Edge TTS lines came out at **-23.2 and -25.0 LUFS**, and a phone recording would
have arrived beside them ten decibels louder. At n=500 that is not polish, it is
the operator riding a volume knob scene by scene, or re-doing the film.

Every artifact is now brought to **-16 LUFS**, ceiling **-1.5 dBTP**, by a
**single measured linear gain** — one `loudnorm` analysis pass for the numbers,
then `volume=NdB`. Not `loudnorm`'s own single-pass mode, which reaches the
target by compressing: that changes how a voice sounds and makes the result
depend on FFmpeg's version, and D-077 requires byte-identical reruns.

Linear gain has a consequence worth stating rather than hiding: **a file whose
peaks are already high cannot reach -16 without clipping, so it does not get
there.** The recorded lines had a 17 dB crest factor, so the peak ceiling
allowed +4.88 dB of the +7.22 dB the target wanted, and the film landed at
-18.8 LUFS. That is the honest ceiling for gain that does not touch a sample's
shape. Getting the last three decibels means a limiter, which is a V1.1 decision
with the music bed, not something to smuggle in here.

The gain is clamped to ±24 dB. Without the clamp, a recording made with the
microphone muted — the classic mistake — arrives as 40 dB of amplified hiss at
full volume in a film about to be delivered.

**2. Every spoken scene carried the provider's padding.** Edge TTS pads each
line with about **0.24 s of silence before and 0.35 s after**, so every cut
landed roughly six tenths of a second after the speech stopped. Over 500 scenes
that is five minutes of dead air nobody chose.

Synthesized speech is now trimmed to `tts.trim_head` (default 0.10 s) and
`tts.trim_tail` (default 0.25 s). The settings say how much padding to **keep**,
so a provider that already pads by less is left alone rather than having silence
invented for it; a negative value keeps everything.

**A recording the operator supplied is never trimmed.** Their padding is a
decision and the provider's is an artifact — trimming the former is the "we
fixed this for you" behaviour plan.md §M2 rules out. Internal pauses are never
touched by either: only a silence that starts at the beginning or runs to the
end is padding.

**3. Changing the normalization made us pay to speak the line again.** The raw
provider output was stored at the normalized artifact's path with a different
extension, and that path's key included the normalization profile. So bumping
the profile — or the loudness target, or the trim — moved the raw file's name
too, the miss went all the way back to the provider, and with BYOK that is the
operator's money for audio we already had.

There are now **two keys**: `hash(text, provider, voice, settings)` names the
raw speech, and `hash(that, trim, profile)` names the normalized artifact.
Proven rather than asserted: changing `tts.trim_tail` and re-rendering wrote two
new `.wav`s and left both `.spoken` files untouched, timestamps and all.

**What this cost.** Two FFmpeg runs per unique audio instead of one, plus an
`ffprobe` when trimming — all sub-second, all behind the content cache, so it is
paid once per line ever rather than once per render.

### D-085 — The window's navigation is a rail, and the two render decisions are screens of their own · Accepted

Decided 2026-08-26, from the author's report on the D-083 window, implemented
in `apps/desktop`. It supersedes D-083's tab row and its Settings tab; the rest
of D-083 stands.

**Three complaints, one cause.** The report was: *"where can I change the voice
like a different voice of Edge"*, *"there is no option to see where to save the
file and what folder and what name"*, and *"why can I see Scenes Render Runs
and Settings [like that] — it is difficult to navigate around"*. All three are
the same defect. The window presented itself as a **viewer of a folder** when
the operator uses it as a **maker of a film**, and the two questions that get
asked before every single render — *in whose voice* and *to what file* — had no
home. One was a bare text box on the fifth tab that wanted `en-GB-RyanNeural`
typed from memory; the other was nowhere at all, because `project.yaml`'s
`output:` was displayed as a fact and never as a control.

**A vertical rail, and every destination at full ink.** The pill row put five
unselected tabs at `--2` on a dark ground, and it was read as five disabled
buttons beside one live one. Selection is now carried by a filled ground, a
left bar and weight; contrast is not spent on it. The rail also has room for
what the pill row had none of: a label per destination, the two standing
answers under them, and the primary action at the foot of the same column, so
setting up a render and starting one are one object.

**Voice is a screen.** Provider status, the whole catalogue, a language filter,
a gender filter, a search box, and the chosen voice said once and said large.
Every row auditions on click. **An audition is not a render**: it speaks one
short line through the same cache and the same normalization a scene gets
(D-084), so it sounds like the film will sound and hearing it twice costs
nothing — which is the difference between comparing six voices and settling for
the first one that worked. `spoonstill_app::audio::preview` is that call, and
it is in the app crate rather than the shell, because the shell owns no
business logic (D-010).

**Output is a screen.** A file name, a folder, a Browse button, and the joined
absolute path shown live. **The join happens in Rust** (`resolve_output`),
because a webview that concatenates a folder and a name is a webview that can
be made to concatenate `../..` — the same reasoning as D-052 and D-054. It
refuses a name carrying a separator, a leading dot or a `..`, refuses a folder
that is not there, and adds `.mp4` to a bare name because a film is an MP4
(D-078) and the operator who typed `holiday` did not mean a file their player
will not open. Refusal happens as the box is typed in, not forty minutes into a
render (D-002).

**Both are overrides for one run.** `project.yaml` is an input and this program
never writes to it (D-013). The window's own choices live in the window's own
storage, keyed by project folder, so they survive a reload without becoming a
fact about the project — an operator who wants a voice to stick writes it into
`project.yaml`, which is also the only way it survives into someone else's
checkout (D-082).

**One CSP line was load-bearing.** The audition plays through the asset
protocol, and `media-src` was absent from the policy — so it fell back to
`default-src 'self'` and every audition would have been blocked silently. The
artifact is also granted to the webview file by file rather than by directory:
it is a file the command just produced inside `.spoonstill/`, not a path the
frontend named.

**And one CSS bug that read as a broken button.** `button:hover:not(:disabled)`
outranks `button.primary` on specificity, so the primary action turned dark
grey under the pointer — it looked disabled at the exact moment it was being
aimed at. Restated explicitly. This shipped in D-083 and nobody saw it, which is
the argument for driving the real HTML in a browser rather than reading it.

**Settings is gone.** Everything it held was either a control that belongs on
Voice or Output, or a fact that belongs on Project. A tab whose content is
"things we could not place" is a tab that gets opened by accident.

### D-086 — Home is the operator's projects; a project is the rail · Accepted

Decided 2026-08-26 from a second round of the author's own use of the D-085
window, implemented in `apps/desktop`. It supersedes D-085's Project tab and
D-083's start screen.

**What was reported, verbatim in substance.** *"Here I cannot click on
project"*; *"if this is the home screen there is no need for render button,
Scenes, Output and all — this is not what we needed"*; *"create a proper home
screen where all the projects are there, and then inside the project we have
voice, settings, scenes and render"*; and, of the language filter, *"this is not
clear which is why it is hard to navigate around"*.

**The window had one level where the operator has two.** It was built as a
viewer of *one folder*: it opened on a start screen with two verbs, and the only
route to a project made yesterday was the folder dialog and the operator's own
memory of where they put it. So the Project tab tried to be a home screen from
inside a project, and failed at it — it restated the folder, the film, the
geometry and the voice, all of which the title bar, the rail and Output already
say, and not one line of it did anything when clicked.

**Home is now the projects.** Every folder that has been opened, newest first,
with the path written `~/Downloads/test` and how long ago. Clicking one opens
it. The list is Rust's, kept in the OS config directory — *which projects has
this person opened* is not a fact about any one of them, so it does not go under
a `.spoonstill/` (D-013 governs machine state **for a project**; this is machine
state for the operator). It is written inside `validate_project` rather than by
its own command, so there is no way to open a project and have it not appear.

**A project that has moved is shown and marked, never dropped.** Struck through,
labelled "moved or deleted", with a Forget button. A list that silently loses a
row is a program that appears to have lost the work; forgetting is the
operator's verb, and it removes a line from a list and never a folder from a
disk.

**Settings is app-level and lives on home.** Whether the voice service is
reachable and how to install it if not (D-002), which voice it falls back to,
the theme, and what the program is. The per-project Settings tab D-083 shipped
is gone: everything in it was either a control that belongs on Voice or Output
(D-085) or a fact that belongs beside the thing it describes. A tab whose
contents are "what we could not place" gets opened by accident and never on
purpose.

**"default" is not an answer to "whose voice will I hear".** `tts.voice`
defaults to the literal string `default`, and the window showed that word.
`Provider` gains `default_voice()`, Edge returns its named default, and every
surface now resolves it — the rail, the Voice screen and Settings all say
"Ava · English (United States)". This is a trait method rather than a constant
read in the shell because the shell must not know a provider's internals
(D-010), and because ElevenLabs will answer it differently.

**A locale code is not a language.** The filter listed `af-ZA, am-ET, ar-AE, …`
in the provider's own order, so the screen opened on Afrikaans and the operator
auditioned `af-ZA-WillemNeural` while looking for English. Names now come from
the platform's `Intl.DisplayNames` — no shipped table to go stale — and they are
built **from the tag's parts**, not from the whole tag. Asked for `en-GB` whole,
the platform answers "British English", which files the English voices under A,
B and I; built from its parts it reads "English (United Kingdom)", and every
English sits together. The list is sorted by that name, the code stays visible
beside it because it is what goes in `project.yaml`, and the filter **opens on a
language the operator can read** — the project's own voice decides it, failing
that the one this machine is set to.

Every voice row now reads `Ryan · English (United Kingdom) · Male ·
en-GB-RyanNeural`, in that order: the name they choose by, the language they
filter by, and the id the renderer needs, last.

**What this cost, and what it did not.** Three commands (`recent_projects`,
`forget_project`, and the `default_voice` the status already carried) and one
screen. It did not cost a state database: the list is a JSON file of at most
thirty entries, and M3's `state.db` is per project and stays that way.

### D-060 — `editly` reviewed: reject the architecture, adopt three specifics · Accepted

`plan/editly` **is checked out** (`master` / `dc46674052ea`, 100 files, ~4,900
source lines, MIT). Every prior document says it is missing and unreviewed;
`refergit.md` §2 and §9 are stale on this point.

The reconciliation's premise was also wrong. It called editly "declarative
JSON → ffmpeg, Ken Burns already implemented" and the highest-value reference
for filter graphs. It is not an FFmpeg-filter tool at all: it renders every
frame in Node with fabric/canvas/GL and pipes raw RGBA to
`ffmpeg -f rawvideo -pix_fmt rgba -i -` (`src/index.ts:224-256`). Its Ken Burns
is canvas scaling (`src/util.ts:138-162`), not `zoompan`.

Reject the frame-server architecture for V1: it needs a JS canvas/GL runtime in
the shipping product, renders the whole video in one process with no per-scene
segments — so no resume, contradicting D-042 — and its pan range is a
resolution-blind magic number (`range = zoomAmount * 1000` px).

Adopt: (a) its declarative JSON config shape as prior art for `project.yaml`;
(b) `src/audio.ts` — the `atrim`/`adelay`/`apad`/`amix` mixdown and `loudnorm`
handling is the cleanest local reference for the V1.1 music bed;
(c) `src/easings.ts` — three easing functions, trivially portable to Rust.

Note the frame-server approach is the correct answer if motion ever needs to
exceed what FFmpeg filters express. It is a V2+ escape hatch, recorded here so
it is not rediscovered from scratch.

### D-061 — Remotion: concepts only, and the checkout can go · Accepted

No Remotion runtime, renderer, Player, or Studio in V1; custom commercial
licence; do not copy implementation code. Its useful ideas — motion as a pure
function of scene-local progress, centralized FPS/duration/dimensions, explicit
clamping, transition overlap modelled in duration math — fit in a paragraph and
are already captured in D-030…D-035.

That is 1.2 GB of the workspace, ~70 % of `plan/`, for a paragraph.
Recommend deleting the checkout. Not done unprompted — it is the author's disk.

### D-062 — Licensing boundary · Accepted

Patterns are not permission to copy code.

- `lossless-cut` is **GPL-2.0-only**. Study behaviour and UX; copying
  implementation into a proprietary-capable product is a licensing decision, not
  a code-review one.
- Remotion: custom commercial licence. See D-061.
- MIT/Apache reference code still needs attribution when copied.
- **The FFmpeg binary is the live risk.** This machine's ffmpeg is Homebrew
  8.0.1 built `--enable-gpl --enable-version3` — fine for development,
  **not shippable with a proprietary product**. Before any release, build or
  source an LGPL FFmpeg, and record the exact source, build flags, enabled
  codecs, and notices.

---

## Resolved from the Open list

> These arrived as questions for the author and have been answered. Kept
> together so the answer is as easy to find as the question was.

### D-070 — 16:9, 9:16 and 1:1 are all V1 · Accepted

Was Open with a recorded default of "yes, V1". **Implemented at M1 as the
default, and the default is now the decision.**

The marginal cost was as predicted — test-matrix breadth, not new code. D-034's
cover-fit into the prescale canvas is aspect-agnostic, so all three ratios come
out of one code path, and `spoonstill_core::geometry::Aspect` derives the
dimensions from a single short-edge parameter: 1080 gives 1920x1080, 1080x1920
and 1080x1080, which are the three sizes an operator actually names.

All three are covered in `motion_matrix` against landscape, portrait and square
sources, and all three are reachable from the CLI.

### D-071 — Cross-platform from M1; the numbers are still macOS-only · Accepted

Decided by the author 2026-08-26: *"whatever you are making should be compatible
for both mac and windows."* This supersedes the recorded default of
"macOS-first through M3".

What that means concretely, and what it does not:

**In force from M1 — the code is cross-platform by construction.**

- Paths are `Path`/`OsStr` end to end; no argument is ever built as a `String`.
- Graceful cancellation is `q` on FFmpeg's stdin, not a signal. There is no
  portable way to send SIGINT to a child on Windows, so the portable mechanism
  is the only mechanism — used on both platforms rather than as a fallback.
- Ctrl-C goes through `ctrlc`, which covers Windows console control events. A
  hand-rolled handler would need `unsafe`, which the workspace forbids.
- `fs::rename` replaces silently on Unix and **fails** on Windows when the
  destination exists, so the atomic move removes the destination first.
- `CREATE_NO_WINDOW` on every child, so no console flashes.
- Test media is built in Rust, not by `scripts/gen-fixtures.sh` — the test suite
  does not depend on bash.
- The Windows CI job is enabled.

**Not in force, and not to be claimed.** Nothing in this project has yet been
*run* on Windows, and every number in `ffmpeg-findings.md` is macOS arm64. Peak
RSS, encoder behaviour and path handling all still need measuring there
(`ffmpeg-findings.md` §8). Packaging, signing and an LGPL Windows FFmpeg build
(D-062) remain M4 work. "Compiles and is written correctly for Windows" is what
is true today; "verified on Windows" is not, until CI has run green there.

---

## Open — do not guess

### D-072 — Captions in M-scope? · Open, and its default is superseded by D-106

Default was: **SRT in V1.1**, not V1 — the text is already present so it is
nearly free. **That default no longer holds.** D-106 burns subtitles into the
picture, which is what was asked for and what a sidecar `.srt` cannot do at the
places a film gets posted. A sidecar file is still worth having one day and is
still nearly free; it is now an addition to D-106 rather than the plan.

What remains genuinely Open here is **word-level karaoke** via Edge TTS word
boundaries — a real differentiator for this genre, V1.1+, and dependent on
D-023's internal build. D-106's cue timings are proportional to character count
precisely because word boundaries are the thing we do not have, and a supplied
recording does not have them at all.

**2026-11-29: the sidecar file is D-214**, and so is the half of the timing
question that did not need a provider — a cue now changes on the pauses in its
own narration, recorded or spoken. What stays open here is word-by-word
highlighting, which still wants the provider's word boundaries.

### D-073 — Project name is `spoonstill`; binary is `still` · Accepted

Decided by the author 2026-08-24, re-confirmed 2026-08-26. Neither `vidio` nor
`kenburns-batch`: both were rejected in the naming session
(`vidio` reads as a misspelling of "video" and collides with a large Indonesian
streaming service; `kenburns-batch` is a description, not a name, and borrows a
living person's name).

```
crates/spoonstill-core      apps/desktop  (M4+)
       spoonstill-media     binary:  still
       spoonstill-tts       state:   .spoonstill/state.db
       spoonstill-state     project: project.yaml (unchanged)
       spoonstill-app
       spoonstill-cli
```

The long name is the product, the repo, and the crates. The **command is
`still`** — five characters, because that is what gets typed a hundred times a
day. Crate names and binary names are independent, so `still` being taken on
crates.io is irrelevant: `spoonstill-cli` produces a binary named `still`.

Availability verified 2026-08-26: `spoonstill` free on crates.io and npm;
`still` free as a local binary name. `strip` is **not** free — it is real at
`/usr/bin/strip` (binutils) — which is why the short command is `still`.

> **Provenance, because this decision was lost once.** The author chose
> `spoonstill` in session `96be93ed` on 2026-08-24 ("lets go with this if there
> is no error: spoonstill"). That session then replied "your final answer:
> **stillstrip**", contradicting the author's own words, and stopped without
> recording anything — which is why this entry sat Open with `vidio` as its
> default for two days while the folder, all four documents, and D-013's state
> directory carried a name nobody had chosen. The lesson is D-073's real
> content: **a decision that is not written into this file did not happen.**

The workspace directory is still `vidio/` and renaming it is the author's call;
nothing in the build depends on it (D-013's constant is the only coupling).

### D-135 — A lock whose failure is tolerated is a lock that was never taken · Accepted

Decided 2026-08-30, from the Windows CI leg failing on `master` at the commit
`v0.1.5` was cut from. The failing test was D-122's own:

```
test runs::tests::concurrent_writers_produce_one_header_and_whole_rows ... FAILED
assertion `left == right` failed: more than one header — two writers both
thought the file was new
```

**It is a race, not a regression.** `runs.rs` has not changed since D-122
landed, and the same commit range passed the Windows leg twice (runs
`33300757792`, `33301401098`) and failed it once (`33301841728`). Code that
passes twice and fails once is not code that broke; it is code that was always
wrong and usually got away with it.

**The mechanism, from the pinned toolchain's own source rather than memory.**
`append_line` opened the log with `.create(true).append(true)`. In
`library/std/src/sys/fs/windows.rs`, `get_access_mode` maps that to
`(false, _, true, None) => FILE_GENERIC_WRITE & !FILE_WRITE_DATA` — a handle
carrying neither `GENERIC_READ` nor `FILE_WRITE_DATA`. `File::lock` is
`LockFileEx`, which requires one of them, and `std::fs::File::lock`'s own
documentation says so in as many words:

> On Windows, locking a file will fail if the file is opened only for append.
> To lock a file, open it with one of `.read(true)`, `.read(true).append(true)`,
> or `.write(true)`.

So `file.lock()` returned `Err` on **every Windows write this program has ever
made**. D-122's cross-process guarantee — the one case a per-project lock cannot
cover — existed on macOS only, and shipped in v0.1.1 through v0.1.5.

**What actually hid it is the line above the lock**, not the lock:

```rust
// A poisoned or unsupported lock is not a reason to lose the row, so
// failure here falls through to the write rather than returning.
let locked = file.lock().is_ok();
```

That tolerance is right — dropping an operator's log row is worse than a rare
interleave — and it is also why a *permanent, platform-wide* failure produced no
signal. The rule this decision is named for: **a lock whose failure is
survivable must still be a lock whose failure is loud.** Tolerating a failure at
runtime is not the same as never asserting it can succeed.

The fix is one access right — `.read(true)` — extracted into
`open_for_locked_append` so that the new test exercises the handle the program
actually opens rather than a copy of it that can drift.

**D-122's own test comment was wrong, and that is the second finding.** It said:

> It does *not* isolate the lock: with the lock alone removed it still passes,
> because within one process the length check and the single `write_all` are
> enough.

Windows disproved it. With no effective lock, two threads both observe `len == 0`
between the open and the write and both write a header — the reasoning mistook a
check and a write *in sequence* for an atomic one. The test did detect the
missing lock; it just detected it only when the race lost, which is why it took
three CI runs to say so. The comment is corrected in place, because a false
claim about what a test covers is how the next person decides not to look.

**Every other file lock in the tree was checked, and D-113's is correct.** The
render lock in `film.rs` opens `.read(true).write(true)`, which carries
`GENERIC_READ`, so `LockFileEx` succeeds there. The serious lock — the one that
stops two renders corrupting one project — was never affected. It was checked
rather than assumed.

**Stated limit, and it is the same one D-132 records.** Compiling for Windows is
clean both before and after this change: the defect is a runtime access right,
not a type error. `the_log_handle_can_actually_be_locked` is deterministic
rather than racy, so the Windows runner will fail it every time against the old
open options instead of one time in three — but **this machine cannot prove
that**, because `flock` on macOS is happy with an append-only descriptor and the
test passes here either way. The proof is the Windows CI leg.

**Closed 2026-08-30.** Run `33323926750`: the Windows leg is green, and the log
shows `runs::tests::the_log_handle_can_actually_be_locked ... ok` on
`windows-2022`. That is the deterministic half — the handle the program really
opens can now be locked on the platform where it never could. The racy half
passed too, but one green run of a race proves nothing on its own and is not
what this rests on.

### D-136 — The installers are executed, not just shipped · Accepted

Decided 2026-08-30, from an outside read pointing out that `install.ps1` has
never run anywhere. That is exactly true, and worse than it sounds:

- It has never run on this machine, which has **no PowerShell** — D-128 says so
  in as many words and calls the file "reviewed, not run".
- It has never run in CI. Neither has `install.sh`.
- Both are the first thing a stranger executes, and both are executed by being
  **piped straight into a shell**.

So the one piece of this project that reaches a person first is the one piece
that had never been executed at all. Every other line here is covered by 469
tests; these two files were covered by reading.

**Two jobs in `ci.yml`, one per platform.** Each runs the script *from the
checkout* rather than from `raw.githubusercontent`, so a pull request tests its
own change instead of what is already on `master`.

macOS asserts four things, each of them a decision that had no runtime proof:

- the CLI is executable where the script said it put it;
- `still --version` carries the **released** tag — which is D-102 checked from
  the outside, on a downloaded artifact, rather than from the workspace
  manifest D-102 already pins;
- the window was installed;
- `com.apple.quarantine` is **gone** (D-099). That attribute surviving is the
  difference between the app opening and the operator meeting a dialog whose
  brightest button is *Move to Trash*.

Windows asserts the CLI runs and that its folder is on the user PATH **by
whole-entry comparison** — which is D-128's substring bug (`…\spoonstill\bin-old`
counting as `…\spoonstill\bin`, so the real folder was never added and `still`
was not found after an install that reported success) being executed for the
first time since it was fixed.

**These jobs depend on the outside world, deliberately.** They install from the
*latest published release*, so they fail if that release is missing or
malformed. That is the same bargain as the `audit` job (D-129): a check that can
go red without our code changing is a check that is watching something real.
D-098 and D-125 are both about a release that looks complete while every
installer 404s — the publish gate asserts the asset **names**, and nothing until
now asserted that downloading and verifying them actually works.

**Expectations were verified locally before pushing, not guessed** — D-132's
lesson is that compiling catches type errors while only a runner catches a wrong
expectation, and a CI assertion is nothing but an expectation. Checked here
first: `still --version` prints `still 0.1.5`, so matching on the tag with its
`v` stripped is right; `tauri.conf.json`'s `productName` is `spoonstill`, so the
bundle is `spoonstill.app`; and `gh release view --json tagName` returns
`v0.1.5`.

**The first real run found a defect in `install.sh`, which is the whole point.**
The macOS job failed on its first line of network work:

```
==> Installing spoonstill for macOS (aarch64-apple-darwin)
curl: (56) The requested URL returned error: 403
```

403 is the *anonymous* GitHub API rate limit, which is per IP address and
therefore shared with every other job on that runner. But the rate limit is the
occasion, not the defect. The defect is this:

```sh
TAG=$(curl -fsSL "$api" | sed -n 's/.*"tag_name" *: *"\([^"]*\)".*/\1/p' | head -n1)
[ -n "$TAG" ] || die "No published release found at ..."
```

The script runs under `set -euo pipefail`. A `curl -f` that exits non-zero kills
it **at that line**, so the carefully written `die` on the next line could never
print. It was reachable only when curl *succeeded* and returned something
unparseable — which is close to never. Every likely failure (a rate-limited
403, an offline laptop, a repository with no releases, DNS) produced a bare
`curl: (56)` and exit code 56.

That is D-123's rule — *an installer says why it failed* — broken in the
installer's very first network call, and it is the exact failure D-123 was
written about: not a vague diagnosis but a **wrong** one, since the operator is
shown a transport error for what is usually a shared office network.

Reproduced both ways before and after, by pointing `SPOONSTILL_REPO` at a
repository with no releases: the old script prints `curl: (56) ... 404` and
exits 56; the new one names the rate limit, offers
`SPOONSTILL_VERSION=v0.1.5` as the way past it, and exits 1. The failure is now
captured rather than propagated, and an API token is used when one is already in
the environment — nobody installing this needs one, but a CI runner and an
office NAT both do.

`install.ps1` did **not** have this defect and passed on its first execution
ever, which is the other half of the answer: two scripts written to do the same
job, and only running them both showed which one was wrong.

**One hazard is known and left to the runner to answer.** `install.ps1` sets
`$ErrorActionPreference = 'Stop'`, and PowerShell 7.4 defaults
`$PSNativeCommandUseErrorActionPreference` to true, which makes a *native*
command's non-zero exit throw. If `winget` is present on the runner and
`winget install Gyan.FFmpeg` fails, the script may die at a step that is meant
to be advisory — the FFmpeg install is explicitly best-effort, because D-062
and D-012 say FFmpeg is the operator's. If that happens it is a real defect for
real Windows users, not a CI artifact, and the fix belongs in `install.ps1`.
This is written down before the first run rather than after it, so that the
outcome is a test of the prediction.

**The first push of this job failed before any of it ran, and that is the more
useful half of the decision.** The workflow referenced `${{ runner.temp }}` in a
**job-level** `env:`. The `runner` context is not available there — only
`github`, `inputs`, `matrix`, `needs`, `secrets`, `strategy` and `vars` are — so
GitHub rejected the file whole. What that looks like is worth writing down,
because it is nothing like a test failure: **no jobs, no logs, no annotations**,
one red tick, and `gh run view --log-failed` answering *"log not found"*.

From which the rule: **CI cannot check its own syntax.** A workflow GitHub
refuses to parse runs zero jobs, so any validation step placed *inside* the
workflow is exactly the thing that does not execute. This check has to happen
before the push or it does not happen — which makes it the mirror image of
D-129, where the point was to move a check *into* CI.

So `make workflows` is a local target, wired into `make lint`. It fails loudly
when `actionlint` is absent rather than skipping quietly, because a gate that
passes by not looking is D-125's asset count all over again. It was verified the
way everything else here is: the defect was put back, the gate failed and named
the line and the context, and it passed once the defect was removed.

The sharpest detail is that **`actionlint` was already installed on this
machine** when the bad workflow was pushed. The tool was there; nothing ran it.
`.github/` was simply the corner of the tree that no gate covered — the same
observation D-125 made about asset names living in three files nothing
type-checked, one directory over.

**What this does not cover.** The `.msi` is gone (D-133), the DMG's contents are
checked by name and not launched, and no GUI is driven — D-131's stated omission
stands. `make workflows` runs `actionlint -shellcheck=`: the expression and
context analysis is the part that decides whether a workflow can run at all,
while `release.yml`'s four shellcheck notes (`ls | grep`, unquoted globs) are
style in scripts handling asset names we control, and failing the gate on them
would teach people to skip it. It also does not test the *published* one-liner,
which fetches from a mutable `master` URL; that is a separate question and it is
still open.

### D-137 — The exit gates run where the author is not · Accepted

Decided 2026-08-30, from noticing while adding D-136 that `make gates` runs in
**no CI job at all**.

That is a strange gap to have. `README.md` calls `make gates` *"the honest
answer to 'does this work?'"*, `plan.md` defines every milestone's exit by it,
and this file's own instruction to anyone checking the work is to run it first.
29 checks that render real media and assert real properties — and they had only
ever executed on one laptop. D-131's phrasing, *"the shell gates stay
macOS-only"*, reads as though they run on the macOS runner; they ran nowhere.

The two jobs that did exist assert something narrower. `cargo test --workspace`
covers the library and CLI behaviour; the gates cover the promises — frame-exact
output, byte-identical films across `--jobs`, cache invalidation, the render
lock, a Unicode filename surviving the join.

**Measured before wiring it up:** 29/29 green in **2m06** locally, with the
release build and fixture generation inside that. Cheap enough to run on every
push.

**A shallow clone breaks M0's fifth gate, and that was found before pushing
rather than after.** The gate is:

```sh
git log --oneline | tail -1 | grep -q "planning corpus before any code"
```

`actions/checkout` defaults to `fetch-depth: 1`, where that last line is `HEAD`.
Verified with a real `git clone --depth 1` of this repository: the gate's own
command exits 1. The job sets `fetch-depth: 0`.

**`edge-tts` is deliberately not installed on the runner.** M2's gate 7 has two
halves, and the author's machine can only ever exercise one of them. Without a
provider, a written line must make the render **fail and name the missing
tool** — never quietly substitute silence for something a person wrote (D-020).
That half has never been checked by anything but reading, and now it runs on
every push.

**The duplication is deliberate.** M0's gates 2 through 4 are `cargo test`,
`cargo clippy` and `cargo fmt --check`, which the `check` job also runs. A gate
that pointed at another job and assumed it had run would be the same move as
D-125's publish gate counting assets without fetching any.

**Known risk, written down before its first run rather than after.** M1's
cancellation gate starts a render, waits for it to report a frame, then sends
`SIGINT`. If a runner ever completes that render between those two points, the
gate reports *"an interrupted render reported success"* — a timing failure, not
a defect. It has not happened here. If it happens there, the fix is a longer
narration fixture, which the gate's own message already says; it is not to
relax the assertion.

### D-138 — A re-run of an old tag must not become the latest release · Accepted

Decided 2026-08-30. Found because D-136 put the installers in CI, which is the
only reason anyone was watching when this broke.

**The symptom.** Both installer jobs failed within three seconds of each other,
on two different runners with two different HTTP clients, each having
downloaded its own asset successfully and then failing on the same file:

```
==> Downloading still-macOS-AppleSilicon.tar.gz   (100%)
curl: (56) The requested URL returned error: 404
!   Could not download SHA256SUMS.txt. Refusing to install unverified.
```

**The wrong diagnosis, and why it is worth recording.** Two platforms, one file,
the same second, and `SHA256SUMS.txt` returning 200 from this machine a minute
later — that reads exactly like a flaky CDN. The fix drafted for it was
`--retry-all-errors`, which makes curl retry a 404.

Running the installer locally is what killed that theory. The 404 reproduced
**four times out of four**, and the reason was not the file:

```
$ curl -fsSL .../releases/latest | sed -n 's/.*"tag_name": *"\([^"]*\)".*/\1/p'
v0.1.2
```

**The GitHub API's "latest release" was v0.1.2.** Both installers resolve
`/releases/latest`, and v0.1.2 predates D-133 — it has the tarball under the
D-098 names, and it has **no `SHA256SUMS.txt`**, because that file did not exist
until v0.1.5. So the asset downloaded, the checksum list 404'd, and both
installers refused to install unverified. **They were right.** The one-line
install advertised in `README.md` was broken on every platform, and the
installers' own refusal is what made it visible instead of silently installing
a two-versions-old binary.

**The cause.** `release.yml` ended with:

```sh
gh release edit "$TAG" --draft=false --latest
```

unconditional. This workflow runs for whatever tag was pushed, and an **old tag
can be pushed again** — at 17:10:57Z on 2026-08-30 one was, and run
`33324527059` for `v0.1.2` completed successfully and marked *itself* latest.
Every install on every platform broke within the minute. (Not from this
session's pushes: `push.followTags` is unset and `remote.origin` carries no push
refspec, both checked.)

**The fix** makes `--latest` conditional on the tag actually being the greatest
published version, decided by `sort -V` over the published, non-draft,
non-prerelease releases with the tag itself included — so a genuinely new
release still wins. Run against six cases before shipping: the re-run of
v0.1.2 (leaves latest at v0.1.5), a new v0.1.6, a re-run of the current newest,
`v0.1.10` against `v0.1.9`, the first release with nothing published, and a
minor bump.

**The test harness was wrong first, which is its own lesson.** Those six cases
initially reported that re-running v0.1.2 *would* mark it latest — the answer
that would have sent me to rewrite a correct fix. The harness was running under
**zsh**, which does not word-split an unquoted variable; the workflow runs under
bash, which does. The logic was right and the test was lying. Re-run under
`bash`, all six are correct.

**`--retry-all-errors` was therefore not taken, and a 404 is deliberately not
retried.** Both installers retry only genuinely transient classes — 5xx, 408,
429, a refused connection. Retrying the 404 would have turned four fast clean
failures into four slow ones and buried the actual defect underneath a plausible
story about CDNs. **A 404 means the file is not there, which is information.**

**Remediation, done and verified.** `gh release edit v0.1.5 --latest` restores
the pointer; `/releases/latest` returns `v0.1.5` again both authenticated and
anonymous; and `install.sh` was run end to end against the real release,
downloading, verifying the checksum and installing `still 0.1.5`.

**What this does not fix.** The next person to push an old tag re-publishes that
release's assets — the guard stops it stealing *latest*, not from running. And
`README.md` still pipes a script from a mutable `master` URL, which is a
separate open question.

### D-139 — The unmaintained parser was not the risk; the caption band was · Accepted

Decided 2026-08-30, from an outside read naming `ttf-parser` as *"the one
genuine supply-chain exposure in the project"*, sitting *"in the path that
processes operator-supplied text"*, and asking for it to be fuzzed, replaced, or
vendored.

**The premise is wrong, and checking it is what found a real defect.**
`ttf-parser` parses **font files**. Every font here is `include_bytes!`d from
this crate's own assets — three fixed Inter weights, byte-identical in every
build (D-106, D-124). Grepped for a font arriving from anywhere else — a path, a
config key, an environment variable, a project folder — and there is none. A
parser that only ever sees three trusted, compile-time-fixed inputs is a
materially smaller risk than one fed attacker bytes, whatever its maintenance
status. **The operator's text never reaches `ttf-parser` as a font**; it becomes
glyph *lookups* by codepoint.

So the entry in `.cargo/audit.toml` stands as written, with one thing added to
it: the reason the exposure is small, so the next reader does not re-derive it.
Replacing `fontdue` or vendoring it would have bought very little.

**What the operator's text does reach is our own code**, and that is where the
defect was. `render_cue` wraps, shrinks and rasterizes; `cues` splits. A hostile
input suite over six themes and both placements — empty, whitespace, control
characters, D-118's `0x1f`, an unbreakable 1 200-character word, a long URL, CJK
with no spaces, Arabic, Hebrew, ZWJ emoji, combining marks, zero-width joiners,
codepoints Inter has no glyph for, astral-plane text — found this:

```
Classic/Bottom/a whole 256 KiB script: 119420px band at y=0 runs off a 1080px frame
```

**And it is reachable through the documented pipeline, not only by calling the
function.** D-126 permits a script file of 256 KiB and calls it valid. D-106
makes a `.txt` beside a recording that scene's caption. `cues` bounds the
*number* of cues by the scene's duration, so a **short** scene forces the text
into very few, very long ones. Measured, on the real path:

| | before | after |
|---|---|---|
| longest cue | 87 334 chars | 87 334 chars |
| band on a 1080p frame | 1920x**39 839** | 1920x**1053** |
| RGBA for one cue | **291.8 MB** | **7.7 MB** |
| time to draw it | **49 s** | 7.8 s |

Multiplied by `--jobs`, and by three cues a scene. This is **D-114 one layer
down**: there the *output* geometry had no ceiling, and here a geometry
**derived** from it had none. The shrink loop already tries to reach
`style.max_lines` by making the type smaller and gives up at `MIN_SHRINK` —
after which nothing bounded the line count at all.

**The clamp is the frame, not `max_lines`.** Every theme declares two lines, and
enforcing that as a hard cap would silently shorten captions that render three
or four lines today and look correct — a change to films that already exist. The
frame is the honest limit: past it there is nothing to see either way. Verified:
the full suite is green, **including D-130's byte-identical caption assertions**,
so no existing render moved.

**It took two corrections, both from the test rather than from thinking.** The
first clamp ignored the outline, shadow and blur margins and produced a 1094px
band on a 1080px frame. The second ignored `style.margin`, the offset that
pushes the band off the frame edge, and failed only on `Placement::Top` at
y=42. The clamp now mirrors `draw`'s own geometry instead of approximating it.

**The suite was trimmed from 301 s to 31 s**, deliberately: the twelve
theme/placement pairs exist to cover the *shapes* of hostile text, and rendering
the 256 KiB case through all of them cost five minutes for no extra information.
Length has its own test, once. A five-minute test in `make test` is a test people
learn to skip, which is D-134's rule about gates applied to a suite.

**Not claimed.** `ttf-parser` is still unmaintained at its latest release and
still ships in every binary; this decision lowers the estimate of that risk and
explains why, it does not remove it. The review date in `.cargo/audit.toml` is
unchanged. No fuzzer is wired into CI — the suite is a fixed corpus of hostile
shapes, not a fuzzer, and it says so.

### D-140 — Reordering re-renders the film, and the alternative is worse · Accepted

Found 2026-08-30 by using the tool rather than testing it: four photographs off
a camera, four written lines, `still new`, `still render`, then `still move 004 1`
and render again. The second render said:

```
4 narrations from cache, 0 segments reused
```

Nothing about the photographs, the narration, the geometry or the subtitles had
changed. Only the numbers on the files had.

**Why.** `MotionSpec::seeded(project_id, scene_index, content_hash)` puts the
scene's **index** in the seed, so a photograph's Ken Burns move is a function of
where it sits. Demonstrated in `reorder_cost.rs` — one photograph, six
positions:

```
  index 0: pan-up@south-east:0.0800
  index 1: pan-right@east:0.0800
  index 2: pan-up@center:0.0800
  index 3: pan-right@north-east:0.1100
  index 4: zoom-in@south-west:0.1200
  index 5: pan-down@south:0.0800
```

A different move is a different segment, so the cache correctly misses. **Two
costs, and the second is the surprising one:**

1. Moving one scene to the front of a 500-scene film re-encodes all 500. At the
   rate D-108 measured (200 cold scenes in 433 s) that is roughly eighteen
   minutes for one drag — and the window has ↑ ↓ buttons on every row (D-100),
   so this is a cheap gesture with an expensive consequence.
2. **The motion changes on scenes the operator did not touch.** They moved one
   photograph; every other photograph now moves differently. Nothing warns them.

**The obvious fix is refused.** Dropping `scene_index` would make the move a
property of the photograph — reorders free, motion stable, both costs gone. It
would also change the Ken Burns move on **every scene of every film already
made**, which is the exact objection D-118 recorded when it left this same
function alone while fixing the hash beside it. A film that re-renders
differently than it did last week is a worse defect than a slow reorder, and
`--jobs 1` and `--jobs 4` producing byte-identical films (D-077, gate 3) is a
promise this project has already made about reproducibility.

**So it stays, and it is written down instead.** The cost is real, it is
inherent to seeding motion by position, and the next person to reorder 200
scenes and wait deserves to find this entry rather than a mystery.

**What would reopen it:** an operator reordering often enough that the wait is
the tool's main cost, or a decision to version the seed — a `motion_seed: v2`
in `project.yaml` would let new projects take the stable-per-photo behaviour
while every existing film keeps rendering exactly as it always has. That is the
shape of the fix if this is ever worth fixing; it is not a one-line change and
it should not be made as one.

**Fixed at the same time, from the same session of use:** the CLI's render
progress printed `[  1/4] 004`, a *completion* counter immediately before a
scene id, which reads as "004 is the first scene in the film". The film was
always correct — the display was not. This is precisely what D-091 fixed in the
window, where logging completion order "read as a scrambled film", and the CLI
kept the misreading because nobody had rendered a real project and read the
output as a stranger would. It is `[  1/4 done]` now.

### D-141 — A DNS failure reads as a Python exception, and the Voice screen had no button to press · Accepted

Reported 2026-08-31: an operator's Voice screen, with `edge-tts` installed and
`provider_status` reporting Ready, showed this in place of the catalogue:

```
the edge voice service is not usable: could not list its voices after 3 attempts: aiohttp.client_exceptions.ClientConnectorDNSError: Cannot connect to host speech.platform.bing.com:443 ssl:<ssl.SSLContext object at 0x102ca4c40> [nodename nor servname provided, or not known]
```

Checked from a second machine at the same time: `speech.platform.bing.com`
resolved and answered — `dig`, `curl -I` and `python3 -c
"socket.getaddrinfo(...)"` all succeeded, and a bare `curl` got the HTTP 400 the
endpoint correctly returns to a request with no payload. The service was not
down. The reported machine had no route to it at that moment — a fact about
that Mac's network (no connection, a VPN, a firewall, a captive portal), and no
more diagnosable from inside this repository than "check the network on that
Mac" is.

**What was actually a defect here, and it is two things, not one.**
`classify()` already puts `ClientConnectorDNSError` in `TRANSIENT` through its
`"ClientConnector"` marker (D-094), so the three retries and the eventual
`Unavailable` were exactly correct. But:

1. `voices()`'s exhausted-retry message is the raw last line of the Python
   traceback, unmodified, in front of an operator who has never seen `aiohttp`.
   `ssl:<ssl.SSLContext object at 0x102ca4c40>` and `nodename nor servname
   provided` are true statements that tell a non-Python-reader nothing to do.
2. `loadVoices()`'s second `try` block — around `invoke("voices", …)`, which is
   the network call `provider_status` above it does not cover — caught the
   error and printed it as the screen's only state text, with `voice-fix` left
   untouched (hidden, from the fresh-tab default). This is the exact defect
   D-105 was written about — *"the Voice screen shipped with the report and
   without the button"* — recurring in the one branch of that same screen
   D-105's own fix did not reach. `ui_contract.rs`'s
   `every_screen_that_reports_a_missing_tool_can_also_fix_it` stayed green
   throughout, because it asserts the button exists **on the screen**, not that
   every failure path on it draws one — a gap worth naming for whoever
   tightens that test next.

**The fix.** `network_hint()` in `edge.rs` groups the same markers
`classify()`'s `TRANSIENT` list already recognises into what an operator can
do about each, and nothing more than that:

- Never got a socket open — `ClientConnector*`, `ClientProxyConnectionError`,
  `socket.gaierror`, `Temporary failure in name resolution`,
  `ConnectionRefusedError` — "check your internet connection, then any VPN or
  firewall, and try again". This is the reported failure's own bucket.
- A socket opened and then stopped answering — `ServerDisconnected`,
  `ConnectionResetError`, `WebSocketError`, `ssl.SSLError`, `websockets` — the
  same check, a different frame: a VPN or captive portal changing its mind
  mid-request, not an address that was never reachable.
- `TimeoutError` — did not answer in time; same check.
- `429`, `503`, `SkewAdjustmentError`, `UnexpectedResponse`, `UnknownResponse` —
  the service answered and said no for now, which this module's own header
  already explains is what a moved anti-abuse token looks like — wait a moment
  and try again.
- Anything else gets `classify`'s own default restraint: "the voice service
  could not be reached", and no invented cause. Guessing wrong here would be
  D-105's mistake with different words — sending someone to check their Wi-Fi
  for what is actually a rate limit, say.

This build targets macOS and Windows both (D-071), and both markers and hint
are matched on the exception's **class name**, which `edge-tts` — one Python
package, either platform — raises identically on both. Only the operating
system's text *inside* `socket.gaierror` differs (macOS: `nodename nor servname
provided, or not known`; Windows: `getaddrinfo failed`), so both strings are
listed as a second net under the class-name markers rather than the only
signal, and a test pins a Windows-shaped `ClientConnectorDNSError` to the same
bucket as the macOS one that was actually reported.

Both places that build a message from an exhausted `Failure::Transient` —
`speak()`'s and `voices()`'s — now lead with this sentence before the raw
reason, so `still voices`, a failed render, and the diagnostics bundle (D-016)
all read it, not only the window. On the window, `loadVoices()`'s `voices()`
catch now calls `drawFix(el("voice-fix"), …)` exactly as the first `try` block
already does for a missing tool: a short `need` ("Could not load the voice
list."), the full hint-led message behind the same "Technical details"
disclosure a missing tool already uses, and a "Check again" button that reruns
`loadVoices()` without leaving the tab.

**What this does not and cannot fix.** No code change here gives a Mac a route
to `speech.platform.bing.com` it does not have — that is the same honest limit
`how_to_install()` already accepts for a missing binary, extended to a missing
network path. What changed is what the operator is told while that is true, and
what they can press.

Proven by `network_hint_names_a_cause_worth_acting_on` in `edge.rs` — the exact
reported stderr (kept as `DNS_UNREACHABLE`), a refused connection, a dropped
websocket, a timeout, a rate limit, and an unrecognised reason, each checked
against the sentence it should and should not produce — and by the existing
`edge_retry.rs` assertions (`detail.contains("3 times")`,
`detail.contains("Cannot connect to host")`) continuing to pass unchanged,
which is what confirms the raw reason is still in the message and not replaced
by the hint.

### D-142 — Windows spells a path with a prefix FFmpeg cannot read, and the FFmpeg it names is not on the shim path · Accepted

Reported 2026-08-31, from `still render` and the window's Settings screen run on
a Windows machine that had `winget install Gyan.FFmpeg` done exactly as the
missing-tool remedy tells an operator to. Two defects, one root each, both
invisible from macOS and both invisible to a Windows runner that only compiles
and runs `cargo test` (D-132) — because one needs a real project folder joined
end to end and the other needs FFmpeg installed the way winget actually installs
it.

**One — `still render` could not finish. In any project folder.**

Every segment encoded, then the join died at the concat demuxer:

```
still: ffmpeg exited -2
  ... -i '\\?\C:\Users\...\.spoonstill\segments\.concat.txt.partial-...txt' ...
  [in#0] Impossible to open '\\seg-0000-4fd68d806422a9bb.mp4'
  Error opening input: No such file or directory
```

`std::fs::canonicalize` answers on Windows in extended-length form,
`\\?\C:\Users\…`. Rust's own I/O accepts that happily, so the prefix travelled
from `import::load` and `ingest::create_project` through the project model into
the concat list's path without one layer objecting. The concat demuxer resolves
each relative entry against **the list file's own directory**, computed with its
own parser rather than Win32's; handed a `\\?\` path it does not recognise the
prefix, and every `file 'seg-….mp4'` line resolved to `\\seg-….mp4` — a share on
a host that does not exist.

D-040 chose the concat demuxer for the join, so this was not a degraded render.
It was no render, on every project folder, on the platform half the release
table is addressed to. The same prefix was also the visible clue, printed for
days without being read as a symptom: `still validate` announced an operator's
own folder back to them as `\\?\C:\Users\…`.

`path_safety::without_verbatim_prefix` strips the prefix at the four places
`canonicalize` is called in `spoonstill-app` (`import::load`, `import`'s
`RealPath` impl and unlisted-image scan, and `ingest::create_project`). It
refuses to strip where the result would not round-trip — past `MAX_PATH` the
prefix is the only reason the file opens, and a `\\?\Volume{…}` GUID has no
second spelling — because a join that fails is a smaller loss than a project
that cannot be read. On macOS and Linux it is the identity function.

**Two — the FFmpeg search could not see the FFmpeg its own remedy names.**

D-103 and D-104 added winget's shim directory, `WinGet\Links`, to the fallback
search. But `winget install Gyan.FFmpeg` — the exact id `INSTALL_HINT` prints —
publishes **no** shim. It unpacks a versioned build to
`WinGet\Packages\Gyan.FFmpeg_<source>\ffmpeg-<version>-full_build\bin` and
leaves `Links` empty. So an operator who ran precisely the command the error
told them to run still had FFmpeg the search could not find, and Settings kept
offering to install what was already installed.

`tools::winget_ffmpeg_bins` reads `WinGet\Packages`, keeps the entries whose
name starts with `Gyan.FFmpeg`, and offers each one's `<build>\bin` — two
levels, filtered to the one package this project names, sorted, so it stays the
set of directories a *named* install writes to and not a hunt across the disk.
It is added to `package_manager_dirs` right after `WinGet\Links`.

**Proof.** Both defects were reproduced on the current tree first: a six-scene
render exited non-zero at the join with the `\\seg-0000-….mp4` error and wrote
no film, and `still validate` on a machine with FFmpeg under `WinGet\Packages`
reported it "not installed yet". With the fix, the same project renders to an
identical 18.05 s film **both** with FFmpeg on `PATH` and with it only under
`WinGet\Packages` — the second case exercises `winget_ffmpeg_bins` and the join
together. Unit tests: `path_safety`'s `a_verbatim_disk_path_loses_its_prefix`
and the UNC / volume-GUID / past-`MAX_PATH` / plain-path cases beside it, and
`tools`' `a_winget_package_build_of_ffmpeg_is_found_without_a_shim`, which plants
the real `Packages\Gyan.FFmpeg_…\ffmpeg-…\bin\ffmpeg.exe` layout plus one
package that must be ignored.

### D-143 — A size is a name, and the one command that makes a film could not be told one · Accepted

Asked for 2026-09-02: render at 2K and 4K, and render a vertical YouTube Short.
Checking what was already there before building anything found that **most of it
existed and none of it was reachable from the command that makes a film.**

`Aspect` has had all three ratios since D-070, `OutputSpec` has taken any legal
short edge since M1, and `MAX_MACROBLOCKS` (D-114) puts the ceiling at exactly
4K — 32 400 macroblocks against a limit of 36 864, so 3840x2160 was always
going to render and 8K was always going to be refused. The filter chain is
aspect-agnostic by construction (D-034's cover-fit), and the caption rasterizer
sizes every length as a fraction of the frame (D-106), so both scale for free.

What was missing was the way in. `--aspect` and `--short-edge` were on
**`still render-scene`**, which renders one segment; `still render`, the command
an operator actually uses, had neither. Geometry for a film was reachable only
by editing `project.yaml` — and the window, which cannot edit `project.yaml`
(D-013), had no way to ask for it at all. So a person with a folder of
photographs could render one 4K *segment* and no 4K *film*, and could make a
Short only by hand-writing YAML.

**Four things, and only the first is new capability.**

**1. A named size (`Resolution`).** `720p`, `1080p`, `1440p`, `2160p`, with
`2k`, `4k`, `qhd`, `uhd`, `hd`, `fhd` and the bare numbers as aliases. It
resolves to a **short edge** and hands that to `OutputSpec::new`, which keeps
every rule about evenness and 16:9's divisibility by 9 in the one place that has
ever had them. All four named edges satisfy both rules, so every name works in
every aspect — asserted, because a fifth name that did not would be a shortcut
that silently only worked in portrait and square.

The short edge is what gets named because it is the parameter that means one
thing across aspects: "4K" is 3840x2160 lying down and **2160x3840** standing
up, and an operator who has to work that out themselves will get it backwards
once and post a film nobody can watch. `2k` is documented as 2560x1440, which is
the consumer usage; DCI 2K is 2048x1080 and is a different number, so the alias
says which one it is rather than leaving it to be discovered.

**2. The destination is the shape.** `Aspect::parse` now accepts `shorts`,
`short`, `youtube-shorts`, `reel`, `reels`, `tiktok`, `story` and `stories` as
9:16. Nobody making a Short is thinking "nine by sixteen"; they are thinking
about where it is going, and all of those places are one frame. Free, and it is
the half of the request that a ratio flag alone would not have answered.

**3. `still render` takes geometry, as an override.** `--aspect`,
`--resolution`, `--short-edge`, `--fps` — and `--resolution` and `--short-edge`
`conflicts_with` each other, because they are two spellings of one setting and
letting one win silently is the thing D-055 refuses. `project.yaml` gains
`resolution:` on the same terms: naming it *and* `short_edge:` is a `Problem`,
not a precedence rule. Nothing writes to `project.yaml` (D-013), so the same
folder is a landscape film and a 4K Short on two consecutive runs and the
project is unchanged by either.

The override is applied by **replacing `project.settings.output_spec`**, once,
before anything reads it. The spec is read in five places — the segment cache
key, the filter graph, the caption rasterizer, the per-segment profile
assertion, and the film's own assertion — and threading a second one through
would eventually mean a segment cached under one geometry and asserted against
another.

**4. The window can ask.** Two `<select>`s on the Output screen, filled from
`output_formats()`, whose pixel dimensions are computed **in Rust per aspect**
rather than multiplied in the webview — a page that worked out 4K portrait
itself would be a second `OutputSpec` with nothing keeping the two honest
(D-010). Both boxes send what they say, which is a `ui_contract` test, because
D-106's position box drove only the preview for a whole release.

**The cache is already right, and that is worth stating.** `segment_key`
carries `{width}x{height}@{fps}` (D-107's field list), so switching to 4K misses
every segment, switching back hits every one, and D-109's two spare generations
mean flipping between two sizes costs nothing after the first pair of renders.
Verified: a second 4K render of a six-scene project reused all six segments and
produced a **byte-identical** film in 0.69 s.

**One real defect, found by using it rather than by reading it.** The scenes
grid decided its thumbnail crop with

```js
project.geometry.startsWith("1080x1920") ? "portrait" : …
```

— one size of one aspect. A 4K Short showed landscape thumbnails. `ProjectView`
now carries `aspect` and `short_edge` as fields, the grid reads the aspect being
rendered (override included, so choosing 9:16 re-crops the grid immediately),
and a test forbids that pixel string from coming back.

**A second defect, in the same shape as the first.** The Subtitles screen's
preview was drawn at a hardcoded `Aspect::Landscape16x9`, on the reasoning that
the themes are fractions of the frame so any size is a faithful scale model
(D-106). That is true of **scale** and not of **shape**: the same sentence wraps
to two lines at 16:9 and to four in a Short, and the caption covers a different
share of the picture. A landscape preview of a vertical film would be wrong
about legibility, which is the one thing D-106 says that preview exists to be
right about. `subtitles::preview` takes the aspect now, the IPC command passes
it, and choosing a shape redraws the preview.

**Measured here, 2026-09-02**, six scenes, `--jobs 2`, from the `renderable`
fixture — every film exactly 18.054667 s, because geometry changes the pixels
and the narration decides the length (D-021):

| | 16:9 | 9:16 |
|---|---|---|
| 1080p | 1.7 MB (at the fixture's 540) | 5.0 MB |
| 1440p / 2K | 7.4 MB | — |
| 2160p / 4K | 12 MB | 9.5 MB |

A single-scene 4K vertical film with `punch` captions burned in rendered in
4.5 s and the caption band scaled with the frame, as D-106's fractions promise.

**Gate:** M2 gate 7b renders six combinations and probes each one, asserts every
duration is identical, asserts 8K is refused and asserts the two spellings
cannot both be given. M2 is 15 gates; `make gates` is 31.

**Not done, deliberately.** No duration check against a platform's limits — a
YouTube Short is capped at three minutes today and was one minute a year ago,
and a gate that goes stale on someone else's product decision is a gate people
learn to ignore. The aspect names are the ones that are stable: the *frame* is
9:16 whatever the limit becomes.

### D-144 — The render pool is sized against the frame, not just the cores · Accepted

Reported 2026-09-03, from a Windows machine with a GPU: a **small** project at
4K did not fail — it **froze the whole machine**, hard enough that the operator
had to hold the power button. `runs.csv` ends mid-render with four `ffmpeg`
children started 17 ms apart and then nothing: no completion, no error, no
FFmpeg stderr. That silence is the evidence. This code logs a non-zero FFmpeg
exit (it does so six times earlier in the same file), so a missing error line
means the process never got to write one.

**D-076 sized the pool from the core count and its whole table is 1080p.**
D-143 then made 4K reachable from `still render` last night, and nothing
revisited the pool — so `--resolution 4k` kept four workers while asking each
for 2.3x the memory. D-044 required RAM-derived capacity and deferred it to M3.
A frozen machine moved it forward.

**Measured 2026-09-03**, macOS arm64, peak RSS of one FFmpeg child, one scene:

| output | prescale canvas | per worker |
|---|---|---|
| 1280x720 | 3840x2160 | 369 MB |
| 1920x1080 | 5760x3240 | **768 MB** |
| 2560x1440 | 7680x4320 | 1219 MB |
| 3840x2160 | 11520x6480 | **2630 MB** |

The 768 MB is `ffmpeg-findings.md` §10b's 780 MB arrived at by a different
method, which is the reason to believe the other three rows. The cost tracks the
**prescale canvas** (D-032), not the output frame: 4K's canvas is 11520x6480,
four times 1080p's, and that is the whole story.

Aggregate, same eight-scene project, `--jobs 4`: **2.9 GB at 1080p, 6.6 GB at
4K.** On a 24 GB laptop both finish. On 8 GB the second one is the machine.

**The fix is `spoonstill_app::capacity`.** One worker costs
`192 MB + 36 bytes x prescale pixels` — a fit over those four measurements that
sits deliberately **above** every one of them by 5-29%, because over-estimating
costs a worker and under-estimating costs the machine. The base was 128 MB in
the first draft, which cleared 1080p by **0.7 MB**: arithmetically above and
practically equal, so a re-measure at 769 MB would have inverted the rule the
module is built on. A test now demands 2% of real headroom rather than mere
ordering. The automatic pool is the lower
of D-076's core rule and `70% of physical memory / that cost`, floored at one.
`RenderProjectOptions.jobs` became `Option<usize>` to make this possible at all:
the cost of a worker depends on the geometry, and the geometry is not known
until `apply_geometry_override` has run, so a number fixed in `for_project` is a
number chosen before the question was asked.

**It narrows a pool and never widens one.** On an 8 GB machine 1080p still gets
four workers and prints nothing new; only 4K drops, to two. A rule that slowed
every render down would be a worse defect than the one it fixes, so both halves
are asserted.

**An explicit `--jobs` is obeyed and warned about, never overruled** — D-076 says
the flag is not capped in either direction, and an operator who has closed
everything else knows something this rule does not. The warning names the number
to use instead (`try --jobs 2`), and it is emitted **before the pool starts**,
because what it warns about is a machine that stops responding and nothing
printed afterwards would be read.

**`SPOONSTILL_MEMORY_BUDGET_MB` overrides the budget**, and the reason is as
much testing as tuning: `plan_within` and `pressure_within` take the budget as
an argument so the rule can be checked at a size other than the runner's. On
this 24 GB laptop every resolution affords four workers, so a test that called
`plan()` would assert the right property on an input that cannot exhibit the
defect and pass forever — D-116's trap exactly. `a_bigger_frame_never_gets_more_workers`
additionally asserts that the counts it saw were **not all equal**.

**The GPU was the reported suspicion and it is the wrong fix.** Measured at 4K
on the shipped filter chain: filter alone 3.59 s, filter + x264 `medium` 4.19 s,
filter + x264 `ultrafast` 3.64 s. The encoder is **0.6 s of 4.19 s — 14%**, so
D-036's "filter-bound, not encoder-bound" holds at 4K and holds harder than it
did at 1080p. NVENC's ceiling here is a 1.17x speedup and it would reduce memory
by **zero**, because the memory is the prescale canvas inside the CPU filter
graph. Hardware encode stays D-036's opt-in draft; it was never the cause and
would not have prevented the freeze.

**Gate:** M2 gate 7c states an 8 GB machine and asserts that **four workers fit
at 1080p and are warned about at 4K** — obeyed at four, told to try two — plus
that the automatic count never rises with the frame and that a machine too small
for one 4K worker still renders rather than refusing.

**The first version of that gate was wrong, and CI caught it.** It compared the
two *automatic* counts and demanded 4K be strictly lower. That passed on this
ten-core laptop and failed on the macOS runner with
*"4K got 1 workers against 1080p's 1"* — a small runner's core rule yields one
worker for every size, so the machine cannot express the difference and the gate
was failing a fix that worked. **The core count cannot be stated the way the
budget can**, so what is asserted instead is core-independent: the same
*explicit* `--jobs 4` fits at 1080p (3.3 GB) and does not at 4K (11 GB), which is
the defect itself rather than a proxy for it. Verified three ways — it passes
here, it passes with `default_jobs()` forced to 1, and it fails against the
unfixed code with *"four 4K workers on an 8 GB machine did not warn"*.

M2 is 15 gates; `make gates` is 31.

**Not done, deliberately.** The audio pool is untouched — ingest normalization
is short, I/O-bound and holds no canvas, and D-023 says its real ceiling is the
provider's rate limit. And the budget is **total** memory rather than
*available*: available fluctuates second to second, so two runs of one project
would pick different worker counts for reasons the operator cannot see.

### D-145 — A photograph smaller than the frame is a trade, and nothing said it was being made · Accepted

Found 2026-09-02 in the production log (`findings.md` F-13), and it is the first
finding in this project that only real films could produce. **699 of the
author's 741 rendered scenes are 1376x768 stills going into a 1920x1080 frame** —
the whole of chapters 1, 2 and 3-5. D-034's cover-fit enlarges them 1.41x to
cover the frame and the Ken Burns zoom then samples a sub-region, so every
frame of every chapter is roughly a **1.57x upscale**. `still validate`
reported **"no problems"** for all 699, and `still render` printed nothing.

The only sources ever tested at size are the three fixture projects
(1999x1001 up to 4000x3000) — **the stills the author does not use**. That is
why nothing caught it: the fixtures cover the geometry hazards D-033 and D-052
care about and none of them is small.

**D-032 is not reopened.** The prescale canvas is not the culprit: it buys
motion smoothness (300 unique frames of 300 at 3x against 280 at 2x) and earns
that at any source size. What was missing was not a different filter chain, it
was a sentence.

**It is a warning, not an error.** Rendering 768px artwork at 1080p is a
legitimate choice — an operator may want one delivery size across a series
whatever the source — and D-089's rule is that a refusal has to be something
the operator can act on. What they can act on here is the *number*, so the
message carries it: how many stills, out of how many, the frame they are going
into, the smallest still and the scene it belongs to, and **the largest
`--short-edge` at which every scene in the project renders at its own detail**.
Taking that number is one change rather than a search — verified by running it:
a project of two 1376x768 stills and one 4000x3000 warns at 1080p, names
`--short-edge 756`, and renders silently at 756.

**One problem for the project, not one per scene.** 699 identical lines state
one fact 699 times, and the fix is one setting rather than 699 new photographs.
This is `ProblemKind::ToolingMissing`'s reasoning applied to a second case, and
the smallest still is named so the operator can go and look at it. The
tie-break is first-in-render-order, so two runs over one folder print the same
sentence.

**The suggestion is measured in display pixels, and it is per aspect.**
`SourceGeometry::display_width` applies SAR, because that is what D-034
actually scales — an anamorphic 1000x720 at 4:3 covers 1333 pixels of frame and
a stored-width check would call it too small. And `native_short_edge` takes the
aspect, because the frame's shape decides which edge binds: the author's
1376x768 still is **756 landscape and 432 portrait**. Every value it returns is
rounded down to a short edge `OutputSpec::new` accepts — a multiple of 18 for
the two 16:9 shapes, 2 for square — because a message that names a size the
next command refuses is worse than no message. A test asserts that for six
sizes across all three aspects, and asserts the source actually fills the frame
the suggestion produces.

**`--no-probe` warns about nothing**, because it measures nothing. The absence
of a measurement is not a small photograph. This is why the geometry is carried
back through `MediaCheck::check` — which now returns
`Result<Option<SourceGeometry>, String>` — rather than probed a second time: the
probe that decides whether a still is usable already knows how big it is, and
asking again would double the cost of `still validate` to learn something
already in hand.

**The warning follows the geometry override.** D-143 lets one run render at a
different size than `project.yaml` asks for, so `apply_geometry_override`
recomputes this problem after replacing the output spec. A leftover line saying
1920x1080 on a `--resolution 4k` run would name a film nobody asked for, at
exactly the size where the enlargement is worst. Both directions are tested and
both fail against the unfixed code.

**And `still render` prints warnings at all now, which it never did.**
`render_project` counted errors and discarded the whole warning list, so the
one surface most operators use said nothing about an unpaired recording either.
`FilmEvent::Warned` carries each one to both control surfaces, emitted **before
the pool starts** for D-144's reason: a line printed under five minutes of
progress output is a line nobody reads.

**Deliberately not done:** no per-scene marking in the window's scenes grid, and
no accounting for the Ken Burns zoom in the suggested size. The zoom's
enlargement is real (another 1.12x) but it varies by move and applies to a
sub-region rather than the frame, so folding it in would produce a number that
is right for no scene in particular. The question this answers is "is the frame
itself an upscale", which is the one an operator can settle by choosing a size.

### D-146 — A scene needs its own narration, not everybody's · Accepted

From the production log, `findings.md` F-12. `film.rs` ran `resolve_audio` to
completion and only then `render_segments`, and across **4531 rows of the
author's real renders the two phases never once overlapped**:

| run | scenes | wall | audio phase ends | idle share |
|---|---|---|---|---|
| ch 1 | 150 | 319.7 s | 78.0 s | **24%** |
| ch 2 | 100 | 273.6 s | 41.3 s | 15% |
| ch 3 | 100 | 363.8 s | 81.8 s | 22% |
| ch 4 | 129 | 304.6 s | 86.6 s | **28%** |
| ch 5 | 112 | 291.7 s | 64.1 s | 22% |

For 78 seconds of chapter 1, ten cores did nothing while `edge-tts` waited on
the network; then the network sat idle for the 228 seconds of encoding that
followed. **A scene needs only its own narration measured before it can be
planned**, so the barrier was stronger than the dependency it enforced.

**`pool::pipeline` is the new function**, beside `pool::run` and with the same
guarantees: both stages bounded by their own job count, both result vectors in
input order, cancellation stops admission in both (D-045). Stage two starts on
an item the moment that item's stage one finishes. The value from stage one is
*moved* through the hand-off queue and handed back afterwards, so nothing is
cloned and the caller still owns the narrations it asked for.

**D-077 is not threatened, and it is proven rather than argued.**
`plan_scene` is the whole of what decides a segment's identity — the still's
content hash, the scene's index, this run's settings — and none of it can see
which worker ran it or in what order. Measured: the same twelve-scene project
rendered by the code before this change and by the code after it produced
**one byte-identical film** (`sha256` of both: one unique value), and gate 7e
additionally renders one project twice at two different pairs of job counts and
`cmp`s the result.

**Measured, with the network stood in for.** The live service is unusable as a
benchmark — three paired runs came back 22.4/25.1/38.1 s against
15.5/24.3/68.2 s, one of them plainly a D-094 retry. So `edge-tts` was replaced
by a script that sleeps for a fixed time and then answers, which is what a
network *is* from this program's point of view: waiting, not computing. Twelve
scenes, 1.5 s per line, `--jobs 4 --audio-jobs 2`:

| | before | after |
|---|---|---|
| rep 1 | 22.43 s | **14.34 s** |
| rep 2 | 25.07 s | **16.32 s** |
| rep 3 | 23.15 s | **15.03 s** |

**35% faster, three times out of three**, and the event log shows the shape
change directly: twelve `audio` lines then twelve segments before, and the two
interleaved after.

**It costs no memory, and that was measured rather than assumed** — the two
pools now run at the same time, which is exactly the thing D-144 sizes. Peak
resident across every child of the render, twelve scenes at `--jobs 4`:
**2900 MB before, 2904 MB after** at `--audio-jobs 8`, and 2909 vs 2905 at
`--audio-jobs 16`. D-144's reasoning is why: a segment worker holds a prescale
canvas and an audio worker holds nothing, so widening the stage that holds
nothing does not move the peak. The capacity rule is unchanged.

**D-002's pre-flight stays, and stays before both pools.** The whole point of
asking the voice service one question up front is that five hundred scenes
should not discover its absence one process at a time (D-094).

**The trade F-12 named, and what was done about it.** Pipelining spends CPU
that a later network failure throws away: under the old shape a failed narration
at scene 1 was known at the barrier, before a single frame was encoded. So
`pipeline` **stops admitting stage-two work as soon as any stage-one item
fails**. What is *reported* is unchanged — the caller checks the narrations
first, because a scene with no narration has no segment and naming the segment
would name the consequence rather than the cause — and a test asserts that a
failure at index 0 does not encode all fifty other items.

**One thing got better on the way past.** Planning a scene — hashing its still,
seeding its move, deriving its cache key — moved out of a loop above the pool
and into `plan_scene`, called per scene inside it. An unreadable still used to
abort the whole render as a bare `FilmError::Media` with **no scene named**; it
is now one entry in the per-scene failure list, like every other thing that can
go wrong with a scene.

**Gate 7e** renders six spoken scenes with the stand-in and asserts that at
least one narration is reported **after** the first segment. Asserted as an
ordering of events and never as a wall-clock number, which on a shared runner
fails for reasons that are not defects. Run against the code before this
change: *"first segment at line 8, last narration at line 7"* — it does not
overlap, and the gate says so.

**The gate's first version was wrong, and it is worth recording why.** It
copied the project to `overlap-twin` for the byte-identity half, and the two
films differed — correctly, because `project_id` is the **folder name** and it
seeds the Ken Burns move (D-035). The twin now keeps the same basename under a
different parent. A gate that compares two renders of "the same project" has to
mean the same project by the definition the renderer uses.

M2 is 17 gates; `make gates` is 33.

### D-147 — The cache keeps what cost money and sweeps what cost a second · Accepted

`findings.md` F-14, derived from the production log's own `bytes=` and
`narration_s=` fields:

| project | spoken MP3 (irreplaceable) | derived WAV (one local pass) |
|---|---|---|
| image (ch 3-5) | 16.9 MB | 539 MB |
| ch 1 | 5.1 MB | 159 MB |
| ch 2 | 4.4 MB | 137 MB |
| **total** | **26.5 MB** | **861 MB** |

**32:1**, on a network volume, because D-109 swept segments and spared the
audio cache entirely: *"a segment is CPU, a narration is a network call and
under D-014 money."*

**That sentence is right about the spoken layer and does not describe the
derived one.** D-084 already keys them as two layers — the raw provider output
under `hash(text, provider, voice, settings)`, the normalized artifact under its
own key on top — precisely so that changing the loudness target or the trim
re-normalizes every line and re-speaks none. The normalized WAV is therefore one
local FFmpeg pass away from an MP3 that is still sitting beside it. It is CPU,
not money, and D-109's own rule applies to it.

**So the sweep now takes the derived half and never the spoken half.**
`AudioCache::is_derived_name` matches exactly what `path_for` writes — a source
kind, a dash, sixteen hex digits, `.wav` — and refuses `spoken-` explicitly as
well as by extension, because the rule is about what a file *is* and not about
how it happens to be spelled today. Same live-set-plus-two-generations bound as
D-109, same refusal to touch a file we did not write, same `--keep-cache`
override, and the same "only after the join succeeds" placement: a failed or
cancelled render leaves both caches alone.

**One rule, one implementation.** `prune_segments` and `prune_audio` are now two
lines each over a shared `prune`, which takes the ownership predicate as its
only difference. The two caches differed in exactly that; everything else — the
spare budget, newest-first ordering, the litter sweep, the refusal to delete a
stranger's file — was one rule that would have drifted as two copies. The
budget also now counts **distinct** live files rather than entries, because many
scenes resolving to one narration is the ordinary case (D-108) and a duplicate
should not buy extra spares.

**Measured**, eight scenes rendered under six voices, which is six generations
of both layers:

| | derived | spoken |
|---|---|---|
| before (`--keep-cache`) | 70.5 MB, 48 files | 2.25 MB, 48 files |
| after | **35.2 MB, 24 files** | 2.25 MB, **48 files** |

Two things to read there. The 31:1 ratio between the layers reproduces the
author's 32:1 from an independent direction, which is the reason to believe the
861 MB number. And **the spoken count is identical** — six generations of
network calls, every one still on disk. The bound is three generations however
many renders happen, so on a folder rendered eighteen times the saving is most
of it.

**Flipping back is still free**, which is the half that makes the bound
acceptable: re-rendering under a voice from two generations ago reports
`4 narrations from cache, 4 segments reused`. That is asserted, because "keep
only the live set" would also be bounded and would make every flip a
re-normalize.

**A voice audition is derived too, and that is correct.**
`spoonstill_app::audio::preview` writes into the same cache (D-085), so a render
may sweep the normalized half of an audition. It can never sweep the spoken
half, so auditioning that voice again is a local pass and not a call — which is
the same trade this whole decision is.

**Gate 4f** renders four spoken scenes under five voices and asserts all four
properties: the derived half ends at twelve files, the spoken half ends at
**twenty**, flipping back to a recent voice resolves nothing, and a
`holiday.wav` an operator dropped in survives. It uses the voice-service
stand-in D-146 introduced, now a shared `stub_voice_service` helper — `edge-tts`
is deliberately absent from CI (D-137), and a gate that depends on somebody
else's service is a gate that fails on their afternoon. Run with the audio sweep
removed: it fails, 17/18.

M2 is 18 gates; `make gates` is 34.

### D-148 — The log that answers "what went wrong" was written by one command out of fourteen · Accepted

`findings.md` F-15. D-093 built `runs.csv` to be *"the one to open when the
question is 'what went wrong' rather than 'what went wrong in this project'"*.
It was constructed **inside `render_project`** (`film.rs:427`), so that is the
only thing it ever recorded. `still validate`, `new`, `add`, `voices`,
`doctor`, `remove`, `move` and the **entire desktop window** wrote nothing to
it — `apps/desktop/src/main.rs` contained no `record` call at all.

**The consequence is in the file.** It covers 2026-08-31 with **1508 rows**,
and the failure the author reported that day — the wall of Python on the Voice
screen, which became D-141 — left **no trace**. The one thing that went wrong
that week is missing from the file whose whole purpose is holding it.

**Why it happened is worth more than the fix.** The sinks are normally two
`Option`s: a project whose `.spoonstill/` will not open, a machine with no
config directory, an event belonging to no project. D-093's `Tee` composes two
sinks that both *exist*, so expressing that took a `zip`, a `map` and a
four-arm match — eleven lines. Nobody writes eleven lines to log one row, so
there was exactly one call site. **A sink that is awkward to build is a sink
that gets built once.**

`Journal` owns the `Option` pair and implements `Diagnostics` itself, so a
surface asks for one and records into it. `Tee` is **removed**: it had one
caller and that caller is this. Three existing sites got simpler for free —
`render_project`'s eleven lines became two, and `still render-scene` and the
window's voice audition, which each opened the *project* log only, now reach
both sinks as well.

**The rule that stops this being litter.** `Journal::for_surface` opens the
machine index always and the project's own log **only where `.spoonstill/`
already exists**. `FileLog::open` *creates* `.spoonstill/logs/`, and a surface
wrapper runs for every command including the ones that only ask a question:
**asking about a folder is not adopting it**, and `still validate ~/Pictures`
must not leave a state directory behind. A project that has been rendered
already has the directory and gets these rows in its diagnostics bundle too.
Both halves are tested.

**One place, above every command.** `run()` in the CLI derives a stable scope
and the project from the parsed `Command` and wraps `dispatch`, so all fourteen
commands are covered by one wrapper rather than fourteen edits that a fifteenth
command would not inherit. The scope is a `&'static str` match rather than
anything derived from `clap`, because a scope that moved when a help string was
reworded would make a six-month-old `runs.csv` unfilterable.

**Two rows per command in the terminal, one in the window**, and the asymmetry
is deliberate. The `invoked` row is what says a command **started and never
came back** — which is exactly how D-144 was diagnosed, from a log that ended
mid-render with four children started and no completion. A terminal command can
run for an hour and be killed; a window command that never returns leaves an
operator looking at a spinner they will describe in words instead.

**The window records now, which it never did.** Sixteen commands hand their
outcome to `journalled`. Four are exempt **by name, each with a reason** —
`resolve_output`, `subtitle_preview`, `activity_log` and `cancel_render` are
pure, local, and answerable from their arguments, so a row about one would be
noise in a file an operator reads. `ui_contract.rs` scans for every
`#[tauri::command]` returning a `Result` and fails on any that neither
journals nor appears in that list, so the next command added cannot quietly
skip it. Verified by removing `journalled` from `voices`: the test fails.

**Measured, end to end**, with `HOME` redirected so the check writes nowhere
real: `new`, `validate`, `doctor`, `subtitles` and `voices` each produce their
pair of rows; `still validate /nonexistent-folder` produces
`"error","validate",…,"command failed","detail=… is not a project folder"`; a
folder that was only validated gains **no `.spoonstill`**; and a project that
has been rendered carries the same rows in its own JSON Lines. The D-141 shape
was reproduced with a stand-in that fails the way the service failed, and the
sentence the operator saw is now in the file.

**Gate 7f** asserts a project command, a machine-level command and a failure
carrying its message, that the refused folder was not created, and that a
render still writes **both** the wrapper's row and its own detailed events to
**both** sinks — D-093 must not be traded for D-148. `HOME` is redirected into
`$WORK`, which is also why this gate is macOS-only like the rest. Run against
the code before this change: it fails, 18/19.

M2 is 19 gates; `make gates` is 35.

### D-149 — A poll interval is a floor under every child, and one probe at a time is a floor under `still validate` · Accepted

`findings.md` F-08, F-09 and F-10, taken together because they are one number:
**`still validate` over 200 scenes took 11.8 seconds on a ten-core machine**,
and almost none of that was work.

**Measured here, 200 scenes, best of three:**

| | one at a time | eight at a time |
|---|---|---|
| 20 ms fixed poll (shipped before) | **11.82 s** | 1.65 s |
| doubling 1→20 ms | — | 1.62 s |
| proportional (shipped now) | 7.64 s | **1.31 s** |

**9.0x.** Reproduce with a folder of 200 stills and 200 recordings and
`time still validate DIR`.

**F-08 — the poll.** `std::process::Child` has no portable timed wait, so
waiting is a poll, and `POLL_INTERVAL` was a flat 20 ms. Its own comment stated
the premise it failed on: *"the interval is irrelevant against a multi-second
encode."* True of an encode. **`still validate` spawns two `ffprobe` calls per
scene and never touches an encoder**, so a probe that finished in 23 ms was
noticed at 40.

The replacement is not a constant and not a plain doubling. It is
`clamp(waited / 8, 1 ms, 20 ms)` — **a look is never further from the last one
than an eighth of how long this child has already run**, so the latency is
proportional to the wait rather than fixed, which is the actual shape of the
problem: a 25 ms probe and a four-second encode want different intervals and
neither wants a constant. The 20 ms ceiling is kept, because the original
reasoning for it is still right; what changed is that a child now has to
*last* before it pays that price.

**A doubling from 1 ms was tried first and is measurably not enough**: 1, 2, 4,
8, 16 reaches the ceiling after 31 ms of cumulative wait, which is exactly where
a probe lives, so it gives most of the win back — 1.62 s against 1.31 s, 19%
worse, on the same tree.

`waited` is the time the loop has **slept**, not the clock, so the schedule is a
function of how many times it has been asked and is asserted **exactly**. A
timing assertion on a shared runner fails for reasons that are not defects. Two
tests pin the schedule and two pin the behaviour it must not change: a fast
child is still reported exactly, and a child that never exits is still killed
and reported as a timeout (D-045).

**F-08 is a `still validate` fix and not a render fix, and the numbers say so.**
Cold render, 60 scenes, `--jobs 4`: **7.57 s before, 7.50 s after — about 1%**,
which is F-08's own honest estimate and is recorded here so nobody re-derives
it hoping for more.

**F-09 — one probe at a time.** `import::load` resolved rows with a single
`.iter().map()`, two `ffprobe` spawns per row, on a ten-core machine. They are
now run `probe_jobs()` at a time — twice the render pool's default, for the same
reason `--audio-jobs` is: a probe is a short subprocess that spends its life
waiting and holds no prescale canvas, so D-144's memory rule does not reach it.
`MediaCheck` gained a `Sync` bound, on the **trait** rather than the one call
site, so "a check may be asked from several threads at once" is a promise every
implementation makes.

**The blocker F-09 named is not the real one.** It warned that the problem list
must stay deterministic — but `order_by_scene` re-sorts by draft index
afterwards and every problem this stage produces is attributed to a scene, so a
shuffled merge would still *print* in the right order. A test asserting that
would have passed against the broken code: **D-116's trap**. What the merge
really carries is `files`, which is indexed by row and looked up as
`files[index]` to attach an image to a scene — get that out of order and scene 3
renders scene 7's photograph, silently, with no problem reported at all. That is
what is asserted, over forty distinguishable images, and it fails when the merge
is reversed.

**And the concurrency itself is asserted without reading a clock.** A stand-in
check refuses to answer until a second check has arrived: run one at a time, the
first waits for a partner that cannot come until it has finished, and the
deadline expires. Two, not eight, because `probe_jobs()` is derived from the
core count and is **two on a single-core runner** — the smallest machine this
has to hold on. Verified by forcing the pool to one worker: it fails, after
exactly the ten seconds it is willing to wait.

**F-10 — the serial hash — was already fixed, by D-146.** The loop that hashed
every still on one thread before the pool started is gone: `plan_scene` now runs
inside the segment pool, so the stills are hashed `--jobs` at a time and the
plan vector is still in input order because `pool::pipeline` returns it that
way. Recorded here rather than left for the next reader to look for.

**There is deliberately no gate.** What this changes is how long something
takes, and this project's own rule — stated in D-130 and again in D-146 — is
that a wall-clock assertion on a shared runner fails for reasons that are not
defects. The schedule, the ordering and the concurrency are all unit-tested;
the seconds are measured here with the command to reproduce them.

### D-150 — Seven messages that were wrong, and one of them printed in `still --help` · Accepted

`findings.md` F-01 through F-07: seven wrong *messages*, each small, each
independent, none of them producing a wrong film. Taken together because a
message an operator cannot act on is the same class of defect as a wrong number
(D-091's rule), and because seven of them found in one scan says the class was
not being watched.

**F-01 — `still new` counted captions as lines to speak, and contradicted
`still validate` about the same folder.** `Ingested::summary` reported
`scripts.len()`, and since D-106 a `.txt` beside a recording is that scene's
**caption**, not a line to synthesize. So one folder answered two ways:

```
still new:      "4 photos, 1 narration paired, 3 scripts to speak, 1 silent"
still validate: "4 scenes — 2 narrated, 1 supplied, 1 silent"
```

Under D-014's BYOK the ingest report **overstated the bill**. `lines_to_speak`
and `captions` split them by the same rule the renderer uses — a script is a
caption when a recording shares its stem — and the summary names both.
Compounding it, the CLI's `(Some(audio), _)` arm dropped the script from the
printed row, so the operator could not see the caption had arrived at all; the
row now shows the recording **and** the caption.

**F-02 — `error.rs` said "ffmpeg exited" when it was `ffprobe`**, with the
`ffprobe` argv printed on the very next line. A sentence contradicted by its
own evidence. `MediaError::Exit` carries the program now, taken from the path
that was actually launched rather than parsed back out of the shell-quoted
command line.

**F-03 — one problem list, two standards.** A broken photograph got
*"source geometry 0x0 has a zero dimension — the image is unreadable or
truncated"*. A broken recording, three lines from it, got `ffprobe exited 1`,
an argv, and `[mp3 @ 0xabac58000] Failed to find two consecutive MPEG audio
frames.` The difference is not deliberate: a truncated JPEG still *probes*, so
it reaches D-052's mapped sentence, while a broken MP3 makes `ffprobe` exit and
never gets there. A probe that fails now leads with a sentence — *"is not a
recording this can read — it is truncated, or in a format FFmpeg does not
know"* — and the argv and stderr follow it, indented, because D-105's rule is
that a terminal loses nothing. What changed is which of the two is read first.

**Deliberately not done:** the window does not yet fold the technical half
behind a disclosure the way it does for a missing tool. `NotUsableMedia` carries
one string, and splitting it is a model change plus a component; the sentence is
now first in both surfaces, which is the half that was actually wrong.

**F-04 — "is 0 MB of text".** Integer megabytes truncate, so **every** file
between D-126's 256 KiB ceiling and one megabyte reported `0 MB` while being
refused for being too big: *"is 0 MB of text — no scene can hold more than
256 KB of narration"*, a sentence arguing against itself. `human_size` reports
bytes, then KB, then one decimal place of MB, and both sites use it.

**F-05 — six places cited D-099 for the arrange work, which is D-100.** D-099
is Gatekeeper quarantine. Two of the six were doc comments on `still remove`
and `still move`, so **the wrong number printed in `still --help`** and every
operator read it. Six string edits.

The check that follows is honest about its limit. `cited_decisions.rs` scans
every source file and fails on a `D-nnn` that is not a heading in
`decisions.md` — which cannot catch D-099-for-D-100, because D-099 exists. What
it catches is the other half of the same mistake, a number that is not a
decision at all, and it also enforces something this project already learned the
hard way: **a decision cited in code must be written in the same commit.** It
failed on this very change until this section existed.

**F-06 — `still diagnostics where` contradicted itself.** The project log's
status block was printed *after* the machine-wide `runs.csv` line, so it read as
belonging to the wrong file:

```
/Users/…/spoonstill/runs.csv   every project, 5078 KB
  (not created yet — it appears on the first render)
```

The block moved above it. The size also goes through `human_bytes` now, and the
"not created yet" line no longer says *"on the first render"*, because since
D-148 it appears the first time the folder is used at all.

**F-07 — `still move` confirmed nothing.** Moving a scene renumbers the files,
so the listing it printed afterwards read `001  001.jpg`, `002  002.jpg`, … —
the one thing the operator wanted confirmed was the one thing it could not
show. `move_to` returns a `Moved` now: the number the scene had, the number it
has, where it went, and the files that travelled. The window's message names
them too, so it can be checked against the grid the operator is looking at.

**None of these changes a film.** They are all messages, and the seven together
are why the class is worth a scan rather than a fix each time one is noticed.

### D-151 — The log recorded what was asked for, not what happened · Accepted

`findings.md` F-16, F-17, F-19 and F-20. Four places where what this program
wrote down was not what it did, three of them in the file D-093 built to answer
*"what went wrong just now"*.

**F-16 — `voice=default` on 200 rows whose own argv says
`--voice en-US-AvaNeural`.** D-086 already settled this: **`default` is not a
voice**, and *"'default' does not answer 'whose voice will I hear'"*. It fixed
every displayed surface and the log never got the same treatment. The truth was
recoverable only because D-081 logs the command line — the row contradicted
itself and the argv was the half that was right.

Fixed by asking the **provider**, not by the caller applying the rule a second
time. `edge::speak` resolves `default` at its line 1104; a caller that repeated
that test would be D-111's defect exactly — one convention implemented twice,
free to disagree. `Spoken` carries a `voice` field now: the voice that actually
spoke, reported by the thing that chose it. The `edge_retry` suite asserts both
directions with its stand-in script — `default` comes back resolved, a named
voice comes back untouched.

**Deliberately not changed:** the cache key still hashes `default` as written.
`DEFAULT_VOICE`'s own comment records why (*"a cache key that hashes 'default'
must mean one voice"*), and re-keying it would re-speak every cached line on
every existing project — under D-014, money — to fix nothing an operator can
see.

**F-17 — "film complete" could not say why a run took the time it did.** It
carried `duration_s`, `scenes` and `frames`. A 112-scene re-render finished in
**9.9 seconds** and the log could not distinguish "the cache did its job" from
"the machine got faster": every performance question asked of this file needed
the render repeated by hand. It now carries `reused_segments`, `reused_audio`,
`spoken` and `freed_bytes`. Measured on a three-scene project: cold reads
`reused_segments=0; reused_audio=0; spoken=3`, and the run after it reads
`reused_segments=3; reused_audio=3; spoken=0`.

**F-19 — nothing in this tree recorded which FFmpeg made a film.** `CLAUDE.md`
claimed **8.0.1**; `still doctor` now says **9.0.1**. The major version moved
underneath this project between two sessions, and **nothing would have noticed
the next one either**: D-041 asserts a strict profile against whatever it finds,
so a new major version passes every gate by construction. That is fine as a
design and useless as a record — a report from a stranger's machine has to say
which build produced it, or D-041 is only confirming a label we wrote ourselves.

`Tools::ffmpeg_version` is one `-version` spawn **per run, not per file**, which
is the same split `Tools::ready` already documents for itself (a stat is on the
path of every validate; a spawn is not). It goes into the run log as
`ffmpeg=9.0.1; ffmpeg_path=…`, and `still doctor` prints it under the tool it
belongs to. `ToolReport::version` is filled **only by `check_all`** — whose two
callers are a person asking what is on this machine — and is `None` from the
per-validate checks, on purpose.

`tools::version_line` is now the **one** implementation, shared with the
diagnostics bundle, which had its own copy. Two answers to "which FFmpeg is
this" is the shape of defect D-126 found in `hash_file` and D-111 found in the
folder scan; there is no reason to keep a third instance of it alive.

**`ffmpeg-findings.md` is not changed.** Its 8.0.1 is correct **as provenance**
— every number in it was measured on that build — and rewriting it would turn a
measurement into a claim. Only the ground-truth line in `CLAUDE.md` was false.

**F-20 — the handoff record was a decision and thirteen tests behind.** D-142,
the Windows fix that matters most to the stated goal, was not in `CLAUDE.md` at
all. It is in the read-before-touching list now, and the counts move with the
work rather than being restated later.

**No gate.** Three of the four are the *content* of a log line, and the fourth
is a document. A gate that asserted the FFmpeg version would fail the day
Homebrew ships 9.0.2, which is not a defect; what was missing was the record,
and the record is now made in three places that a report can be checked
against.

### D-152 — A `README.md` in a folder of photographs was being read aloud · Accepted

`findings.md` F-22. `TEXT_EXTENSIONS` is `["txt", "md"]`, and D-080's importer
pairs **by stem first, then by position**. So `still new proj photos/*` over a
folder that holds a `README.md` — which is most folders — paired it with a
photograph and **spoke it**. Visible in the ingest report, billable under
D-014's BYOK, and easy to miss in a list of thirty rows.

**The harm is the guess, not the extension.** A `.md` whose stem names a still
— `001.md` beside `001.jpg` — is a statement of intent, and projects made by
earlier builds contain exactly that. What was wrong was the *second* pass, where
a leftover file is dropped into whichever still has nothing, in order. That pass
is right for recordings (`IMG_2931.HEIC` and `take-1.wav` is the ordinary case
D-080 exists for) and wrong for a file whose presence in the folder has nothing
to do with the film.

So `POSITIONAL_TEXT_EXTENSIONS` is `["txt"]`, and `assign` takes the predicate
that decides what its second pass may consider. `.md` still pairs by stem; it is
never guessed into a scene.

**Deliberately not "remove `md` from the list".** That was the obvious fix and
it is worse in two ways: a `.md` already sitting in a project would go silent
with no explanation, and the folder scan and the importer share the constant, so
one edit would change two surfaces in a way nobody would see until a film came
out without its words. Both halves are tested — the README is refused, and a
stem-named `.md` still becomes narration.

**And it says so.** A `.md` the importer would not guess about is reported as
`Skipped` with the sentence *"not paired with any photo by name — rename it to
`.txt`, or name it after the photo it belongs to, if it is a line to speak"*.
Silence here would leave an operator wondering where their words went, which is
the same defect one layer along.

Worth recording, because it is the reason nothing is lost: **markdown markup is
spoken literally.** `# Chapter One` reaches the provider as those characters.
`.md` was never a good narration format, so refusing to *guess* at one costs the
operator nothing they would have wanted.

**Measured by running it.** Two photographs, a `README.md` and one `.txt`:

```
001.jpg      photo-a.jpg  +  photo-a.txt (spoken)
002.jpg      photo-b.jpg  +  silent
skipped      README.md — not paired with any photo by name — rename it to `.txt`, …
2 photos, 1 script to speak, 1 silent, 1 skipped
```

Before this, the README was `002.md` and would have been sent to a paid
provider. The test fails against the unfixed rule with *"the README became a
line to speak"*.

**No gate.** This is one rule in the importer with three tests around it — the
refusal, the stem-named `.md`, and the positional `.txt` that must keep working
— and a gate would render a film to assert a pairing decision made before any
FFmpeg runs.

### D-153 — The motion seed is versioned, so a reorder is free and no film already made moves · Accepted

`findings.md` F-21, which is D-140 reopened on the terms D-140 itself set.

**Reproduced first.** Eight scenes, `still move 008 1`, render again:
`8 narrations from cache, **0 segments reused**`. Every scene re-encoded, and
every scene's Ken Burns move changed — the operator touched one row. At the
author's chapter sizes that is about four minutes per drag; at the 500-scene
design point, eighteen.

**D-140 refused the one-line fix and named this as the shape of the right one:**
*"a `motion_seed: v2` in `project.yaml` would let new projects take the
stable-per-photo behaviour while every existing film keeps rendering exactly as
it always has. That is the shape of the fix if this is ever worth fixing; it is
not a one-line change and it should not be made as one."* This is that change.
**The author chose this option over the alternatives**, which were: opt in by
hand, change it for everybody, or leave it.

**`MotionSeed::V1` is frozen.** `MotionSpec::seeded` is untouched and a test
pins the six descriptors D-140 recorded, because a value there changing means
somebody's re-render no longer matches the film they made. Absent means V1, and
absent is every `project.yaml` written before this key existed.

**`MotionSeed::V2` is `project id + occurrence + content hash`** — no scene
index, so a photograph's move is a property of the photograph. `occurrence` is
how many earlier scenes use the same still, and it carries the one thing the
index was genuinely for: D-035's promise that one photograph shown twice does
not move identically both times. Unlike an index it does not change when an
unrelated scene moves past, so the only pair a reorder re-renders is two scenes
that actually swapped places in that photograph's own sequence. It is counted
by resolved **path**, because the content hash is computed inside the pool
(D-146) and re-reading every photograph here would put back the serial pass
D-149 removed.

The seed is tagged `motion-seed-v2`. Without the tag, V2's first occurrence
would hash the same bytes as V1 at scene index 0, so one scene in every film
would be unchanged while the rest moved — a coincidence that reads as a bug in
whichever direction it is noticed.

**The index was in the segment's filename too, and that is the defect one layer
down.** With the motion seed fixed the measurement was *still*
`0 segments reused`: `seg-{index:04}-{key:016x}.mp4` names a file after where a
scene sits, so a moved scene with an unchanged key looked for a name that did
not exist. It is `seg-{key:016x}.mp4` now. The index bought legibility in `ls`
and cost every reorder a full re-encode. Checked before removing it that
`scene_index` reaches nothing in the encoded bytes — in `spoonstill-media` it
appears in three log fields and in one `MotionSpec::seeded` call that only runs
for `still render-scene`, which renders one segment and has no film to order.

**`still new` writes a starter `project.yaml`, and this is the one exception to
"ingest writes no settings file".** It is narrow: nothing here ever touches a
file that already exists, and `add_media` still writes none — D-013's rule is
about the renderer not writing to its own input, and that holds. What is
different about *creating* a project is that there is nothing to overwrite, and
that a folder which says nothing renders under V1 forever, **including folders
made tomorrow**, which would make D-140's cost permanent for projects that did
not exist when it was written. One key, not a template: an absent setting is a
valid setting (D-056), and a scaffold full of commented defaults is a file
somebody edits by accident.

**Measured, and this is the claim the whole decision rests on.** A project with
no `motion_seed:` key, rendered by the build before all of this and by the build
after it, in folders with the **same basename** — because `project_id` is the
basename and it seeds the move, which is the trap gate 7e already fell into
once:

| | |
|---|---|
| old build vs new build, no `motion_seed:` | **byte-identical** |
| same project with `motion_seed: v2` | different, as it must be |
| v2 project, move a scene, re-render | **6 of 6 segments reused** |
| v1 project, move a scene, re-render | 0 reused — unchanged, deliberately |

**One migration cost, and it is one-time and invisible.** A project already
rendered by an older build holds `seg-0007-<key>.mp4` names, so its next render
re-encodes every segment once. The film that comes out is **byte-identical** —
verified — and the old names are matched by `is_our_segment` so D-109 bounds
them as a spare generation rather than leaving litter nothing sweeps. This is
the same trade D-107 and D-118 took, for the same reason.

**Gate 4g** asserts both halves plus the film's length and that `still new`
declares its rule. The v1 half asserts `0 segments reused`, which is asserting
that a documented cost *persists* — deliberately, because it is the promise
being kept. Gate 6's name pattern moved with the segment name; what that gate
is actually for — **no operator spelling anywhere in the segment directory**,
because the concat list is the one text format here — is unchanged.

**And running it found a gate that had been passing by doing nothing.** D-147's
insertion split a two-line `check "…" \` invocation and left
`gate_reuse_checks_length` orphaned on the line below, so for three sessions
**gate 4e reported PASS while running no command at all** — and the orphaned
function then executed at the top level, where its `ls:` errors went to the
terminal outside the harness's capture and were read as noise. D-116's trap, in
the harness rather than in a test. `check` now refuses a call with no command
and says so as a failure; verified by orphaning the function again and watching
it fail. Every `make gates` figure reported between D-147 and here included one
vacuous gate.

Once it ran again it **failed for a second, real reason**: it found its two
segments by globbing `seg-0000-*` and `seg-0001-*`, and the index had just left
the name. It asks each segment how many frames it has now — 60 against 240 —
which needs no filename at all and so survives the next rename. **A gate that
identifies an artifact by its name is coupled to a naming decision it has no
stake in.**

**Not done:** `still render-scene` still seeds V1 unconditionally. It renders
one segment from two named files, has no project to read a setting from and no
order to be stable under; giving it a flag would be a knob with no question
behind it.

### D-154 — M3's goal is met by the content cache; the database is an index, not a resume · Accepted

`findings.md` F-23 says M3 is not started. Before writing a schema, M3's own
exit gates were run against the tree as it stands, on a **500-scene fixture at
1080p** built for the purpose. The result is that the milestone's *goal* is
already met and its *deliverable list* is not — and those are different things.

M3's goal, in its own words: *"A 500-scene project renders, survives being
killed at scene 147, resumes without redoing 146, and re-renders exactly one
scene after a one-word edit."*

**Measured 2026-09-04**, 500 scenes, 1920x1080, `--jobs 4`:

| gate | asked for | measured |
|---|---|---|
| 1 clean run | wall time and peak RSS, recorded | **161 / 151 / 154 s**; peak RSS **2873 MB** |
| 2 kill and resume | *"log shows ~0 re-renders"* | killed at 60 s with **167 of 500** done; resume **reused exactly 167**; film identical to a clean run |
| 3 determinism | byte-identical across a re-run | **three** cold runs, all byte-identical |
| 4 single-scene invalidation | exactly 1 scene re-rendered | one narration edited → **499 of 500 reused** |
| 5 mismatched segment refused | a test | `profile.rs` unit-tests every field, `concat.rs` applies it before the list is written |
| 6 cancellation leaves nothing valid-looking | a test | `cancellation_leaves_no_valid_looking_stub`, plus M1's gate 5 |

**Resume works because the cache is content-addressed, not because anything
remembers.** D-043 keys a segment on its content and every output-affecting
setting, so a killed run leaves 167 finished segments that the next run finds by
asking the same question again. There is nothing to reconcile, nothing to
migrate, and no state to be wrong: `.spoonstill/` is deletable at any point, as
plan.md §M3 itself requires, precisely because it holds no authority.

The four `.partial-` files the kill left behind were swept by D-115's rule after
the join — verified, litter went 4 → 0.

**The first attempt at gate 2 was vacuous, and it is worth writing down why.**
It ran after gate 1 with a warm cache, so the render finished in 14 s and the
`kill -9` at 45 s hit a process that had already exited — then reported
*"500 scenes had finished"* and a clean resume. It looked like a pass. **A
resume gate must start from a cold cache, or it measures nothing**, which is the
same trap gate 4e fell into two decisions ago and the same one D-116 named.
Gate 1's first number was wrong for a duller reason: a `ps`-every-200ms RSS
sampler and a cold page cache made one run 506 s against a true ~155 s. Both
numbers were thrown away and re-measured.

**So what M3 still owes is not resume.** It is:

- **`.spoonstill/state.db`** — as an *index over work already on disk*, which is
  what CLAUDE.md has said all along (*"M3 gives them an index, not a home"*).
  Its value is reporting and inspection: which scenes failed and why, how long
  each took, what a run did — questions `runs.csv` now answers across projects
  (D-148) and nothing answers within one. It is **not** load-bearing for
  correctness, and writing it as though it were would put a second source of
  truth beside a cache that is already authoritative.
- **Transitions** — `cut`, `fade`, `dissolve` (D-057). Still `cut` only, still
  deliberately, until the `xfade` cost curve is measured at n=500. That
  measurement is now cheap, because the fixture exists.
- **An integration test for gate 5.** The mismatch logic is unit-tested per
  field and wired into `concat.rs`; nothing puts a genuinely mismatched segment
  on disk and watches the join refuse it. D-041 exists because FFmpeg returns
  exit 0 on a bad join, so this is the one gate that should not stay a unit
  test.

**Delivered here as part of it:** plan.md §M3's *"`project.yaml` is never
written to. A test asserts its mtime and hash are unchanged after a full
render"* — promised in `settings.rs`'s own module note since M2 and never
written. It is gate 7g now, and it matters more since D-153 made
`create_project` write a starter file: the rule became "written exactly once,
when the folder is created, and never again", and the second half is the one an
operator's own edits depend on. It runs validate, add, render, re-render, move
and remove, compares hash **and** mtime, and separately proves the file was
actually read.

**M3's RAM-derived pool sizing was already delivered by D-144**, early, because
a machine froze.

### D-155 — A test's stand-in child is a program, and a program is not a portable name · Accepted

`master` was red. The Windows CI leg — the only leg that runs on the other
platform D-071 puts in scope — failed on two tests added the session before,
in D-149's work on the poll interval:

```
thread 'command::tests::a_child_that_exits_at_once_is_still_reported_exactly' panicked:
/bin/echo starts: BinaryMissing { tool: "ffmpeg", tried: "/bin/echo",
  source: Os { code: 3, kind: NotFound, message: "The system cannot find the path specified." } }
thread 'command::tests::a_child_that_never_exits_still_times_out' panicked:
/bin/sleep starts: BinaryMissing { tool: "ffmpeg", tried: "/bin/sleep", … }
```

104 passed, 2 failed. Nothing about the code under test is wrong on Windows:
`wait_until`'s schedule, the retention threads and the kill path are all fine
there. What is wrong is that the tests named their child `/bin/echo` and
`/bin/sleep`, which is D-128's rule — **Windows is a different platform, not a
different spelling** — arriving in the test module, where it had not been
looked for.

**Windows has no `echo` or `sleep` binary at all.** Both are `cmd` builtins, so
the obvious repair is to spawn a shell — and reaching for a shell is the one
thing `no_shell_strings.rs` exists to refuse (D-011). `ping -n 31` and
`Start-Sleep` are the usual workarounds and both trade one unstated assumption
about the machine for another; `timeout.exe` is worse than either, because it
refuses to run at all when stdin is redirected, which is exactly how every
child here is spawned.

**The stand-in is this test binary.** `std::env::current_exe()` re-run with
`--exact` against one of two `#[ignore]`d helpers in the same module: one
prints a marker and exits, one sleeps for thirty seconds. It is the one program
guaranteed to exist wherever these tests run, it needs no shell, its arguments
stay a vector like every other invocation in this crate, and it needs nothing
installed — the tests keep running on a machine with no FFmpeg, which
`tools::tests` already has to skip for.

**A filter that matches nothing runs no tests and exits 0** — measured, not
assumed — so a helper renamed out from under this would leave a "successful"
child with no output. That is why the fast half asserts the **marker** rather
than the exit status alone; the slow half needs no such care, since a child
that exits at once cannot outlive a 250 ms wait.

The properties both tests were written for are unchanged: a child that has
already exited is still reported with its status and its output, and a child
that never exits is timed out and killed (D-045). They now assert those on both
platforms instead of one.

**The lesson is about where the platform rule reaches.** D-128 fixed the
product's quoting and D-132 added a Windows cross-compile that catches lints and
type errors — neither can see a path that only exists at run time inside a
`#[cfg(test)]` module. Only the Windows runner finds those, which is what it
found, one commit after the code was written. **Wait for the Windows leg before
calling a session finished** — D-132 already says this for a tag, and it is the
same sentence for `master`.

### D-156 — Making a project opens it, so the first thing done in it is not refused · Accepted

Reported from a fresh install: **New project, choose a folder, drag the
photographs in — and nothing happens.** The window stays on the "Choose
photos…" screen. Doing it again, and again, eventually works, which is what
made it read as flaky.

It is not flaky. Every command that writes into the operator's folder is bound
to the project this window has open (D-127), and `Session` learned which
project that is in exactly one place — `validate_project`. `create_project`
returned a path and told `Session` nothing. So the sequence is:

```
create_project(/tmp/new)      -> "/private/tmp/new"      session.root = None
  page: project = { root, … }                            the page thinks it is open
drop 001.jpg                  -> add_media(root, files)
  project_root(session, root) -> Err("no project is open in this window")
```

The refusal lands in the status line, at the bottom of the one screen whose
entire job is to receive that drop, next to an "Add photos…" button that fails
the same way for the same reason. **The recovery is to open the folder you just
made** — All projects, Open a project folder, choose it — which runs
`validate_project` and adopts it. That is the "doing it multiple times"
in the report.

**Two halves, and each is correct alone.**

`create_project` now takes the session and adopts the folder it made. The
window made the folder; there is no sense in which it is not open on it. It is
adopted **after** the folder exists and never on the way to a failure, so a
refused folder (D-080's *already a project*) leaves the window open on whatever
it had — asserted, because the tempting placement is next to the call and that
version adopts a folder that was never made.

And `newProject` hands the returned path to `load`, which is how `openProject`
has always worked. **A project is opened in one place.** The page used to build
a `ProjectView` of its own out of the path, which was wrong in three separate
ways beyond the one that was reported: it carried none of the fields the grid,
the Output screen and the render button read; it never reached `remember`, so a
brand-new project was absent from Home until something else validated it — the
hole in D-086's *"written inside `validate_project` so there is no way to open a
project and have it not appear"*; and it took the name by splitting the path on
`/`, which is not how a Windows path is spelled (D-128, again).

A brand-new folder is checked, not assumed, to survive the round trip:
`create_project` writes a starter `project.yaml` (D-153) and nothing else, so
`import::load` returns a project with **one** `NoScenes` problem, which is
exactly the condition `ProjectView::empty` is defined by — the window lands on
the same fill screen it landed on before, now with Rust knowing about it. Had
that come back an `Err`, the page would have bounced to the start screen, which
is worse than the defect being fixed.

**Both halves are tested and both were run against the unfixed code.**
`making_a_project_opens_it` in `main.rs` fails with the operator's own message,
*"no project is open in this window"*; `ui_contract.rs`'s
`making_a_project_opens_it_the_same_way_opening_one_does` fails when the page
assembles its own view. The second one's first version passed against the
broken page, because its 600-character window reached the definition of `load`
a few lines below the call it was looking for — D-116's trap, in a test written
to catch D-116's shape of defect. The window is 200 characters now and the
match is `await load(`.

**The lesson is the one D-127 half-wrote.** That decision bound six commands to
the open project and added a `ui_contract` test that every one of them still
*sends* `root`. Nothing asserted the other side: that the window is ever *told*
what it has open. A guard whose only entry point is one command is a guard that
fails closed on every path that command does not run, and in a webview it fails
closed in silence.

### D-157 — A caption is drawn by a face that has the glyphs, and shaped · Accepted

Reported with a screenshot: a Hindi caption rendered as a row of small black
and yellow boxes, each reading **NO GLYPH**. Reproduced in one command.

That is not a rendering fault, it is Inter's `.notdef` glyph, drawn once per
character. Inter covers Latin, Greek and Cyrillic and has no Devanagari at all,
and `fontdue` answers a request for a character it does not have with glyph 0 —
which in Inter is a box with those two words in it. So every Devanagari
character in every caption became a little warning label, and nothing anywhere
said why.

**Coverage is only half of it, and the smaller half.** A font with the glyphs
still draws Hindi wrong when it is laid out one character at a time, which is
what this module did: `स` + `्` + `त` is a single conjunct glyph, and `ि` is
drawn to the **left** of the consonant it follows in the text. Devanagari needs
a shaper.

- **Noto Sans Devanagari**, SIL OFL 1.1, the same three weights as Inter so a
  theme means one thing whatever it is asked to draw. 742 KB embedded with
  `include_bytes!`, licence in `THIRD-PARTY-NOTICES.md` (D-124), and the licence
  test now loops over both families so a third cannot be added without its
  licence following it.
- **`harfrust`** — HarfBuzz ported to Rust, four new crates. `rustybuzz` was
  the obvious choice and was written first; `cargo audit --deny warnings`
  (D-129) refused it on the spot, because it was declared **unmaintained on
  2026-07-11** (RUSTSEC-2026-0206) — and that advisory names `harfrust`,
  maintained and part of the HarfBuzz project, as the replacement. Adding a
  crate the audit gate refuses and then adding an ignore entry for it is the
  wrong way round; the gate did exactly what D-129 built it for, on its first
  new dependency since. The port was one commit and every test passed
  unchanged, **including the byte-identity one**. Shaping is done in **font
  units and cached per word**, not per size, because `balance` bisects and
  would otherwise shape the same word a dozen times.
- **A run is a maximal span of one face.** A space is drawn by the primary face
  wherever it appears, so a Hindi sentence is one run per word — which keeps
  word spacing identical whatever the words are, and makes the shaping cache
  key a word.

**Latin is deliberately not shaped, and that is the load-bearing decision.**
One code path would be tidier. It would also re-kern every Latin caption ever
burned in, because fontdue reads the legacy `kern` table and HarfBuzz reads
GPOS — so every film already made would render differently on its next pass.
Measured instead of assumed: three Latin cues were rendered by the build before
this change and the build after it, and both are **byte identical**. Two of
those hashes are now pinned in a test, and the test says in as many words what
breaking it costs.

**The band grew where it had to.** Its height comes from the ascent, and the
ascent used to be Inter's whatever was being drawn — so Devanagari's marks,
which sit higher, would have been cut off against the top of the canvas. That is
D-117's defect in a different term of the same sum. `line_metrics` now takes the
maximum over the faces **these lines actually use**, so a Latin caption keeps
Inter's numbers exactly and the D-139 clamp is computed against the band that
will really be built.

**What is still not drawn is said out loud.** Bengali, Tamil, Arabic, Chinese
and an emoji still come out as boxes; bundling a Noto face per script is tens of
megabytes and the wrong trade for a batch renderer. Stopping there is
defensible — being *silent* about it is the original defect one script along, so
`caption::undrawable` names the characters and `ProblemKind::UndrawableCaption`
carries them to `still validate`, the window and the render, one warning for the
project with the first scene named (D-145's rule). Only when subtitles are on,
and re-decided in `film::apply_subtitle_override` for the run that is actually
happening, exactly as D-143's geometry warning is.

The characters are printed **plainly and one space apart**, not through `{:?}`,
which escapes a combining mark to `\u{9be}` — a message about characters that
cannot be shown, which does not show them (D-150).

**M2 is 21 gates; `make gates` is 37.** The work is covered by unit tests
rather than a shell gate: what a gate would add over
`a_hindi_caption_is_drawn_by_a_face_that_has_it_and_is_shaped` is a real render,
and a real Hindi render needs the voice service, which D-134 already ruled must
not be what a gate depends on. It was run end to end by hand: a 1080p film with
`--subtitles boxed` and the conjuncts, matras and danda all correct.

### D-158 — The script a line is written in chooses the voice, when nobody else has · Accepted

Found by rendering the caption D-157 had just fixed: **a Hindi project could not
be rendered at all.**

```
FAILED 001: cannot speak its line — edge produced no audio for
"नमस\u{94d}त\u{947} द\u{941}निया…": the service accepted the request for
en-US-AvaNeural and returned no audio. A line with no speakable words in it —
only punctuation, digits or symbols — does this.
```

Three things wrong in one line. The voice is `en-US-AvaNeural` because that is
what `default` means and nobody said otherwise. The service accepts the request
and returns nothing, because that voice cannot read Devanagari. And the message
blames **the operator's text**, over a perfectly ordinary sentence, sending them
to look at the one thing that was fine.

**A default is not a choice.** `spoonstill_core::language::of` reads a BCP-47
primary subtag off the characters — the dominant non-Latin script by character
count, so one English word inside a Hindi sentence does not change the answer —
and the Edge provider uses it **only** when the voice is `default` or empty. A
voice the operator named is obeyed whatever the line says, which is D-076's rule
about an explicit `--jobs` applied to a different setting.

**Latin returns `None`, deliberately.** Every project already made keeps the
voice it had, the cache key it had and the audio it had.

**A script is not a language, and the honest thing is to say which way this
errs.** Devanagari is also Marathi, Nepali and Sanskrit; Cyrillic is a dozen
languages; Han is Chinese and half of Japanese. This project's usual rule is to
refuse to guess (D-111, D-152) — and here refusing means the render fails, which
is worse than one an operator retunes with `--voice`. So the most widely written
language of each script is taken, and the one ambiguity worth resolving properly
is: **Han with kana is Japanese, Han without is Chinese.**

**The voices are named, not searched.** Picking "the first `hi-` row in the
catalogue" makes a render depend on a list Microsoft changes, and the voice
reaches the audio cache key (D-043) — same reasoning as `DEFAULT_VOICE` itself.
Each of the 21 was checked against the live catalogue; **Punjabi, Odia and
Armenian are recognised by the detector and deliberately absent from the table,
because Edge has no `pa-`, `or-` or `hy-` voice at all** and naming one would
turn "no audio" into `Invalid voice`, a different wrong answer rather than a
better one. A live test under `make tts-live` asserts every row is still
offered, because a hand-written table of names that nothing checks is a table
that rots.

**And the message names the real cause.** `wrong_script` compares the line's
language with the voice's primary subtag and, when they differ, says so and
names the voice to use — or says the provider has none. The old sentence about
an unspeakable line is still right when the line really is Latin, and is still
what gets printed then. The line itself is quoted plainly rather than through
`{:?}`, which had been rendering the operator's own Hindi as `नमस\u{94d}त\u{947}`
(D-150).

Measured end to end: the same project that failed above renders with
`voice=hi-IN-MadhurNeural` in `runs.csv`, and an explicit `--voice
en-GB-RyanNeural` now fails with *"this line is written in hi; en-GB-RyanNeural
speaks en and cannot read it"* and the voice to use.

### D-159 — The graphics card is detected by using it, and it is still not what renders · Accepted

Asked 2026-09-05 from the Windows machine D-144 was reported from: *does it
detect the GPU, and if not, fix it.* It did not. D-036 settled the encoder in M1
in one sentence with three clauses — *"probe availability at runtime, expose it
as an explicit fast draft mode, and always fall back to libx264"* — and only the
third was ever built, by never leaving it. Through eight releases no surface
could answer the first question an operator with a graphics card asks.

**`spoonstill_media::hardware` answers it, and answers it by encoding.** The
temptation is to grep `ffmpeg -encoders`, and that is a specific false answer
rather than no answer. Measured on this machine — an RTX 3060 *and* an AMD
Radeon, FFmpeg 9.0.1, the build the README's own `winget` line installs:

| encoder | `-encoders` says | actually encodes |
|---|---|---|
| `h264_nvenc` | present | **yes** |
| `h264_amf` | present | **yes** |
| `h264_mf` | present | **yes** |
| `h264_qsv` | present | no — `Error creating a MFX session: -9` |
| `h264_vaapi` | present | no — needs a hardware frames context |
| `h264_d3d12va` | present | no — needs a hardware frames context |
| `h264_vulkan` | present | no — needs a hardware frames context |

**Four of seven.** `-encoders` reports what the build was *compiled* with, and a
general-purpose build is compiled with everything: `h264_qsv` is listed on a
machine with no Intel graphics at all, and `h264_vaapi` — a Linux API — is
listed on Windows. A detector that read that list would tell this operator they
have seven hardware encoders. So each candidate is run, which is the rule
already written down twice here: the spawn is the authority (D-103), and a check
that passes by finding nothing to check is not a check (D-125).

**The probe feeds software frames, and that is the whole design.** The three
that fail with *"Impossible to convert between the formats"* are not broken
drivers — they will only accept frames already on the GPU. Our filter graph
produces software frames and always will (D-030 through D-037 all run on the
CPU, which is where D-144 measured the time and all of the memory going). An
encoder that cannot take a software frame is not a drop-in for libx264 here,
so reporting it unusable is the correct answer rather than a limit of the probe.

**Running it immediately found a defect in it.** The first draft reported
FFmpeg's *last* stderr line. For `h264_qsv` that is
`[out#0/null] Nothing was written into output file, because at least one of its
streams received no packets` — the muxer complaining about a consequence three
components downstream, which would have sent the operator to look at their
output settings. The cause is the *first* line naming the encoder, because
FFmpeg reports causes before cascades. `reason_from` takes that line now, and
the test carries the real eleven-line stderr and fails against the rule this
module was written with an hour earlier. A second defect came from a test: the
`-encoders` legend line ` V..... = Video` also has a six-character flags column,
so the parser reported an encoder named `=`.

**It is still not what renders, and now that is measured here rather than
inferred.** D-144 timed the encoder at 14% of a 4K render on macOS and put any
encoder change at a 1.17x ceiling. Re-measured on Windows on the shipped chain,
4K, 112 frames, best of three:

| | wall | vs shipped |
|---|---|---|
| filter only, no encode | 4.53 s | — |
| `libx264 -preset medium` (shipped) | 5.86 s | 1.00x |
| `libx264 -preset ultrafast` | 4.66 s | 1.26x |
| **`h264_nvenc`** (RTX 3060) | **4.78 s** | **1.23x** |
| `h264_amf` (Radeon) | 5.00 s | 1.17x |

So the encoder is **22.7% of a 4K render here, not macOS's 14%**, and NVENC is
worth **1.23x** — more than D-144 inferred, and still nowhere near the thing an
operator imagines when they ask why their graphics card is idle. The filter
graph is 77% of the wall clock and NVENC reduces memory by **zero**, because the
memory is the 11520x6480 prescale canvas on the CPU. D-036's default stands, and
`still doctor` says so in two lines under the list, every time — because a list
of usable encoders invites exactly one wrong conclusion.

**Where it is surfaced:** `still doctor` (1.7 s, four spawns) and the
diagnostics bundle (D-016), and nowhere on the render path — D-151's split, for
D-151's reason. Nothing here counts towards `doctor`'s exit status: a missing
`h264_qsv` on a machine with no Intel graphics is the correct pairing, not a
fault to be fixed.

**Checked by a test rather than a shell gate, on purpose.**
`crates/spoonstill-media/tests/hardware_report.rs` cross-checks every claim in
both directions — each encoder reported usable must encode, and **each encoder
reported unusable must fail** — against an FFmpeg invocation the test builds
itself rather than through the module under test. The second half is the half a
`-encoders` grep could never pass, and it is what fails if `detect` is ever
rewritten to trust the listing. It is a Rust test and not a `scripts/m2-gates.sh`
gate for two reasons: the gates are macOS-only by D-131 and use BSD `stat -f`
and `shasum`, so this session could not have **run** one from Windows — D-128's
precedent for not shipping a check nobody has executed — and the interesting
machine for this decision is precisely the one the shell gates do not run on.
It is honestly vacuous on a machine with no FFmpeg, and says which case it ran
in rather than passing quietly.

**The fast draft mode is still not built, deliberately.** D-036 says hardware
bands visibly on slow pans across smooth gradients, which is exactly this
content, so a draft mode trades quality for 1.23x — and wiring it touches the
segment cache key (D-107) and the D-041 profile assertion, which are two of the
load-bearing invariants here. Detection was what was asked for and detection is
what this is. The measurement above is what a decision about the draft mode
should be made from.

### D-160 — The window had no name on Windows, and the config could not give it one · Accepted

Found by **running the window on Windows**, which nothing in this project had
done: `apps/desktop` was excluded from D-132's cross-compile check because
`tauri-winres` wanted `llvm-rc` and the Mac had no linker for it. On real
Windows it builds in 2m08 and opens correctly — the screenshot shows the
projects list, the theme toggle and the operator's own four projects. What it
also shows is a **blank native title bar**, and a taskbar and Alt-Tab entry with
no name on them.

`tauri.conf.json` sets `"title": ""`, and that is right for macOS:
`titleBarStyle: "Overlay"` makes the title bar transparent and the page draws
its own header, so a title string there would appear twice. But **D-132 already
established that `title_bar_style` is `#[cfg(target_os = "macos")]`** in the
pinned `tauri-runtime-wry` — Windows keeps its native title bar, and an empty
title leaves it empty. This is the same defect as D-132's 82px of traffic-light
padding, one row higher up, and it survived D-132 because that decision was
reached by *compiling* for Windows and this one needs the window on screen.

**The obvious fix is wrong, and the pinned source says so.** Putting
`"title": "spoonstill"` in the config would fix Windows and change macOS:
`TitleBarStyle::Overlay` maps to `with_titlebar_transparent(true)` plus
`with_fullsize_content_view(true)` and **not** to `with_title_hidden(true)`
(read in `tauri-runtime-wry-2.11.4/src/lib.rs`, not assumed — `tao` only calls
`setTitleVisibility(Hidden)` for the `title_hidden` flag). So the title text
stays visible on macOS and would be drawn over the header the page draws itself.
The title is therefore set at runtime under `#[cfg(target_os = "windows")]`,
which is D-132's own pattern and leaves the other machine provably untouched.

`the_window_names_itself_on_windows` asserts **both halves**, because each alone
is a bug: the config must stay empty, and `main.rs` must set a title on Windows.
Verified failing against the unfixed code and passing after, and verified on
screen — `MainWindowTitle` was `''` before and is `'spoonstill'` now.

**What this session could not establish about the window, stated rather than
implied.** Launched repeatedly from an automated non-interactive shell, the
window exits cleanly (code 0, no stderr, no event-log entry) about two seconds
in, roughly two runs in three. That looked like a regression from the commits
pulled this morning, and **it is not**: at n=5 the *installed v0.1.7* build —
the one the operator has been using all week — does the same thing four times in
five, and the first two trials that suggested otherwise were n=1 each. It is
almost certainly the launch context rather than the product, and D-131 already
records that this project has no GUI automation. What is proven is that the
window **builds, passes its 18 tests, opens, renders its real content, and now
has a name**; what is not proven is unattended lifetime, and nothing here should
be read as proving it. Recorded because the next person to automate this window
will see the same two seconds and should not spend the morning bisecting
`master` for it, which is most of what this one cost.

### D-161 — The diagnostics bundle stops describing an FFmpeg that is not there · Accepted

Two defects in the **environment block**, which is the one surface in this
project written to be read by somebody who is **not at the machine** (D-016).
Both are invisible on a working machine, which is why eight releases and a full
`make gates` never showed either: the success path of each is one line long and
correct.

**The graphics line invented a build.** D-159 added `graphics:` to the bundle
and guarded the *same list* on `still doctor` with `ffmpeg_ready`, for a reason
its own comment states — without an FFmpeg every candidate answers "not in this
ffmpeg", "which is four lines of noise underneath the one line that matters —
D-103's defect exactly". The bundle got the field and not the guard, so on a
machine with no FFmpeg it read

```
ffmpeg:                <could not be run: … No such file or directory (os error 2)
graphics:              h264_videotoolbox: not in this ffmpeg
```

— a **specific false claim about a build that does not exist**, two lines under
the field that already said the binary could not be run. A reader of a
stranger's bundle would go looking at their FFmpeg build; the answer is that
there is no FFmpeg. One missing binary is reported once, as itself.

The guard is `crate::tooling::ffmpeg().ready` — **the same function** that
`still doctor` reads through `check_all()`, and itself one call to
`Tools::from_env().ready()`. So the two surfaces cannot drift into two ideas of
what "there is an FFmpeg" means, which is D-151's rule and D-148's.
`graphics_summary` takes the answer as a **parameter** rather than asking, so
the defect is reachable from a test without mutating the environment — the same
shape D-144 needed for its memory budget.

**And the line above it was truncated mid-sentence.** Look again at that
`ffmpeg:` value: the bracket **opens and never closes**. `version_output`
(D-151) formats a failure as `<could not be run: {error}>` and `version_line`
keeps `.lines().next()` — right for a version banner, whose first line is the
whole answer, and wrong for a `MediaError`: **`BinaryMissing` displays as two
lines**, so everything from the newline onwards was dropped on the floor,
including

> spoonstill does not fall back to a different binary — a render made with an
> unknown build is not reproducible.

That is exactly the sentence the reader of somebody else's bundle needs, because
without it the obvious guess is that spoonstill simply failed to look hard
enough — and D-103 and D-142 exist because that guess is the common one. Fixed
where the failure is *built*, not where it is trimmed: the `Err` arm flattens
whitespace, so `version_line`'s "first line of the banner" rule stays true for
the success path and there is no second place that has to remember this.

**Both tests were run against the unfixed code and seen to fail** — the graphics
one printing `h264_videotoolbox: not in this ffmpeg`, the version one printing
the unclosed bracket. The paired test that the guard is not the whole function
(a machine *with* FFmpeg still gets a real answer) matters here for D-116's
reason: a guard that returns early always would pass the first test perfectly.

Measured end to end on this machine, both ways: with no FFmpeg the bundle now
reads `<no ffmpeg to ask — see the ffmpeg field above>` and carries the whole
two-sentence failure inside a closed bracket; with FFmpeg it is unchanged —
`h264_videotoolbox: usable`, `ffmpeg version 9.0.1`. **`make gates` is still
37**: nothing here changes what renders, and a gate that needs a machine with no
FFmpeg cannot run on the machine that has one.

**The tests were then audited the way the code was, and three of them were
weak.** Written down because the audit found more than the first pass did:

- `the_environment_names_the_build_under_test` lists the keys a bundle must
  carry, and **`graphics` was not in it** — D-159 shipped the field with no test
  that it is in the bundle at all, so deleting it outright was caught by
  nothing. Added.
- The version test asserted the literal sentence *"does not fall back"*, which
  couples it to another module's `Display` and would fail on a rewording that is
  not this defect. It now asserts the property **structurally** — the failure is
  *built* as one line, and `version_line` returns it unchanged — plus a separate
  unit test of `one_line` on an input written here as two lines. That second
  test exists for D-116's reason: if `MediaError` were ever reduced to one line,
  the integration test would keep passing while testing nothing.
- The paired "the guard is not the whole function" test **returned quietly** on
  a machine with no FFmpeg. A check that passes by finding nothing to check is
  not a check (D-125) and a vacuous pass that looks like a real one is D-154's
  lesson; it now says which case it ran in, as `hardware_report.rs` already
  does, and asserts the guard's own sentence is **absent** when FFmpeg is there.

**Five mutations, five distinct failures, no overlap** — each test catches
exactly one and no test is redundant:

| mutation | caught by |
|---|---|
| the failure is not flattened (the original defect) | `a_failure_to_run_reaches_the_bundle_whole` |
| `one_line` truncates rather than flattens | `a_multi_line_message_is_flattened_without_losing_any_of_it` |
| the guard is removed (the original defect) | `the_graphics_line_does_not_describe_a_build_that_is_not_there` |
| the guard is the whole function | `the_graphics_line_answers_when_ffmpeg_is_there` |
| the `graphics` field is deleted | `the_environment_names_the_build_under_test` |

The second row is the one that justifies the extra test: the *original* defect
is caught without it, and the most plausible **wrong fix** is not.

Also here, and not a code defect: **`.gitignore` now holds `Icon?`**. Finder
writes a custom-folder-icon file whose name is `Icon` followed by a carriage
return, and six of them sat permanently untracked in `git status`. A status
listing with permanent noise in it is how a real untracked file gets missed.

### D-166 — A voice says who chose it, and the fallback voice finally does something · Accepted

Reported as a workflow: *"I divided a video into ten parts and made ten
projects; in a hurry I sometimes forget to change the voice."* The proposal was
to abolish the default — no render without an explicit pick. That is refused,
for a reason in the next section; what the report actually found is a **defect**,
and it is not the one being described.

**The machine's fallback voice was saved, displayed, and ignored.** D-092 built
it exactly for this case: set one voice in Settings and every project that names
none uses it. The page holds it in `appDefaultVoice`, and `appDefaultVoice` is
filled **only** by `loadFallbackVoice()`, which is called **only** from
`openSettings()`. So on any launch where the operator went straight from Home
into a project — which is every launch that is not about changing a setting —
the variable was `null`, `effectiveVoice()` fell through to the provider's own,
and the render request sent `null`. The setting existed, persisted correctly to
`app-settings.json`, showed the right voice in its own `<select>`, and changed
nothing about any film. **The feature that answers the report was already
built and had never once run.**

Fixed where it cannot recur: `voice_choice` reads `app_settings` **itself**. A
page cannot forget to load something it never holds.

**And two spellings of one rule.** The Render summary drew `effectiveVoice()`;
the render request built `chosenVoice || (projectNamesNoVoice() ?
appDefaultVoice : null)` — the same precedence, written twice, in one file,
with nothing asserting they agreed. They did agree, by luck. `resolve_voice` in
Rust is now the only statement of it and returns both answers in one value:
what to display, and what to send. D-010's rule, applied to a rule the webview
had quietly acquired two copies of.

**The four answers, and the one that could not be said out loud.** Precedence is
D-092's, unchanged: this run's pick, then `project.yaml`'s `tts.voice`, then the
machine's fallback, then nothing. What was missing is that the window could name
the voice and never say **whose choice it was**, and the two that matter most
looked identical — a project that asks for a voice and a project that asks for
nothing both displayed a real voice id, so `en-US-AvaNeural` read as somebody's
decision when it was the absence of one. Worse, the tag under it said **"From
project.yaml"** for all three non-override cases: a *false statement about a
file*, on the one screen whose whole job is to say whose voice you will hear.
D-091's class of defect, and D-086's sentence — *`default` is not a voice* —
applied to every surface except this one.

`VoiceOrigin` is `Run | Project | Fallback | Unchosen`, and every surface that
names a voice now names its origin too: the tag, the row mark in the catalogue,
the rail fact the operator reads at the moment they reach for Render, and the
Render summary. `Unchosen` carries a sentence rather than a word, because it is
the state that renders ten parts of one film in ten voices and the operator
needs to know there is something to do about it.

**`Unchosen` deliberately sends no override.** It would be easy to send
`provider_default` — it is what the screen displays, and it would look
identical here. It would also **speak a Hindi project in English**: D-158 picks
a voice per line from the script the line is written in, and only when the
request says `default`. So the two answers the window owns (`Run`, `Fallback`)
are sent, and the two it does not (`Project`, `Unchosen`) are handed back to the
renderer, which owns them. The `Unchosen` sentence names the provider's default
as *an example for English lines* rather than as the answer, for the same
reason.

**Why the reported fix is refused.** Requiring a manual pick before every render
prevents *forgetting to change* the voice and does not prevent *choosing
differently* — nothing stops part 3 getting Ryan and part 4 getting Ava, so the
failure that actually costs a re-render is still reachable. It would be paid on
every render forever, including the single-project renders where nothing was
ever wrong. On the CLI it would have to make `still render DIR` fail without
`--voice`, which breaks every project already made, `make gates`, and D-158,
whose whole reason for existing is that refusing to guess makes a render
*fail*. The cost is real and lands in the wrong place. What the report is owed
is that the state be **visible** and the fallback **work** — this decision — and
then that it be asked about **once** rather than every time, which is the next
one.

**Tested as a table, because the defect this guards is a precedence change**,
and a precedence change is invisible to any test that supplies one input at a
time. Nine rows, including the three spellings of "nobody said" (`default`, the
empty string, whitespace). Four mutations were run against the rule and each
was caught: the fallback outranking the project, `Unchosen` sending an
override, `Unchosen` tagged as the project's, and `default` counted as a voice.
The middle two are each caught by exactly one test, which is what earns those
tests their place.

Two contract tests hold the seam. `the_voice_shown_is_the_voice_sent` fails when
the render request builds its own answer again — verified by restoring the
original expression. `the_page_has_a_word_for_every_origin_rust_can_return`
reads the variants out of `main.rs` and the keys out of `VOICE_MARK`: the two
files are joined by a serde name that no compiler checks, and a fifth origin
added in Rust would otherwise leave a blank column on the screen this decision
exists to fix. Verified by adding one.

**`make gates` is 39** — one gate more than before this work, and the extra one is D-167's; nothing here changes what renders — the same
project renders the same film — and what changed is which voice a *window*
asks for, which no shell gate drives (D-131: there is no GUI automation here).

### D-167 — The voice is asked for once, not every time and not never · Accepted

D-166 made the unchosen state **visible** and made the fallback **work**. This
is the other half of the answer to the same report: being told is not the same
as being stopped, and the operator who has just been told is exactly the
operator who is about to render ten parts in ten voices.

**The window blocks, and only when nobody has answered at all.** Not "no voice
picked in this project" — `renderBlocker` fires on `origin === "unchosen"`,
which by D-166's precedence means no run pick, **and** no `tts.voice`, **and**
no machine fallback. So one visit to Settings ends it for every project on the
machine, forever. That is what makes this asking *once* rather than a step
added to every render for the rest of the tool's life, which is what the
reported fix would have been.

**Scoped to projects that speak.** `count("tts") > 0`, because the voice
changes no frame of a film made of supplied recordings, and holding one up over
it would be a nuisance on every render of every recorded film. Checked in the
one function that decides whether Render can run and says why (D-089) — a
second `disabled = true` elsewhere would grey the button out with no sentence
beside it, which is the defect D-089 was written for.

**The message names the way to stop being asked**, not just the way to satisfy
this one render. *"Pick one on Voice — or set a fallback in Settings, and you
will not be asked again."* A block whose message only says "choose something"
teaches the operator to choose something every time, which is the friction this
decision exists to avoid.

**The CLI warns and never refuses**, and that asymmetry is deliberate.
`tts.voice: default` is a legal, documented, deliberately-supported answer:
D-158 reads the script a line is written in and picks a voice for it, and that
rule exists **because refusing to guess makes the render fail**. Making `still
render DIR` fail without `--voice` would break every project already made,
`make gates`, and D-158 itself. So the terminal gets one line, before the pool
— D-145's placement, for D-144's reason: a warning printed under five minutes
of progress output is a warning nobody reads.

**It is not a `Problem`**, so `still validate` does not report it. A `Problem`
is a fact about the folder, and this depends on what *this run* asked for:
`still validate` cannot see `--voice`, so a warning there would fire on a
project that is about to be rendered perfectly and would be exactly the kind of
warning people learn to scroll past. Computed in `film.rs` after
`apply_voice_override`, the same shape D-145 used for the geometry warning and
for the same reason — it is recomputed after the thing that can silence it.

**One line for the project, not one per scene.** `undersized_sources`' rule
(D-145): the fix is one setting, so 500 copies of it say nothing new 499 times.

**Gate 7i proves the wiring, which no unit test can.** The unit tests cover
`unchosen_voice_warning` itself; what only a gate shows is that the sentence
reaches a terminal, exactly once, before the pool, and that **both** documented
answers silence it — `--voice` and `tts.voice:` — and that a project with
nothing to speak is never asked. It asserts the *output* and never the exit
code, deliberately: the warning is printed before `check_voice_service`, so on
a machine with no `edge-tts` every render in the gate fails after printing it
and every assertion still holds. Same bargain as gate 7 (D-020).

Measured on this machine: two spoken scenes with no voice named warn once and
render (780 KB); the same project with `--voice en-GB-RyanNeural` renders with
no warning (785 KB — a different voice is a different film, which is D-107);
`tts.voice:` in `project.yaml` silences it too. The window half was driven
through the real `app.js` in node behind a stub DOM, both ways: with no
fallback saved a spoken project is stopped and a recorded one is not, and with
a fallback saved nothing is stopped at all.

**M2 is 23 gates; `make gates` is 39.**

### D-168 — The machine's voice is one setting, in one place, reachable from both surfaces · Accepted

The reported workflow is *several projects*, and the answer to it is the
fallback voice D-092 built. D-166 found that it had never run. Setting out to
put a control for it on the Voice screen — where somebody has just found the
voice they want for all ten parts — found the deeper reason it had not: **the
setting was somewhere the command line could not reach.**

**Two directories on the same disk.** `AppSettings` was written to Tauri's
`app_config_dir()` — `~/Library/Application Support/`**`com.spoonstill.desktop`**`/`
— while every other piece of machine state this project keeps is in
`spoonstill_state::runs::config_dir()`, `…/`**`spoonstill`**`/`, whose own doc
comment reads *"where this machine keeps what belongs to the operator rather
than to any one project"*. On this machine both exist and neither knows about
the other. So a fallback voice set in the window changed nothing about `still
render`, which is this project's own rule broken outright: **if the CLI cannot
do it, it does not exist.** The rule is in `CLAUDE.md` and has been since M0;
D-092 shipped past it because a *window-only* setting reads as a window
preference until somebody asks the terminal the same question.

`spoonstill_app::machine` is the one file now — `settings.yaml`, beside
`runs.csv`. YAML and not JSON, and **no new dependency for it**: `serde_yaml_ng`
is already here for `project.yaml`, which is the format an operator of this tool
has already read. A pre-D-168 `app-settings.json` is **adopted once** on the
window's next launch, as a read rather than a move — a machine that runs an
older build again still finds its setting where that build left it.

**One rule, four callers.** D-166 put `resolve_voice` in `apps/desktop`, and it
lasted one session: the fallback is read inside it, so a rule only the window
could call was a setting only the window could honour. It is
`spoonstill_app::voice` now, and `apply_voice_override` calls the same
`resolve` per scene — so the Voice screen's promise and the render's behaviour
are one function, not two that agree.

**The two surfaces ask differently and must not answer differently.** The
window resolves first, because it has to *show* which voice will speak before
the render starts, and passes the answer as `voice`. The terminal passes the
raw inputs — `--voice` and `RenderProjectOptions::fallback_voice` — and lets
`apply_voice_override` decide. `the_window_and_the_terminal_reach_the_same_voice`
walks six combinations through both routes and asserts one destination; nothing
else would notice them parting.

**`fallback_voice` is deliberately not folded into `voice`.** The obvious CLI
change is `voice: args.voice.or(machine_fallback)`, and it is wrong: `voice`
overrides *every* scene, so a fallback would overrule a project's own
`tts.voice` — the one thing a fallback must never do. Precedence stays in one
place and it is the renderer's.

**On the command line:** `still voices --use NAME` sets it, `still voices
--forget` clears it, and the listing marks the fallback row with `*` and names
it in a line underneath. `--use` is **checked against the catalogue** when there
is one to check against, because a misspelt voice is otherwise a setting that
silently fails every render on the machine until somebody remembers making it.
When there is not — no provider installed yet, a machine offline — it **sets it
anyway and says it could not check**, naming the two commands that confirm it
later. `--forget` runs **before the provider is asked anything**, for the same
reason: an operator whose renders are failing must be able to undo the setting
that is failing them.

**That second path is a fix, and CI found it.** `--use` first shipped requiring
the catalogue outright, so setting a *preference* needed the voice service —
and the macOS exit-gates leg, which deliberately has no `edge-tts` (D-137),
failed on that line while this machine passed. Reproduced locally with
`SPOONSTILL_EDGE_TTS` pointed at nothing. The gate now drives the no-provider
path on **every** machine rather than only where it happens to be the real one,
and asserts three things: that it succeeds, that it does not claim to have
checked a catalogue it never saw, and that the voice really reached
`settings.yaml`. Neither the whole `Remedy` nor its `need` is quoted in that
line, because both end in *"Press Install"* — the window's button, and not a
thing a terminal has (D-105).

**On the Voice screen:** one button beside the chosen voice, and it is a
**toggle** — the same control that sets the fallback clears it. A setting an
operator cannot find their way back out of is worse than no setting. Clearing
it can return a project to "nobody chose", which D-167 holds Render on, so the
button re-asks the blocker. `VoiceChoice::is_fallback` is what it reads, and it
is **not** `origin == Fallback`: a voice picked for this run can also be the
machine's, and a control that could not tell those apart would offer to set
something already set.

**Step 2's warning gained the third fix, and it is named first** — `still
voices --use NAME` before `--voice` and `tts.voice:`, because the report is
several projects and only the first of the three answers that.

Measured on this machine with `HOME` redirected: no fallback → the warning and
`voice=en-US-AvaNeural`; `--use en-GB-RyanNeural` → no warning and
`voice=en-GB-RyanNeural`; a project naming `en-US-GuyNeural` → `voice=en-US-GuyNeural`,
the fallback correctly overruled by the project; `--voice ja-JP-KeitaNeural` →
that, overruling both. Gate 7i asserts the first three, in a **fresh `HOME`**
so it tests the rule and not the machine it runs on, and does the fallback half
**before** the `project.yaml` half in a voice no other step uses — written the
other way round it would have rendered a project that already named that voice
and passed without the fallback doing anything (D-154). The half that needs the
voice service says which case it ran in rather than passing quietly.

The window half was driven through the real `app.js` in node behind a stub DOM:
pin, unpin, and the render held again afterwards.

**M2 is 23 gates; `make gates` is 39.**

### D-169 — A new project records the voice it was made with · Accepted

The last of the four steps the reported workflow asked for, and the one that
turns a preference into a property of the film.

D-168's machine fallback keeps ten folders matched **while the machine keeps
that setting**. Change it — a different film, a different client, a new
laptop — and the ten parts stop matching on the next render of any of them,
silently, because each still says nothing about its own voice. `still new` now
copies the fallback into the starter `project.yaml` at the moment the folder is
made, so the folder says what it sounds like and renders the same on a machine
that has never heard of this one.

**Only when there is an answer to record.** No fallback set means no `tts:`
block, and `default` is refused explicitly through `voice::names_a_voice`,
because writing `voice: default` would record the *absence* of a decision as
though it were one (D-086) — and would then stop D-167 asking, since a project
that names a voice is a project that has been answered.

**It stays D-153's narrow exception, on D-153's terms.** `project.yaml` is an
input the renderer never writes to (D-013). Nothing here touches a file that
exists, `add_media` still writes none, and the starter file is still the fewest
keys that answer a question the folder cannot answer for itself — there are now
two such questions, the motion rule and the voice, and neither is a commented
scaffold of defaults an operator edits by accident (D-056).

**The cost, stated rather than discovered.** A project made before a fallback
was set stays on `default` and keeps following the machine; changing your mind
about ten already-made projects means editing ten files. That is the trade being
bought: a folder that cannot drift is a folder that cannot be re-pointed from
one place. It is the right way round for the reported workflow, where the films
are cut from one recording session and are supposed to be identical forever.

**`create_project_with` takes the voice as a parameter**, D-144's shape: a test
of what a new project says would otherwise depend on whether the machine running
it happens to have a fallback, which is the kind of test that passes here and
fails on a colleague's laptop for a reason nobody can see. The pre-existing
`a_new_project_declares_the_motion_seed_rule` — which asserts the starter file
has exactly one key — was changed to state `None` for exactly that reason, and
**gate 4g's `still new` had the same exposure** and now runs under a redirected
`HOME`.

The starter file is asserted by **parsing** it, not by matching characters: an
indent wrong by two spaces is a file that looks correct and names no voice.

Measured with `HOME` redirected: with no fallback, a new project writes one key
and no `tts:`; with `en-GB-RyanNeural` set it writes the block; and after the
machine is moved to `ja-JP-KeitaNeural` that project still renders
`voice=en-GB-RyanNeural` while a folder with no `project.yaml` renders
`voice=ja-JP-KeitaNeural`. Both halves are in gate 7i, in a fresh `HOME`, with
the "no answer writes none" half on a **second** fresh `HOME` so it cannot pass
by inheriting the first one's state. Two mutations caught by both a unit test
and the gate: `still new` not recording, and `default` recorded as a voice.

**`make gates` is still 39** — gate 7i grew; no gate was added.



### D-175 — A destructive harness fails closed, and a stated number is a counted one · Accepted

Two housekeeping findings from the audit, taken together because they are one
lesson: **the parts of this tree that no gate covers are where things rot.**
D-136 already learned it once — `.github/` was the one corner nothing checked,
and a workflow GitHub rejected ran no jobs at all. `scripts/` was the other
corner.

**`shellcheck -S warning scripts/*.sh` reported 15**, and the audit's read of
which ones matter is right:

| code | where | judged |
|---|---|---|
| SC2164 — `cd` with no guard | `m1-gates.sh:9`, `m2-gates.sh:15` | **the real one** |
| SC2115 — `rm -rf` on an unguarded var | 5 in `m2-gates.sh`, 1 in `install.sh` | low odds, unrecoverable |
| SC2010 — `ls \| grep` | 1 in `m1-gates.sh`, 5 in `m2-gates.sh` | harmless *here*, wrong in this suite |
| SC2034 — an unused local | `m2-gates.sh` gate 7b | noise, and noise is the point |

**The `cd` pair is the one that would actually fire.** `set -e` is deliberately
absent from these scripts — they aggregate failures rather than stopping at the
first — which is correct and is exactly why `cd` needs its own guard: a failure
there runs every gate in the caller's directory, where `target/release/still` is
not, and reports a product that is fine as broken.

**`set -u` does not catch the `rm -rf` sites**, which is why they are worth the
four characters. A failed `mktemp -d` leaves `WORK` **set and empty**, and every
`rm -rf "$WORK/..."` then names an absolute path off the root. The mktemp result
is now checked, and every removal is `${WORK:?}` / `${proj:?}`.

**The first version of that check was a macOS whitelist and would have stopped
the suite dead on Windows.** It accepted `${TMPDIR:-/tmp}`, `/tmp/*` and
`/var/folders/*` — three macOS shapes — while Git Bash's `mktemp -d` can answer
`/c/Users/…/AppData/Local/Temp/tmp.XXXX`, which matches none of them. That
would have refused to run every gate on the other platform D-071 puts in scope,
to guard against something `[ -d "" ]` already catches. It tests what the
directory must **not** be — empty, `/`, `$HOME`, the repo — and never where it
is. D-090's lesson arriving again: the legal set is the platform's, not ours.
Caught by asking what this change does on Windows *before* handing the tree to
a Windows session, which is the only reason it was caught at all.

**The `ls | grep` six are harmless where they stand and wrong in this suite**,
which is the whole argument for changing them: `gate_hostile_names` exists
*because* this project renders files with spaces and Unicode in their names, and
a filename with a newline counts as several lines through `ls` and as one file
through a glob. Six globs, and a `count_matching` helper beside `check` so the
counting is done once.

**`install.sh` got the guard rather than a suppression.** The audit's read is
correct — `src` is checked non-empty four lines above, so shellcheck simply
cannot see it — and their advice was a `# shellcheck disable` with the reason.
`${apps:?}/$(basename "${src:?}")` is better: it is the form the tool asks for,
it self-documents, and it means **`make lint` carries no suppressions at all**.
A file of exceptions is a file people add to; a clean run means a new finding is
a new defect.

**`make shell` runs it, wired into `make lint`** beside `make workflows`, and
names the tool when it is missing — D-136's own pattern, for D-136's own reason.

**And the README's stated numbers were counted by nothing.** 601 `#[test]`
functions claimed against **646**; 131 numbered decisions claimed — in **two**
places — against **141**. Same shape as the gate count `readme_claims.rs`
already derives, and the same reason it drifted: a number in prose is checked by
nothing. Both are derived now, the decision count in both places, which is the
trap `every_gate_count_in_the_readme_is_the_same_number` was added for. Both
tests were run against the stale README and seen to fail.

**The alternative was to delete the numbers**, and it is defensible and cheaper.
It is refused because this README's whole manner is to state a checkable number:
removing them to avoid maintaining them would make the page less useful in order
to make it easier to be right about.

### D-171 — Machine state is replaced, not overwritten, and a broken file is reported · Accepted

`machine::load` was
`read_to_string(..).ok().and_then(from_str(..).ok()).unwrap_or_default()`.
Three different things — **no file**, **unreadable**, **unparseable** — with one
answer: the defaults, in silence.

**Reproduced**, with `HOME` redirected:

```
$ still voices --use en-GB-RyanNeural       # set, and confirmed marked with *
$ printf 'default_voice: "en-GB-Rya' > .../spoonstill/settings.yaml
$ still voices en-GB | grep -c '\*'         # rows marked as the fallback
0
```

No message anywhere. The setting is gone and the operator finds out from the
films.

**Why this one matters more than it looks.** D-168 added the catalogue check on
`still voices --use` for exactly this reason — *"a misspelt voice is otherwise a
setting that silently fails every render until somebody remembers making it"* —
and then the file it writes to reintroduced the same failure one layer down. The
module's own note invites hand-editing (*"small enough to edit by hand when that
is the quickest thing"*), so the damaged file is most likely something the
operator typed. And the consequence is D-166's original complaint arriving by
another road: ten folders that no longer match.

**Three cases, three answers.** `read()` returns a `Loaded { settings, problem }`.
`NotFound` is the **only** silent arm, because a machine nobody has configured
is the ordinary first run and is not a problem to show anyone. Anything else is
still the defaults — a render must not fail over a preference — plus a
`Remedy::manual` (D-105) the caller shows. `load()` stays, for the callers with
no surface to report on.

**The sentence says what it cost, not what the parser thought.** *"This
machine's settings file is damaged, so it is answering with its defaults —
including which voice a project that names none is read in."* The YAML error is
`detail`, which is the bundle and the disclosure triangle and never the first
thing anybody sees. `install` is `None`: there is no package manager answer to a
file somebody hand-edited.

**Written beside, then renamed.** `fs::write` truncates first, so a crash
between the truncate and the write leaves the file empty or half-written —
precisely the state now being reported. Rename replaces (D-119), so the previous
contents survive until the new ones are complete on disk.

`replace_file` is **public and takes a path**, and that is D-010's doing rather
than a convenience: the window keeps `recent-projects.json` in Tauri's own
`app_config_dir()` (D-086, deliberately not moved — that would be a migration
with no beneficiary), and `architecture.rs` forbids the window from reaching
`spoonstill-media` where the rename lives. One implementation, both callers, and
the file stays where it was.

**The damaged file is kept, not replaced.** `save` moves it to
`settings.yaml.broken` first, best-effort, so failing to preserve it never stops
an operator setting the thing they asked to set. And `app_settings` will not run
the pre-D-168 migration over a damaged file — adopting an old setting on top of
one that may still be repairable by hand is the wrong way round.

**`recent-projects.json` gets the writer and keeps its silence.** Losing that
list costs no data: the folders are all still on disk. What it must not do is
leave a half-written file where a whole one was, because an empty home screen
reads as *"spoonstill forgot everything I have ever opened"*.

**Two mutations, each caught by exactly one test.** Reverting `replace_file` to
`fs::write` fails `a_replaced_file_is_never_seen_half_written` with the defect
verbatim — *"a reader saw a half-written settings file: `""`"*, the empty file
the truncate leaves. Making `damaged_file` always answer `None` fails
`setting_one_again_moves_a_damaged_file_aside`.

**Gate 7i grew rather than a gate being added**, because what only a gate can
show is that the sentence reaches a terminal. It asserts the **output** and
never the exit code — the line is printed before the provider is asked anything,
so it holds on a machine with no `edge-tts` (D-020's bargain, D-137's runner) —
and it asserts the warning **does not survive its own fix**. **`make gates` is
still 39.**

### D-172 — A cross-build assertion is made of constants, not of media · Accepted

`make gates` has been **38 of 39 on macOS since 2026-09-07**, and the one red
gate was a false alarm printing the most alarming sentence in the suite:

> the libx264 cache key moved, so every project on every disk would re-encode.

**The key had not moved.** Gate 7h pinned six segment *filenames* produced by
rendering `fixtures/projects/renderable`. A segment's name is its content key,
which holds the still's content hash — and **`git ls-files fixtures` returns
zero**. `.gitignore` excludes `/fixtures/generated/` and `/fixtures/projects/`,
and `scripts/gen-fixtures.sh` encodes every still with whatever FFmpeg is
installed. So the names track the *image bytes*, which differ per machine.

**The cause, which the audit named the class of but not the cause:** the six
were pinned in `bce4246`, and `CLAUDE.md` records that session in as many words
— *"This session ran on Windows; NVENC and AMF were measured here."* A Gyan
Windows build's mjpeg encoder does not emit the same bytes for `testsrc2` as
Homebrew's. **The gate has been red on macOS since the day it was written and
green on exactly one machine.** Knowing that is what makes this a half-hour
rather than an investigation, and it is what says the fix is a golden vector
rather than six new constants — pasting this machine's names in would turn the
gate green here and red on Windows, the same defect wearing the other hat.

**What stays.** Everything above the pinned block in gate 7h is a real
within-run assertion and all four pass here today: the hardware film differs
from the software one, the D-041 profile assertion passed on a hardware segment,
the plain render afterwards reuses **every** software segment, and the reused
film is byte-identical to the first. Only the constants leave.

**What replaces it.** `the_segment_key_is_pinned_to_a_value_no_build_may_move`
— literal inputs, a literal `u64`, no image, no FFmpeg, no platform, and
microseconds. The gate's own comment moves with the assertion, because it is
correct and is the whole justification: *a within-run sequence cannot detect a
key that moved between builds.*

**The number was derived by hand, and that is not a detail.** A golden vector
taken by running the new code agrees with whatever the new code does, which is
D-116's trap in the purest form available. It was computed independently in
Python — FNV-1a-64, length-prefixed, over the nine fields spelled out from
`segment_key`'s own list — with the published FNV reference vectors reproduced
first to prove the primitive. Rust then agreed exactly: `0x342b94f321039a02`.

**It earns its keep beside the test that was already there.** Two mutations:

| mutation | `segment_key_before_d162` | the golden vector |
|---|---|---|
| a tenth field added to the key | **fails** | **fails** |
| `profile::COLOR_SPACE` changed | passes | **fails** |

The second row is the reason this exists. `segment_key_before_d162` is a
spelled-out second implementation and catches any change to the key's *shape* —
but it reads the same `PIX_FMT`, `COLOR_SPACE` and `VIDEO_TIMESCALE` constants
and the same hash function, so a change *underneath* both agrees with itself.
A literal number is the only thing that does not.

**M2 returns to 23/23 and `make gates` to 39** without weakening anything.

### D-173 — One read per photograph, and the memo is narrower than either audit thought · Accepted

Both audits proposed memoizing the still's content hash, and the same
uncommitted edit was in the working tree. Both were right that it is not
single-flight — `film.rs` was check, unlock, hash, lock, insert, and `plan_scene`
runs inside `pipeline`'s stage-two closure on `--jobs` threads, so every worker
that missed read the file. Neither asked **how often the memo can hit**, and the
answer turns out to be the interesting part.

**Measured before anything was designed: on an ordinary project it never hits.**
`fixtures/projects/renderable` renders six scenes with **six misses and no
hits**, and it cannot do otherwise: convention mode gives every scene its own
file, and manifest mode derives the scene id from the image stem, so a CSV
naming one image twice is a `DuplicateId` error and is refused. What is left is
a **link** — `img/a.jpg` with a symlink beside it is two scene ids and one
resolved path, confirmed by rendering exactly that. It is also the shape D-153's
`occurrences_of` counts.

**Where it does hit it earns its keep, and that was measured too.** Eight scenes
over one 103 MB photograph, three runs each:

| | `--jobs 1` | `--jobs 4` |
|---|---|---|
| with the memo | **7.94 / 7.95 / 8.30 s** | 3.54 / 3.79 / 3.84 s |
| no memo (before) | 9.13 / 9.28 / 9.94 s | 3.46 / 3.66 / 4.38 s |

About **170 ms per avoided read**, 1.2 s of a 9.3 s serial render — and **inside
the noise at `--jobs 4`**, where the reads overlap with encoding. D-126 records
why the large case is the one to care about: *"a still can be a 400 MB scan"*.

**Single-flight is not adopted for a number, and saying so is the point.** The
racy version and this one are indistinguishable at `--jobs 4` here, because the
duplicate concurrent reads come out of the page cache. It is adopted because the
racy version's cost is `jobs` reads rather than one, bounded by nothing the
machine promises — and `CLAUDE.md` records this author working from a **network
volume**, where a second read of a 400 MB scan is not a memcpy. Reporting that
3.7 s as evidence either way would have been D-162's contended benchmark in
another costume.

**The shape is D-108's, deliberately.** A map lock claims a per-path cell; the
cell's lock is held across the read. Two workers wanting one photograph queue
behind each other; two wanting different ones never meet. Holding the map lock
across the read instead would serialize every photograph in the project behind
whichever one is being read — a wrong fix that looks right, and the test for it
**deadlocks**, which is the bargain D-149 already struck for a concurrency claim
with no clock in it. A failed read leaves the cell empty, so a volume that went
away for one scene has not made that photograph permanently unhashable.

**And the obvious alternative is refused with a reason**: hashing the distinct
paths once before the pipeline would read every photograph in the project before
the first narration was even requested, putting a barrier back in front of the
network stage D-146 exists to overlap, and paying it in full on the ordinary
project where nothing repeats.

**The first test written for this was flaky and was thrown away.** Eight threads
racing on one path, asserting one read: it caught the racy version **7 times in
20**. A test that reproduces a defect one run in three is a test people learn to
re-run (D-121). The guard is D-108's own shape instead — `Arc::ptr_eq` on the
cell, which is deterministic and which the racy version cannot satisfy because
it has no cell at all. Three mutations, three distinct tests: a fresh cell per
call fails the pointer test, remembering a failed read fails the retry test, and
holding the map lock across the read hangs the two-photograph test.

**Noticed and deliberately not acted on:** `occurrences_of` counts by path, so
two *copies* of one photograph at `001.jpg` and `007.jpg` are occurrence 0 both,
have the same content hash, and therefore get the same V2 seed and the same Ken
Burns move — which is what D-035 says must not happen. D-153 records the
path-counting choice and its reason (the content hash is computed inside the
pool), so this is a known trade rather than an oversight, and reopening it is
the author's call and not this commit's.

### D-174 — Stage one stops when stage one has failed, and says so without inventing a cancellation · Accepted

Both audits arrived at the same uncommitted `pipeline` edit — one as its author,
one as its reviewer — and **both missed what it does to the failure report**.
Gemini named the stake better and is right about it: stage one is
`resolve_audio`, which calls the provider, which under D-014's BYOK is **money
and rate limit**. A doomed render must not keep buying narration. D-002's
pre-flight does not cover this — it asks whether the service is reachable
*before* the pool, and this is a failure *during* it.

So the change stays. The rest of this is what it cost.

**Reproduced**, eight scenes through a stub voice service with scene 003's line
poisoned:

```
WITH the edit                              WITHOUT it
still: 6 narrations could not be           still: 1 narration could not be
       resolved:                                  resolved:
  scene 003: cannot speak its line …         scene 003: cannot speak its line …
  scene 004: not started — the run
             was cancelled
  scene 005: … (and 006, 007, 008)
```

Two wrongs, and the second is worse. **Five lines state something that did not
happen** — nobody cancelled anything, which is D-150's whole class and D-091's
rule that a misleadingly-true state is a defect of the same kind as a wrong
number. And **the count went from 1 to 6**: the header is the first thing read,
and it now sends the operator to look at five files that are fine while the one
real cause becomes something to find rather than something shown.

**The cause is a message written when its case had one meaning.**
`Outcome::NotAdmitted` meant D-045 cancellation and nothing else, so
`film.rs` rendered it as *"not started — the run was cancelled"*. It has two
meanings now. **The pool says which** — `NotAdmitted(NotStarted::Cancelled |
NotStarted::EarlierFailure)` — rather than the caller inferring it from the
list, because inference is exactly what would be wrong again the next time a
reason is added. The reason is computed once per run, since both causes are
run-level, and cancellation wins where both hold.

**A consequence is counted, not listed.** `collect` returns `Failed { failures,
not_started }` and the message ends with one line: *"3 more scenes were not
started, because a narration failed before them."* That is the same judgement a
cancelled run already got a few branches up — *a list of "we stopped" is not a
list an operator needs to read* — applied to the second reason as well. The
header counts the scenes with a file to go and look at.

**The test that should have caught the edit did not, and why is the lesson.**
`a_first_stage_failure_stops_admitting_second_stage_work` asserted `SECOND_RAN <
50` and **passed against both programs**. With one producer and item 0 failing,
the old code ran all fifty, handed off forty-nine, and the consumers skipped
every one because `first_failed` was already set — so stage two ran **zero**
times either way. The assertion could not tell the two programs apart. D-116's
trap, in a test written to catch this exact shape of defect, and the reason the
edit reached the working tree untested.

It counts **stage one** now — the stage the money is in — and asserts `1` and
`0` rather than a bound. Against the code before the edit it reports 50.

**The multi-producer case asserts one thing, and its first version asserted
two.** Four producers are held inside their first item by a barrier, so which
indices are in flight when the failure is decided is a fact rather than a race,
and the three that are running must come back `Done(Ok(_))`: work already paid
for must not be discarded.

It also claimed a bound of `2n` on how many further items start, reasoning that
each producer could slip at most one more through before its next look at the
flag. **That was wrong, and `cargo test --workspace` found it** — `first_failed`
is stored *after* index 0's closure returns, so a producer descheduled at that
moment lets the other three churn. Beside two hundred other tests it started
**16 of 50** and failed. The bound is gone. The "stops admitting" half is exact
in the serial test, where the answer is 1, and asserting it again loosely bought
nothing and cost a flake. **A bound that holds on an idle machine is a
measurement, not a guarantee** — D-162's lesson arriving from the other
direction.

**The report has two tests and needs both**, because either alone passes against
a wrong fix: the count, and the absence of the word *cancelled*. A third asserts
that a run that really was cancelled still collapses to the one line it always
did — the fix must not be bought by breaking the case it was modelled on.


### D-170 — A rename never lands on a file nobody parked · Accepted

Found by running the tool rather than by reading it, while checking an outside
audit's claim that an interrupted removal can split a scene. That claim is true
and it is the smaller half. The larger half is that the file left behind is then
**silently destroyed by an ordinary `still move`**, while `still remove` prints
*"Nothing was deleted"* — this module's own promise, stated in the same breath
as it is broken.

**An orphan needs no failure to exist.** `renumber`'s pass one parks every file
that belongs to a *scene*, and D-050 defines a scene by its **still** — so a
narration whose photograph was deleted in Finder belongs to nothing, is never
parked, sits at a name a later scene wants, and pass two renames over it. One
deleted photograph is enough.

Reproduced with no failure involved at all:

```
proj/  001.jpg 001.txt  002.jpg 002.txt  003.jpg 003.txt  004.txt(orphan)  005.jpg 005.txt
$ still move proj 005 4
$ cat proj/004.txt   ->  "narration 005"      # the orphan is gone
```

And `recover()` had this right all along — it has `if target.exists() {
continue; }` — while `renumber`, which is the path every ordinary command takes,
did not. Two implementations of one rule, and the one that runs is the one that
was wrong. D-111's shape exactly.

**The refusal is made before anything moves.** `occupied_destination` walks the
names the renumber wants and the names it is about to vacate, and answers with
the first file in the way; `renumber` asks it first, and `remove` asks it again
*before* parking, because by the time `remove` reaches `renumber` the scene is
already in `removed/` and a command that refuses ought to refuse having done
nothing. There is a second check in pass two as well. It is unreachable behind
the first and is kept anyway: **a parked file is recoverable (D-121) and an
overwritten photograph is not**, so the one thing this module must never do
deserves a net under it rather than an argument.

**Cost, stated rather than discovered:** a project carrying an orphan now
*fails* a reorder that used to appear to work. That is the right way round —
what it used to do was destroy the orphan — and `still validate` already reports
an unpaired narration, so the operator has been told before they arrive here.
The message names the file and says both ways out.

**And a removal is recoverable now, which is the audit's own finding.** It used
to rename each file straight into `removed/`; a failure on the second one left
half a scene in the project and half in the bin with `renumber` never reached —
a still with no narration, rendering in silence. It parks first, under
`.removing-<stem>.<ext>`, and then moves the parked files on. That is D-121's
journal, reused rather than reinvented, and `recover` runs it before the project
is *read*.

**The removal arm has no rollback, deliberately.** The files that travelled
before the interruption are already in the bin under their final names and carry
no record of having belonged to this scene, so "put it back" would be the branch
that leaves a scene in two places — the defect being fixed. Finishing is the
only reading that ends with the scene whole, and nothing is lost either way,
because `removed/` is what the operator drags back from (D-100).

**`still validate` counts both parked shapes**, before the dotfile skip that is
the whole reason they were invisible.

**Tests, and what each one catches.** The two orphan tests were run against the
unfixed code and seen to fail — `move_to` returning `Moved { was: "005", now:
"004" }` over a folder it had just damaged. Then the fix was mutated: removing
the pass-one check alone fails exactly `a_renumber_never_overwrites_a_file_it_
did_not_park`, and removing `.removing-` from the validate filter fails exactly
`files_parked_by_an_interrupted_arrange_are_reported_whichever_shape`.

**The first version of the orphan test passed against the unfixed code**, which
is worth more than the test. It asserted "the folder is exactly as it was"
through `contents()` — which reads the folder through `scenes()`, which runs
`recover()`, which put the parked folder right *before the assertion saw it*.
D-116's trap, walked into inside a test written for it. It asserts the raw
listing now.

**The interrupted-removal test builds the state rather than racing a kill.**
D-121 set that precedent for the same reason, and there is a second one here:
making a rename fail needs `chflags uchg` on this platform and something else
entirely on Windows (D-090, D-155). The `chflags` reproduction belongs in this
paragraph, not in the suite.


### D-162 — The graphics card can be asked to render, and is still not asked by default · Accepted

D-036 settled the encoder in M1 in one sentence with three clauses — *"probe
availability at runtime, expose it as an explicit fast draft mode, and always
fall back to libx264"*. D-159 built the first and recorded that only the third
had ever existed. **This is the second, and it changes nothing about a render
nobody flags.**

Reported the way these things actually get reported: a 50-scene 4K render with
Task Manager beside it, CPU at 96%, memory at 15.0 of 15.2 GB, and the RTX
3060's **Video Encode graph flat at 0%**. The observation was right and the
inference — *"this is Mac software that was never finished for Windows"* — was
wrong in an instructive way. `scene.rs` had **no `#[cfg]` on the encoder at
all**: `libx264` was hardcoded for every platform, so a Mac was not using
VideoToolbox either. Neither platform was optimised; one of them was just being
asked about it.

**What is new is a flag, not a default.** `--encoder auto|off|<name>` on `still
render` and `still render-scene`, resolved by `resolve_encoder` in the CLI
before the pool starts. `auto` takes the first *usable* entry from D-159's
detection — which proves an encoder by encoding a frame, not by reading
`ffmpeg -encoders` — and **falls back to `libx264` with a printed line rather
than failing**, which is D-036's third clause restated as code. An explicit name
that this machine cannot run is refused **with the usable list in the message**,
because a refusal an operator cannot act on is D-089's defect. Absent, `off`,
`cpu`, `software` and `libx264` all resolve without asking the machine anything,
so an unflagged render costs exactly what it always did.

**`-crf` is x264's alone, and pretending otherwise is the silent failure here.**
NVENC spells the same idea `-cq`, AMF `-qp_i`/`-qp_p`, Quick Sync
`-global_quality`, Media Foundation has no quantizer at all, and **VideoToolbox
counts the other way** — `-q:v` is 1-100 and upwards is better. A passthrough
would have meant that lowering `crf` in `project.yaml` made a **Mac** render
worse, which is a quality regression with no error and no log line on the
platform this work was required not to damage. The mapping is one `match` with
no default arm that guesses, and `every_candidate_has_quality_flags_of_its_own`
fails the build if a candidate is added to `CANDIDATES` without one. The preset
is translated for the same reason: NVENC accepts the name `medium` and means
something else by it, so it maps onto `p5`.

**Measured on this machine before any of it was designed**, because the whole
change is worthless if the segment profile moves. Both NVENC and AMF, through
the shipped filter tail, produce `h264 / High / level 40 / yuv420p / tv /
bt709 / SAR 1:1 / timebase 1/90000` — **an exact match for `SegmentProfile`**.
So **D-041's assertion is not weakened by one field**, and a hardware segment
joins a software one legally. That was the load-bearing unknown and it is
retired by measurement rather than by argument.

**The cache key gains a field only when it is used.** A hardware encoder makes
different bytes from the same inputs, so `--encoder auto` must miss (or the flag
appears to do nothing). But the **software** arm builds `"{preset}:{crf}"`
exactly as it always has, so **every project already on disk still hits its
cache**. D-107 and D-118 each cost every project a full re-render; this one
costs none, and `hardware_keys_apart_and_software_keys_exactly_as_before`
asserts it against a **second, spelled-out implementation** of the old field
list rather than a hash taken from the new code — D-116's trap, avoided
deliberately. Run against the naive version that always includes the encoder
name, it fails with *"the software key changed — every project on disk would
re-render"*.

**It is an override for one run, and it is not written to `project.yaml`**
(D-013) — for the usual reason and one more: *which encoders exist* is a fact
about the machine, so a project naming `h264_nvenc` is a project that cannot
render on the operator's other laptop. Nothing derives the encoder from the
hardware on its own; a render that silently picked one because of the card it
found would produce different pixels on two machines from one project, which is
the opposite of D-077.

**What it is worth is unchanged from D-159 and is still not much.** NVENC is
1.23x on a 4K segment here and saves **zero** memory, because the memory is the
11520x6480 prescale canvas in the CPU filter graph (D-144). `still doctor` keeps
saying so under the list. The far larger lever on the reported render is D-145's
own warning, which that project was already printing and which no flag can
substitute for: **50 of 50 stills were 1376x768 going into a 3840x2160 frame**,
an 8.2x larger filter canvas for pixels that contain no more detail.

**Measured end to end on this machine, and the first measurement was wrong in a
way worth writing down.** Six scenes at 4K, `--jobs 2`, audio cache warm, three
runs each: `libx264` **19.71 / 22.06 / 21.79 s** against `h264_nvenc` **19.28 /
17.44 / 16.91 s** — about **1.19x**, which is D-159's 1.23x confirmed rather
than improved on.

The first attempt at that measurement produced **2.96x**, and reporting it would
have been a lie built out of real numbers. The operator's own 50-scene 4K render
was still running in the window throughout — three FFmpeg workers at ~3 GB each,
the machine at 99% memory — so both columns were contended and the CPU column
was contended *worse*, because it wanted the cores the other render was already
using. The same software render measured **114 s** under that load and **21 s**
on an idle machine: a **5x** contention penalty, larger than the entire effect
being measured. **A benchmark taken while the machine is doing something else
measures the something else.** D-154's vacuous resume gate is the same mistake
in a different costume, and the tell was identical — a number far better than
the recorded expectation, believed because it was welcome.

**Not claimed: VideoToolbox is unverified.** This session ran on Windows.
NVENC and AMF were measured here; the macOS arm is written from Apple's
documented `-q:v` scale and is covered by unit tests on the mapping only. The
top of `CLAUDE.md` has always said not to claim a platform that has not been
run, and this does not.
### D-074 — The `kenburns-batch` master brief does not exist on this machine · Accepted

Searched 2026-08-26: no file matching `*kenburns*` anywhere under `~/Desktop`,
`~/Documents`, `~/Downloads`, or `~/Projects`, and no content match for
`kenburns-batch` in any sibling project. The only mentions on disk are inside
this workspace's own documents, all of them citing it rather than quoting it.

`plan/BRIEF_RECONCILIATION.md` calls it "Authoritative" and supersedes
`plan/PROJECT_BRIEF.md` against it. That comparison was made against a document
no longer available for inspection, so **reconciliation's claims about what the
master brief said are hearsay and rank below this file** — as the precedence
block at the top already states.

Every requirement in this file is traceable to a document that *is* here. If the
master brief resurfaces, reconcile it against this file explicitly; it does not
win on age.

### D-176 — The gates run on Windows, and what cannot run there says so · Accepted

The first session to run `make gates` on Windows scored **17 of 23** on M2 and
6 of 8 on M1. The five M2 failures were already diagnosed in `CLAUDE.md` and
none of them was a defect in the product: the diff that fixes them touches
`scripts/` only, and the films, the caches and the profile assertions were
correct on this platform all along. M2 is **23/23** here now.

**The stand-in voice service is one implementation, trampolined.**
`stub_voice_service` writes a `#!/usr/bin/env bash` file and points
`SPOONSTILL_EDGE_TTS` at it. Windows spawns that through `CreateProcess`, which
cannot execute a shebang — the file is text there, not a program — so the three
gates that need speech failed with the service reported missing. D-155's class
exactly, which fixed the Rust tests and never reached the shell gates.

Rewriting the stand-in in batch was rejected: a second implementation of the
same behaviour is a second thing to keep in step, and the bash one is the half
that is verified on the platform the gates were written on. Windows gets a
two-line `.cmd` that runs **that same file** through `$BASH` — the shell already
interpreting the suite, named absolutely rather than resolved against whatever
`PATH` cmd.exe inherits (D-103's rule, and D-155's). It therefore adds no
dependency the harness did not already have, which is what ruled out `ping` for
the delay and `timeout.exe`, the latter refusing to run at all with stdin
redirected — which is how every child here is spawned.

Checked before it was built: a `.cmd` named in `SPOONSTILL_EDGE_TTS` really is
spawnable by the product on Windows, measured through `still voices` rather than
assumed from Rust's documentation.

**A gate that borrows the stand-in now gives it back, however it leaves.**
`stub_voice_service` exports into the shell, and both gates that call it removed
the export as their **last statement** — after ten `return 1` paths. A gate that
failed therefore left `SPOONSTILL_EDGE_TTS` pointing at its stand-in for every
gate that ran afterwards.

That is how the shebang defect presented, and the presentation was misleading:
`gate_bounded_audio` returned at its first render, the export survived, and
`gate_tts` four gates later failed against a stand-in it never asked for. One
broken gate reported as two, and the second report named the wrong cause. The
borrow is returned on every path now, by a wrapper that is the body's only
caller.

**The first draft of this decision got that wrong, and the correction is the
point.** It claimed the leak was unconditional and therefore that `gate_tts` was
red on the CI runner — with a `status=0` "measurement" to prove it. The
measurement was of a stand-in exported by hand in a scratch shell, not of the
script, which has cleaned up after itself on the success path since the
stand-in was written. The runner was green, and the run log says so.

Checking that is what found the real defect, which is narrower and more useful:
not *the export leaks* but *the export leaks when a gate fails*, invisible on
the platform where the gate passes. **A gate's own cleanup is a claim about its
failure paths, and the only way to read it is to look at where they return.**
`gate_tts` keeps a defensive `unset` — one line, and it makes a gate that
branches on tool availability independent of what ran before it — but it is
belt and braces and the comment there says so.

**`stat` has two spellings and only one of them fails when it is wrong.** The
mtime check was BSD's `-f %m`; GNU `stat` reads `-f` as `--file-system` and
answers a six-line filesystem dump, so the gate compared two dumps differing in
their free block count and reported a render as having rewritten `project.yaml`.
`mtime_of` tries GNU's `-c %Y` **first**, because BSD rejects `-c` outright while
GNU *accepts* `-f` and answers a different question — the spelling that fails
cleanly belongs second. The result is then required to be a number, so no branch
can hand back a dump or an empty string and have the comparison pass by
comparing two equal wrong things (D-116, D-154).

**`HOME` is macOS's answer to where machine state lives, and nobody else's.**
`config_dir` reads `HOME` on macOS, `APPDATA` on Windows and `XDG_CONFIG_HOME`
on Linux. Seventeen sites redirected `HOME` and so redirected **nothing** here:
every assertion about a fresh machine was made against the real
`settings.yaml`, and the suite was **editing the settings of whoever ran it**.
Gate 7i sets a fallback voice four steps before checking that a machine with no
fallback writes none, so the second step found the first step's voice and
reported the product broken.

`with_machine_state` sets all three variables rather than choosing one by
`uname`, because each platform reads exactly one and ignores the rest: there is
no branch here to get wrong, and the harness holds no second copy of a rule that
already lives in `config_dir`. `APPDATA` is converted with `cygpath`, because it
is read by a native process that joins it to a path. This is D-071's existing
rule — *a gate that needs machine state asks the product* — extended from
`machine_state_dir`, which asked correctly and was then handed a `HOME` that
meant nothing.

**Gate 7i's first three renders were about a machine with no fallback and did
not redirect at all.** The gate already carries the note that redirecting
asserts "the rule and not whatever the machine running it happens to be set to";
those three never got it. It fails on any machine whose owner has ever run
`still voices --use`, Mac included. Redirecting them also makes the two
*silenced* assertions mean what they say: under the ambient machine they would
pass whether `--voice` did anything or not (D-154).

**Cancellation is a console event on Windows, and the harness cannot send one.**
M1's gate 5 sends `kill -INT`. Measured rather than reasoned about: a
3600-frame render, signalled the moment it reported progress, **rendered every
one of its 3600 frames and wrote a 32 MB film**, while `wait` returned 130.
The signal reached MSYS's job record and nothing else.

The product's half is built — `ctrlc::set_handler` registers a
`SetConsoleCtrlHandler` there, so a real Ctrl-C in a real terminal reaches the
same `request()`. What does not exist is a way for this shell to deliver
`CTRL_C_EVENT` to a native process it started with redirected pipes. So the gate
**skips on Windows and says why**, which is gate 7h's precedent in this same
suite and D-134's rule: a gate that fails for a reason that is not a defect is a
gate people learn to ignore.

That skip is stated loudly because two of the gate's three assertions *pass*
under the broken signal: 130 is non-zero, so "an interrupted render reported
success" is satisfied by a render that was never interrupted, and a render that
completes leaves no `.partial-` file. Only the destination check fails. A later
session that makes this green by relaxing that one check will have a gate that
asserts nothing — D-116's trap, laid where the next person will step.

**Not fixed, and not ours: Smart App Control.** This machine enforces it
(`VerifiedAndReputablePolicyState: 1`), and it blocks freshly linked unsigned
binaries by hash — proc-macro DLLs, `cargo test` binaries, and
`target/release/still.exe` itself, which produced `Permission denied` across
whole gate runs and a different score on each of three consecutive runs. It is
why `cargo clippy --workspace` cannot complete here: `webview2-com-sys`'s build
script is blocked outright. Rebuilding a blocked file clears it, which is why
the 23/23 above is a real result and not a lucky one. No harness change can fix
an OS policy that refuses to run the product, and turning it off is the
machine owner's decision and irreversible, so it is recorded rather than worked
around.

### D-177 — A gate greps a log it filled, not one another gate filled · Accepted

`make gates` is 39 of 39 on macOS and 23 of 23 on Windows, and one of those 39
was passing because of a row a different step had written four renders earlier.

Gate 7i's D-169 half is the claim that **a project made while a machine fallback
is set keeps that voice after the machine changes its mind** — the thing that
keeps ten parts of one film matched a month later. It asserted it by rendering
the folder and grepping `runs.csv` for `voice=en-AU-NatashaNeural`.

`runs.csv` is append-only, and the D-168 half five steps above renders the *same*
project under the *same* redirected machine state with that *same* voice. So the
row was already in the file before this half rendered anything.

**Reproduced rather than reasoned about**, by making the regression D-169 exists
to prevent: the `tts:` block was deleted from the folder `still new` had just
written, which is exactly the state of a project made before D-169 landed. The
film then spoke `en-US-GuyNeural` — the machine's *new* answer, the failure in
full — and the gate reported the voice kept. The voice rows in order say it
plainly:

```
voice=en-AU-NatashaNeural     <- the D-168 half's render of $proj
voice=en-AU-NatashaNeural     <- ditto, its second scene
voice=en-US-GuyNeural         <- $made, having kept nothing
```

**The fix is a state directory nothing else writes to**, not a different voice.
Picking a voice no other step uses is what the D-168 half's own comment already
does, and it is the weaker answer: it holds only until somebody adds a step, and
the failure when they do is silent. A fresh `with_machine_state` directory makes
the row this half greps for a row this half wrote, by construction, and needs
nobody to remember anything.

**A second assertion goes with it, and it is the one that states the property.**
Both rows can sit in one file at once, so a grep for the *right* voice cannot
see an overrule on its own — only the *absence* of `voice=en-US-GuyNeural` says
the machine's new answer was spoken by nothing. Mutation-tested both ways: clean,
one Natasha row and a pass; mutated, one Guy row and both assertions fire.

**And the last call in that gate was reading the operator's own machine.** The
silent-project half — *a project with nothing to speak is never asked for a
voice* — rendered without redirecting anything. On a machine whose owner has run
`still voices --use`, **nothing** warns, so that assertion passed by finding
nothing to check; it also wrote into that operator's real activity log, which is
the complaint D-176 makes about seventeen other sites. It runs under the same
no-fallback machine as the three renders at the top of the gate now.

**What this is an instance of.** D-176 fixed a `HOME` redirect that redirected
nothing and D-154 named the vacuous resume gate; both are *a gate that passes by
finding nothing to check*. This is the third shape of it: **a gate that passes by
finding something another gate left behind.** The tell is the same one D-162 and
D-154 record — an assertion that cannot fail for the reason it names. Where a
gate greps an append-only file, the question to ask is not *is the right thing in
it* but *could only this step have put it there*.

**`make gates` is 39 of 39**, unchanged in count: gate 7i grew an assertion and
lost a dependency on its own history.

### D-178 — A short join names the scene, and a failed export leaves nothing invisible · Accepted

**Reported as** *"when I export, the file is hidden in the folder — I have to
export several times to make it visible."* Two defects, one visible to the
operator and one underneath it, and the visible one is a **consequence** of the
invisible one. Both were read out of `runs.csv` rather than reasoned about.

#### What actually happened

Four exports on 2026-09-15, 06:23 to 06:35, of a 50-scene 4K project. Every one
failed the D-041 film assertion with the same three numbers:

```
nb_frames:      expected 10522, found 4244
video duration: expected 350.733333, found 141.465333
```

**The arithmetic is an address.** Summing the `-frames:v` of all fifty scenes
out of the same log: scenes 1..=22 total **4243** frames and the film holds
**4244**. So the film is scenes 1 to 22 and stops. Scene 23's segment,
`seg-9c1d8ae0f0e62406.mp4`, was rendered at 05:33:51 onto the SMB volume
`/Volumes/home/…` — the run that also logged `Error closing file: Bad file
descriptor` and nine `ffprobe … no response after 30s`. The project folder was
then copied to `~/Downloads`, damaged segment and all.

The reuse check (D-110) reads the container header — profile plus declared
`nb_frames` — and that file's header is intact. Its picture is not. FFmpeg's
concat demuxer stopped at it and **exited 0 with no warning**, which is the
exact behaviour `ffmpeg-findings.md` §5 measured and the entire reason D-041
makes the assertion ours.

#### Why it could never recover

The assertion caught it, so no wrong film shipped — that half worked. What it
then reported was the **film**, which is the one file in the run that is not at
fault, and nothing evicted the bad segment. Every retry reused it and failed
identically. The operator, reading an error about a file they never made, did
the only thing available: moved the destination. `ch 4/ch 4.mp4`, then
`Downloads/ch 4.mp4`, then `Downloads/cha 4.mp4`. Three folders, four failures.

`MediaError::JoinStopped` replaces the `nb_frames` mismatch when the film is
short: the first segment whose running total passes what was actually written
is the one the join could not read through. It names the scene, names the file,
**discards it**, and says that rendering again rebuilds that one scene. The
eviction is the same judgement `render_one` already makes when a cached segment
fails its probe — a file that passed the header checks and has no picture is
not a segment, whatever its name says.

**The one-frame overshoot is why the rule is stated as it is.** The film is
4244 and the scenes before the break total 4243, so a rule looking for an exact
boundary finds none. It is the first running total to *pass* the count, not to
equal it.

#### The hidden file

`atomic::partial_path` writes `.<name>.partial-<pid>-<n>.<ext>` beside the
destination. The leading dot is right while the run is alive: a half-written
film is not mistaken for a finished one, not indexed, not picked up by a backup
mid-write. It is wrong the moment the run is not alive, and **the destination
of a film is the operator's own folder, not a cache we own** — so four
invisible part-films accumulated across three folders with nothing in the
product able to see them again, and nothing in Finder able to show them.

Measured first, because the obvious theory was wrong: a dot-to-visible rename
sets **no** hidden flag (`ls -lO` shows none, no xattr) and Finder does list the
renamed file. It is not a flag and not an "execution policy". It is litter.
What the operator described as *the file is hidden, and exporting again makes
it visible* is a correct observation with an incorrect cause: a failed export
leaves an invisible part-film, and a later successful one produces a visible
`.mp4`.

Two changes, because the leak has two halves:

- **`atomic::Partial`** — an RAII guard. Every failure path in
  write-beside-then-rename has to remove the temporary, and there is always one
  more path than the author remembered. The one that shipped was a **failed
  rename**: `move_into_place(&temporary, dest)?` propagated with `?` and left
  the file. A guard cannot be skipped by a `?` and runs while a panic unwinds,
  which is D-123's reasoning applied to the one artifact an operator actually
  looks for.
- **`atomic::sweep_partials`** — litter from a run this process never saw: a
  crash, a force quit, a power cut. Run **before** the join rather than after,
  so it goes even when this run fails too.

**The sweep's predicate is the whole safety argument**, because it deletes
inside a folder this program does not own. `is_abandoned_partial`'s rule in
`film.rs` — starts with a dot, contains `.partial-` — is safe inside
`.spoonstill/` and is **not** safe in `~/Downloads`, where it would take a
stranger's `.notes.partial-backup.txt`. `is_partial_of` matches the exact shape
`partial_path` writes, scoped to one destination filename, with both counters
required to be digits. Pinned to the writer by
`what_partial_path_writes_is_what_the_sweep_recognises`, so the two cannot
drift apart into a sweep that recognises nothing.

#### One hole in the sweep, found by reviewing it rather than by it going wrong

The render lock is per **project** (D-113), and a destination folder is not a
project. Two projects exporting to one path — which is already last-writer-wins
and already loses somebody's film — would have had the second run's pre-join
sweep delete the first run's part-film *mid-write*, turning a silent overwrite
into a rename failing with an `ENOENT` nobody could explain. Strictly worse than
what it replaced.

So a partial that has been written to within the last minute is left alone: a
file something is still writing has just been written to, and a join is a stream
copy that writes continuously. The guard **delays** collection rather than
preventing it — litter from a crash thirty seconds ago survives one render and
goes on the next — which is the right way round, because being wrong in that
direction costs a render's delay and being wrong in the other deletes a film
somebody is making.

The clock is a parameter (`sweep_partials_settled_before`), so the rule is
testable without sleeping for a minute — D-144's shape: the input that decides
is passed in, not arranged for.

#### Mutations

Five, each caught by exactly one test. Restoring `self.keep = true` on a failed
rename fails `a_failed_rename_does_not_leave_an_invisible_file_behind`; making
`sweep_partials` return 0 fails
`litter_from_a_dead_run_is_swept_and_a_strangers_file_is_not` and nothing else;
the attribution tests are built from the log's own fifty frame counts, so
`the_scene_a_short_film_stopped_at_is_named` reproduces 10522/4243/4244 rather
than agreeing with whatever the new code computes.

#### Not done, deliberately

**The reuse check still reads the header.** Verifying a cached segment's bytes
means decoding it, and D-096 is explicit that the reuse check must stay as fast
on six hours as on four seconds — at 500 scenes that costs more than the
re-encode it would save. The trade is unchanged; what changes is that being
wrong about it is now self-repairing instead of permanent.

### D-179 — A probe that ran out of time is tried again, because the stall is not the file · Accepted

**Found while reading the same `runs.csv` as D-178**, and it is the reason that
log had a damaged segment in it at all. Ten `ffprobe` calls ran out of time on
the SMB volume `/Volumes/home/…`, each one failing the scene it belonged to.

**What they have in common is not size, and that is the whole decision.**

```
36.7s  decoding  .seg-1dacd883fec0044e.mp4.partial-28740-197.mp4
31.1s  decoding  .seg-c0f89088c4c2f8d2.mp4.partial-2198-88.mp4
30.0s  header    12.jpeg
30.0s  header    tts-c550868aa8c2bc33.wav
        … ten in total
```

Three of them are a **1376x768 JPEG and two normalized narrations** — files of a
few hundred kilobytes. No amount of scaling the ceiling by file size would have
saved one of them, which is the fix that suggests itself and is wrong.

**Nine of the ten are a read-after-write.** Seven are `.partial-` segments
probed the instant FFmpeg wrote and closed them, and two are normalized
narrations the same. Only `12.jpeg` is a plain read of a file that had been
sitting there. A share that has just taken a write and has not settled is the
textbook transient stall, and the same volume probed hundreds of other files in
those runs without trouble.

So the ceiling stays where it is and a probe that hits it is **tried once
more**. This is D-094's judgement arriving at the other process boundary: a
failure whose cause is a network is retried, and one whose cause is the media is
not. An `ffprobe` that ran and reported the file is not media has answered the
question; asking again gets the same answer more slowly.

**`DEFAULT_PROBE_TIMEOUT`'s own comment claimed the property the log
disproves** — *"Generous against a slow network volume, short against a hang."*
It was generous against neither. The comment now says what the evidence says,
which is D-151's rule about a program's own writing.

**What it costs is stated rather than hidden:** a probe that is genuinely stuck
takes twice the ceiling to report. That is the trade — one extra wait on a hang,
against a 500-scene render failing because a share hiccuped once. It costs
nothing on a working machine, because it is only reached after a probe has
already run out of time.

**D-096 is untouched.** That decision scaled the *counting* probe by frames and
was right; four hour-long scenes failing at a flat 30 s is a different fault
with a different cause. Seven of the ten timeouts here are counting probes that
had already been given D-096's larger ceiling and stalled anyway, which is what
says the remaining problem is not arithmetic.

**Tested at both levels, because one of them is D-116's trap.** `with_retries`
is separate from `probe_inner` so the rule can be driven by a closure that fails
on demand — a policy tested only through a real `ffprobe` is tested on the one
input that cannot exhibit the case it is about. The wiring is then proved
against a **real** `ffprobe` on a FIFO with no writer, which is the one input
measured to make it block rather than answer: both attempts run out of time and
the clock has to show two. Asserted as a **lower** bound on elapsed time, the
safe direction on a shared runner (D-130) — a loaded machine makes it more true,
never less. Unix only, and said so rather than skipped silently, because there
is no FIFO to make on Windows.

Two mutations, each caught. `PROBE_RETRIES = 0` — the shipped behaviour — fails
both tests, the wiring one reporting *"waited 426ms for a ceiling of 400ms"*.
Retrying `Err(_)` rather than only a timeout fails the policy test alone, on the
arm that says a verdict about the file is not retried.

**And end to end, twice over.** A segment damaged the way the SMB volume damaged
one — zeroed through the middle of `mdat`, header untouched — makes the join
stop and exit 0, is named, is discarded, and leaves the output folder holding
nothing invisible. Rendering again reuses five of six segments, rebuilds the one,
and produces a film **byte-identical** to one built from a cache that was never
damaged. Compared against a control project of the **same folder name**, because
`project_id` is the basename and it seeds the move (D-035) — the first attempt at
that comparison used a differently-named folder and reported a difference that
was correct and meaningless, which is D-146's own trap repeated.

### D-180 — A test invocation owns its output, so two sessions cannot delete each other's · Accepted

**Found in two outside audits of 2026-09-19 and put first in the work order,
ahead of six findings about the product, because while it stands every one of
those findings is measured on an instrument that can lie.**

`crates/spoonstill-media/tests/common/mod.rs` built
`target/spoonstill-test-out/<test>` — a fixed path keyed on nothing but the test
name — and `remove_dir_all`'d it on entry so a rerun could not pass on a file
the previous run left. Two concurrent copies of one test in one checkout
therefore delete each other's output mid-flight.

**Reproduced here before it was believed, three times out of three.** A second
copy of `the_production_recipe_at_1080p_is_frame_exact`, started the moment the
first copy's `.partial-` file appeared (observed at 0.08–0.11 s, not guessed at
with a sleep), gives `[101, 0]`:

```
the production recipe renders: Exit { program: "ffprobe", …
  /…/spoonstill-test-out/production-1080p/.segment.mp4.partial-7253-0.mp4",
  code: Some(1), stderr: "… No such file or directory" }
```

The first copy's `ffprobe` is looking for a temporary the second copy's
`remove_dir_all` has just taken. Nothing about the product is wrong; the harness
reports it broken.

**Why this is not a tidiness finding.** This author runs several models in
parallel terminals against this one tree — three audit directories written
against one commit is the evidence. One audit's own `make gates` scored M1
**7/8** and 8/8 on an isolated re-run of the failing test, which is this defect
exactly. **A gate suite that can fail for a reason outside the product is a gate
suite whose failures get explained away**, and this project has already written
that lesson down twice (D-153's gate that passed while running no command,
D-154's resume gate that measured nothing).

`CARGO_TARGET_DIR` is not a workaround: `workspace_root()` is derived from the
manifest path, not from the target directory.

**The run id goes under the test name, not above it.** The directory a human
looks in is still the one named after the test that failed —
`spoonstill-test-out/production-1080p/run-<pid>-<millis>/`. It is `pid` **and**
wall clock because neither alone is enough: pids are recycled, and two processes
can start inside one millisecond.

**A `TempDir` is the obvious fix and is wrong.** These artifacts exist to be
looked at *after* a panic, and a temporary that vanishes on unwind removes the
evidence precisely when it is wanted. That is the whole reason this writes under
`target/`, and it is why the acceptance test asserts the two markers are still
on disk after both copies have exited rather than only that both exited 0.

**Per-invocation directories trade a race for a disk unless something collects
them**, and the fixed path at least held exactly one generation. So the sweep:
the newest **three** runs of a test survive and the rest go — but **only once
they have gone ten minutes untouched**. Both guards are load-bearing and
neither is sufficient alone. Without the count, `target/` grows without end,
and this tree is already 37 GB. Without the grace window, a busy afternoon of
four parallel sessions has one session deleting another's output the moment a
fourth run starts — which is the defect being fixed, wearing the fix's clothes.
**A delayed collection is the right way round** (D-178's sweep, same
judgement). Anything under a test's directory that is not a run directory is
from the layout before this decision and is collected on the same terms, rather
than sitting there forever.

**Ten minutes is measured, not picked.** The grace was an hour first, and an
hour is not a bound: this session's own mutation testing left **58**
`motion-matrix` runs and **188 MB**, not one of them collectable. The longest
test process in this crate is `caption_hostile_text` at **34 s** and the whole
media suite is **66 s**, and a live run's directory is touched as it writes — so
ten minutes clears anything real by more than an order of magnitude. The honest
bound is therefore *three generations, plus whatever an active ten minutes
produces*, and it is stated that way rather than as a flat three.

That number is pinned by a test, because the assertion that recent runs survive
passes for **any** non-zero window: a grace of one second would satisfy it while
being useless. Mutating the constant to `1s` fails
`the_sweep_leaves_a_recent_run_alone_however_many_there_are` on its floor
assertion, and mutating it to zero fails it on the behaviour. The tests drive
the shipped constant rather than a literal of their own, so tightening it
cannot pass silently.

**The acceptance test spawns two copies of itself**, which is D-155's pattern
for D-155's reason: no shell, no installed tool, arguments still a vector, and
the one program guaranteed to exist wherever these tests run. The overlap is a
**fact rather than a sleep** — neither copy proceeds until both have announced
themselves in a rendezvous directory that is deliberately **outside** the
directories under test, because a rendezvous living inside them would be wiped
by the very defect being measured and the test would fail for the wrong reason.
The twenty-second bound is D-149's bargain: a concurrency claim with no clock in
it fails as a deadline. And the exit status is worth nothing on its own — a
filter that matches nothing runs no tests and exits 0 (D-155) — so `1 passed` is
asserted too.

**Run against the unfixed code and seen to fail**, naming the defect rather than
a symptom: *"…/concurrent-namespace/marker holds another copy's pid: two
concurrent runs of one test shared one output directory"*.

**The sweep's two bounds are parameters, not constants, at the point a test
drives them.** Every run directory on this machine is seconds old, so a test
calling the shipped function would assert the right property on an input that
cannot exhibit the behaviour — D-116's trap, and D-144's answer to it.
**Four mutations, each caught by exactly one test**: dropping the grace guard
fails only `the_sweep_leaves_a_recent_run_alone_however_many_there_are`; never
collecting the surplus, never collecting a pre-D-180 leftover, and keeping the
oldest instead of the newest each fail only
`the_sweep_keeps_the_newest_runs_and_collects_the_rest`. Its two batches are
separated by more than a second because the rule is *by modification time* and a
filesystem coarser than the gap would order them arbitrarily — a test that ties
is a test people re-run (D-121).

**`media_dir()` is deliberately unchanged.** It is a content-named cache shared
on purpose, written through `build_cached`'s temporary-then-rename, and its own
comment already records the Windows sharing violation that taught it that. Two
sessions sharing a built fixture is the design; two sessions sharing an output
directory is the defect.

### D-181 — The join is stoppable, and a run the operator stopped publishes nothing · Accepted

**The one defect in either 2026-09-19 audit that reports success for work the
operator cancelled.** `concat::concat` took no [`Cancel`] and so could not
consult one: it waited with `child.wait_until(CONCAT_TIMEOUT)`, which reads a
clock and nothing else, and then renamed the film into place. `grep -rn Cancel`
over the three crates reached `scene.rs`, `film.rs`, `render.rs` and `pool.rs`
and **nothing else** — not `concat.rs`, not either `audio.rs`, not `import/`,
not the whole of `spoonstill-tts`.

**Reproduced end to end on a real 500-scene project, cache warm, no injected
delay.** A `SIGINT` sent the moment `joining 500 segments` appears:

```
joining marker seen: True
exit=0   reacted in 0.49s
film published: True  10,985,610 bytes
  500 scenes, 3000 frames, 100.021s (expected 100.000s)
```

Exit **0**, a film on disk, and nothing anywhere in the output saying a
cancellation was ever asked for. Afterwards:

```
exit=1   reacted in 0.46s
film published: False
still: cancelled — finished segments are kept, so the next run resumes from them
```

**The signal goes to the parent only, and that is not a detail.** The first
attempt used `killpg`, which signals FFmpeg too — FFmpeg then dies of the
signal, the join fails for an unrelated reason, and the run exits 1 looking
correct. **That reproduction would have refuted the finding.** The case that
matters is the flag being set with nothing else touched, which is exactly what
the window's Stop button does (`cancel_render` → `cancel.request()`, no signal
anywhere), and this author tests through the installed window. So the report
would have arrived as *"I pressed Stop and it made the video anyway."*

**Three checks, at three different points, and each is load-bearing.**

1. **Before the process starts.** A Ctrl-C landing between the pool returning
   and the join beginning used to start an FFmpeg it would immediately have to
   kill.
2. **While it runs**, at `scene.rs`'s cadence. That loop has polled `Cancel`
   since D-045; this is it arriving at the one process boundary that never got
   it. The `CONCAT_TIMEOUT` ceiling is kept and still reported exactly as
   `wait_until` would.
3. **Immediately before the rename**, which is the window the defect actually
   lives in. Everything above it writes to a temporary the `Partial` guard
   removes; the rename is the only thing an operator ever sees. At 500 scenes
   `validate` spends seconds probing the finished film, and a cancellation
   landing in there used to publish it.

`publish` is its own function for the third check rather than two statements
inline, because **a test can hold a function open and cannot hold open a gap
between two lines**. It is the one irreversible step in the join and it now
says so.

**A cancelled join is `FilmError::Cancelled`, not a media failure.** That
variant already existed, carried the right sentence — *"finished segments are
kept, so the next run resumes from them"* — and **nothing had ever constructed
it**: the pool's own cancellation collapses to one line inside `collect`, so
the only path that could have reached it was this one, and this one exited 0.

**Verified against the other three things a stopped export must not do:** a
film already at that destination is byte-identical afterwards (yesterday's
export survives), no `.partial-` litter is left, and the next render reuses all
500 segments and publishes normally.

**Each of the three checks is caught by exactly one test, and the third one
took two attempts.** Deleting the mid-join check makes
`a_running_join_notices_a_cancellation` fail on its deadline; deleting the
publish check fails the two tests that assert its two consequences; deleting
the pre-spawn check **passed everything** at first, because the wait loop
catches an already-set flag on its first pass and answers identically. That is
D-116 in its purest form — a test written for one guard, satisfied by another.
The fix is the input, not the assertion: the `Tools` in that test names a
binary **that does not exist**, so reading the flag before the process boundary
returns `Cancelled` and reading it after returns `BinaryMissing`. One input,
two distinguishable answers.

**The mid-join test stalls a real join on a FIFO**, the instrument D-179 used
on `ffprobe`, and its rendezvous is exact rather than a sleep: opening a FIFO
for writing blocks until a reader opens it, so *our `open` returning is FFmpeg
having started to read*. A sleep there would sometimes set the flag before the
process existed and the pre-spawn check would answer instead — passing while
proving nothing. Against the unfixed loop the test does not fail, it **hangs**
for `CONCAT_TIMEOUT`'s hour, so it carries its own 30-second deadline and that
deadline is the failure message (D-149). Unix only, and said out loud on
Windows rather than compiling to nothing (D-179's rule); the other two checks
are unit-tested on every platform.

**Deliberately not done here:** import, audio and speech still take no
`Cancel`. That is the larger patch — it changes public signatures in three
crates — and it is a *delay*, not a lie: SIGINT during validation is obeyed in
1.26 s at n=500 against 0.11 s during the pool. The join was split out because
it is the only one of the three that reports success for work that was stopped.

### D-182 — Saving one line reads the project's shape, not its media · Accepted

**Measured before and after, by counting processes rather than seconds**, on a
500-scene project:

| one narration saved | `ffprobe` spawns | the command |
| --- | ---: | ---: |
| as it shipped | **500**, and another 500 when the page reloaded | 1.58 s |
| now | **0** | **0.054 s** |

A thousand processes per keystroke-save, gone. `set_narration_inner` ran a full
probing `import::load` and used the entire result for one thing —
`if !matches!(project.mode, Mode::Convention)` — then threw it away and wrote a
text file. The page then called `load(project.root)`, which validated the whole
project again. Two full reads of five hundred scenes to record a sentence the
operator had just typed themselves.

**The cheap stage already existed; what was missing was a caller that stopped
there.** The folder scan, the YAML, the mode decision, the pairing and every
pure validation rule all run before the probe pool at `import/mod.rs:420`.
`still validate` on 500 scenes is **1.32 s** and `still validate --no-probe` is
**0.01 s**, so the probes are essentially the entire cost of reading a project
and everything before them is free.

**`SkipProbe` moved out of the CLI into `spoonstill_app::import`.** It was
behind `--no-probe` and nothing else; it now has two callers, and this codebase
has already paid once for one convention implemented twice (D-111). What it
gives up is stated where it is defined rather than where it is used: nothing is
measured, so a truncated photograph is believed and no D-145 undersized warning
can be produced. **A caller that reports problems to an operator wants
`ProbeCheck`; a caller that wants to know which scenes exist wants this one.**

**The command answers with the row it changed.** That is what lets the page
stop asking for the project back, and it is what keeps the rule in Rust
(D-010). `EditedScene` is deliberately **not** a whole `SceneView`: `index`,
`image`, `image_path` and `audio` cannot move when a text file is written, and
returning them from a probe-free read would be returning fields that can
disagree with the grid — a scene whose photograph is broken is dropped by a
probing read and kept by a probe-free one, so the two disagree about `index`
while agreeing about every field that comes from the scene's own spec.

Those five fields are read by one function, which `validate_project` now calls
too. A row that was edited and a row that was reloaded agree **by
construction** rather than by two people remembering the same rule — and the
rule is not obvious: a `.txt` beside a supplied recording is that scene's
**caption**, not its narration (D-106), so the badge stays `file` and the words
go somewhere else entirely.

**A scene the folder does not have is now refused.** Unreachable from the grid,
which can only send an id off a row it drew — and reachable from a webview,
which is what the check is for. Without it an unknown id wrote a `NNN.txt` that
paired with nothing and surfaced later as an unpaired narration with no trace
of where it came from. It is checked against the **scenes the importer can
see**, which is deliberately the permissive set: a scene whose photograph is
broken must still be editable, because writing what it should say is part of
fixing it.

**`None` means ask for everything.** If Rust cannot find the scene it has just
written to, something changed underneath; its cheap answer would be a confident
wrong one, so the page falls back to a full reload.

**The trade, stated rather than discovered.** Between a save and the next
Re-check, the page's *problem list* is as of the last full read — a narration
in a script nothing can draw (D-157) will not appear there until then. It
cannot reach a film: `render_project` does its own probing `import::load` and
refuses on errors, and warnings arrive through `FilmEvent::Warned` before the
pool starts (D-145). The Re-check button and the export both still do the whole
job.

**The tests do not count processes, and that is on purpose.** Counting them
needs an environment variable, which is process-global and races every other
test in the binary. **The photographs in these tests are text files instead**:
a probing read refuses them, drops both scenes, and the save fails with *"there
is no scene 001"*; a probe-free read keeps them and the save works. One input,
two answers, no environment and no process table. Swapping `SkipProbe` back for
`ProbeCheck` fails three tests verbatim, and has been seen to. Said out loud in
the test: on a machine with **no** `ffprobe` it would pass either way, because
`probes` is then false and every extension is believed — every CI leg here
renders real media, so every CI leg has FFmpeg.

**The page half was driven through the shipped `app.js` in node behind a stub
DOM**, the way D-166 and D-171 were checked, because a source assertion cannot
say what the page *does*. The reported sequence — open the narration cell,
type, press Enter — invokes exactly one command:

```
as it shipped:  set_narration, validate_project, voice_choice, …   (the reload cascade)
now:            set_narration
now, on null:   set_narration, validate_project, voice_choice, …   (the fallback, correctly)
```

and the row on screen afterwards is the row Rust returned, badge, voice,
caption and all.

**Six mutations, each caught.** Restoring the probe (3 tests), deleting the
scene-exists check (1), never returning the row (3), a recording's words
becoming its narration (1), and on the page: putting the reload back (1) and
never applying the returned row (1). The page's two halves are asserted
together because **either alone passes against the defect** — keeping the
reload *and* applying the row is slower than before, and applying nothing while
dropping the reload leaves the operator's own sentence off the screen they just
typed it on.

### D-183 — Every level of ink is readable, and the keyboard can see where it is · Accepted

**Four accessibility defects in the window, each measured rather than
eyeballed, and now each held by a test that computes the number instead of
restating it.**

**`--ink-3` was below the AA minimum everywhere, and it is used 42 times.**
Recomputed here from the `oklch()` tokens rather than sampled off a rendered
canvas — an independent method from the audit's, agreeing **within 0.02**:

| `--ink-3` on | dark | light |
| --- | ---: | ---: |
| page | 3.99 | 3.46 |
| panel | 3.81 | 3.81 |
| raised | 3.61 | 3.63 |
| grid | 3.93 | 3.87 |

`--ink-2` is already 6.52–7.41:1 in both themes, so there is no palette
problem — only the one token is short, which is what makes this two numbers
rather than a triage of 42 sites.

**The audit's proposed values are not enough, and finding that out is the
substance of this decision.** It solved for four backgrounds. There are
**ten**, and `--ink-3` really lands on eight of them: `--hover` through
`.grid tbody tr:hover td` and `.projects li:hover`, `--eb` through
`.grid tr.problem td`, `--in` through the fields, `--c` through the cards. At
the proposed `0.598` / `0.541` a hovered row in light mode is **4.20:1** and a
problem row is **4.34 / 4.35** — still under. **Hover is not an edge case in a
grid: it is the state every row an operator is reading happens to be in.**

So the values are solved against every surface the ink can actually land on:
**dark `0.545 → 0.612`, light `0.605 → 0.520`**, worst case **4.59:1** in both
themes with about 2% of headroom. The hierarchy survives — 16.9 / 7.4 / 5.3
dark, 15.3 / 6.5 / 4.9 light — and a test asserts that too, because the
cheapest way to satisfy a contrast rule is to make all three tokens the same.

**`--accent-soft` is the one surface no value clears**, and it is fixed where
it happens rather than by moving the token further and flattening the series:
a selected voice row steps its secondary text up to `--ink-2`. That is not an
invention — **`.chip.on .n` already did exactly this, on exactly that
background**, before any of this. A selected row is the row being read, so its
metadata being *more* legible is right anyway. The rule is asserted by a test
of its own, because the contrast test's omission of that surface is only
honest while it exists.

**`.arrange { opacity: 0.42 }` composited its label to 2.19:1 dark and 1.98:1
light** — enabled controls that read as disabled, in the column an operator had
already failed to find once (D-101). The comment above it argues correctly that
they must be visible at rest; 0.42 is simply the wrong instrument. **The
transparency is what made the number meaningless, so the transparency is what
went**: `--ink-2` at rest (7.06 / 7.18) is still a step below the row's own
text, and the whole group steps up to full ink under the pointer or focus. The
genuinely disabled buttons keep their own `opacity: .3` and stay plainly
distinct — WCAG exempts them, and that is the one thing in this column meant to
be indistinct.

**The stylesheet had zero `:focus-visible` rules.** Three selectors set
`outline: none` and tinted a border instead, which for somebody who cannot see
where the caret is removes the only indication of where they are. Each now has
a `:focus-visible` companion that puts a real ring back, and **nothing changes
for the mouse**. The test does not look for the rules: it finds every selector
that gives up the ring and requires the same selector back with
`:focus-visible`, so a fourth one added tomorrow is caught.

**The narration cell was a `<span>` with a click handler** — no `tabindex`, no
`role` — so the one thing the scenes grid exists to let an operator do could not
be done without a mouse, and a screen reader announced it as text. It is a
`role="button"` with `tabindex="0"`, Enter and Space open the editor (Space
with `preventDefault`, or the grid scrolls out from under the editor about to
open), and **focus goes back to the row when editing ends** — including the
Escape and error paths, or every edit drops the keyboard at the top of the
document. The redraw detaches the cell, so the focus is restored by finding the
new one.

**Driven through the shipped `app.js` in node behind a stub DOM**, the whole
keyboard path:

```
cell tabIndex: 0   role: button   label: Narration for scene 001
Enter opened an editor: true   default prevented: true
commands invoked: [ 'set_narration' ]
focused after the save: .narration
```

**Six mutations, each caught by exactly one test:** the palette as it shipped
(names the surface and the ratio), the series flattened to pass by cheating,
the focus ring taken away again (names the selector to add), the arrange
opacity restored, the cell returned to a plain span, and the accent-soft
step-up removed.

**The contrast arithmetic is a second implementation, in the test, on
purpose.** Thirty lines of oklch-to-sRGB and WCAG luminance rather than a
crate: the window has no build step and no dependencies of its own, and a
number the design was chosen against is worth exactly what an independent
computation of it says — D-172's golden vector, same reasoning. The surfaces
are **listed** rather than derived, because which background a piece of text
can sit on is a fact about the markup, and each entry says which rule puts it
there.

**Deliberately not taken:** Gemini's `::-webkit-scrollbar` styling and
`transform: scale(0.98)` on `:active` are cosmetic and cannot be verified on
this machine (the scrollbar argument is specifically about WebView2). Its
`tabular-nums` on `.l-detail` is refused outright: that element is already
`var(--mono)`, and a monospace face has fixed-width digits by definition, so it
prevents jitter that cannot occur.

### D-184 — An artifact is measured once a run, not once a scene · Accepted

**Measured on a 500-scene project, warm cache, one binary against the other,
same fixture state:**

| | `ffprobe` spawns | of which the shared silence | warm render |
| --- | ---: | ---: | ---: |
| before | **1,501** | **500** | 4.80 s |
| after | **1,002** | **1** | **4.14 s** |

The 1,501 is the audit's count reproduced to the digit: 500 images, 500
segments, the film, and **five hundred probes of one silence file**. Many
scenes resolving to one artifact is the *ordinary* case here — one recording
used throughout, one line repeated, a folder of silent stills — which is D-108's
own observation arriving one layer along. D-108 stopped the artifact being
*made* sixteen times; every scene then measured it anyway.

**The wall clock is 0.66 s, and the estimate said 1.2–1.6 s.** Eight
interleaved runs, medians 4.80 → 4.14, and the two ranges do not overlap
(before 4.68–5.46, after 3.96–4.25). Interleaved rather than batched because
this machine has an ordinary desktop load on it and a benchmark that measures
one column before the other measures the drift (D-162). **The estimate assumed
the saved probes were on the critical path in proportion, and they were not:**
the 1,002 that remain are the image and segment probes in the segment stage,
and D-146 overlaps the audio stage with it, so a third of the probes were
already hidden behind work that had to happen anyway. That explanation is a
hypothesis; the 0.66 s is the fact, and it is what is reported.

**It is not a trust cache, and the distinction is the whole of the safety
argument.** The memo lives on one `AudioCache`, which is built once per render,
so it remembers nothing across runs and nothing across projects. Every artifact
is still measured — once — by the same `audio::measure` that re-asserts the
normalization profile. What is reused is the evidence of a check made seconds
ago, **in this process, by this process, on a file only this process may
write**: two renders of one project are refused by `render.lock` (D-113).
D-110 records what reusing something on weaker evidence than a fresh check
costs, and this is not that.

**Keyed on the kind as well as the key.** `key_lock` keys on the `u64` alone
and is right to — a collision there costs two unrelated artifacts a needless
queue. A collision **here** would hand one scene another scene's path and
duration, which is a film of the wrong length reported as correct. The pair is
the same one that names the file on disk.

**Single-flight, in the shape this codebase already uses twice** (D-108,
D-173): the map lock is held only long enough to claim a cell, and the cell
lock is held across the probe. Two workers wanting one artifact queue behind
each other and share one answer; two wanting different artifacts never meet,
which is what keeps D-108's promise that the fast path does not serialize the
run.

**The producer's own measurement counts.** `spoonstill_media::audio`'s `finish`
probes the temporary before renaming it, so the number a cache *miss* hands
back is a measurement of the same bytes a reader would probe — not a computed
length, which would break D-021. Without remembering it, the scene that made
the artifact would leave the next one to probe it anyway.

**Four mutations, each caught by exactly one test**, and the measurement is a
parameter so the tests can *count* it (D-144's shape, D-173's precedent) —
what this exists for is how many processes a render spawns, and nothing
observable from outside can show that. Removing the memo counts 500 instead of
1; remembering a failure hands the second scene the first one's failure;
keying on the `u64` alone hands one kind the other's duration; and holding the
map lock across the measurement **fails on a ten-second deadline** with
*"only 1 of 2 measurements were ever in flight at once"*. That last one was a
`Barrier` first, which **hung the whole test run** instead of saying why —
D-149's rule, and it took a second pass to get right.

**Gate 4c grew rather than a twenty-fourth being added** (D-177's shape): it
already rendered sixteen scenes sharing one narration with no voice service,
which is the exact input. It now runs that render a second time, warm, with
`SPOONSTILL_FFPROBE` pointed at a counting stand-in, and asserts the shared
artifact was probed **once**. Against the unfixed code: *"the one shared
narration was probed 16 times, not once"*. The stand-in is one bash file with
a two-line `.cmd` trampoline into it on Windows, built exactly like
`stub_voice_service` for exactly its reasons (D-155, D-176), and the borrow is
returned on every path through a wrapper. The gate also asserts **at least 16
probes in total**, because a counter wired to nothing reports zero and would
pass the real check by finding nothing to count (D-125, D-154).

**Verified end to end, three ways.** A cold 500-scene render is **byte-identical**
before and after. A cache entry whose header is destroyed is still evicted,
rebuilt, and produces a film byte-identical to one from a cache that was never
damaged. And `make gates` is 39 of 39.

**Noticed and deliberately not acted on, because it is neither caused nor
worsened by this.** A cache entry truncated to 200 bytes is still a
*structurally valid* WAV — 48 kHz, stereo, s16, duration 0.001 s — so
`measure` accepts it and every scene renders one frame: 500 scenes came out as
a 16.7-second film instead of a 100-second one. Checked against both binaries
and they behave identically, so this predates the memo. The interesting part
is that it is **checkable**: a silent artifact's key *is* its sample count, so
a file claiming 0.001 s under a key that says 2.0 s is provably wrong without
probing anything else. That is D-110's judgement one layer along and it is a
change of behaviour, so it is the author's call rather than this commit's.

### D-185 — No keystroke rebuilds a list or crosses the process boundary on its own · Accepted

**Measured through the shipped `app.js` in node behind a stub DOM, by counting
the work rather than timing it:**

| typed | before | after |
| --- | ---: | ---: |
| 12 characters into the scene filter | **12** grid rebuilds | **1** |
| 9 characters into the subtitle box | **9** `subtitle_preview` calls | **1** |

A grid rebuild is `rows.innerHTML = ""` and every `<tr>` built again —
**about 8,500 elements at 500 scenes**, including each row's `img.src` and its
three buttons.

**Five handlers, not the two the audit named**, because the rule is what
matters and there were three more of it one line apart: `search` and
`voice-search` each empty a list and refill it (the second one over the
provider's entire voice catalogue), and `subs-text`, `out-name` and `out-dir`
each ask Rust. One helper covers all five, and a test derives the set rather
than listing it, so the sixth is caught too.

**Nothing stale can be drawn, and that is why the coalescing needs no token of
its own**: every coalesced function reads its field's **current** value when it
runs, not a value captured when it was scheduled. Proven rather than asserted —
typing `001` into a 500-scene filter inside one frame gives one rebuild showing
**one row**, not the 500-odd that `0` matches.

**The interesting choice turned out not to be one, and finding that out is
worth more than the choice.** The first version of this decision said the
helper must throttle rather than debounce, *"because a debounce would postpone
the redraw for as long as somebody kept typing"* — and there was a test
forbidding `cancelAnimationFrame` to enforce it. **That is true of a
`setTimeout` debounce and false of this one.** `cancelAnimationFrame` followed
by `requestAnimationFrame` inside one frame still runs on the next, so both
forms redraw exactly once per frame. Measured both ways: twelve keystrokes over
twelve frames gave **twelve** redraws either way, and twelve inside one frame
gave **one** either way. The comment and the test are corrected; the form
shipped is kept because it holds no handle and cannot cancel a callback that
has already begun, **not** because it behaves differently. A test that forbade
the other would have been pinning a preference and calling it a property.

What the test asserts instead is the one thing that can silently undo this: a
version of the helper that calls straight through would leave every handler
*wrapped* and every keystroke doing the work again. Mutating it to `return ()
=> fn()` fails with that sentence.

**`refreshOutput` gained the net `drawPreview` has had since D-106.** It
crosses the same boundary and had none, and it paints the destination path —
the one thing the Output screen exists to be right about. Coalescing makes two
answers overlapping rarer, which makes a stale path **harder to notice** rather
than impossible, so the token went in with the coalescing rather than instead
of it. Its variables are held until the token is checked, so a discarded answer
also leaves `outFull` and `outError` alone.

**Three mutations, each caught by exactly one test:** one handler losing its
wrapper (the derived scan names the statement), the helper calling straight
through, and `refreshOutput` losing its token check. The derived scan also
asserts it found at least five handlers, because a scan that matches nothing
passes by finding nothing to check (D-125, D-154).

**Deliberately not done: row windowing.** `AI Model/claude/plan.md` rejects it
and this measurement is the reason to keep rejecting it — one redraw per frame
instead of twelve removes most of the cost, and virtualizing the table would
cost browser find-in-page over the whole list, screen-reader row counts and
scroll restoration, on the strength of a 31.5 ms figure its own authors said
"is not evidence of a multi-second freeze". If it is ever reconsidered, measure
in the real WKWebView and WebView2 first.

### D-186 — Stop reaches every phase, and a run that was stopped is not a run that failed · Accepted

**D-181 gave the join a `Cancel`. This gives one to the other three phases, and
the timing turned out to be the smaller half.**

| SIGINT at n=500 | before | after |
| --- | ---: | ---: |
| during import/validation | **1.09 s** to be obeyed | **0.01 s** |
| during the segment pool | 0.09 s | 0.10 s |

**What the operator was told is the part worth fixing.** Ctrl-C during
validation did not report a cancellation — it reported *"**7 problems** stop
this render — fix them, or run `still validate` to see them again"*, and on
the next four runs 7, 6, 6. **The count varies because it is however many
`ffprobe` children the signal killed**, each one surfacing as an unreadable
photograph. So pressing Ctrl-C told the operator that six or seven of their
photographs were broken, differently each time.

And cancelling during the pool said *"**1 scene failed to render**: scene *:
cancelled"* — the same sentence a genuinely broken scene gets, over a run
nobody said had failed. All three phases say one thing now:

```
still: cancelled — finished segments are kept, so the next run resumes from them
```

**`ImportError::Cancelled` exists because the alternative was silent.** A
cancelled probe pool hands back `NotAdmitted` for every row it never started;
the old code turned each into a default with no resolved image, and the
resolution loop drops a row with no image. So `load` would have returned
**`Ok(project)` holding however many scenes happened to finish**, and every
caller would have believed it. There are **two** checks, not one: any
`NotAdmitted` row, and the flag itself after the loop — because a signal
landing in the final moments leaves every row `Done` and is exactly the case
that produced the false problem count.

**`Stopped` splits a cancellation from a failure** at the point where the two
used to be one `Failed` row reading `cancelled`. The distinction is not
cosmetic: the old row went through the same formatter as a real defect and
came out as *"1 scene failed to render"*.

**`Cancel` and `CANCEL_GRACE` moved into `command.rs`**, beside the waiting
they interrupt, and are re-exported so every `scene::Cancel` in the tree still
resolves. Four things consult the flag now and three are nowhere near a scene.
With them went **one** cancellation-aware wait: D-181's `wait_for_join` was a
copy of `scene.rs`'s loop, speech needed a third, and `scene.rs` keeps its own
only because that loop also drains progress and cannot be expressed as a
shared call.

**The speech half is money, not time** (D-014). `persevere` is **untouched**,
and that is the payoff of it taking its two halves as closures: a cancellation
is a `Permanent` failure — no version of "try again" helps — so the retry rule
already knew what to do with one. What changed is that the attempt asks before
spending a request, the pause between attempts is interruptible, and the child
is waited on with the flag in hand.

**Eight mutations. Two of them passed at first, and both gaps were in the
tests rather than the code.**

- Making the backoff pause uninterruptible **passed**: the attempt closure
  catches the flag either way and the run count is 1 regardless. Only the
  clock distinguishes them, so the test now uses a **five-second** backoff and
  asserts the stop takes under two. Against the mutation: *"the run took
  5.22s to stop against a five-second backoff"*.
- Making the child wait ignore the flag **passed**: the stand-in answers
  immediately, so a wait that never blocks looks identical. A second stand-in
  blocks and never answers; against the mutation the stop takes **30.36 s**.

**And that blocking stand-in failed against working code first**, which is the
lesson to carry: written as `sleep 30`, the shell forks a grandchild that
inherits the pipes, so killing the shell leaves them open and collecting the
dead child's output blocks for the full thirty seconds. `edge-tts` is one
process and has no such shape. It is `exec sleep 30` now — **a stand-in whose
process tree differs from the real tool's is testing the stand-in**, which is
the thing this file's own opening note warns about.

**Where the flag is deliberately not threaded, and why each one is a decision
rather than an omission.** `still validate` installs no `ctrlc` handler, so
SIGINT keeps its default disposition and ends the process at once — a flag
there would be *slower* than what already happens. The window's
`validate_project`, `set_narration` (0.01 s, D-182) and `ingest` offer no way
to stop them and run off the UI thread. Each passes an unset flag rather than
the parameter being made an `Option`, because an optional cancel is a second
thing every provider then has to remember to check.

### D-187 — A renumber that would change nothing does nothing · Accepted

**Measured on 500 scenes, five runs each:** `still move p 001 1` on a project
already in that order took **0.06 s** and now takes **0.01 s**, and every
file's `ctime` moved before and moves no longer. `move_to` computed the same
order it already had and handed it to `renumber`, which parks every file and
renames every file back, unconditionally — a thousand renames to change
nothing. The 0.06 s reproduces Codex's 0.0626 and 0.0624.

The wall clock is the small part. A `ctime` is what a backup tool, a sync
client and `find -newer` read, so a no-op move told every one of them that all
500 photographs had changed.

**The condition is the names, and that is the whole decision.** The obvious
early return is *"the position did not change, so there is nothing to do"*,
and it is wrong: a project of twenty scenes stemmed `0001`..`0020` is in the
right order and the wrong width, and the renumber is what repairs it — Codex's
own run of `still move` on a fresh fixture normalised four-digit stems to
three. An early return on the position would skip that repair **in silence**.
So the rule is `already_in_place`: every file is already at the name
`renumber` would give it.

It sits in `renumber` rather than in `move_to`, which gets it right for both
callers at once — and `remove` can never trigger it, because taking a scene
out leaves every scene after it non-canonical by construction.

**`occupied_destination` is not skipped so much as unreachable.** When every
file is already at its destination, every destination is one of `order`'s own
files, so each is in the `leaving` set that check ignores and it cannot fire.
D-121's recovery journal is untouched: `recover()` runs inside `scenes()`,
before any of this.

**Four mutations, each caught.**

| mutation | caught by |
| --- | --- |
| an early return in `move_to` keyed on the position | *"the stems were left four wide"* — and, separately, the D-170 overwrite guard |
| no early return at all | the `ctime` test |
| the rule ignores the stem width | the rule's own test, and the repair test |
| the rule always answers "in place" | five existing tests, including every real move |

The first of those is the trap, written the way somebody would actually write
it, and it takes the D-170 test with it — a position-only early return skips
the occupied-destination check in exactly the case it was added for.

**Two of these tests failed first for a reason worth keeping.** They compared
`Project::contents()` against filenames, and `contents()` is **provenance** —
each file holds the name it was *created* as, which is how the existing tests
prove a photograph moved rather than a name being rewritten over a different
photograph. `listing()` is the names. Both are asserted now, which is
stronger than either: the folder reads `001.jpeg`, and that file still says it
began life as `0001.jpeg`.

**The `ctime` test is unix-only and says so.** No platform exposes a portable
"this file was renamed" signal — a rename changes neither mtime nor size —
and the rule itself is tested on every platform as a pure function. The
instrument matters more than the assertion here: `stat -f %c` is whole
seconds and the effect is about ten milliseconds wide, so the audit's own
first attempt at this reported no change and read as a clean refutation.
`ctime_nsec` has the resolution the effect needs.

**And the first measurement of the fix said it was three times *slower*** —
0.35 s against 0.09 s. That was the release binary's own cold page cache, one
run after rebuilding it. Five runs each says 0.06 → 0.01. A benchmark whose
first sample is the first execution of a freshly linked binary is measuring
the loader.

### D-188 — A path is spelled once, and a copy says which step refused it · Accepted

**Both found by reading this machine's own `runs.csv` rather than the code,
and both are Windows-only in their effect.** Neither changes a frame of any
film.

#### A path component may not carry a separator

`AUDIO_CACHE_DIR` was the string `"cache/audio"`, joined as one component.
`Path::join` takes a separator inside its argument verbatim, so on Windows
every audio artifact this program wrote down read

```
C:\Users\…\.spoonstill\cache/audio\tts-ba5c505aeeb3fda0.wav
```

**Counted, not estimated:** of 25 479 rows of this operator's activity log,
**15 572 carry `cache/audio` and 92 carry `cache\audio`** — two spellings of
one directory in one file, which means a `grep` for either one misses the
other. Those rows are `runs.csv`, the project's own JSON Lines, the
diagnostics bundle a stranger is sent (D-016), and the `scene resolved` line
an operator is pointed at when a render fails.

**Nothing moves on disk and no cache is invalidated**, which is the whole
reason this is a safe change: Win32 accepts either separator, both spellings
open `.spoonstill\cache\audio`, and the cache key has never contained the
directory — it is `{kind}-{key:016x}` and nothing more. Verified by
re-rendering a 300-scene project after the change and reusing **300 of 300**
narrations and **300 of 300** segments, byte-identical.

This is the second half of D-142's complaint one constant along: *"every path
spoonstill prints wears the prefix too."* It is `["cache", "audio"]` now, so
the defect cannot come back as a string, and a test refuses a separator inside
any component.

**The test does not bite everywhere and says so** (D-179's rule). The
constant check fails on every platform; the component check is vacuous on
unix, where `/` already is the separator; and the printed-form check — the one
that actually failed — is trivially true on unix. Stating that is the
difference between a test and a test people trust.

#### A failed copy names the step, not just the two files

`copy_in` does **three** things — read the source and write a temporary beside
the destination, claim the destination name, rename the temporary onto it —
and reported all three as

```
could not copy <source> to <destination>: <the operating system's words>
```

So the message named two files and neither need be the one that was refused.

**This is not hypothetical.** The same log holds four consecutive `add_media`
failures against an SMB share on 2026-09-16, all reading `Access is denied.
(os error 5)`, and nothing in it can say whether the share refused the
photograph being read, the scene name being claimed, or the dot-prefixed
temporary — three faults with three different remedies. Attributing it needed
a purpose-built probe and physical access to the machine, which is exactly
what the log exists to avoid. D-091's rule: a message an operator cannot act
on is the same class of defect as a wrong number.

`CopyStep` is `ReadingSource | WritingTemporary | Claiming | Renaming`, and
the first two are told apart by **asking** rather than guessing: `fs::copy` is
one call over two files and its error does not say which, so a failure opens
the source once more. One syscall on a path that has already failed, and it
turns "one of these two" into *"the source itself could not be read, so
nothing about the project folder is at fault"* or *"the source reads, and
`.001.jpeg.partial-11928-3.jpeg` — the temporary it is copied to beside
`001.jpeg` — could not be written"*. The second of those is the remedy nobody
would ever guess from a message naming only `001.jpeg`, and a share that
refuses names beginning with a dot is an ordinary Samba configuration.

**Three of the four steps are driven end to end; `Renaming` is not, and that
is written down rather than left as a hole.** Making a rename fail while the
claim succeeds needs a seam this function does not have. Its words are
asserted directly instead, alongside the other three — which is where the
value is: a `match` whose arms all produced one sentence would pass the wiring
test perfectly while recording the step and saying it uselessly (D-116).

#### And the claim handle is closed before the rename

The claim is a **name reservation**, but `if let Err(e) = claim` leaves the
`Ok(File)` alive to the end of the function, so the rename replaced a path
this process still held open for writing. **Proven open rather than argued:**
opening the destination with a share mode of zero while `copy_in` held it is
refused.

**It is not a defect anything here reproduces, and that is stated rather than
dressed up.** Rust opens with `FILE_SHARE_DELETE`, and both NTFS and the
operator's own SMB share rename over it regardless — measured, including
against the exact `\192.168.0.2\home\main` path the failures above name. It
is closed because it costs one line and because it is what the comment beside
it always claimed was happening, not because a bug was found.

#### What was looked for and refuted

The Sep-16 `Access is denied` does **not** reproduce: the same `still add`
against the same share today fails with `There is not enough space on the disk
(os error 112)`, and `Z:` reports **0 bytes free of 32.6 TB** — a quota on the
NAS, which is the operator's storage and not this program. No fix is invented
for it. What is ours is that the log could not say so.

Also refuted, from the same log: a reading that the scene counter fails to
advance because three `add_media` attempts all targeted `001.jpeg`. It
advances correctly — a copy failure stops the ingest by design, so nothing
ever landed and the next free slot is `001` every time. And a reading that the
segment cache is dead because 18 of 19 finished films report
`reused_segments=0`: every one of those is a **different project folder**,
each rendered once, and the one folder rendered twice changed between runs.
Measured directly instead — a 300-scene project re-rendered warm reuses
300 of 300 and 300 of 300, 2 m 47 s against 10.9 s, byte-identical.

### D-189 — A shell script is LF on every checkout · Accepted

**`make lint`'s shell half could not pass on Windows, and not one of the
findings was about the scripts.** D-175 wired `shellcheck -S warning
scripts/*.sh` into `make lint` and got it to zero on macOS. Measured here on
2026-09-20 with `core.autocrlf=true`, the same command reports **53**:

| code | count | what it is |
| --- | --- | --- |
| SC1017 | **50** | literal carriage return |
| SC1041, SC1042 | 3 | a heredoc terminator the CR made unrecognisable |

**The scripts are not at fault and that is checkable in one step:** strip the
CR into a scratch directory and the same `shellcheck` invocation is
**completely clean**. The files are LF in the repository — `git show
HEAD:scripts/m2-gates.sh` is 1 651 LF and 0 CRLF — and CRLF only in the
working tree, because `core.autocrlf=true` rewrites them on checkout.

`*.sh text eol=lf` in `.gitattributes`. After forcing a re-checkout all five
scripts are LF, `shellcheck -S warning scripts/*.sh` is clean, `bash -n`
passes on all five, and **`git status` reports no change** — which is the
whole argument that this is safe. Git already stores LF; the attribute only
says check it out that way.

**It is a no-op for macOS and Linux, and that is inspected rather than
assumed.** Every `.sh` blob in the repository is already LF, so a checkout
there is byte-identical before and after.

**It is not only the linter**, which is why this is worth a decision rather
than a comment. A trailing `
` becomes part of the last token for several
`sh` builds — the D-155 class one layer down, a harness that works on one
platform and not the other for a reason nothing in it mentions. The gates did
run with CRLF here (M1 8/8, M2 23/23), so nothing was broken; what was broken
was the tool that checks them, and D-175's whole point is that a clean run
means a new finding is a new defect. Fifty standing findings is a run nobody
reads.

**Scoped to `*.sh` deliberately.** `Makefile` is CRLF here too and a CRLF
recipe is a real hazard, but **`make` is not installed on this machine**, so
that is a claim this session cannot test — and a `.gitattributes` line added
on the strength of "it is probably better there" is the thing this project
keeps writing down as the mistake. `* text=auto` was not taken for the same
reason: it renormalises every file in the tree, including fixtures, and the
measurement only covers shell scripts.

**Taken on the Mac the same day, for the half that could be checked there.**
`Makefile text eol=lf` is in `.gitattributes` now. The reasoning above is
right about what that session could prove and the gap it leaves is one this
machine can close from the other side: `git show HEAD:Makefile` is **110 LF
lines and 0 CRLF**, so the attribute only says "check it out the way it is
stored", and on macOS the whole change is inspected rather than assumed —
`git status` is clean after adding the line, no other file renormalises, and
`make gates` still runs 39 of 39.

The hazard is the one the paragraph above names and is worth stating once
more, because it is circular: every recipe line is handed to a shell, so a
trailing `` becomes part of the last token exactly as it does in a `.sh` —
and `make lint`, which is where D-175's `shellcheck` run lives, **is itself a
recipe**. A CRLF Makefile is a broken linter reporting on scripts it has
already been told to check with a broken shell.

**Still not claimed: that `make` works on Windows.** Nothing has run it
there, and this removes one known reason it would not — that is the whole of
it. `* text=auto` remains untaken for the reason above, unchanged: the
measurement covers shell scripts and a Makefile, and renormalising the
fixtures is exactly the kind of change this project does not make on a
guess.

### D-190 — A cached WAV holds every byte its header declares, and the window's script is parsed before it ships · Accepted

**The defect D-184 recorded and left for the author, now acted on at the
author's request** (2026-09-24: *"make the software more stable … test
everything which you change"*). A normalized narration in the audio cache,
cut to 200 bytes, is still a *structurally valid* WAV to `ffprobe` — 48 kHz,
stereo, s16, 0.0006 s — so `measure` accepted it and that scene rendered as
**one frame**. Reproduced on `fixtures/projects/renderable`: the film went
from **18.055 s to 12.788 s**, exit 0, `6 narrations from cache` — a scene's
whole voice gone from a film reported as a success. The way a file gets cut
short on this author's machine is already on record: D-178's segment damaged
on the SMB volume, header intact and picture gone.

**The check is the header against the length, not a second probe.** Every
artifact the cache holds is written by FFmpeg to a seekable file, which
rewrites the RIFF and `data` sizes once the last sample is out. Measured on
all six artifacts of that fixture — `fmt `, a 26-byte `LIST`, then `data` —
the RIFF size plus eight is the file's length **exactly**. A file cut
anywhere keeps its header and loses its tail, so the two disagree. `whole_wav`
reads a few dozen bytes, walks the chunks to `data` (honouring the pad byte,
because FFmpeg's `LIST` chunk is the kind that can be odd), and refuses a
`data` chunk that runs past the end even when the RIFF size was rewritten to
match. It runs **before** the probe, so a damaged entry costs no `ffprobe`
spawn. A scene is at most `MAX_SCENE_SECONDS`, 691 MB of normalized PCM, so a
32-bit size never overflows here.

**D-184's suggested check was narrower and is not what was built.** It noted
that a *silent* artifact's key is its sample count. True, and it covers one
kind of three: the cut that matters most is a spoken line, whose key is a hash
of words and says nothing about length. The header covers all three and needs
no knowledge of the key.

**It lives in `measure`, which has exactly two callers**, and both are the
right place: the cache hit in `spoonstill_app::audio::cached`, which already
evicts an entry `measure` refuses when it holds the key's lock (D-108), and
`finish`, which measures FFmpeg's temporary before the rename — so a normalize
killed mid-write can never be renamed into the cache either.

**Verified end to end:** the damaged project re-rendered with the fix rebuilt
the entry (200 → 1 017 678 bytes), reported `5 narrations from cache`, and
produced a film **byte-identical** to the one rendered before the damage.
`cut_short_audio.rs` states the load-bearing claim about somebody else's
program against real FFmpeg output for all three artifact kinds — silence, a
supplied recording, a trimmed spoken line — and then cuts each to 200 bytes,
half, and one byte short. Two mutations, each caught: switching the check off
fails the integration test with *"silence cut to 200 of 384078 bytes was
accepted as 0.0006 s"*, and dropping the pad byte fails the odd-`LIST` unit
test.

**Not covered, and stated:** a WAV whose samples are overwritten in place with
zeros keeps its length and its header, so it passes and plays as silence of
the right duration. That is D-178's picture damage in audio form, and
detecting it would mean reading every sample of every cached narration on
every render. The raw provider MP3 is not checked either — MP3 carries no
total length to compare against — but it is written beside and renamed
(`edge.rs`), so only damage after the fact can reach it.

**And `make ui`, in `make lint`.** CLAUDE.md recorded that nothing in this
repo syntax-checks `app.js` and that a broken edit there is silent in a
webview — the window opens, draws its markup, and every control is dead.
`node --check` over `apps/desktop/ui/*.js`, beside `make shell` and
`make workflows` and failing the same way when the tool is missing. Verified
both ways: a file holding `function (` fails the target, and with `node` off
`PATH` it names the tool and exits non-zero rather than passing by checking
nothing.

### D-191 — Python is found by its install folder, not only by `PATH` · Accepted

**Reported 2026-09-29 from this Windows machine:** Settings said *"Spoonstill
needs a small program called edge-tts … it is not installed yet"*, and Install
it for me failed with *"`pipx` is not on this machine; `python` is not on this
machine; `python3` is not on this machine"*. `runs.csv` holds twenty identical
`install_tool` failures in six minutes.

**Both tools were installed.** `%LOCALAPPDATA%\Programs\Python\Python312\
python.exe` and `…\Python312\Scripts\edge-tts.exe` (7.2.7) were on disk. What
had changed was the **user `PATH`**: 1 471 characters holding the machine
`PATH` three times over, ending in a truncated `C:\Program Files ` — the shape
`setx PATH "%PATH%;…"` leaves, since it copies the merged value into the user
key and cuts it at 1024. The python.org installer's two entries were cut off
the end, so every program launched afterwards had no Python at all.

**The fault that is ours:** `tools::locate` searched `PATH` and then a short
list of package-manager folders, and on Windows that list had `%APPDATA%\
Python\*\Scripts` (where `pip install --user` writes) but **not** the
python.org installer's own default, `%LOCALAPPDATA%\Programs\Python\Python3xx`
and its `Scripts` — which is where a plain `pip install edge-tts` writes. D-103
is exactly this defect for Homebrew on macOS; the Windows list was simply
missing the most common Python there is.

Now searched on Windows, all by reading the disk rather than naming versions:

- `%LOCALAPPDATA%\Programs\Python\Python*` and each `Scripts`, and `Launcher`
  (`py.exe`) — the per-user python.org install;
- the same under `%ProgramFiles%` — the all-users install, filtered to
  `Python*` so this is not a walk of Program Files;
- a Microsoft Store Python's `pip --user` target,
  `Packages\PythonSoftwareFoundation.Python.*\LocalCache\local-packages\
  Python*\Scripts`;
- a Conda base environment in `~\miniconda3`, `~\anaconda3`, `~\miniforge3`.

And the Windows installer list gains `py -3 -m pip install --user edge-tts`,
the one spelling of Python that its installer puts in a folder of its own.

**Measured against a control.** With `PATH` set to `C:\WINDOWS\system32;
C:\WINDOWS` — no Python, which is what the damaged machine amounted to —
`still doctor` built from 66c6d6b reports `missing edge` with the exact
sentence in the screenshot, and built from this change reports `ok edge`. A
real narration was spoken and a captioned film rendered under that same `PATH`.

**Deliberately not searched:** `%LOCALAPPDATA%\Microsoft\WindowsApps`. On a
machine without Store Python its `python.exe` is the alias that opens the Store
and exits 9009; naming it would turn "not on this machine" into a stranger
failure. When that folder is on `PATH` it is already found there.

**This machine's `PATH` was repaired by hand**, with the old value kept in
`~\user-PATH-backup-2026-09-29.txt`: the duplicated machine entries and the
truncated one removed, Python, its `Scripts`, the launcher and `~\.cargo\bin`
put back. That is an operator's environment rather than this program, and is
recorded here so the next session does not mistake it for a regression.

### D-192 — The speech installer says why it failed, and `install`'s documentation is its own · Accepted

**Found 2026-09-29 on the Mac, checking D-191 before it was released.** D-191
widened where `edge-tts` and Python are looked for; the Install button that
report was about had a second defect beside it, older than D-191 and not in it.

**D-123 was applied to one of the two installers.** It found that
`tools::install` reported every failure of `spawn().and_then(wait_until)` as
*"is not on this machine"*, when four things can fail and only
`BinaryMissing` means that, and it fixed FFmpeg's. `Edge::install` kept
`Err(_) => "… is not on this machine"`. Its ceiling is **five minutes**, and a
`pip install edge-tts` on a slow connection — which on Windows is the
installer that normally runs — can outlive it. That operator watched Python
work for five minutes and was told Python was missing, which is D-123's wrong
diagnosis in the one place D-123 did not reach, on the screen D-191 is about.

`describe_failure` is public now and `Edge::install` calls it: one sentence
per failure kind, one implementation, both Install buttons. **Not separately
tested**: the four cases are pinned by D-123's
`an_installer_that_fails_says_why_rather_than_guessing`, and driving
`Edge::install` into a timeout would need `locate` redirected for `pipx`,
`python` and `py`, which it is not built to be. What is unproven is the one
line of wiring.

**And D-123 cut `install`'s documentation in half.** `describe_failure` was
inserted between `tools::install`'s doc comment and the function, under its
`# Errors` heading, so rustdoc gave *"Fetch FFmpeg through whichever package
manager this machine has …"* to `describe_failure` and left `install` with
only its error paragraph. Each comment is back on its own function. No
behaviour changes.

### D-193 — A chapter is imported, cut where the story allows, and each line waits for its picture · Accepted

**Asked for 2026-09-30, by the author, in their own words:** a new picture
*"with each sentence or sometimes a group of words, every 3 to 5 seconds"*;
*"paste the entire chapter and it auto cuts everything, and with each cut I
make an image and put it in front of it"*; *"keep the current thing"*; and,
once the first cuts were shown, *"the cuts should make sense in the story or
narration"*. The author makes the pictures in Google Flow, one per line.

**The workflow this replaces** was measured in the author's own folder: ten
scenes between 21:34 and 21:54, one picture saved as `NNN.jpeg` and one line
typed into `NNN.txt` at a time. At three-to-five-second scenes a chapter is a
hundred and fifty of them.

**One kind of project, and an "Import chapter…" button — not a mode chosen at
New project.** Two kinds of project would put a question on every screen and
lock a folder into the answer given on its first day, and real work mixes the
two: a chapter imported, then photographs added the old way; an old project
given its next chapter. The button is on the empty project's screen beside
"Choose photos…", which is where the choice was asked for, and on Scenes. The
CLI has the same thing: `still import-chapter DIR CHAPTER [--apply]`, which
shows the cuts and writes only with `--apply`.

**The cut is a shortest path over word gaps** (`spoonstill_core::chapter`),
where a gap after a full stop is free, after a comma or dash costs 2, before
`and`/`but`/`when`… costs 6, anywhere else 25, and after a dangling function
word 20 more — plus a cost per second outside the pacing, gentle for the first
2.5 s over and steep after it. **The story decides and the seconds are a
guide**: a sentence with no pause in it stays whole well past five seconds.
And one shape is refused outright, because it reads as a mistake — **the end of
one sentence joined to the start of the next.** The first version produced
*"playing a game. Then his vision had gone black,"* from the author's own
opening; that is the reason for the rule, and a test holds it. A blank line is
always a cut; a single line break is not (text pasted from a document arrives
hard-wrapped). `Mr.`, `Dr.` and a single capital initial end no sentence; `no.`
deliberately does. Devanagari's danda and CJK full stops end sentences.

**The seconds are an estimate, and every surface says so.** 15 characters a
second was **measured** on the author's own ten lines in their own voice
(`en-US-AndrewMultilingualNeural`, 965 characters, 63.9 s, spread 12.8–17.0).
It is deliberately not `edge.rs`'s 17.3, which is the fastest observed rate
and is used to refuse a line no scene could hold — a ceiling, where this is a
typical value. The real length is measured when a line is spoken (D-021).

**A numbered line with no picture is a scene waiting for one.** This is the
change under everything else. Until now a scene was its still (D-050), so a
numbered `.txt` alone was `UnpairedFile` — *"pairs with no image, so it is not
part of any scene"* — and, worse, D-170's orphan, which makes every renumber
refuse. Importing a chapter would have appeared to do nothing and then broken
the arrows. Now:

- the folder scan returns it in `Rows::awaiting` / `Project::awaiting`, with
  its words, instead of an `UnpairedFile`; a stem that is **not** a number is
  still an `UnpairedFile`, exactly as before;
- `arrange::scenes` includes it, so it is moved, removed and renumbered like any
  scene and a renumber never lands on it. D-170's guard stays and is still
  tested — against a folder at a scene's name, the one thing left that belongs
  to no scene;
- `ProblemKind::NeedsPicture` is **one line for the project** (D-145's reason) —
  a warning while some scene has a picture, because the render leaves waiting
  ones out exactly as it always left an unpaired file out; an error when none
  has, replacing a `NoScenes` that would have said "no image/narration pairs
  found" over a grid full of the operator's lines;
- the window lists it in film order with a dashed empty picture slot and a
  **NO PICTURE** badge, under its own "Needs a picture" filter; its words can be
  edited but not emptied, since emptying them would delete the scene in
  silence, which is Remove's job.

**The effect on existing projects is a message, not a film.** A folder with a
numbered narration whose photograph was deleted renders exactly as it did —
that file was left out then and is left out now — and says "has no picture yet"
instead of "pairs with no image". Its arrows now work instead of refusing.

**Import never overwrites and never shows a half-written file.** Numbering
starts one past the highest scene number of *any* kind — a waiting line holds
its number as firmly as a finished scene — and each file is written beside its
name, claimed with `create_new`, and renamed (D-120). A folder mid-renumber is
recovered first (D-121). A manifest project is refused before anything is
written, because numbered files would not become scenes there. A chapter file
is measured before it is read (D-126): 4 MiB, a round number.

**The screen is built for repetitive work at speed**, as asked: large text, one
line of help, and nothing written until one button — *Add N scenes* — is
pressed. The cut list edits like text: Enter splits a cut at the cursor,
Backspace at the start joins it to the one above, Delete at the end joins the
one below, and the arrows walk between cuts. A cut more than 2.5 s over the
maximum shows its seconds in the warning colour — worth a look, not an error. A
`.txt` dropped on this screen is the chapter, not a scene.

**Not in this step, and next:** a picture dropped onto one particular row, with
the row it will land on highlighted while dragging, and a picture on the wrong
row removable or movable to another; the style note and Copy button for Google
Flow; a scene with no picture rendering as a placeholder; and whether each cut
is spoken separately or the chapter in one go. Until then `still add` and "Add
photos…" still fill waiting scenes in order, because they number from the
highest *picture* — which is the next waiting line — though a drop that also
carries scripts stops at the first name a waiting line already holds, and says
so, rather than overwriting it.

### D-194 — A picture goes on the row it was put on, every change can be undone, and the log says how the window is used · Accepted

**Reported 2026-09-30 by the author, on v0.1.15:** *"the plus image icon is not
opening anything, and when I drag and drop the image on a particular sentence
it's selecting the entire window"*. Both were defects in what shipped: D-193
drew a **+** that did nothing and a drop that always meant "add at the end".
Then, while it was being built: *"make sure I have an option to remove the
image in case I put it in another sentence, or drag and drop it to the correct
place"*, *"prevent accidental change of image, in case of a laggy system or by
mistake"*, *"the user can select the length of auto cut — one sentence, two
sentences — in Settings"*, and *"whatever the user is doing, keep it in the
logs so later you can optimise the software for how it is used"*.

**`spoonstill_app::picture`** is the one place a picture is put on, taken off or
moved between scenes, with `arrange`'s and `ingest`'s rules: copied in and
never moved from where the operator keeps it, never seen half-written (D-120),
**nothing deleted** — a replaced or removed picture goes to `removed/` under a
name that never overwrites what is there — and a swap parked under D-121's
journal names so `recover` finishes one that was interrupted. `set` checks the
new picture with the same probe `still validate` uses and puts everything back
if it does not read. `fill` puts several down at once: the first on the scene
dropped on, each next one on the next scene **still waiting for a picture**,
never over one already there, and refused before anything changes when a file
is not a picture or too few scenes are waiting. `undo` takes back any of these,
refusing — and changing nothing — if the folder changed since. The CLI is
`still picture DIR SCENE FILE | --remove | --to SCENE`.

**The drop found the wrong row, twice over, and both were found only by
dragging a real file in the real window.** Tauri types the drag position as
`PhysicalPosition` on both platforms; read in the pinned wry 0.55.1, macOS
reports window **points** and Windows physical pixels (`ScreenToClient`).
Dividing by the Retina ratio on macOS lit the row at half the pointer's height
— reported as *"it's selecting randomly"*. And once the whole-window "add at
the end" overlay was up, `elementFromPoint` answered with the overlay, so no
row could ever be found and every drop went to the end: the overlay is
`pointer-events: none` now.

**What the window does with a picture**, all with one label saying what letting
go will do, before it happens:

- **+** on a waiting row opens the system picker, for any folder.
- **A file dragged onto a row** lands on that row — *"Put on scene 024"*;
  several fill from there — *"9 pictures → scenes 025–033"*; onto a row with a
  picture it replaces, in the warning colour — *"the old one is kept"*. A drop
  that would fail is refused in red and changes nothing.
- **A picture dragged from its row onto another** moves, or swaps with one
  already there. Pointer events inside the page, not the system's drag, which
  Tauri takes for files. A press must travel six pixels to be a drag, so a
  click is never a move; a click opens **Replace… / Move to scene… / Remove**.
- **The list scrolls itself** while anything is held near its top or bottom
  edge — at 580 scenes most rows are off screen.

**Mistakes are made hard, and every one can be taken back:** **Undo** beside
every picture message and **Cmd+Z** (never while typing), fifty deep, per
project. **One change at a time**: while one is being saved, further drops,
drags and undos are ignored and said so — measured with a backend made to take
a second per change, one move went out, not two. **A drag whose button release
is lost** — a click that switched windows, a busy machine — is cancelled on
the next pointer movement with no button held, captures the pointer, and ends
on window blur; before this, the operator's next ordinary click would have
completed a move they never made. After a re-read the list keeps its scroll
position instead of jumping to the top.

**A re-read no longer re-probes every picture.** At 580 scenes the window's
full read took **1.49 s**, after every drop. The window now remembers each
probe answer keyed by path, role, size and modification time — only usable
answers, because a timeout (D-179) must not mark a good picture broken — and
Re-check forgets them all.

**How the chapter is cut is a setting**: `CutBy::Time` (D-193's 3–5 s) or
`CutBy::Sentences(1..=10)` — whole sentences, never part of one, a blank line
still a cut. Stored as `chapter_cut` in the machine's `settings.yaml` (D-168),
chosen in **Settings › Chapter cutting**, offered again on the Import chapter
screen for one chapter, and `still import-chapter --by time|1|2|3`.

**The activity log now says how the window is used.** Picture, scene and
chapter commands record the sentence the window showed as the row's `detail`
(`journalled_said`), and a `usage` command records what never reaches Rust:
a cut and how, a split or join, a refused drop and why, a drag let go on
nothing or cancelled, an undo and whether by key or button. **Counts and scene
numbers only — never the words of a narration**; `usage` cuts anything longer
than 160 characters itself, so a careless caller cannot change that.

**A safeguard against the worst defect of this work.** An edit removed two
sections of `app.js` and the window opened on its own title bar and nothing
else — past `node --check`, every Rust test and the UI contract, because all of
them check that the script *parses*, none that it *runs*. `scripts/ui-smoke.mjs`
imports it against a stand-in page and fails on any error while starting; it
is in `make ui` (so `make lint`) and in CI on every push, and was proven to fail
on the broken script and pass on the fix. It then caught a page-wide listener
on its first day.

**How this was tested, since nothing here had GUI automation (D-131):** real
drags from Finder into the real window with a `CGEvent` tool, on a copy of the
author's 580-scene project; then — once the author was using the same desktop —
the real `app.js` in a Chrome tab behind a stand-in backend that records every
command, so a test could assert not only that the right change was sent but
that **no other** was.

### D-195 — The voice service is asked at a pace it will keep answering · Accepted

**Reported 2026-10-03 by the author, on v0.1.16:** *"after 321 it pauses and
crashes"*, with `runs.csv`. It is not a crash and not the pictures. The first
render of a 431-scene 4K project sent **335 lines to `edge-tts` in three and a
half minutes** — eight at a time, 77/93/103/62 a minute — and then every
connection to `speech.platform.bing.com` was refused: `ClientConnectorError …
[Connect call failed ('150.171.27.10', 443)]`, and in the next run the same
from `150.171.28.10`. **Eleven renders over the next fifty-four minutes failed
at scene 353 within forty seconds of starting**, each speaking nothing; the run
at 06:31 spoke one line. DNS resolved throughout and two of one company's
addresses refused alike, so the reading is a throttle on this machine's
requests. That is an inference — Microsoft documents no limit for this
service — and it is labelled as one.

**Nothing was lost**, which is D-075 working: the 335 lines are in the speech
cache and every later run asked for only the remaining 73. What was wrong is
that the program provoked the refusal and then, with D-094's three attempts
0.5 s and 1.5 s apart across eight workers, kept knocking on the door it had
just been turned away from, and told the operator to check their internet.

**`spoonstill_tts::pace`**, one gate for the whole process — the throttle is
per machine, so it is not per render and not per `Edge` value:

- at most **two requests in flight**, whatever `--audio-jobs` says (the audio
  pool still sizes the waiting, the normalization and the cache work);
- request starts at least **1.2 s apart**, so at most fifty a minute, about
  half the rate that was refused. The real threshold is unknown; this number
  is a margin, not a measurement;
- a **refused connection** (`Connect call failed`, `ConnectionRefusedError`,
  a `429`) starts a cool-down **every** request waits out — 15 s, doubling to a
  120 s ceiling while refusals continue, reset by the first line spoken. A DNS
  failure is deliberately *not* a refusal: an offline machine is told so in
  seconds, not after cool-downs meant for a throttle.

The wait is cancellable at D-186's poll interval, so Stop is obeyed during a
two-minute cool-down. And `network_hint` checks for a refusal **before** the
no-route bucket, which also matches `ClientConnector`: the message now says the
service stopped taking connections after many lines, that every spoken line is
kept, and to wait and render again.

**What it costs.** At 4K a segment takes far longer than a line (the author's
233-scene render: 33 minutes, ~7 segments a minute), so under D-146's overlap
speech at fifty a minute is never the stage being waited on and the cost is
zero. At 1080p with short lines it can be: 500 new lines take at least ten
minutes to speak. That is the trade, taken against an hour locked out.

**The size of the pictures plays no part.** 500 scenes with distinct 1K or 2K
stills cost the same speech as 500 scenes with one photograph; what is paced
is the number of *distinct lines not already in the cache*.

`Pace::unpaced()` exists for tests against a stand-in tool and nothing else.
`edge_retry.rs`'s `a_refused_connection_waits_out_the_cool_down_before_trying_again`
drives the log's exact stderr through a stand-in and fails (retried after
168 ms inside a 600 ms cool-down) with the `gate.refused` call removed.

**And silence for an ordinary sentence is asked again.** The same log holds
**twelve** renders stopped by `NoAudioReceived` — *"the service accepted the
request … and returned no audio. A line with no speakable words in it — only
punctuation, digits or symbols — does this"* — over lines like *"Marcus
doesn't ask a single question, just pulls…"*. Every one of the twelve spoke on
the operator's next render, unchanged. D-094 filed `NoAudioReceived` on a
short line as permanent, which is right for `...` and wrong for a sentence:
here it was the service's momentary answer, and calling it the line's fault
sent the operator to their text. `worth_asking_again` — the line has letters,
in a script the voice reads (D-158's `wrong_script` is `None`) — makes it
transient, in both places silence is detected (the exception and the
exit-zero, zero-byte answer). A line with no words, or Hindi handed to an
English voice, is still refused on the first attempt with the same sentence
as before, and a long line keeps its own transient reason. Giving up after
three attempts now says the service answered with silence and to render
again, rather than blaming the words.

`a_permanent_failure_costs_one_attempt_and_not_three` asserted one attempt for
an ordinary English sentence — the behaviour being reversed — and now asserts
it for `... !!! --`; `silence_for_an_ordinary_sentence_is_asked_again_and_speaks`
is its counterpart through the stand-in.

**Stress-tested on the author's own project, 2026-10-03, macOS arm64.** The
431-scene folder is a pre-release asset (`stress-fixture`, 292 MB: photographs,
lines and `project.yaml` only) and `scripts/stress.sh DIR [TIMES]` fetches and
renders it on any machine.

| run | result |
|---|---|
| 1x cold, speech cache empty, 720p, captions | **431 lines spoken fresh, 0 refusals**, ~49 lines a minute, exit 0, 8 min 50 s, film 1867.99 s |
| 40x: 17 240 scenes, every still a distinct file | `still validate` **48 s**; exit 0, **0 errors**, 17 240 segments encoded, joined into a **74 718.69 s (20 h 45 min), 18.2 GB** film that passed D-041 |

The 40x film is 0.83 s shorter than forty times the 1x film — 48 µs per join,
frame rounding across 17 240 seams. The CLI's own peak footprint was 83 MB;
encoding ran at ~113 scenes a minute while the machine was awake. The 40x run
took 11 hours of wall time because **the laptop slept** through most of it
(`pmset` log: `Dark Wake Thermal Emergency`, lid closed on AC); `caffeinate
-w` held it awake once noticed. Not run on Windows.

What 40x does **not** test is forty times the speech: its lines are the same
431, served from the cache. 17 240 fresh lines at a pace that does not trip
the throttle is about six hours of continuous requests, and making them to
prove the throttle is not tripped would be the abuse being avoided.

### D-196 — A short line shares a picture, a section mark is not a scene, and the estimate is the author's voice · Accepted

**Asked by the author, 2026-10-03:** *"what do you think of the cutting … I
think there is a problem"*, then *"fix it"* with the three open questions
handed back — D-193's own pattern. Checked first against their 431-scene
chapter, every scene's real spoken length taken from a render in their voice:
only **204 of 431 (47%)** were inside the 3–5 s they asked for; **20 were under
two seconds** — `"Okay!"` and `"Let's do it."` at 0.77 s, `"Mr. Cole?"` at
0.90 — and scene 291 was `√`, spoken as a second of the voice reading a symbol
under a picture of its own.

**The cause of the flashes is one rule: a blank line was an absolute cut.** In
a novel every line of dialogue is its own paragraph, so a two-word reply could
never share a picture with anything. A paragraph end is now the cheapest cut
there is (cost 0) and is **crossable**: at [`PARAGRAPH_JOIN`] = 3, only by whole
sentences (the straddle rule treats a paragraph end as a sentence end, so no
piece carries half a sentence across a blank line), and stacked on the
existing narration/quote cost of 4 — so two paragraphs share a picture only to
avoid a flash. And a piece below two thirds of the minimum pays a steeper
price, `4 × (flash − s)` on top of D-193's `2 × (min − s)`.

**A paragraph with no letter or digit is a section mark** (`√`, `***`, `---`,
`🙂`) and is left out, in both cut modes. `cut`'s promise is now "every word of
every paragraph that has words", and the 1 500-chapter random test asserts that
form; it is what found the emoji case.

**`CHARS_PER_SECOND` is 16.3, from 431 lines, not 15.0 from ten.** 30 391
characters over 1 868 s of spoken scene. At 15.0 every estimate ran 8% long, so
a piece the cutter believed was 3.0 s was 2.76 s and the whole cut aimed short.

**What the author's question 2 is answered with:** the maximum stays soft. A
whole sentence is kept whole rather than broken mid-phrase, and the price of
running over is unchanged, so the longest pieces are a short sentence joined to
a long one rather than left to flash — measured at most 7.3 s.

**Measured on a stand-in.** The original chapter file is on the author's other
machine; the stand-in is their 431 lines rejoined, a new paragraph at each line
of dialogue the way the novel is laid out (163 paragraphs). Estimates below are
at the measured 16.3:

| | cuts | under 2 s | under 3 s | 3–5 s | over 6 s | longest | no-word scenes |
|---|---|---|---|---|---|---|---|
| before | 544 | 47 | 195 | 310 (57%) | 2 | 6.1 s | 1 (`√`) |
| after | 476 | **12** | **106** | 280 (59%) | 15 | 7.3 s | **0** |

The twelve flashes left sit between a closing quote and an opening one —
`"That's sick," his buddy said.` — where both join costs apply and a beat is
what the text is. The current build does **not** reproduce the author's scene
004 (a 2.5 s sentence glued to a 5.5 s one, 7.9 s): on the same words it cuts
them apart, so that scene came from a different paragraph layout or a later
edit, which the stand-in cannot tell.

**The search is now over the whole chapter, so it was made cheaper.** Walking
each candidate's words to check the straddle rule cost `O(n·w²)`, and once a
search crosses paragraphs that took the 1 MB test from 16 s toward its 20 s
limit. `Straddle` answers from running totals in constant time: that test is
**2.4 s**, a 155 000-character chapter (the author's 1 907-cut one) cuts in
**0.14 s** release, and the random test asserts the totals equal the walk on
every chosen piece and on sampled spans the search never picked.

Mutation-tested: `PARAGRAPH_JOIN` set to 1000 (the old absolute cut) fails
exactly `a_line_of_dialogue_too_short_to_hold_a_picture_joins_a_neighbour`;
keeping no-word paragraphs fails exactly
`a_paragraph_with_no_words_is_a_mark_and_is_left_out`.

**Found by this decision's own stress test, and fixed in it.** With the blank
line crossable, `Chapter 24` joined the first sentence — *"Chapter 24 The fall
air had a little bite to it."*, one breath to the voice and one line to the
caption — and a bare `2024` joined the line before it. A paragraph with no
sentence end has no pause in it but the blank lines around it, so it is never
joined to either neighbour (`paragraph_is_whole`, crossing costs 1000). The
stand-in chapter has no such paragraph and cuts identically with and without
this rule; `a_heading_or_a_bare_number_is_never_joined_to_the_next_paragraph`
holds it. Probed and correct: a file of only marks is refused (*"has no words
in it"*) and writes nothing; CRLF endings and whitespace-only lines cut
normally; `He said:` keeps its own scene — cautious, never a run-on.

**Stress-tested end to end, 2026-10-03.** The stand-in chapter five times over
— 154 935 characters, the size of the author's 1 907-cut chapter — cut into
**2 380 scenes in 0.4 s** (`still import-chapter --apply`), filled by `still
add` with 2 380 distinct photographs in 14 s, every one landing on its waiting
line; `still validate` clean in 6 s; rendered at 720p with captions in **25
minutes, exit 0, 0 errors, 0 refusals** from the voice service, 477 lines
spoken fresh and 1 903 from the cache. The cut estimated **9 308 s**; the film
measures **9 342 s** — 0.4%, which is the recalibrated 16.3 confirmed on text
it was not measured on. Not run on Windows.

### D-197 — A tool the release installs is installed from its own lock file · Accepted

**v0.1.18's macOS app leg failed** an hour after v0.1.17's had built from the
same workflow: `error[E0063]: missing field bundle_vc_runtime in initializer of
WindowsSettings`, compiling `tauri-cli v2.11.4`. `cargo binstall` fetches a
prebuilt binary when it can and **compiles from source when it cannot**, and
that source build resolved tauri-cli's dependencies fresh — a newer
`tauri-utils` than 2.11.4 was written against. The Windows legs got the
prebuilt binary and passed, which is why only one leg failed. D-125 pinned the
CLI's *version* and gave our own build `--locked`; the tool's own dependencies
were the one thing still resolved on the day.

`cargo binstall --locked`: tauri-cli 2.11.4's published crate ships its
`Cargo.lock` (`tauri-bundler 2.9.4`, `tauri-utils 2.9.3`), checked by
downloading it, and binstall v1.22.0 — the pinned action — takes the flag. The
failed v0.1.18 was a draft, never published; it was deleted and the tag moved
to the commit carrying this fix, which is D-102's rule (a tag holds the commit
that builds) rather than an exception to it.

### D-198 — The encoder's share is a property of the CPU, and two of the three things this platform reported were wrong · Accepted

**Run on Linux for the first time, on a 12th-gen Core i3-1215U** — 6 cores, 8
threads, 15 W, Intel UHD graphics, 23 GB. D-071 puts macOS and Windows in
scope and that is unchanged; what this machine is good for is being **slow**,
which is the machine class the author was asking about and the one no number
here had ever been taken on.

**`cargo test --workspace` failed on arrival**, and the failing test was the
one built to catch exactly this. `every_candidate_has_quality_flags_of_its_own`
(D-162) asserts that every entry in `CANDIDATES` has an arm in `quality_args`,
because a missing arm falls through to the empty vector and encodes at
whatever the driver's default is — "a quality regression with no error and no
log line". The `#[cfg(not(any(macos, windows)))]` list shipped **`h264_vaapi`**
and `quality_args` has no VAAPI arm. The guard worked; nothing had ever run it.

**The fix is removal, not a new arm, and that is measured rather than argued.**
VAAPI wants frames already on the GPU, and D-030 through D-037 all run on the
CPU. Fed the software frames this pipeline actually produces, on a machine with
`renderD128` present and `i915` loaded: `Could not open encoder before EOF`,
`-22`. That is the *same* measured reason the Windows list above it excludes
`h264_vaapi`, `h264_d3d12va` and `h264_vulkan` — so adding an arm would have
bought a line of `Unusable` noise under a heading about the operator's
graphics card. `h264_qsv` replaces it, because it is the one that works and it
already has an arm: one line, no new mapping.

**`subdirectories` was dead code here**, which is D-128's asymmetry exactly —
that decision gave `windows_quote` a `dead_code` exemption and never wrote the
symmetric one. Every call site sits inside a macOS or Windows block, so the gate
is `#[cfg(any(target_os = "macos", target_os = "windows", test))]`, which is
the shape `python_org_dirs` four functions below already had.

**Both changes are inside non-target `cfg` blocks and doc comments. macOS and
Windows compile byte-identically**, which is the condition the work was done
under: this platform is a place to find defects, not a platform to trade the
other two for.

#### The number that was wrong

`still doctor` said, every time, under the list of usable encoders:

> The encoder is at most a fifth of a 4K render, so hardware would not make one
> much faster (D-159).

14% on macOS (D-144) and 22.7% on the Windows desktop (D-159). **Both are
real, and both were taken on a fast CPU** — which is the half the sentence left
out. The encoder's *share* is a property of how slow everything else is, so on a
slow machine the same encoder is a bigger fraction of the same render.

Measured here, 24 of the author's own 431 scenes at 720p, audio cache warm so
nothing crosses a network, each run from an empty segment directory:

| encoder | `--jobs 4` | `--jobs 2` |
|---|---|---|
| `libx264` (D-036's default) | **279.1 s** | 302.9 s |
| `h264_qsv` (`--encoder auto`) | **167.4 s** | **161.4 s** |

**1.67x at the same job count, 1.73x at the one hardware prefers** — against
1.19–1.23x on an RTX 3060. So the sentence talked an operator out of the flag
on precisely the machine where it pays, which is D-151's class of defect: the
product asserting a number that is not true where it is being read.

**Not a default change, and deliberately not.** D-036 chose libx264 on quality
grounds and this measurement does not overturn it — the cost is real: SSIM
**0.985** (Y 0.9846) against the software render and 12% more bitrate at the
same `crf`. Changing the default would also move every segment key and cost
every project on every disk a full re-render, which D-107 and D-118 each did
once deliberately. What changed is the *sentence*, which now names both ends of
the range, the flag, and what the flag costs.

**What the hardware run proves beyond the clock:** the QSV segment probes as
`h264 / High / level 40 / yuv420p / bt709 / SAR 1:1 / timebase 1/90000` — an
exact match for `SegmentProfile`, so D-041's assertion passes and a hardware
segment joins a software one legally, and the film's duration is
`104.454667 s` either way. That is D-162's own load-bearing measurement
reproduced on a third vendor.

#### D-076's cap was checked here and is right

The pool cap of four was derived on a 10-core Mac and confirmed on a 16-core
Windows machine. A 15 W 8-thread laptop is where one would expect it to be
wrong. It is not — same 24 scenes, warm audio, segments deleted each time:

| `--jobs` | 1 | 2 | 3 | 4 | 6 | 8 |
|---|---|---|---|---|---|---|
| wall | 484.2 s | 302.9 s | **277.9 s** | 279.1 s | 282.8 s | 283.4 s |

It flattens at **three** and regresses by about 1.5% past four — the same shape
as §10's macOS curve and §13's Windows one. `default_jobs()` returns 4 here and
that is within noise of the optimum, so **nothing is changed.** Worth recording
because a measurement that confirms a setting is as useful as one that moves it,
and because the alternative was guessing that a slow machine wants a smaller
pool. A single `libx264` child already drives this machine's load average to
10, which is why more workers buy so little.

**Not claimed:** no Linux release, no Linux CI leg, and `README.md` still says
the gates are macOS-only. VideoToolbox remains unverified by measurement (D-162
said so and still does). The 40x stress project was not rendered to completion
here — at the measured throughput that is roughly 75 hours, so the at-scale
check was run against orchestration rather than against 17 240 encodes.

### D-199 — A throttle is waited out, not reported, and a render uses the graphics card unless told not to · Accepted

**Reported 2026-10-07 by the author, on Windows, v0.1.19:** *"some of the
voices it's not generating, or if it generates it only generates half of
them"*, and *"this computer has a GPU so I do not know if it auto detects the
GPU and switches its work to GPU or not — fix both"*.

#### The voices: D-195's pace did not prevent the throttle, because it is a count

Read out of the operator's own `runs.csv` and their 431-scene project's log
before anything was changed. Three renders were cut off by the voice service:

| when | build | rate | lines before the cut | how it arrived |
|---|---|---|---|---|
| 2026-10-03 (D-195) | v0.1.16 | ~100 a minute | 335 | `Connect call failed` |
| 2026-10-03, `fanfic neew` | v0.1.16 | eight at a time | 388 | `ConnectionTimeoutError` |
| 2026-10-06, `skill g` | **v0.1.19** | **~20 a minute** | ~390 | `ConnectionTimeoutError` |

The third ran with D-195's pacing in force — two in flight, 1.2 s apart — at a
fifth of the rate that was first refused, and was cut off after the **same**
count. So the limit is a number of lines in some window, not a rate, and no
pace slow enough to be usable avoids it. Microsoft documents none of this; the
reading is from three logs and is labelled as one.

What the service did the second and third time was **let connections time out**
rather than refuse them. D-195's cool-down started only on a refusal (`Connect
call failed`, `ConnectionRefusedError`, a `429`), so each line spent its three
D-094 attempts inside a few seconds of the throttle, **seven or eight scenes
failed, and the whole render stopped** (D-146 stops admitting work after a
stage-one failure). Every spoken line was kept (D-075) and the next render
finished, which is why it read to the operator as "half of them".

Three changes in `spoonstill-tts`:

- **`ConnectionTimeoutError` / `Connection timeout to host` is a refusal** for
  `is_refusal`. It is aiohttp's *connect* timeout — the address resolved and
  then nothing answered. A read that stalls once a line is under way
  (`asyncio TimeoutError`, our own kill) stays an ordinary transient failure.
- **A refused line waits the streak out.** `endure` runs D-094's `persevere`
  round after round while the service is turning this machine away and the
  streak is younger than `Pace::patience` — **60 minutes** once this process
  has spoken a line, **3 minutes** (`patience_cold`) when it has not, because
  a firewall that drops the service from the first request should not cost
  an hour to be told about. Every attempt still enters D-195's gate, so a
  round waits out the growing cool-down (15 s doubling to 120 s) before it
  knocks. Only a refusal earns another round: a dropped socket, a DNS failure
  and every permanent failure end exactly where they always did.
- **The render says it is waiting.** A watcher beside the two pools polls
  `Gate::throttle` and emits one `FilmEvent::Warned` per streak, on both
  surfaces and in the log, because a narration column that stops for twenty
  minutes reads as a hang — which is how D-195 was first reported. The segment
  pool keeps encoding every scene whose line is already spoken meanwhile.

`network_hint` gained the timeout's own sentence: the service stopped
answering, which it does after a few hundred lines, every spoken line is kept;
and, because a blocked network looks the same from here, to check the
connection if it happens before any line is spoken.

Mutation-tested: removing the timeout from `is_refusal` fails exactly
`a_connection_that_never_opened_is_a_throttle_and_says_so`,
`a_line_waits_through_a_throttle_and_speaks_when_it_lifts` and
`a_throttle_that_outlasts_the_patience_reports_every_attempt`. `endure` is a
pure function over closures so that it is tested on Windows, where
`edge_retry.rs` cannot run (D-155).

**Not done, deliberately:** slowing the pace further. A count quota is not
avoided by going slower, and D-195 already costs a 1080p render with short
lines ten minutes per 500 new lines.

#### What the real render showed, and the two things it changed

Run on the author's 431-scene `fanfic neew` (a copy with the same folder
name), `en-US-AndrewNeural`, 1080p, captions, the new build, on this Windows
machine. The voice was not in the cache, so every line was spoken fresh.

- **The throttle arrived at line 338**, 06:21 UTC — D-195's 335 again. The
  render printed the warning, kept encoding every spoken scene, and **failed
  nothing**. The service let two lines through by 06:33, then refused
  everything until ~06:55, and the render resumed on its own: 390 lines by
  06:56. That is precisely where v0.1.19 failed seven or eight scenes and
  stopped.
- **A second streak began at 390** — ~50 lines per recovery — and the service
  then **trickled**: one line in thirty minutes, the rest refused.

Two defects in this decision's own first version, both only visible by
watching it:

- **Every trickled line restarted the patience.** A line spoken ends the
  streak, so the next refusal starts a fresh half-hour — a service letting one
  line through every twenty-five minutes would have held a render for hours.
  Each line now also carries **its own** clock (`still_worth_waiting`): it
  gives up after `Pace::patience` of its own waiting, whatever the streak says.
- **Every trickled line repeated the warning**, six times in forty minutes. It
  is said once per streak and at most every ten minutes
  (`worth_announcing`).

**And a waiting line no longer holds up the scenes behind it.** The 40x run
(17 240 scenes, 15 640 of them with their line already in the cache) stalled at
**392 segments**: the audio stage admitted scenes in film order, so all eight
audio workers took the first eight lines the service was refusing and the
ready scenes behind them could not start — the graphics card idle for the whole
throttle. `pool::pipeline_in` admits stage one in a given order and still
returns both vectors in input order; `resolve_and_render` puts every scene
whose narration needs no request first (`audio::provider_needed`, the same key
`resolve` computes). What is encoded is unchanged; only when.

**And the patience is an hour, not the half-hour first written.** The first
streak here lasted ~35 minutes and D-195's log shows one of at least 54, so
thirty minutes would still fail the render of an operator who walked away — and
a film an hour later is worth more to them than an error that asks them to come
back and press Render. Each line waits in parallel, so the render waits at most
about an hour past its last progress before it reports what is left.

And one the throttle exposed elsewhere: **`still voices --use` refused to save
a preference when the catalogue could not be fetched** — gate 7i failed on a
throttled machine with *"could not set a fallback voice"*. The no-provider path
already saved with *"not checked against a catalogue"* and its comment named a
machine that has lost its network as the reason; the installed-but-unreachable
path now does the same.

And the log was missing what the service said: each refused attempt's stderr
reached `runs.csv` only when a line finally gave up. `Gate::refused` keeps the
last refusal's text and the warning row carries it as `said` (D-016).

#### The graphics card: it was never used by the window, and now it is the default

The window had **no way to ask for the card at all** — `--encoder` (D-162)
existed only on the command line — so every film the author made in the window
was encoded by libx264 on the processor while the RTX 3060 sat idle. That is
the answer to *"does it auto-detect"*: it detected (D-159, `still doctor`) and
never used what it found.

Asked which way to go, **the author chose the graphics card on by default**,
with a switch to turn it off. That reverses D-036's default and D-162's "a
draft mode, not a better default", on the author's authority, with the costs
stated rather than discovered:

- **Speed**: 1.20x on this machine (D-159, D-162 and the 2026-09-20 session
  measured 1.19–1.23x), 1.67x on a slow laptop (D-198).
- **Quality**: SSIM 0.985 against libx264 on this content (D-198); slight
  banding on slow pans across smooth gradients. `off` is the sharper picture.
- **One full re-encode per project**: a hardware segment has its own cache key
  (D-162), so the first render of every existing project after upgrading
  re-encodes its video once. Narration is untouched — the audio cache does not
  key on the encoder.
- **Determinism (D-077) is per machine now**, not per project: two machines
  with different cards produce different bytes from one project. Each one is
  still deterministic against itself.
  **Corrected 2026-10-07, measured: not on macOS.** `still render-scene
  --encoder auto` run twice on one scene, same binary, same Mac: two
  different VideoToolbox video streams; `--encoder off` gave identical
  bytes. The 431-scene film rendered twice gave identical audio and
  different video. The films are correct (same frames, duration and audio, and
  the segment cache still reuses what it made), but a re-render with the card
  is not byte-identical, and a byte comparison must pass `--encoder off`.
  Whether that changes the default is the author's call; not changed here.

How it is built:

- `machine::Machine::use_graphics` in `settings.yaml`; absent means on, and only
  `use_graphics: false` is ever written.
- `tooling::default_encoder()` — the card when this machine *proved* it can
  encode a frame with it (D-159) and the setting is on; libx264 otherwise.
  Detection is once per process. `SPOONSTILL_GRAPHICS=on|off` overrides it for
  one process.
- **Resolved by the control surfaces, never inside `render_project`.** A library
  render that names no encoder still means libx264, so every test that pins a
  film's bytes keeps describing the same film; the gate scripts export
  `SPOONSTILL_GRAPHICS=off` for the same reason, and gate 7h still asks for the
  card by name.
- **A scene the card refuses is encoded on the processor** rather than failing
  the film — a driver's session limit or memory taken by a game can refuse a
  real scene after the probe frame worked. Legal because D-162 measured both
  against `SegmentProfile` field for field, and the fallback is asserted
  against it again inside `render_scene`.
- **Every render says what encoded it** — `FilmEvent::Planned.encoder`, on the
  CLI's first line and in the window's log — and `runs.csv` records the
  encoder's name.
- **The switch is in both places**: the window's Settings → *Graphics card*,
  and `still doctor --graphics on|off`, which also prints what renders will
  use.

### D-200 — Undo checks the scene's content, and recovery checks the picture slot · Accepted

**Reproduced in the review of v0.1.18, fixed 2026-10-04.** Replacing scene
001's picture, moving that complete scene to position 002, then undoing the
replacement put the old picture onto the *other* narration at 001 and said
"Undone". `Placed` remembered a filename and Undo checked only that it still
existed. The window retained that history across renumbering. The same weakness
reached removed pictures and swaps, and a different picture written under the
same filename also passed the check.

**Each picture change carries evidence of its affected scenes.** Before any
file moves, their filenames and streamed content hashes are captured, including
narration and recordings, and the expected result is derived from the change.
Undo verifies that result, the project root and any picture kept in `removed/`
before moving anything. A bulk fill checks every affected scene first. A stale
record refuses without changing files; it does not guess which renumbered scene
the operator meant. The existing window reports the reason and pops that record
as before. A narration edit also invalidates that scene's older picture record;
this is the conservative reading of D-194's refusal when the scene changed.

Evidence is content, not a timestamp: undoing successive replacements in order
restores the bytes an older record expects and allows that older undo. The
existing bounded, streamed hash reader is reused. Only affected scenes are
hashed, with one directory walk for an entire bulk Undo; no whole-project media
probe or persistent index is added. This checks stale state before an operation;
it does not lock out an external editor modifying files concurrently.

**A second reproduction stopped a swap after its first rename.** With
`001.jpg` parked for `002` while `002.png` was still in place, D-121 recovery
saw `002.jpg` free and moved the first picture there. The result was a missing
picture at 001 and two at 002. `still validate` refused the project.

Recovery now treats *any picture extension on the target scene* as an occupied
picture slot. If the first park is all that happened, it rolls back; if both
pictures were parked, it completes the swap. The rollback slot is checked by the
same rule so a different-format replacement there is not joined by an old
picture. Occupied picture stems are collected only when pictures are parked,
and updated as recovery proceeds; healthy reads do no additional file probes.
Existing parked names remain readable; no new journal format or migration is
needed.

**The shared recovery path needed its own check.** A whole-scene renumber may
park a picture and its narration while the destination still has a silent
picture of another format. Rolling back only the parked picture would send its
words onto that other scene. Parked companions with the same source and
destination now take one recovery direction together. The picture is restored
last, preserving the evidence for that direction if recovery itself stops.
Conflicting parked copies are left for validation rather than overwritten.
Groups with no parked picture retain D-121's existing recovery behavior.

**Regression evidence.** Seven new assertions failed against the unfixed code:
placed/removed/swapped Undo after a scene reorder, same-name replacement,
changed backup, preflight of every picture in a bulk Undo, and recovery after
each rename of a mixed-extension swap. The companion test of successive Undo
already passed and continues to protect that behavior. Recovery is checked at
all five stopping points with same and different extensions and must leave one
complete pair, unchanged narration, no parked files and an idempotent second
recovery. An additional regression failed against the first recovery fix and
checks that a parked narration rolls back with its picture, including a stop
after the narration has returned. No Windows runtime claim is made here.

**Final verification, 2026-10-05.** On macOS, `cargo test --workspace` passed
765 / failed 0 / ignored 11; `make gates` passed 39/39; `make lint` and
`cargo audit --deny warnings` passed. D-132's Windows cross-check passed with
warnings denied. The full workspace output was kept.

**One timing failure was captured rather than discarded.** An earlier full
suite running concurrently with the gates failed the unchanged
`edge_retry::a_stopped_run_does_not_try_again`: 2.415564916 s against its 2 s
ceiling. It returned cancellation and made only one attempt; the timing
assertion failed. The isolated test, a subsequent sequential full workspace
run and the final gates all passed. The failed output is retained in
`/tmp/spoonstill-picture-workspace-tests.log`; the passing full run is
`/tmp/spoonstill-picture-workspace-final.log`. This identifies this failure,
not the unnamed failure recorded on 2026-09-20.


### D-201 — Which pass stopped is written down, not inferred one file at a time · Accepted

**Found 2026-10-07 by killing `still move` and `still picture --to` at random
on the author's 431 scenes**, every fifth picture a `.png` so D-200's mixed
extensions were in play. Round 15 of the first 400 left
`.arranging-206-to-207.jpg` and its `.txt` parked with both 206 and 207
taken, and from then on **every arrange command refused the project**, naming
the parked file as *"not a numbered scene"*. The one surface that repairs the
folder turned it away, which is D-121's original failure by another road.

**The cause is D-121's rule, not D-200's change to it.** `renumber` parks every
file in film order (pass one) and then places them (pass two), and recovery
decided each parked file alone: destination free means finish, otherwise roll
back. In pass one a destination is often free only because *its owner was
parked a moment earlier*. Moving 295 to 115 shifts 115..294 up by one; killed
after old 205 and old 206 were parked and before old 207 was, recovery moved
old 205 forward onto 206, found old 206's destination (207) still in place and
its origin (206) just filled, and left it parked for good. D-121's 2000-scene
kill test removed a scene, which shifts files *down*, and processing parked
names in ascending order happens to resolve a downward shift. An upward shift
is the ordinary case for "move this to the front".

**The phase is decided once, before anything moves.** `renumber` writes
`.arranging` (`PLACING_MARKER`) when pass one is complete and removes it after
pass two; the picture swap writes it between its parks and its renames. With
the marker, recovery finishes, which is D-121's rule. Without it, recovery
rolls back, and that is exact: pass one only vacates names, so every parked
file's origin is free. One more signal covers folders written by earlier
builds and has no false positive in pass one: **any parked file whose origin
is already taken** means something was placed, so that recovery finishes too.
The marker is not named `.arranging-…`, which `still validate` counts as a
file part-way through a rename, and recovery removes a stale one once nothing
is parked.

**What it gives up, stated.** A folder from an earlier build, killed in pass
two where no placed file had landed on a parked file's origin, now rolls those
files back rather than forward. Every file is visible and every scene keeps its
pair, which is the property D-121 exists for; the order is a mix of before and
after, and one more `still move` puts it where the operator wanted.

**Evidence.** `a_renumber_stopped_in_pass_one_rolls_back_whatever_is_free`
builds the stuck state on five scenes and fails against the previous rule with
the files still parked. Two existing tests simulated pass two by hand without
a marker and now write one; `an_unmarked_renumber_with_both_names_free_goes_back`
and `a_swap_stopped_before_its_marker_is_undone` pin the other reading. The
kill harness, `scripts/kill-stress.py` (not a gate: it needs the 431-scene
fixture that `scripts/stress.sh` fetches), checks after every round that no
picture or narration was lost, duplicated or separated from its partner, that
a second recovery changes nothing, and that `still validate` passes: before the
fix it stuck at round 15; after it, **1 200 rounds, 1 033 killed mid-run, 0
failures** across three seeds. The render stress, run on the same tree before
the fix, was unaffected by it: 431 scenes cold in 8 m 49 s, 431 lines spoken
with no refusal, 1867.855 s against 1867.833 s expected. **Not run on
Windows.**

### D-202 — The kill harness runs where it is pointed, and says whether it hit anything · Accepted

**Found 2026-10-08 running D-201's `scripts/kill-stress.py` on Windows 11**,
the first time any of D-200 or D-201 was executed on this platform. The
product held; the harness could not start, three ways, each D-198's shape — a
rule written for one platform and handed to its sibling:

| | on Windows |
|---|---|
| `signal.SIGKILL` | does not exist in Python's `signal` module there, so the first kill is an `AttributeError` |
| `cp -c` | a macOS clone flag, and there is no `cp` outside Git Bash at all |
| `target/release/still` | `CreateProcess` does not resolve the documented relative path, so the first round is `FileNotFoundError` |

`p.kill()` is SIGKILL on unix and `TerminateProcess` on Windows — the same
"no chance to clean up" the harness exists to provoke. `shutil.copyfile` gives
the same bytes everywhere, which is all the harness compares. The binary path
is made absolute, with `.exe` added where it exists.

**The fourth defect would have passed, which is why it matters most.** The
kill fell at `uniform(0, 0.06)` s for a move and `0.02` s for a picture move —
right on an APFS laptop, and on NTFS a 431-scene move takes **0.58–0.73 s**.
Measured first: with the old window, 5 kills out of 5 rounds, and nothing said
whether any of them reached a rename. A harness whose kills all land in process
start-up reports `0 failures` truthfully and tests nothing (D-154's vacuous
resume gate, D-116's trap). The window is now **measured** on the machine
running it — each command timed there and back, so the project is unchanged —
and the final line counts the kills that **left a parked file**, which is the
case under test. A run where that number is 0 has tested nothing and says so.

**Measured on Windows, after:** three seeds, **1 200 rounds, 1 062 killed
mid-run, 542 stopped a rename part-way, 0 failures** — no file lost,
duplicated or separated from its partner, recovery idempotent, `still
validate` clean after every round. So D-201 holds on NTFS with
`TerminateProcess`, against roughly half its kills landing inside pass one or
pass two.

Also checked here, because only this platform can: WebView2 holds no handle on
a displayed thumbnail. With the window open on a 30-scene project, picture
swaps (one mixed `.png`/`.jpg`), a scene move, a remove and a replace all
renamed cleanly and validated with no problems. And **NVENC is deterministic
against itself** on this RTX 3060: one scene rendered twice with `--encoder
auto` gave identical bytes, as `--encoder off` did — so D-199's correction
(VideoToolbox is not) is a macOS fact, not a graphics-card one.

**And the render path, on the same tree:** 120 of the author's scenes, spoken
and captioned at 720p on the graphics card (D-199's default), cold in 2 m 53 s,
524.388 s against 524.367 s expected, no refusal. Then `still move 120 1` and
a picture swap of 050/051, re-rendered: **120 narrations from cache, 118 of 120
segments reused** in 5.8 s — the move free under `motion_seed: v2`, the swap
re-encoding exactly its two scenes. `cargo test --workspace` **774 passed / 0
failed / 11 ignored**, desktop included; `make gates`' three scripts **39/39**.

### D-203 — A removal takes its whole scene, and a dotfile is never a scene · Accepted

**Found 2026-10-13 on Windows 11 by widening D-201's kill harness** to every
command that renames inside a project — `move`, `picture --to`, `picture
--remove`, `picture FILE` and `remove` — and by reading `remove` before
believing the harness. Two defects, both in `spoonstill_app::arrange`, neither
reachable by the harness as it shipped, which killed only `move` and `picture
--to`.

**A removal killed mid-park split its scene.** D-170 parks a scene's files as
`.removing-<stem>.<ext>` so that recovery finishes a removal rather than
leaving the scene in two places — but parking is one rename per file, and the
still is parked first. Killed between the two, recovery finished what was
parked: the photograph went to `removed/` and the narration stayed as `003.txt`,
which since D-193 is an ordinary *scene waiting for its picture*. `still
validate` then reported one warning and no error. Reproduced by hand, which is
exactly the state a kill leaves; the window is microseconds wide, so a random
kill finds it about never (300 kills of `remove` alone hit it zero times),
which is why the proof is a unit test and not the harness.

The rule is decidable from the disk: `remove` renumbers only after every file
has reached the bin, so while anything is parked as `.removing-<stem>`, no other
scene can be called `<stem>`. Whatever still wears that stem is the rest of the
scene being removed, and recovery parks it too — parked rather than moved, so a
recovery that is itself killed resumes. `picture --remove` does not use this
journal (it moves straight to the bin), so a scene losing only its picture is
never mistaken for one being removed. A test fixture,
`a_removal_finishes_around_files_already_in_the_bin`, had built a state no run
produces — a parked `.removing-002.jpeg` while `002.jpeg` was still in the
folder — and now builds the one a kill leaves.

**A dotfile with an image extension stopped every arrange command.** `scenes()`
took every file with an image extension, including dot-prefixed ones, while the
folder scan has always ignored them (D-050). Found when the harness killed
`still picture 185 FILE` mid-copy: the copy's `.185.jpg.partial-9484-0.jpg`
temporary made every later `move`, `remove` and `picture` refuse the project as
*"not a numbered scene, so this project's order is not spoonstill's to
rewrite"* — permanently, over a folder `still validate` called clean. Two
implementations of one rule disagreeing (D-111's shape). It is not only a
crash's leftover: a Mac writes `._001.jpg` beside every file it touches on an
exFAT or SMB drive, which is where an operator who works on both machines keeps
their media. Confirmed with a hand-made `._002.jpg`: refused before, moves after.

**And the killed copy's temporary is now collected.** A whole photograph under
a name the file browser hides is D-178's litter in the project folder. `recover`
already walks the folder before every arrange and picture command; it notes any
`.<NNN>.<ext>.partial-<pid>-<n>.<ext>` — a numbered scene name only — and hands
it to `atomic::sweep_partials`, which keeps its exact-name match and its
one-minute grace for a copy another process is still writing. A clean folder
pays nothing.

**And one sentence.** `ProblemKind::InterruptedRename` with one file read
*"1 file is are part-way through a rename"* — the count a single killed rename
most often leaves. Pinned now.

Each of the four tests was run against the code without its fix and seen to
fail, alone. `scripts/kill-stress.py` gained `remove` (a ninth of its rounds, so
a long run does not empty the project) and counts `removed/` with the project
when it checks that nothing was lost.

### D-204 — A renumber renames the scenes whose names change, and no others · Accepted

**Measured 2026-10-13 on Windows 11, while testing D-203.** `renumber` parked
and re-placed **every file in the project** whenever any name had to change, so
swapping two adjacent scenes of the author's 431 was 862 files renamed twice —
**0.52–0.57 s** on NTFS for a change of four names. D-187 already skipped the
renumber when *nothing* changed; this is the same rule one scene at a time.

**Why it cannot weaken recovery.** A wanted name is one per position, so a
scene already wearing its wanted name is not the origin of any other file and
not the destination of any other file: leaving it out of both passes removes
nothing D-121's journal, D-170's occupancy check or D-201's marker reads. Every
argument those decisions make is about the files that move, and those are
exactly the files that still move. A change of width (999 → 1 000 scenes)
changes every wanted name, so it renames everything, as it must.

**Measured, 431 scenes, six runs each:** an adjacent swap near the end,
**0.52–0.57 s → 0.13–0.14 s**; moving the first scene to the last renames
everything either way and stays at **0.52–0.55 s**. A removal now renames only
the scenes after it, and removing the last renames nothing. On a network share,
where this author keeps media and where every rename is a round trip, the
saving is larger than on a local disk; that is directional and was not
measured.

**The test runs on Windows, which D-187's could not.** It holds the untouched
scenes' files open without `FILE_SHARE_DELETE`, so renaming one is a sharing
violation and the move fails — with the skip removed it fails on `001.jpeg`,
*"being used by another process"*. On unix it compares `ctime` as D-187 does.
### D-205 — A refusal at the door is read by what it says · Accepted

**Read out of the author's own `runs.csv` on 2026-10-15.** Nine renders between
**05:10:09 and 06:07:21 on 2026-10-14** — fifty-seven minutes, one operator
pressing Render again and again — each ended after **three attempts in
seconds** with eight narrations failed and eighty-five scenes never started.
**790 scenes abandoned across the nine.** Every one of them on the same line:

```
aiohttp.client_exceptions.WSServerHandshakeError: 403,
message='Invalid response status',
url='wss://speech.platform.bing.com/consumer/speech/synthesize/readaloud/edge/v1?TrustedClientToken=…'
```

**`is_refusal` knew two shapes and this was neither.** D-195's is a connection
the service would not take (`Connect call failed`, an address in it); D-199's is
one never opened in time (`ConnectionTimeoutError`). A refusal at the websocket
handshake is the opposite of both: the socket **opened**, and it opened
**promptly** — the service read the upgrade request and refused it at the door.
`classify` answered `Transient` correctly (the line carries `aiohttp`), so the
line *was* retried; it was just never waited through. And `network_hint` had no
branch for it — 403 is not in `BUSY` (`429`, `503`) and the text matches nothing
in `NO_ROUTE` or `DROPPED` — so nine renders told the operator **"the voice
service could not be reached"**, which is the one sentence that is not true. It
was reached. It said no.

#### The first fix was wrong, and measuring it is what said so

The obvious reading is that this is D-195's throttle in a third shape, and the
first version of this decision treated it as one: waited out for up to an hour,
status code deliberately **not** matched on, because *"a refusal at the
handshake is the service saying no whatever number it picks"*.

Then it was run against the real service, which was refusing this machine at
the time, and three things came out of that run in order:

1. **It worked as designed** — six attempts over five minutes instead of three
   in a second, the two unaffected scenes still rendered.
2. **The same 403 came back from a bare `edge-tts` call** with no spoonstill
   anywhere in the path. So it was never about our pacing.
3. **`edge-tts` was 7.2.8, and 7.3.1 had been released on 2026-10-13** — the
   day before those nine renders. **Upgrading returned 13 680 bytes of audio on
   the first attempt.**

So a 403 here is the signature of a **stale tool**, not of a rate limit: the
service changed what anti-abuse token it accepts and the installed `edge-tts`
had not caught up. It is permanent until the tool is upgraded, and *"wait a
while and render again"* is advice that can never work for it. The first fix
replaced a useless sentence with a wrong remedy and five minutes of waiting for
it — which is worse than it sounds, because the operator believes it.

**So the status code is matched on after all**, and the earlier reasoning is
recorded above rather than quietly dropped, because it was the obvious call and
the next person will reach for it too:

| at the handshake | reading | what happens |
|---|---|---|
| **403**, **401** | this client is refused — measured: a stale `edge-tts` | **permanent**, in **one second**, naming the upgrade |
| **429** | a genuine rate limit | **waited out**, D-199's ladder, film still made |
| anything else | the service's own trouble | ordinary transient, three attempts |

`stale_tool` is `handshake_rejected && (403 or 401)`. `401` is included as the
same class of answer though only `403` has been seen. The reported error is
`TtsError::Unavailable` and not `NoAudio`, because nothing is wrong with the
line — the provider cannot run until it is upgraded, which is precisely what
that variant is for. The sentence names the upgrade first, because that is what
was measured to work, and the service-is-refusing reading second, because it is
the one that would otherwise send someone to reinstall a tool that is current.

#### And the same nine renders held a second defect, which is why they disagree

Five of the nine recorded a `voice service turned this machine away` warning
and four did not — on *identical* failures. Only `gate.refused` writes that
warning and only `is_refusal` reaches it, so something was matching. It was
`reason.contains("429")`: aiohttp quotes the whole synthesis URL inside a
`WSServerHandshakeError`, and that URL carries two random nonces —
`Sec-MS-GEC`, 64 hex characters, and `ConnectionId`, 32 — so a three-digit code
looked for *anywhere in the line* is also looked for inside ninety-six
characters of noise.

**Measured 2026-10-15**, 400 000 trials: a random nonce pair contains `429`
**2.21%** of the time. Across the twenty-four requests of one of those failed
renders that is **41.6%**, against **5 of 9 = 55.6%** observed — the same number
at n=9. So whether an attempt counted as a refusal, started a cool-down and
warned the operator was **a coin flip on a nonce**. The live run confirmed the
mechanism from the other side: its `Sec-MS-GEC` contained no `429`, so under the
old code that exact failure was not a refusal at all.

`status_says` cuts the line at `url=` before looking for a code. Every shape
seen here reports the status *before* the URL, so this keeps every real match
and drops only the accidental ones — and it is what makes the table above
decidable, since a 403 read out of a nonce would be a stale-tool verdict on a
dropped socket. `429` and `503` are out of `classify`'s `TRANSIENT` list and
matched this way instead: a three-digit code is the one marker a hex nonce can
forge, and every other entry in that list is a class name or prose, which it
cannot. The test is the collision itself — a dropped socket, which D-195 is
explicit is *not* a refusal, carrying `429` in its nonce.

#### A third defect, found by watching the first fix work

The live run printed *"This render is waiting for it (**up to an hour**)"* and
then gave up after **five minutes**. `throttle_warning()` was one fixed string
and the bound it quoted is `Pace::patience`; the branch it was printed from is
`Pace::patience_cold`, three minutes, which D-199 chose precisely because *"a
machine whose firewall drops the service from the first request should not wait
half an hour to be told so"*. So the sentence overstated its own wait
twentyfold, in exactly the case where the operator cannot tell a throttle from
their own network — the message disagreeing with the code (D-151), on a surface
D-091 calls the same class of defect as a wrong number. `Throttle` carries
`spoken_any` now, which is the one fact the surface was missing, and the cold
branch names both readings and the wait it actually takes. The numbers stay in
`pace.rs`; the wording stays in the surface.

#### And a test that failed for load rather than for a defect

`a_stopped_run_does_not_try_again` asserted that Stop beats D-094's backoff in
under **two seconds** against a five-second pause, and that ceiling was read off
an idle machine. Measured: stopping costs **0.44 s** run alone and **2.83 s**
under a full `cargo test --workspace`, where ten cores are already busy — so the
suite failed it for being busy, which is the one thing a gate must not do
(D-130). The pause is sixty seconds now and the ceiling fifteen, both named
constants: five times the worst latency measured, four times clear of the
failure it looks for. Proven non-vacuous by putting `std::thread::sleep` back in
place of `cancel.sleep` — it fails at **60.41 s against a 60 s backoff**, which
is how the gap was originally found.

#### Checking it

`scripts/throttle-e2e.sh` renders a real project through a stand-in that
answers the status asked for, and covers both halves:

| run | measured 2026-10-15 |
|---|---|
| `throttle-e2e.sh DIR` (429) | **exit 0 in 108 s**, 5 calls, two scenes, 4.021 s against 4.000 expected |
| `STATUS=403 throttle-e2e.sh DIR` | **exit 1 in 1 s**, **1 call**, naming the upgrade |

The 1 s against 108 s is the whole decision in two numbers. The same 429 run
started while `make gates` was saturating the machine took **1104 s** — recorded
because it is the one that would make somebody think it had hung: the cool-downs
are sleeps, but the render either side of them is not.

**Deliberately not in `make gates`.** The 429 half *means* waiting out D-195's
ladder — 15 s, 30, 60 — so an honest run costs about two minutes of sleeping,
which is the right price for a command run when this path changes and the wrong
one on every `make gates` (D-134's rule, and D-149's reason for leaving a timing
fix ungated). The script refuses a `refusals` below three, because under D-094's
budget of three attempts a smaller number never makes one line exhaust its
attempts and it would pass against the unfixed code — D-116's trap, written into
the script rather than left for the next person.

**`make gates` is the other half of the evidence.** Before the upgrade the
suite came out **35 passed, 1 failed, 1 stopped** — the failure M2's gate 7 and
the stopped one the `unchosen` render, **both of which need the live service**,
with gate 7's render in the log waiting the refusal out for five minutes and
naming it. After `pipx upgrade edge-tts` the identical suite is **39/39, exit
0, M2 23/23**. A red voice gate in this project is worth checking
`edge-tts --version` against PyPI before reading any of our code.

**Identified and deliberately not done: record the `edge-tts` version the way
D-151 records FFmpeg's.** The root cause of this entire finding was a version
number, and **nothing in 16 552 rows of `runs.csv` recorded it** — the
diagnosis took a `pipx list` and a PyPI lookup by hand. D-151's argument for
`ffmpeg=` and `ffmpeg_path=` on every render is word for word the argument for
`edge_tts=`, and `availability_of` already runs `edge-tts --version` and throws
the output away. It is not done here because `Availability::Ready` carries no
payload, so threading a version through it touches the trait, both control
surfaces and their tests — a change worth making on its own and not alongside a
release. What covers the gap meanwhile is that the operator is now **told** to
check the tool rather than having to be diagnosed from a log.

**What this does not claim.** It cannot make Microsoft answer a machine it has
decided to refuse, and it cannot upgrade anybody's `edge-tts` for them. What it
changes is that each of the three answers now gets the response that fits it:
the one that an upgrade fixes is reported in a second with the upgrade named,
the one that waiting fixes is waited out with everything already spoken kept,
and neither is decided by a hex nonce.
### D-206 — A segment declares the length it has, and the join is told it rather than asked · Accepted

**Reported 2026-10-10:** "as the video is rendering the user can not see the
video". The activity log had the whole story. An 800-scene, 4K, captioned
film rendered all 800 segments, joined them, and was then **refused by its own
assertion and deleted** — four times in a row, the same number each time:

```
field=video duration; expected=3877.033333 (+/- 0.033333); actual=3876.995089
```

`nb_frames` was exact (116 311). Every frame was in the film; only the declared
length was 38 ms short, and the tolerance is one frame (33 ms).

**Cause, measured on the author's own segments.** An MP4 states a track's
length in its edit list, in the *movie* timescale — and FFmpeg's default for
that is **1000**, while D-040 pins the *track* timescale to 90 000. So a
119-frame segment, 3.966 667 s, was declared `0xf7e` = 3 966 ms. Whether a
given segment rounds down depends on the whole filter chain (a plain encode of
the same length rounds up), and 52 of the 800 did, on **both** tracks. The
concat demuxer starts each file at the previous file's declared end, so each of
those joins lost 0.67 ms: 52 x 0.667 ms = 34.7 ms, plus sub-millisecond losses
elsewhere = 38.2 ms. Summing the segments' own declared video durations gives
**3876.995 087** — the join was faithful; the segments were not. The per-segment
check could not see it: 0.67 ms is far inside one frame. **It only exists at
scale**, which is why every gate passed — n=500 is the design point, and this
broke at n≈800 on a 30 fps film.

**Two halves, because there are two populations of segment.**

1. **New segments are written with `-movie_timescale 90000`**, the track's own
   clock, so the edit list states the exact length. Same for the film itself.
2. **The concat list carries a `duration` per entry**, from the frame count
   each segment was asserted at. The timeline is the frame grid whatever a
   header says. Boundaries are rounded to the demuxer's microsecond on the
   *cumulative* position, so no entry is off by more than half a microsecond
   and the error never accumulates (tested to 80 000 scenes, at 24/25/30/60).

**The segment cache key is deliberately unchanged**, against D-107's instinct
that what a segment *is* belongs in its key. The flag changes only a header;
the packets are byte-identical. Half 2 makes every segment cached before the
fix join exactly — proven on the author's 800 original segments: joined in film
order with the new list, **3877.033 333 s, 116 311 frames**, against 3876.995
before. Changing the key would have re-encoded 800 4K scenes (about an hour) to
fix a number the join no longer reads.

**Measured end to end:** the same project through the fixed `still render`,
with the window's own settings — `card` subtitles, 2160p, `libx264`, the voice
the window used — **800 narrations from cache, 800 segments reused, the film
in 61 s**, 3877.033 333 s video, decoding clean at the head, the middle and the
tail, audio and video ending within one AAC frame.

**Tests, each run against the code with its half removed first.**
`join_drift.rs` renders the 119-frame case and asserts it declares 357 000
ticks (fails without half 1), and joins sixty copies of a segment whose edit
lists are patched 60 ticks short (fails without half 2). Two dead ends worth
recording, because both produced a green test that proved nothing: a
stream-copy remux with `-movie_timescale 1000` **rounds this segment up**, so
the fixture lost its hazard — the fixture now asserts the length it declares;
and shortening only the *video* edit list left the audio's true end in charge,
because the demuxer advances by the longer track — so both are shortened.

**Found on the way, not a defect:** the installed window was v0.1.19 and its
log said the failing render ran there. A fix in `master` reaches an operator
only through a release.

**A second defect, found because the gates went red while checking the
first.** `edge_retry.rs`' `a_stopped_run_does_not_try_again` failed 8 runs in
15 with the suite in parallel, and passed alone. Timestamped, Stop itself was
fast — 5–10 ms from the flag to the return — and the 1.3–3.3 s went **before
the stand-in had started**: macOS checks a freshly written executable before
its first run, ~0.46 s alone and seconds under twelve parallel tests, and both
stop tests started their stopwatch before `speak`. They now time from the
moment Stop is pressed, which is the property their names state. 20 parallel
runs, 0 failures.

Chasing it found the real one. A Stop that lands **while `edge-tts` is
mid-request** went through D-045's ladder: write `q` to stdin, wait
`CANCEL_GRACE`, then kill. That `q` is FFmpeg's — `edge-tts` never reads stdin
— so every such Stop waited **two seconds for nothing**, and the in-flight test
allowed fifteen. `wait_until_cancellable_with` states the grace; speech passes
`Duration::ZERO`, FFmpeg keeps its two seconds. The in-flight test now demands
under one second from Stop, and with the grace put back it fails:
*"took 2.008703292s to stop"*.

### D-207 — Install is also Update, and the copy it makes is this application's own · Accepted

**Reported 2026-10-15**, with a screenshot of the Render screen: every scene of
a 344-scene project failed with D-205's sentence — *"Microsoft's voice service
turned this request away before it started. The speech tool is out of date …
Press Install to fetch the current one, or run `pipx upgrade edge-tts`."* The
author's `runs.csv` holds 21 such failed renders across two days.

**D-205's diagnosis was right and both of its remedies were dead ends on the
machine that reported it.** Measured there: the `edge-tts` spoonstill located
was Homebrew's **7.2.7**, and it answers `WSServerHandshakeError: 403`; PyPI's
**7.3.1**, installed into a scratch venv, spoke the same line on the first try.
But:

- **Install did nothing.** `Edge::install` began *"already there — return
  Ok"* whenever `--version` succeeded, and a stale tool still starts. The
  button reported success and changed nothing.
- **Homebrew could not help either.** `brew upgrade edge-tts` was a no-op —
  the formula was still 7.2.7 — and `/opt/homebrew/bin` is the first directory
  `locate` searches, so a newer copy elsewhere would be shadowed by it.
- **`pipx upgrade edge-tts` named a tool that machine did not have.**

**Install now makes or refreshes a virtual environment this application owns**,
at `config_dir()/edge-tts` beside `runs.csv`, with `python -m venv` and
`pip install --upgrade edge-tts` — current from PyPI whatever any formula says,
and the sanctioned answer to PEP 668's externally-managed Python. It runs even
when a working tool exists, because **installed is not current**. Only when no
Python can make the venv *and* nothing works does it fall back to the package
managers, as before; a working-but-unupdatable tool is reported as exactly that
rather than as a successful no-op.

**The private copy is preferred only while it can start**: `from_env` takes the
override, then the private copy if its interpreter link still resolves, then
`locate`. A Homebrew Python upgrade that removes the venv's interpreter makes
the package manager's copy win again instead of silencing every render — and
pressing Install rebuilds the venv. Checked with `exists()`, which follows the
link, so building a provider spawns nothing.

**Not D-012's refusal.** D-012 refuses downloading a *build nobody chose*; this
is pip fetching the package the operator's own button names, from the index the
README already sends them to — the same thing the `--user` pip candidate did.

**Surfaces.** `still voices --install` updates rather than printing *"already
installed"*. Settings shows **Update voice tool** when the service is ready.
The Render screen draws the same button under a failed render whose error
carries D-205's sentence — recognised by a phrase `ui_contract.rs` pins against
`STALE_TOOL` itself, mutation-tested both ways. `STALE_TOOL` now names
`still voices --install` instead of pipx.

**Measured on the reporting machine:** `still voices --install` took **7.1 s**
and left 7.3.1 at `~/Library/Application Support/spoonstill/edge-tts`; a copy of
the reported project's first six scenes, rendered with its own settings (4K,
`card` subtitles, `en-US-AndrewMultilingualNeural`), spoke all six lines and
produced **35.021 s against 35.000 s expected**. Homebrew's 7.2.7 is untouched
and still answers 403 — it is simply no longer the one used.

### D-208 — Four more subtitle looks, and the one that matched a real channel draws in Montserrat · Accepted

**Asked for 2026-10-16** by the author, pointing at a manhwa recap video
(`youtu.be/b7NvzLgNEEg`, channel "Manhwa For You"): *"add the effect with the
subtitle style"*, then *"add some more other subtitle style also"*.

**What that video's subtitle is, measured rather than eyeballed.** A 1080p
frame and a five-minute sample: white heavy geometric sans (Montserrat's `a`,
`t` and `y`, not Inter's), a ~3px edge of `#900010` crimson with a soft crimson
fall below and right, one line, baseline ~84px off the bottom, **25–28
characters a cue** and about 1.5 s each. No box. Hard cuts between pictures,
median shot **3.98 s** over 61 cuts.

**Four themes, none of which changes a caption that already exists.**

| theme | face | look |
|---|---|---|
| `recap` | Montserrat ExtraBold | white, thin crimson edge, crimson fall, one line, 28 chars |
| `bold` | Montserrat ExtraBold | white, thick black edge, hard drop shadow, one line |
| `glow` | Montserrat ExtraBold | white, thin cyan edge, cyan halo with no offset |
| `pill` | Montserrat ExtraBold | near-black on a white rounded tag, one line |

**Inter could not draw it, so a face was added rather than imitated.** D-106
holds: no system font, nothing loaded from a path. `Weight::Heavy` is a fourth
stack — **Montserrat ExtraBold, then Inter Bold, then Noto Sans Devanagari
Bold** — because Montserrat has no Greek: a Greek word in a `recap` caption
falls through to Inter rather than to a `.notdef` box, so `undrawable` (which
asks the Regular stack, Inter + Noto) stays true for every theme. One weight,
455 KB, OFL 1.1; the licence is in `assets/fonts/LICENSE-Montserrat.txt` and
in `THIRD-PARTY-NOTICES.md`, and D-124's test now walks three families.

**`max_lines: 1` is the look and is not a truncation.** `cues` lengthens a cue
that would flicker (D-116), so a one-line theme can be handed more than a line;
`render_cue` shrinks to `MIN_SHRINK` and then takes a second line rather than
lose words. Every existing theme keeps two.

**The six old themes are byte-identical**: they draw from the same three Inter
stacks as before, and D-157's pinned hashes still pass. A segment's key carries
the theme's *name* (`SubtitleSpec::key_fields`), so nothing already rendered
re-encodes.

**The other half of "the effect" is deliberately not built here, and why.**
The video's pictures *move* — people walk past in the background, faces turn —
which is an image-to-video model (Kling, Veo, Runway), not a camera move. No
filter over a still produces that, and pretending a stronger Ken Burns is the
same thing would be a false claim. What spoonstill can already match is the
rest of it: a hard cut on every narration boundary, a slow push on each
picture (D-030), and scenes of 3–5 s from the chapter cut (D-196). Taking a
**video clip** as a scene's picture — so a clip animated in Google Flow can be
dropped in where a still goes — is the way to the rest, and it touches D-030
through D-034 and the segment profile; it is the author's call, not slipped in
under a subtitle change.

**A defect the stress run found, older than this decision.** `render_cue`
shrinks the type when a cue wraps to more lines than the theme allows — and a
single word wider than the frame is *one* line, so it never shrank and ran off
both edges. A 66-letter word did it in `recap`; the same word with the shrink
removed does it in `punch`, so it was always reachable and the wider face only
reached it sooner. After balancing, the widest line is measured and the type
scaled until it fits. A line that already fit is untouched, so no caption that
rendered whole changes; D-157's pinned hashes still pass.
`a_word_wider_than_the_frame_is_shrunk_to_fit` fails without the fix.

### D-209 — A line's own patience yields to a service that is answering other lines · Accepted

**Found in the Windows machine's `runs.csv`, 2026-10-12.** A 687-scene render
was throttled at 05:23 after ~410 lines in an hour (D-199's count, again). It
waited correctly, trickling a line every few minutes, and at **06:26:50** gave
up on scene 489 after *"12 times over 61 minutes of waiting"* — which failed
the render with **181 scenes not started**. In the 22 seconds before that,
**seven other lines had been spoken** (06:26:28 … 06:26:50): the service had
come back, and one unlucky line's clock ran out at the moment it did. The
operator pressed Render again at 07:06 and it finished.

D-199 gave every line its own clock because a trickling service resets the
streak each time it lets a line through, and without a second clock a render
could wait for hours. That reason stands. What it did not distinguish is a
service that is **still refusing** from one that is **answering other lines**.
A refusal is about the connection, never about the words, so a line turned
away while others are being spoken is unlucky rather than doomed.

`Schedule` now remembers when a line was last spoken; `still_worth_waiting`
lets a line past its own patience while some line was spoken in the last five
minutes (`ANSWERING` — the gate's longest cool-down is two), up to
`LINE_CEILING` = three patiences, so nothing waits for ever. Stop and the
streak's own clock are unchanged. With the service still refusing, a line gives
up after an hour exactly as before.

`a_line_that_waited_its_patience_keeps_going_while_the_service_answers_others`
fails against the old rule with the reason in its message.

**What the same logs say and this does not change.** Every throttle in them
follows the same count: **386–410 lines**, then the service times out
connections for **~35 minutes to ~1¾ hours** (2026-10-10, -12, -22, -27 on
Windows; D-199's three before). It is Microsoft's limit, per machine, and no
pace avoids it (D-199). The only lever left is **fewer requests** — speaking
several scenes' lines in one request and cutting the audio at sentence
boundaries — which is D-193's open voice question and the author's call. Until
then a 680-scene project spends one throttle waiting, and the film is still
made.

### D-210 — A project folder renamed while the window has it open is named as moved · Accepted

**Found in the Mac mini's `runs.csv`, 2026-10-22.** `ch 1-50` was opened, a
chapter imported into it, and the folder later renamed to `ch 1-5` in Finder.
The next two photo drops were refused with *"…/ch 1-50 is not a folder"* — true,
and no help: it reads as a fault in what was dropped, and nothing on screen said
the window was looking at a name that no longer exists. The operator found the
way out by reopening it.

`project_root` — the one gate every write command in the window passes through
(D-127) — now checks the open folder still exists and, if not, says it was
*moved, renamed or deleted after this window opened it*, that nothing was
changed, and to open it from Home where it is now. Nothing re-creates the old
folder. The CLI is unaffected: it names its folder on every command, so there is
no remembered path to go stale.

### D-211 — Closing the window during a render is written down · Accepted

**Found in the Windows machine's `runs.csv`.** Two renders — `ball` on
2026-10-10 at 09:39 and on 2026-10-13 at 06:24 — end mid-run with no row
saying why: no `film complete`, no failure, no cancellation. D-115's close
handler requests cancellation, but the process exits before the render can
record it, so a closed window and a crash look identical in the log. The one
file meant to answer "what went wrong" (D-093) could not.

The close handler now writes one `warn` row — *"window closed during a
render"* — to the machine log and the project's own, before the process goes.
It is written only when a render is actually running. GUI automation is still
absent (D-131), so the handler firing is not clicked in a test; the row is a
single `record` call beside the `cancel.request()` that D-115's test already
covers.

### D-212 — A lost network partway through a render is waited out, not fatal · Accepted

**Found by this session's own stress run, then found again in the Windows
log.** The author's 431-scene fixture rendered cold on the Mac on 2026-10-27:
184 lines spoke in 3 m 41 s, then DNS for `speech.platform.bing.com` failed
for about a minute (`ClientConnectorDNSError … nodename nor servname
provided`), eight lines used their three attempts in seconds, and the render
failed with **237 scenes not started**. DNS answered normally when checked a
minute later. The Windows log has the same ending on 2026-10-16 at 05:36: render
`hp new`, lines already spoken, one `getaddrinfo failed`, render over.

D-195 decided a DNS failure is *not* a throttle so that **an offline machine is
told in seconds**, and that stays right for a machine that has spoken nothing.
It is the wrong reading once this process has spoken lines: the network worked
a moment ago, so the likeliest cause is a blip — a Wi-Fi hand-off, a router, a
VPN reconnecting — and failing a long render over it costs the operator a
re-run.

`worth_a_round(reason, spoken_any)` is the rule now: a refusal as before, **or**
`lost_network` (DNS failure, no route; never a proxy, which is configuration)
once the gate has seen a line spoken. It goes through the same gate and the
same patience as a throttle — every worker backs off together, the segment pool
keeps encoding, Stop is obeyed, and an hour without the network still ends it.
The render's warning names the network rather than Microsoft (*"This machine
lost its connection to Microsoft's voice service partway through"*), and the
log row says the same. Cold, nothing changed: an offline machine is still told
in seconds.

`a_lost_network_is_waited_out_only_once_lines_have_been_spoken` covers both
platforms' wording and the proxy exclusion, and fails against the old rule.

### D-213 — A throttle is shown as waiting, the voice list survives one, and a removal can be undone · Accepted

**Found in the author's `runs.csv` for 2026-11-01**, which holds 29 of the
file's 32 errors since 2026-10-15. F01 spoke 299 lines in six minutes and F02
another 107 straight after, and at about 400 lines Microsoft stopped accepting
connections from this machine (`Connect call failed`) — D-199's count, again.
Nothing in the render was wrong: each run waited, as D-199 says it should, and
F01 finished by itself once the service came back. What failed was everything
the operator could see.

- **F02 was started twelve times in under three hours and the window was
  closed on it every time**, after 9 s to 8 min. The throttle was one warning
  line in a list, and the counter beside it sat at `107 of 300`. A counter that
  stops with nothing beside it is a frozen window to the person looking at it.
  `FilmEvent::VoiceWaiting { seconds }` is the *state*: sent when a streak
  begins, every 15 s while it lasts and once with `None` when it ends, and the
  window draws it on the progress line itself — *"107 of 300 — waiting for
  Microsoft's voice service (4 min so far). It carries on by itself; stopping
  loses nothing."* The sentence-once-per-streak warning (D-199) is unchanged;
  the terminal, which has already printed it, ignores the state.
- **The Voice screen failed fourteen times in four hours**, because
  `--list-voices` crosses the same network as speech, so choosing a voice —
  which needs no network — was unavailable for exactly as long as the render
  was. `spoonstill_app::catalogue` writes each catalogue that arrives to
  `voices-<provider>.tsv` beside `settings.yaml` and answers from it when the
  provider cannot, **saying so** on both surfaces. It never invents a voice: a
  machine that has never fetched a list still gets the error. Settings'
  fallback-voice list had the sibling defect — every failure, a throttle
  included, read *"Install the voice service first"* over an installed one —
  and now says what actually happened.
- **Scene 601 was removed twice in two seconds** (a double-click arms and then
  confirms D-100's two-step Remove), the second removal taking what had been
  602, and **Undo was pressed six times** to be told *"There is nothing to
  undo."* — Undo covered pictures only (D-194). `arrange::restore` puts a
  removed scene back: its files return as a new last scene and `move_to` takes
  it to its old position through the journalled renumber, so an interruption
  leaves it whole at the end, never split. Not through `renumber` directly: a
  bin file called `601.jpg` already *has* the name position 601 wants, so
  `already_named` would leave it in `removed/`. A removal is
  `picture::Change::SceneRemoved` on the same undo stack, refused if a removed
  file's content has changed. And the page's `arrange()` holds `pictureBusy`
  now, so a second click cannot start a second renumber of the same folder
  while the first is running.

Not changed, deliberately: how many lines a machine may speak, and how long a
render waits. Both are D-195/D-199's and were right here; the voice service
answered normally the next morning (checked 2026-11-02).

### D-214 — A caption changes where its narration pauses, and the film's words can be saved beside it · Accepted

**Asked for by the author on 2026-11-29**: the subtitles his other renderer
gained two days earlier — *"scene texts drawn as one timed line, plus an .srt
next to the video"* — here as well, tested on one of his own chapters: 280
stills, 280 narrations already recorded, 280 texts.

This closes what D-106 left open, and withdraws the reason it gave. D-106 timed
a cue by its share of the characters because *"the only source of true word
timing is the provider's own word-boundary events … which a supplied recording
does not have at all."* A recording does not need anybody's events. A voice
stops at a full stop and breathes at a comma, and both are in the samples.
D-072's other half — the sidecar file it called *"nearly free"* and deferred —
is the second thing here. Its word-level karaoke stays open.

**What changed, in the order a scene meets it.**

1. **The cut is a sentence at a time** (`captions::cut`). It used to pack words
   up to the theme's budget and break where the next one did not fit, which is
   a rule about the screen. Now each sentence is its own cue; one longer than
   the budget becomes the *fewest* pieces that fit, cut at its commas where it
   has them and evenly where it does not; and a piece too short to read joins
   the rest of its own sentence before it joins anybody else's. D-116's floor
   and D-095's ceiling are unchanged and still swept.
2. **The narration is listened to** (`spoonstill_media::audio::levels`,
   `spoonstill_core::speech`). One loudness figure per hundredth of a second,
   read straight out of the normalized artifact — no decoder, no process; 0.28 s
   for all 280. A pause is 80 ms or more that is 22 dB under the speech. Only
   for a caption of more than one cue, and never for a silent scene.
3. **The punctuation is lined up against the pauses, in order**
   (`pauses_of_marks`), and a change that falls on a mark takes that mark's
   pause, starting 50 ms before the voice does. A change in the middle of a
   phrase is placed by its share of the characters *between the two nearest
   marks that were heard*.
4. **The picture's window is stated in frames** (`scene::first_frame_at`). It
   was the cue's own time, which asks FFmpeg whether `111 x (1/30)` is at least
   `3.700` — it is `3.6999999999999997`. A cue timed on a pause starts on a
   hundredth of a second, and at 30 fps one in ten of those is a frame's own
   time.
5. **`--srt`** (and `subtitles.srt:`, and a box on the window's Subtitles
   screen) saves the same cues as `film.srt` beside `film.mp4`, offset by the
   *frames* of the scenes before them.

**Measured.** Three ways, because each can only see part of it.

*Against the voice service's own time for every word*, on 70 takes, at
`recap`'s budget — the error nine changes in ten are inside:

| | v0.1.28 | now |
|---|---|---|
| a change after a full stop or comma | 0.47 s (64 changes) | **0.11 s** (87) |
| …of which more than 0.3 s *before* the word | 22 | 2 |
| a change in the middle of a phrase | 0.43 s (101) | 0.25 s (98) |

*Against its sentence boundaries*, on 213 takes: of the changes that begin a
sentence, **158 of 159 within 0.15 s**, where v0.1.28 had 34 of the 61 it made
at all. The one that is not follows a comma the voice ran straight through,
beside a long pause that the line-up gives to the comma.

*Against the film*, every frame of it — 41 128 frames and 965 lines of a film
cut to the author's recordings, then 43 076 and 985 of one spoken by the live
service. Every line's words first appear on exactly the frame its time in the
`.srt` names; on no frame inside a line do they change; and no frame inside
one is without them. That sentence took two fixes to become true, and the
check is how both were found: one cue at exactly 3.700 s was a frame late,
which is item 4; and one line was named a frame before its picture, because
the file rounded *scene offset plus cue time* to a millisecond where the
picture rounds the cue's own time — so the file now rounds the cue first.

**Three things were tried on the way, and measured out.** Matching each
change to the nearest pause by distance alone — the other renderer's rule,
ported first — left 12 of those 159 more than 0.15 s out, the worst 1.44 s.
Letting a mid-phrase change take any free pause in the same reach put two of
seven at `punch`'s budget more than 0.3 s early; it may take one within 0.12 s
now. And counting a numeral as it is written — *"128"* is three characters and
six words aloud — put both changes of one scene on the pause after their own,
so a digit counts as five.

**The file is asked for, not assumed**, though the other renderer writes one
whenever there is text. It lands in the operator's own folder under the film's
name and **replaces** what is there — and a `.srt` somebody corrected by hand
must not be replaced by a render that was never asked for one. It is also
independent of burning in: `--no-subtitles --srt` is a clean picture and a
file, and adding the file to a finished film re-encodes nothing, because cues
reach a segment's key only when they reach its pixels (D-043). A film with no
words writes no file and says so. A file that cannot be written fails the run
*and says the film is finished* — both halves, or an operator renders an hour
again for four kilobytes.

**What an existing project sees.** A scene whose caption is one cue keeps its
segment: that path is unchanged to the bit, and a test holds it there. A scene
with more re-renders once, because its cues really are different; its narration
is reused.

**Not done.** No new look — the other renderer's yellow line is `punch` with a
thinner edge on one line, and ten themes were already nine more than it has. No words
wrapped inside the file: a player wraps, and a break we chose would be wrong
at somebody's width. And a mid-phrase change is still an estimate, 0.25 s at
the ninetieth percentile; closing that needs the word timings D-072 is waiting
for.

**Found on the way, and not this decision's:** `findings.md` F-24 — a joined
film holds two audio packets a scene more than its timeline has room for.

### D-215 — A line the voice service did not finish is asked for again, and never kept · Accepted

**Reported by the author on 2026-11-29**: *"sometimes it makes gibberish sound,
hard to understand English, like the TTS engine crashed."* Nothing in his own
cache is such a take — all 229 of the lines the service spoke for that chapter
were transcribed by a speech recogniser and every one says its line, give or
take a name no recogniser can spell — so the
service was put under the same load and watched. Three defects, each
reproduced, and D-216 is the fourth.

**1. A line cut off half-way was kept as a whole one.** `edge-tts` 7.3.1, run
against a stand-in service that closes the connection half-way through,
**writes half the audio and exits 0** — 11 520 bytes of 23 760, nothing on
stderr. Its loop over the websocket simply ends when the socket does, and the
only thing it checks afterwards is that *some* audio arrived. Here that half
then became the line for ever: the speech cache never asks twice (D-084), so
every later render spoke half a sentence. `edge-tts` 7.4.0, released the same
day, raises `IncompleteAudio` for exactly this.

So a take is held to **the service's own account of the line**. `edge-tts
--write-subtitles` gives each sentence's start and end as the service sent
them, and a whole take is as long as the last of those says. Measured on 213
takes and seven chosen to be awkward: the audio ends between 0.051 s before
that and 0.96 s after — a short line is padded with silence — so only a
shortfall is evidence, and one beyond 0.15 s is a cut. The length is read off
the byte count, which is exact for the constant 48 kbit/s the service sends
and is trusted for nothing else: a take that starts any other way is not
judged. Neither is one with no account. The account is the operator's words,
so it never outlives the call (D-016).

**2. A dropped connection ended the render.** *Measured 2026-11-29*, 280 lines
asked for once each, one at a time: **67 answered with no audio — 24% — in
runs of up to eight**, 27 seconds from the first request to the last answer.
A line had three attempts in two seconds, so any run of three lost it, and that
sample holds five. A 280-line render that evening stopped with eighteen lines
spoken and 258 scenes never started — the *"answered with silence … render
again"* in the author's own log, twice, five days earlier.

A line answered with nothing now rests and is asked again — 5, 10, 20 and 40
seconds, fifteen requests in all — while every other line carries on.
Deliberately **not** D-199's wait: that one closes the gate for the whole
machine, which is right when the service is turning the machine away and
wrong when it is speaking the lines either side of this one.

**3. The release that fixed (1) would have made (2) worse.** `edge-tts` 7.4
reports a dropped connection as `ConnectionClosedBeforeAudio` and a cut one as
`IncompleteAudio`. Neither name was in `classify`'s lists, and its default is
*permanent* — one request, no retry, a Python class name for a message. Install
is also Update (D-207), so the next operator to press it would have had a
render fail on its first dropped connection. Both are in the family (2) waits
for, and the tests hold the two lines 7.4.1 really prints.

**Measured after.** The same 280 lines, the same evening, the released build
having stopped at eighteen: **a finished film**, 370 requests for 261 lines,
109 of them answered with nothing, fourteen lines needing more than three and
one needing ten. Every take transcribed again, and then the film's own audio
cut at its scene boundaries and transcribed: 280 scenes, each saying its own
line. The number of requests a line took is in the log now (`attempts`),
because afterwards nothing else says the service was having a bad evening.

**What (1) cannot see**, stated rather than left to be found: a cut that falls
in the breath between two sentences, before the next sentence's boundary has
arrived, leaves audio exactly as long as its account. 7.4 closes that by
refusing any stream that did not finish. A check on the words — that the
account covers the whole line — would catch it too and was not added: an
English voice given a line that is half Hindi accounts for the English half
only, measured, and that line would then never pass.

### D-216 — A line is read by the voice for the script most of it is written in · Accepted

**Found 2026-11-29, looking for D-215's gibberish**, and of the four it is the
one that sounds like the report. With no voice chosen, D-158 picks one from the
script a line is written in — and it counted only the scripts that are not
Latin, so the largest of them won *however small it was*.

Measured against v0.1.28, three scenes with no voice chosen:

| The line | Read by |
|---|---|
| *"Kai walks into the hall and bows to the old master…"* | `en-US-AvaNeural` |
| *"Kai walks into the 武道館 and bows to the old master…"* | `zh-CN-YunxiNeural` |
| *"…about −40 °C, and the Ω symbol glowed on the panel."* | `el-GR-NestorasNeural` |

One Greek letter made the sentence Greek. A speech recogniser heard the third
as *"…about Sarada Sea, a diosymbol glowed on the panel"*, and the film
changed voice for one scene and back.

**Latin has a vote now, and still is not an answer.** The script most of the
line's letters are in wins; a line that is mostly Latin gets no language from
`language::of`, exactly as a line that is all Latin does, and falls through to
the voice it was always going to have. An even split goes to the other script,
whose voice at least attempts both halves. After: all three in
`en-US-AvaNeural`, and the third heard as *"…about minus 40 degrees Celsius,
and the omega symbol glowed on the panel."*

**The cost, said plainly.** A voice handed a word it cannot read leaves it
out: the second line is now *"Kai walks into the … and bows"*. That is one word
lost where a sentence was mangled, and the operator who wants the name spoken
writes it the way it sounds — which is what the author's own scripts already
do (*"Mah Shahn"*, *"Gahng"*).

**This moves a cache key, on purpose.** D-158 warned that an answer which
changed would re-speak a film. It re-speaks exactly the lines that were being
read in the wrong voice, and no others: a line with no stray character, and
every line of a project that names a voice, keys as it did.
### D-217 — Narration that arrives after its pictures goes onto the scenes already there · Accepted

**Reported 2026-11-29**, with a screenshot of a 280-scene project in which every
scene read SILENT: *"i can import all the images but i can not imports all the
naration files or if i have alreaady narated or made audio i can not import
them"*. The folder holds `image 1-5/1.jpg … 280.jpg`, `Audio 1-5/001.mp3 …
280.mp3` and `ch 1-5/001.txt … 280.txt`.

**Reproduced on a copy of that folder before anything was changed.** With the
280 pictures in the project as `001.jpg … 280.jpg`, `still add` of the 280
recordings, of the 280 scripts, as a folder or as files, copied **nothing** and
said *"nothing usable in those 280 arguments"*. `add_media` paired a recording
only with a photograph **in the same drop** (D-080); whatever found none was
counted as "no photo left to pair with" and not copied. The window's own log
shows what the operator did instead: `Import chapter…` on `001.txt`, which made
a scene 281, and then `New project` on the same folder, refused twice. The
button that would have taken the files was labelled **Add photos…**.

**What is left over after a drop's own photographs are served is now offered to
the scenes already in the project, by the rule a drop has always used: by name
first, then by position.**

- **By name.** The same stem, folded for case (D-111), or the same **number**:
  `17.mp3` and `017.mp3` both mean scene `017`. The zeros are ingest's and the
  count is the operator's — the reporting folder counts its pictures `1.jpg`
  and its recordings `001.mp3`. Digits only: `+17` parses as seventeen in Rust
  and is not a count anyone wrote.
- **By position.** A file whose name is no scene's — `Voice 014.m4a`, D-080's
  ordinary case — goes onto the next scene that has none, in the folder scan's
  own order (`import::rows::natural_key`, now shared, so "the nth scene" cannot
  be a second sort). A `.md` is still never guessed (D-152).
- **Nothing is replaced** (D-080's rule 2). A file that names a scene whose
  place is taken is skipped with a reason naming the scene and the file that
  holds it, and is **not** passed on to the position pass: a second take of
  scene 1 placed on the first silent scene is the wrong voice on a scene nobody
  named.
- **A script's role is decided when it lands** (D-106, F-01): a caption if its
  scene has a recording by then — including one from the same drop, which is
  why recordings are placed first — and a line to speak if not.
- A line waiting for its picture (D-193) is a scene and can be given its
  recording. A number this drop's own photograph is about to take is not
  offered, or two copies would claim one name and the drop would stop.
- **Not in a manifest project.** A file beside `scenes.csv` belongs to no row
  of it (D-050); leftovers there are counted as before.

**Not changed:** pairing inside a drop, and what happens to files no scene is
left for — counted, reported, not copied.

**The limit of it, stated.** After the pictures are in, their own names are
gone, so a recording is matched to the scene's number. If scenes were removed
or reordered in between, the numbers no longer mean what the files meant, and
neither rule can know.

**Surfaces.** `still add` prints one row per file placed — the scene, what it
is to it, and whether its place was a guess. The window's button reads **Add
photos, audio, text…**, the Scenes header says narration can be added at any
time, and the status line shows the first two refusals and a count instead of
all of them. `add_media` now writes its summary to the activity log; the row
this report was read back from said "window command finished" and nothing else.

**Measured on the copy of the reporting folder:** 280 recordings added in
**0.30 s**, then 280 scripts as captions; **0 of 560** files differ from the
source of the same number; `still validate` went from *"0 narrated, 0 supplied,
280 silent"* to *"0 narrated, 280 supplied, 0 silent"*; adding two of them again
copied nothing and named both scenes. The first six scenes, scripts first and
recordings second, rendered to **25.855 s against 25.833 s expected**.

**Tests.** Eleven in `ingest`, one through the window's own command
(`narration_added_after_the_pictures_reaches_their_scenes`). Nine mutations were
run and each failed the test that guards it — the fix switched off fails eight.

### D-218 — The window updates itself, and trusts one key · Accepted

**Asked for 2026-11-29** by the author: *"everytime we have to remove the old
version and install the new version … as long as the software or pc is
connected to the internet it will give a update popup now later and we can also
do from setting also update now or scan for update … make it secure"*.

Thirty releases had reached an operator the same way: they heard there was one,
downloaded it, dragged it over the old one and, on a Mac, talked Gatekeeper
round again (D-099). `plan.md` put the cure in M5 beside code signing —
*"Auto-update via the Tauri updater with signing keys configured and insecure
transport rejected in release builds"* — and it does not need to wait there:
the updater's signature is this project's own key and costs nothing, where an
operating system's certificate costs money and lead time. **This discharges
that one line of M5 and no other.** The builds are still not code-signed, not
notarized, and still use the operator's FFmpeg (D-062, D-087).

#### What it does

- **When it opens, and every six hours while it is open**, the window asks
  whether a newer version has been published. A check that could not be made is
  retried after fifteen minutes, so a laptop opened before its Wi-Fi has joined
  finds a release that afternoon. The time is kept against the wall clock on a
  five-minute tick, not with one long timer: a machine that sleeps runs no
  timers, and six hours has to mean six hours.
- **When there is one, a dialog says so: Later, or Update now.** *Update now*
  downloads it, verifies it, puts it where the old one was and starts it. On
  the author's Mac that was **63 ms** from verified to in place and the new
  version had finished its own first check **2.9 s** after that.
- ***Later* is a day, for that version**, or until the app is next opened. A
  newer release than the one put off is raised at once.
- **Settings › Updates** has the version that is running, *Check for updates*,
  *Update now* when there is one, and the downloads page. Home's Settings
  button says *update available* in words while one is waiting (D-091).
- **Never over a render.** The dialog waits for a render to end, and
  `update_install` refuses while one is running — in Rust, beside the render
  slot, because installing ends the process and a button the page is trusted
  to have disabled is not a guard.

#### What is trusted

**The signature, and only the signature.** Each update is signed with an
Ed25519 key (minisign). The public half is in `tauri.conf.json` and compiled
into the binary; the private half is two repository secrets that one step of
one job is handed. A file that does not verify is never unpacked.

- **The signature names its version** (`requireSignedVersion`). The list of
  releases is fetched over TLS and is not itself signed, so without this a
  tampered list could announce a new number over the genuine, signed installer
  of an **old** release. Turned on from the first release that has an updater,
  so there is no older signature in the field it would have to forgive.
- **`https`, enforced.** The plugin refuses any other endpoint in a release
  build. Nothing depends on GitHub being honest, only on it being reachable.
- **Never downwards.** Only a version greater than the running one is offered.
- **The page chooses nothing.** `update_check`, `update_later` and
  `update_install` take no argument: no address, no version, no file. The
  plugin's own commands, which do take them, are never granted — the
  capability file holds no `updater:` permission. A page that has gone wrong
  can at most install the release this build's own key vouches for.
- **The notes are a stranger's text.** They are not covered by the signature,
  so Rust bounds them at 600 characters and strips control characters, and the
  page sets them with `textContent`. The rehearsal's notes held an
  `<img onerror=…>` on purpose; it was drawn as those characters.

#### The plugin, and why that version

`tauri-plugin-updater` **2.14.1**, pinned `~2.14`. Not the newest for its own
sake — three things between 2.12.0 and it are the reason this is safe to ship:

| | |
|---|---|
| 2.13.2 | On macOS **a failed install no longer deletes the installed app**: the bundles are swapped in one `renamex_np`, or the old one is restored. |
| 2.13.3 | `minisign-verify` 0.3, which rejects a signature with a non-canonical `S`. |
| 2.14.0 | The signature can name its version, and `install` verifies the bytes it is handed. |

It needs Tauri 2.12, so **Tauri moved from 2.11.5 to 2.12.7** and the bundler
from 2.11.4 to **2.12.6** (the release that shipped with it, and the first
whose signatures carry a version). 53 crates arrived, `rustls` and `ring`
among them: `cargo audit` found **nothing new in 581**, and five ignored
advisories *left* with Tauri 2.11's `unic-*` (D-129's list is 18).

#### Where it will not

**A copy the bundler never made is not offered an update at all**, and this is
a guard against destroying something rather than a nicety. The updater installs
over "the bundle the executable is in"; for a bare binary that is the folder it
sits in, so an update accepted from `target/release/spoonstill-desktop` would
swap the whole of `target/release` for an application. A debug build, a binary
outside a `.app`, and a Windows binary no installer placed all say why and
point at the downloads page. So does a copy run from a disk image or from
Gatekeeper's read-only translocation, before the download rather than after it.

#### What a release publishes now

Five downloads and one list (D-133), **and two files the app reads**:
`updater-macOS.app.tar.gz` — the universal `.app`, named for what reads it so
it is not a second thing to click beside the `.dmg` — and `updater.json`, which
every installed copy asks for at `releases/latest/download/`. On Windows the
update is the installer itself: one file, two uses. The two `.sig` files are
folded into `updater.json` and deleted, as the checksums are folded into
`SHA256SUMS.txt`.

**Verified before it is public.** The publish job checks each signature with
`minisign` — the reference implementation, a second one on purpose, since the
app verifies with a Rust crate — against the key in the tree **and the version
in the tag**, before the release is undrafted. Run under bash on a made-up
release: it passes a good one and exits 1 for a file signed for another
version, a file with one byte changed, and a file signed with another key.
`updater.json` is written by `scripts/updater-manifest.py`, which a test runs
on every push, because a workflow is executed by nobody until a tag is cut.

**What the dialog says about a release is the tag's own message.**

#### The first one is by hand

0.1.29 and everything before it has no updater, so **0.1.30 is installed the
old way, once**. After that it is the dialog.

#### The key

The private half is at `~/.tauri/spoonstill-updater.key` on the author's Mac,
encrypted; its password is in the login Keychain as *spoonstill updater signing
key*; and both are repository secrets (`TAURI_SIGNING_PRIVATE_KEY`,
`TAURI_SIGNING_PRIVATE_KEY_PASSWORD`). **If the key is lost, no installed copy
can ever be updated again** — a release signed with a new key is, to them, a
file somebody else signed — and every operator reinstalls by hand once. It is
worth a second copy somewhere that is not this laptop.

#### It ships no test hook

A `--update` flag was written first — install without asking, then quit — so
that the update could be executed where nothing can press a button. It was
taken out before it shipped: it put an install-without-consent path into every
copy for the benefit of a test, and it tested that path rather than the one an
operator's click takes.

`scripts/update-e2e.py` does it without one. It builds the tree twice — signed
as itself, and as version 0.0.1 — and the old build's page is this tree's page
**plus one line, appended to a copy**, that presses *Update now* when the
dialog appears. The Rust is unchanged. It installs the old one as an operator
has it, serves the new one from the same machine with a key made for the run,
and has it update three times: a download with one byte changed and a new
version number over a build signed for another **must be refused**, and then
the real one must install, start again by itself and find nothing newer. The
refusals come first because a signature check that has only been seen to say
yes has not been seen to work. CI runs it on macOS and on Windows on every
push; it needs neither the release key nor a release.

**It found a defect on its first run, by accident.** The stand-in's window
appeared on the author's screen while they were working, and the update
installed itself **2.7 s** after the dialog opened without any test having
pressed anything: the dialog arrived with *Update now* focused, in front of
somebody typing. Nobody asks for this dialog, so nothing in it is armed now —
the focus goes to the box, Tab reaches the buttons, Escape is *Later*.

#### Measured

On the author's Mac (macOS 27.2, Apple Silicon), `update-e2e.py`, start to
finish in **108 s** including both builds:

- *tampered* — refused with *"The signature verification failed"*, still 0.0.1.
- *rollback* — refused with *"signed for version 0.1.30 but the update
  endpoint announced version 9.9.9"*, still 0.0.1.
- *genuine* — 6,796,611 bytes verified, in place 63 ms later, relaunched by
  itself, and the relaunched 0.1.30 wrote *"0.1.30 is the newest version"*.

And again with the old copy put in **`/Applications`** and opened through
LaunchServices, as a double-click opens it — the place macOS guards, and an
unsigned app replacing itself there was the thing most likely not to be
allowed. All three cases the same, **109 s**, no request for a password, and
nothing left beside the app.

34 mutations, one per property a test claims — the key reaching a second step,
`requireSignedVersion` off, the dialog arming its button, a build directory
being offered an update — **34 caught**.

#### What the first three pushes found

CI ran the update on a macOS runner and a Windows runner for the first time on
2026-11-30. macOS passed all three cases each time. Windows took three pushes,
and neither thing it found was in the updater.

- **Two tests matched across a line break.** `release_assets.rs` looked for
  `"\nname = \"tauri\"\n"` in `Cargo.lock` and `"\n  update:\n"` in `ci.yml`. A
  Windows checkout writes every text file but the shell scripts with CRLF
  (D-189 pinned only those), so neither string exists there. Reproduced before
  it was changed: a `core.autocrlf=true` clone on the Mac that wrote them
  fails exactly those two. The file now reads everything with the
  repository's line endings; the 406 tests of the three crates involved pass
  on the same clone, and the job passes on the runner.
- **The test's old build had no page.** Both builds, the signature and the
  silent install all worked on the runner, and then the installed 0.0.1 logged
  nothing for three minutes. The first run's output could not say why. The
  second kept a screenshot: the app was open, on a real desktop, showing
  *"Index of D:\a\_temp\update-e2e\page\"*. The script gave the old build its
  page through `build.frontendDist` as an absolute path, and on Windows that
  begins `D:` — which the parser of that setting reads as a URL whose scheme
  is `d`. Nothing was embedded, so no line of the page ever ran. The copy is
  now named by a path relative to the Tauri folder.
- **Third push: all eight jobs pass**, the Windows update among them — a
  download with one byte changed refused, a rollback refused, the genuine
  update installed by the NSIS installer and the new version started by
  itself and found nothing newer.

The lesson is PROCESS.md's, again: the plausible reading of *"it never asked
for an update"* was a WebView2 or a desktop-session problem on the runner, and
either would have been "fixed" by a change to the app. The screenshot cost one
push and pointed at four lines of the test.

#### What this is not, and what is not known

- **Windows has been run on a runner and on no other machine.** There is no
  Windows machine here; see *What the first three pushes found*, above. It
  passed there on the third, and what an operator's own Windows 10 or 11 does
  with it is still not known.
- **The command line is not updated by this.** `still` is a different file,
  put somewhere else by `install.sh`, and re-running that is still how it
  moves. The window links the same code and does not use the `still` on PATH.
- **There is no switch to stop it asking.** A check is one `GET` of
  `updater.json` from github.com, with `tauri-plugin-updater/2.14.1` as its
  user agent and nothing about the operator or their projects in it.
- **Not D-012's refusal.** D-012 refuses a *renderer* that fetches a build
  nobody chose, because its output could not then be reproduced. This is the
  shell replacing itself with the release its operator pressed a button for,
  signed by the key they already trust; no render fetches anything.
- **D-010 holds, with one stated exception.** Every other command in `main.rs`
  is a translation of `spoonstill-app`. These are not, because what they act
  on is the shell's own bundle and there is no question here the command line
  could answer differently.

### D-219 — A scene with a recording shows what the recording says, and it can be written · Accepted

**Reported 2026-11-30**, the morning after D-217: *"when i insert the audio i do
not have any option to import txt because of that the subtitle can not be
gerateed"*.

**Read back from the activity log before anything was changed** — which D-217
had made possible that same morning, by having `add_media` write down what it
did. The operator, in a build with D-217 in it, added the 280 text files
(*"280 scripts to speak added to the scenes they are named for"*) and fourteen
seconds later the 280 recordings (*"280 recordings added to the scenes they are
named for"*). Both imports did exactly what they say. The folder held `001.mp3`
and `001.txt` side by side, 280 times, which is a recorded scene with its
caption (D-106).

**And the window then showed none of the words.** For a scene with a recording
the grid drew the recording's **file name** in the cell where a scene's words
go, and left the cell closed: no click, no keyboard, a tooltip saying the scene
has a recording. So the text the operator had just imported vanished from the
screen at the moment their audio arrived, and what they concluded is what the
screen told them — that a recorded scene has nowhere for words, and therefore
no subtitles. The files were right and the report was right.

`set_narration` already did the correct thing for such a scene, and a test has
held it to that since D-106: writing words beside a recording leaves the scene
recorded and makes the words its caption. The page simply never asked.

**A recorded scene's cell now holds what the recording says.**

- The words are drawn there. The recording is named beside the picture it
  belongs with — `001.jpg + 001.mp3` — so both files are still on the row.
- The cell opens, like any other row's, on the caption that is there, and
  saves through the same command. An empty one reads *"Write what this
  recording says, for its subtitle…"*.
- The line under the grid says what was saved from the row Rust hands back,
  not from what was typed: beside a recording a line is **shown**, not spoken,
  and *"Scene 003 will be spoken"* would have been a second wrong sentence.
- The Subtitles screen, when some scenes have no words, says where words come
  from.

**The editor opens on the existing caption, and that is the half that would
have destroyed something.** Opening it empty over a scene that has words and
pressing Enter is a save of nothing, which deletes `NNN.txt`. The test asserts
the three properties separately — drawn, opens, opens on what is there —
because each alone leaves the defect in place or adds a worse one.

**Measured on the reporting folder's own files**, in the reported order —
six pictures, then their six recordings, then their six text files, each added
on its own: `6 photos, 6 silent`, `6 recordings added to the scenes they are
named for`, `6 captions added to the scenes they are named for`. Rendered with
`--subtitles recap --srt`: **25.855 s against 25.833 s expected**, a `.srt` of
**20 cues** whose words are **identical** to the six text files end to end, and
*"Base City D Six."* in the frame at 1.5 s.

**What the same log shows and this does not change.** Between the two imports
the operator also added the 280 pictures a second time, and the project now has
560 scenes, the last 280 of them silent and byte for byte the first 280.
Nothing was wrong with that drop — a second drop appends (D-080) — but it is
the second time in two days that "import everything for this chapter" has
meant three folders in a row, and a drop of pictures that are all already in
the project is at least worth saying so. Not built here: whether the same
photograph twice is a mistake or a title card is the author's call.

### D-220 — Recap Forge's look: the Recap camera, karaoke subtitles, and voices on this computer · Accepted

> **Amended by D-250:** a word-timed caption reaches FFmpeg as one small video,
> not as a file of frames and an expression with a term for each of them.

**Asked 2026-12-06**: take the subtitles, the zoom and *"all other things"* from
Recap Forge, the author's own Python tool, install the voice it uses, and do it
without slop. Recap Forge's source was read, and where a number exists there it
is used here unchanged; where its output exists it was compared against.

- **The Recap camera** (`camera: recap`, `--camera recap`, the Output screen's
  Camera box). The same seeded moves as the plain camera, on an eased clock, and
  the cut lands with a zoom punch: 10, 12 or 14% too close, settling over 0.2 s.
  `Camera::Classic` is untouched to the byte — the pinned chain and the pinned
  segment key both still pass — so no existing project re-encodes.
- **Karaoke subtitles** (`subtitles: karaoke`). Three white capitals at a time
  with a black edge; the word being said turns yellow and grows 16%, and each
  cue pops in. Cut exactly as Recap Forge cuts: **280 of 280** captions of the
  Samir chapter split identically. Every picture of a scene goes into one raw
  stream that `setpts` moves onto its frames, so a scene costs one extra input
  and one `overlay` however many words it has.
- **When each word is said** is heard, not guessed: faster-whisper `base.en`
  aligns the narration, and the script's own spelling is kept by matching its
  words to what was heard. Read back off a rendered segment, the lit word of
  Samir's scene 006 changes on frames 9, 26, 138, 148, 155 and 167, the frames
  its words start on. Without the kit, words are placed by the pauses — a
  median error of about 102 ms against about 40 ms heard — and the render says
  so once. Cached per narration in `.spoonstill/cache/words/`.
- **Voices on this computer**: Kokoro-82M through `kokoro-onnx`, with Recap
  Forge's fifteen voice blends (Atlas, Kai, Nova and the Hindi six) and its
  per-sentence mood. Atlas here and Atlas there are **the same sound**: 161,883
  samples, largest difference 3·10⁻⁵. Installed by one button (or
  `still voices --provider kokoro --install`) into a venv in the config folder;
  the models are checked by SHA-256. An install whose pip packages were already
  cached took **8.3 s**; a cold one downloads about 354 MB plus Whisper's model
  and was not timed.
- **The window**: the Voice screen chooses Online or On this computer, the
  Output screen the camera, the screens are numbered 1–5 with a *Next* on each,
  and the subtitle preview shows karaoke with a word lit. A click-through of the
  real page against a recorded bridge passed 27 of 27, and failed when the
  provider was taken out of the render request and when the reset forgot it.

**Measured on a copy of Samir** (8 scenes, 1080p, Recap camera, karaoke): its
own recordings rendered in **12.5 s** cold and **0.69 s** again; spoken by Atlas,
**19.6 s**.

**Found by using the real window**, and fixed: a karaoke scene logged
`subtitles drawn cues=0` (it counted only plain caption bands; it now counts
cues and the word pictures apart), and the small-stills warning offered
`--short-edge 756` to a window, which has no flags — its Size box now offers
that size, and the warning names both places.

#### What this is not, and what is not known

- **A fallback voice stays a Microsoft voice.** "Use for every project" is off
  for a local voice: most projects name Microsoft's service, which has no Atlas.
- **The kit is tried on this Mac only**; Windows and Linux are untested.
- **The real-window walk-through was interrupted** at the Scenes screen; the
  rest of the flow is covered by the click-through above, not by hand.

### D-221 — A cut under the Recap camera punches, and sometimes whips or dissolves · Accepted

> **Superseded 2026-12-25 by D-249:** a cut is a clean cut, and at most one in
> ten scenes has an accent. What is below is why the effects were tried, and why
> the size and the length of a punch distracted.

**Asked 2026-12-07**, with Recap Forge's own preview of the Samir chapter
(`Test_preview.mp4`): *"you did not add the sense effect which it does"* and
*"so that it gives verify also and does not look boring"* — scene effects, and
variety. Its sound tracks for effects and ambience are silent (−91 dB), so the
variety is all in the picture.

**The first version ported all eleven of Recap Forge's effects** — punch,
punch-blur, zoom-through, whip, push, blurred dissolve, iris, wipe, light leak,
glitch, dip to black — with its table and its rules. The author watched the
ten-scene film and answered: *"the transition effect is kind of distracting"*,
then *"look glitched and AI slop"*. Read frame by frame beside the reference,
they were right, and the reasons were specific:

- FFmpeg's `zoomin` magnified the old shot into a blank, blocky frame before
  the new one arrived; the reference's zoom-through is a short radial streak
  FFmpeg has no filter for.
- The push held two scenes side by side for 0.4 s at an even speed — Recap
  Forge eases it, and `xfade` cannot.
- The light leak flooded the frame orange; the glitch was a stretch of noise
  where the reference's is two frames of split colour.

One suspicion was measured and ruled out: the frame each cut starts from is
the previous scene's last frame, exactly. Brightness across a cut is flat
(67.2 → 67.8), and the framing is the same; what changes is the new caption.

**What is kept is what reads as editing.** Most cuts land with the camera's
zoom punch — the look the author first asked for, 112% easing to 100% over
about six frames. Some whip — Recap Forge's, a 0.28 s slide under a blur that
peaks mid-move, more often when the line moves. Some dissolve, in 0.25 s. A dip
to black only when the line says time has passed, and the film opens out of
black. A whip or a dissolve never follows itself; after three punches a fourth
is less likely.

**Each cut is drawn at the start of the incoming scene from the outgoing
scene's last frame, held** — Recap Forge's construction — drawn again from the
previous still and its move, so scenes still render in parallel and the film
is still joined by copying. `xfade` hands back 4:4:4, which the encoder's High
profile refuses, so every cut converts back to 4:2:0.

**Measured.** The ten-scene Samir copy, spoken by Atlas with karaoke: cut
fade-in, punch, punch, punch, whip, punch, whip, punch, punch, punch, rendered
in **12 s** with the narrations cached. A test reads a whip off a segment frame
by frame — the old shot whole on frame 0, only ever leaving, half gone and on
the left half-way, gone at the end — and failed when the direction was
reversed. A plain-camera film keys every segment as before: the cut is a key
field only when there is one.

### D-222 — Four more of Recap Forge's subtitle looks · Accepted

**Asked 2026-12-07**: *"add more subtitles which this one has"*. Recap Forge
offers eleven looks. The four that need no new typeface are added, timed by the
word as karaoke is, with its numbers:

- **pop** — one to three big words (0.086 of the frame), the group landing from
  115% with no bounce, the word being said in yellow.
- **reveal** — one line that builds as it is said: words not yet said are not
  drawn, each new one lands from 115%, the newest is yellow, and every word
  keeps the place it will have when the line is whole.
- **wordbox** — white capitals with no edge, the word being said on a bright
  purple rounded box. The CapCut look.
- **storyglow** — one line of white capitals with a dark-blue edge and a soft
  blue glow. It lights no word, so a cue is one picture.

**Verified on rendered frames**, not only on the renderer: the reveal line
seen growing *The → The last → The last thing → … Kai*, the box under
*REMEMBERS* and then the next word. The first look at these was wrong in a
way worth writing down: the command line had been built before the renderer
changed, so the films showed the new names drawn the old way, and the
segments they left were keyed as the new looks. The binary was rebuilt and
the folder's segments cleared before the frames above were read.

**Not added**: Stranger, Wick, Storybook, Cinematic and System need Fraunces,
Playfair, Bebas Neue and Orbitron. All four are OFL and ship with Recap Forge;
bundling them is a separate decision about the binary's size.

### D-223 — A shot with a thought bubble moves to it, and only when it is sure · Accepted

> **Amended by D-249:** a shot still goes to a thought bubble, at the gentler
> speed every shot has now.

> **Amended by D-254:** a bubble is one of the things a shot can go to, in more
> ways than two, and as the thought is spoken.

**Asked 2026-12-07**, with a picture from the Samir chapter: *"There is one
scene or effect in which it does to the cloud bubble and it should only happen
when there is a cloud bubble"* — and, of the picture, *"like this if it happens
you can go a zoom in or slide zoom effect which happen in Recap one"*.

**The move.** Under the Recap camera a shot whose picture holds a thought
bubble does one of two things over the whole shot, eased in and out: a
**push** from the whole frame to 1.3× toward the bubble, or a **slide** that
starts at 1.15× on the other side of the picture — where the thinking
character usually is — and glides across to the bubble at 1.3×. The window is
clamped inside the picture on every frame. Both take three to seven seconds,
which stays calm at 2× playback, as the author asked of every effect. A shot
without a trusted bubble keeps its seeded move.

**Finding the bubble** is the part that decides whether this is an effect or a
camera diving into corners. Recap Forge's own image model, CLIP ViT-B/32
quantized (89,117,001 bytes, SHA-256 `583fd111…`), reads each picture in 34
overlapping windows at two sizes, each scored against two phrasings of a
thought bubble and the thirteen things the model was found to mistake for one
(lightning, explosions, the Earth from space, a skyline, a room, a crowd, a
monster, a face, a person, a golden aura, a hologram, the sky, a building).
Their text embeddings were computed once and ship in the helper, so only the
vision model is installed.

**Measured on all 280 pictures of the chapter, each labelled by eye** — 267
with a bubble, 13 without; three thumbnail labels were found wrong at full
size and corrected first:

- **Zero-shot with one phrasing pair, first try: unusable.** Bubbles at 0.04,
  an explosion at 0.67. Not shipped.
- **Sureness, as shipped:** no picture without a bubble above 0.11; the
  lowest bubble 0.29. Threshold 0.55.
- **Place.** The peak of the windows' scores, the lower half of the frame
  weighted down (bubbles sit above heads). The large and small windows each
  vote on the place; more than 0.25 of the picture apart and the place is
  not trusted. Every accepted point was looked at drawn on its picture; the
  best-single-window alternative was compared on 48 and lands on the
  character more often. Two points land on the trail of circles between head
  and bubble (084, 110); at 1.3× both bubbles stay largely in frame.
- **Result:** 227 of 267 bubbles moved to, none of the 13 without. Reading
  the 280 takes 105 s on this Mac, once: readings are cached per picture.

A render test reads a push and a slide back off segments: a box in the top
right starts small at the corner, ends more than 1.5× larger and nearer the
middle, and the slide begins on the far side; with the focus removed it fails.

#### What this is not

- **Measured on one chapter.** There is no other chapter on this machine; the
  only other folder of pictures holds the same 181 files. The rule is cautious
  on purpose — a missed bubble costs a plain shot.
- **Not a bubble animation.** The picture is a still; the camera moves to it.
- **Not under the plain camera**, and not without the voices-on-this-computer
  kit installed since this change: the render says so once and moves on.

### D-224 — The Recap camera is Recap Forge's, measured shot by shot against the reference · Accepted

> **Superseded 2026-12-25 by D-249:** the moves are slower than the reference's
> and are limited by speed, not by size.

**Asked 2026-12-07**, with the reference film again: *"analyse this screen by
screen and then make the effect like that"*.

**Measured first.** Each of the reference's twenty shots was found in its own
source picture (Samir 001–020) at five moments, by normalized cross-correlation
over zooms 1.00–1.60: every frame located at 0.78–0.97. The reference's camera
zooms between 1.00 and 1.24, makes six kinds of move, never the same twice in a
row, and aims its pushes, pulls and travels at points of interest — exactly
Recap Forge's `plan_camera`. Its points come from `saliency_points` (spectral
residual, colour, a centre bias); ported to numpy, they predict the measured
window of all nine pushes and pulls to within 0.01 of the picture.

**Ported** (`spoonstill-core::shot`, the kit's `interest`): the seven moves
with Recap Forge's zooms, easings and weights; reveal only past 5.5 s, no
travel or reveal under 2.2 s, judged on the line's estimated length (2.6
words a second) because the voices have not spoken when the film is planned.
A push or a travel in a picture with a trusted thought bubble goes to the
bubble (D-223); the other moves stay Recap Forge's, which keeps a chapter
where nearly every picture has a bubble as varied as the reference.

**The look**, Recap Forge's numbers: the grade (`eq`, saturation +10%,
contrast +7%) once on the still, and the 0.2 vignette. FFmpeg's `vignette` was
measured and rejected — it darkens from the middle out, and shaped to 16:9 it
blacks the corners out. Recap Forge's formula is drawn once as a mask and
applied with `lut2`, light above black and colour toward neutral by the same
factor: on a flat grey frame, corners 0.798 and sides 0.935 against Recap
Forge's 0.800 and 0.941; through the whole chain 0.773 and 0.930. 300 frames
at 1080p cost 0.2 s more.

**Read back off the new film** with the same tracker: pans 1.12–1.16 crossing
about 0.10, pulls 1.18 to 1.02, a drift 1.06 to 1.08, travels 1.18–1.22, and
shot 5 — a push in both — 1.04→1.14 ending at (0.55, 0.44) against the
reference's 1.02→1.14 at (0.56, 0.46). The plain camera is byte for byte what
it was; its pinned chain and segment key pass.

**Also fixed, found in the author's session**: *New project* on a folder that
already holds pictures refused it ("open it instead of creating it") and left
the window on Home; it now opens it. The author then rendered a folder of
twenty upscaled stills through it.

#### What this is not

- **Not the same dice.** Which move lands on which shot is spoonstill's draw;
  Recap Forge's comes from Python's `random` and its energy reading of each
  line, neither ported.
- **No depth parallax yet.** The reference's "living pictures" move near and
  far parts of a still apart (Depth Anything V2, a 99 MB model). It is the one
  layer of the reference not reproduced.
- **No tilt** of a degree on one shot in four: `zoompan` cannot rotate.

### D-225 — Living pictures: Recap Forge's depth parallax, drawn in Rust · Accepted

> **Amended by D-254:** every planned Recap shot is drawn this way, with or without
> depth, and one pass of the model finds the depth, the heads and the bubbles.

**Asked 2026-12-15**: *"i like here how they use motion of the image"* — of
Recap Forge, the author's own tool. D-224 had ported its camera and named the
one layer it left out: the "living pictures", where near and far parts of a
still move apart as the camera moves.

**Depth** is Depth Anything V2 Small (99 MB ONNX, the file Recap Forge uses,
sha256 `d2b11a11…`), fetched by the voices-on-this-computer install with the
others and run by the same helper. Each picture is read at 518², stretched
between its 1st and 99.5th percentiles, dilated by an ellipse of 1.2% and
blurred by 1.4% of a 640-wide map, as Recap Forge does; the dilation was
rewritten to OpenCV's own row reach until the two agreed to 0.0. Against
Recap Forge's `dp.estimate` on the Samir pictures: mean difference
0.006–0.015 per pixel, the 64² grid 0.01. Maps are cached under
`.spoonstill/cache/depth/` by content and reader version.

**Motion**, Recap Forge's numbers (`spoonstill-core::living`): amplitude
0.0085 of the width (0.6 of that under 1.4 s), sideways with the shot's pan,
±0.35 up and down, focus 0.12 nearer than the subject, so the subject holds
still and what is behind it moves; a breath of 0.0035; a tilt of 0.3–0.9° on
one shot in four. Each pixel moves by −clip(depth − focus, ±0.55)·sway −
breath·depth·(x − centre). One change: the sway and breath swell in and out
with sin(π·p), so a shot's last frame does not depend on its length — the
cut into the next scene is drawn from it, and that frame is in its cache key.

**Drawn in Rust**, not by FFmpeg: no filter displaces by a map. `Drawer`
enlarges the still once (FFmpeg, to raw yuv420p), works the map out on a grid
every 4 px, interpolates it along each row and samples Y, U and V bilinearly
through the camera's own crop — zoompan's crop, to the pixel: with no depth
the drawn camera is zoompan's within 1.0 px over a whole shot. Frames go to
FFmpeg on a pipe; the grade, vignette and cuts are the same chain as before.
9.3 ms a 1080p frame on an M5. A failure to draw falls back to zoompan for
that scene and says so in the log.

**Measured**: a box in front of a far field slides against it by 0.55·sway
within 1.5 px in every frame, and the far field stays put; flipping the sign
of the offset fails that test. On ten Samir scenes the optical flow between
living and flat renders is p10 0.0, median about 1, p90 2–8 px — a picture
that breathes, not one that wobbles.

#### What this is not

- **No particles and no shake.** Recap Forge floats embers, snow and dust over
  some shots and shakes on impacts. Left out: they are the part of that look
  most likely to read as decoration over the picture (the rule in D-221).
- **Not on the plain camera.** It belongs to the Recap camera.

### D-226 — Text and pictures make a spoken film; the window says so, and offers the voices · Accepted

**Reported 2026-12-15**, with screenshots of 0.1.29: a 280-scene chapter
rendered with every scene silent. The pictures were in the project and the
lines in a `txt 1-5/` folder beside them; the status line said *"0 photos,
280 files with no photo — add more photos to use the rest"*. And: *"if the
user only put image and txt then it should auto generate the audio as we
selected from the voice and speed of the voice … there is no kokoro … it
should be like pop up"*; *"make one button for import txt one for import
image one for import audio"*; *"in one [scene] I do not see the full txt"*;
too much text that needs nothing doing.

**On current master the import itself was already right** (D-217): numbered
text added after the pictures goes onto its scenes and is spoken. Reproduced
with `still add` on a copy of the chapter — 21.45 s of voice on the first five
scenes. What failed was everything around it: the author's 0.1.29 has no
updater, the lines sat one folder away, nothing pointed at them, and a render
of 280 silent scenes ran without a word.

**What the window does now**

- **Three buttons**, *Import pictures…*, *Import text…*, *Import audio…*, each
  opening on its own kind of file; the empty project shows the same three.
  *Import chapter* is *Split a chapter…*, set back, and *Re-check* is gone: the
  folder is read again whenever the window comes to the front.
- **Lines found beside the pictures** (`ingest::nearby_media`): a folder of
  the project's own holding numbered `.txt` files or numbered recordings, more
  than half its media, is offered on the Scenes screen — *Found 280 numbered
  text files in "txt 1-5" — 280 scenes have nothing to say yet. [Use as the
  lines]* — and never added unasked.
- **A render where nothing speaks is asked about**, not run: *Every scene is
  silent*, with *Use "txt 1-5"*, *Import text…* and *Render without sound*.
- **The voices on this computer are offered in a dialog** when the Voice
  screen opens on a computer without them, or when *On this computer* is
  chosen; and, under the Recap camera, when an older kit lacks the picture
  models. Install runs the same `install_tool` as before.
- **Speed**, 0.75–1.5× beside the voice switch (`--speed`, 0.5–2, on the
  command line), for the preview and the render; Kokoro is given `speed`,
  Edge a `rate` in percent, and 1.0 writes nothing, so every cache key at the
  voice's own pace is what it was. Kokoro's pauses between sentences now keep
  time with it: measured on three Samir lines, 1.25× reads 1.24× faster and
  1.1× reads 1.07× — the voice model rounds each sound to whole frames, which
  eats part of a small change.
- **Quieter**: one-line headers; notes that need nothing doing (an enlarged
  still, a `.md` that is not a scene) fold under *Show 2 notes*, and the render
  screen says how many there are in one line; narration wraps to three lines
  in the grid, the whole line in its tooltip.
- **The Recap camera is where a window opens a project** that has not chosen,
  with *Living pictures* (D-225) ticked under it.

**Tested as the author would, on a new Mac**: the window run with its home
folder in a scratch directory — no kit, no recent projects — on a copy of the
chapter laid out as theirs is. The banner offered `txt 1-5`; Render asked
first; *Use "txt 1-5"* made 280 spoken scenes; the Voice screen opened the
install dialog; Install fetched every model in about 80 s and closed itself;
*On this computer (Kokoro)* listed 15 voices; the preview at 1.25× measured
2.03 s against 2.48 s at 1.00×. Then all 280 scenes through the release build
— Atlas at 1.1×, Recap camera, living pictures, karaoke — in 531 s from
nothing spoken: 22 min 06 s, mean −22.7 dB, no silence of 2 s anywhere, 280 of
280 shots living, 92 aimed at thought bubbles.

**Found on the way**: a debug window drew one living scene a minute, its
encoders idle behind the unoptimised drawer. `spoonstill-core` and
`spoonstill-media` are now optimised in debug builds too.

### D-227 — Faster cold renders, visual scene mood in the Recap camera, and four OFL genre subtitle looks · Accepted

> **Amended by D-249:** the lists of words that chose a cut's effect are gone. The
> four subtitle looks and the reading of a picture's mood stay.

**Asked 2026-12-15**, over the 280-scene Samir chapter and the Recap Forge
reference: speed up cold Recap renders without weakening any profile or cache
invariant, use CLIP to read the mood of each picture rather than only its
thought bubbles, finish porting Recap Forge's clean genre subtitle looks under
open licences, and tighten the desktop window's feedback and keyboard support
without decorative clutter.

#### Speed, measured before and after on the 10-core Apple M5

Profiled on the 280-scene Samir chapter (1080p, 30 fps, Atlas at 1.1×, Recap
camera, living pictures, karaoke, VideoToolbox):

| Stage (280 scenes, cold) | Before (D-226) | After | Speedup |
|---|---:|---:|---:|
| CLIP reading (34 bubble windows + visual mood) | ~98.0 s | **59.8 s** | **1.64×** |
| Depth Anything V2 maps | ~73.0 s | **37.4 s** | **1.95×** |
| Main render (280 Kokoro + 280 Whisper + 280 living segments + join) | 531.0 s | **437.9 s** | **1.21×** |
| **Total cold end-to-end wall time** | **~702.0 s** | **536.2 s** | **1.31× (−165.8 s)** |

Every optimization was proved equivalent before keeping it:

- **Living-picture frame drawer (`8.42 ms → 6.23 ms/frame` at 1080p, `1.35×`)**:
  reused `Scratch` displacement and frame buffers across every frame of a shot
  (zero heap allocations per frame), stepped luma and chroma coordinates in 4-px
  and 2-px blocks, added a fast interior `2×2` bilinear path that skips edge
  clamping inside the canvas, and sampled `U` and `V` together from shared
  weights (`sample_uv`). `the_fast_frame_drawer_matches_the_pixel_by_pixel_reference`
  asserts **byte-for-byte identity** against the original per-pixel reference on
  a tilted, breathing parallax frame.
- **Persistent render-scoped Kokoro and Whisper workers**: a 280-scene word-timed
  render spawned `kokoro.py` 560 times (280 `speak` + 280 `words`), paying
  Python startup (~700 ms), Kokoro ONNX session init (232 ms), and Whisper ONNX
  session init (107 ms) on every scene. `warm_for_render()` now holds one long-lived
  `worker speak` process and one `worker words` process over TSV stdin/stdout
  pipes (`FfmpegCommand::spawn_lines`, the single process boundary in
  `spoonstill-media::command`) for the duration of a render and reaps both on
  drop or cancellation. Also fixed a concurrent cache race where parallel
  Python helpers shared `py.partial-{os.getppid()}` in the audio cache.
- **Sharded CLIP and Depth passes + 2-thread I/O prefetch + separable morphological
  row scan**: `bubbles` and `depth` shard cold batches across up to 4 worker
  processes (`threads_per_worker = cores / workers`), overlap JPEG decode and
  resize on a 2-thread `ThreadPoolExecutor`, and replace the inner Python row
  loop in `dilate_disc` with slice maxima (`4.59 ms → 0.92 ms` per depth map,
  `0.0` pixel difference).
- **Eliminated 560 redundant `ffprobe` spawns per 280-scene render**: `SceneRequest`
  now accepts the already-validated `source_geometry` from project import and the
  `narration_duration` just measured by the audio pool, skipping two `ffprobe`
  spawns per scene while keeping the mandatory post-encode `segment::validate`
  assertion intact.
- **Measured and rejected**: `CoreMLExecutionProvider` on Apple M5 fragmented
  both quantized ONNX graphs into 50–106 CPU/CoreML partitions (`271.4 ms` vs
  `175.3 ms` CPU on CLIP-34; `8.36 s` compile warmup + `262.4 ms` vs `165.6 ms`
  CPU on Depth). Changing CLIP's 34-window batch tensor shape was also rejected:
  `DynamicQuantizeLinear` computes per-batch activation scales, so changing the
  batch size drifted scene 025's window agreement across 0.25. Keeping the exact
  34-window batch and scoring 1–3 full-height views separately for visual mood
  preserved every D-223 thought-bubble hit while still cutting total cold CLIP
  time from ~98 s to 59.8 s.

#### Visual + text scene energy in the Recap camera

`kokoro.py` now embeds all 45 precomputed CLIP ViT-B/32 float16 scene vectors
(action/impact, calm scenery, dark mood, and LitRPG system HUD panels) and
classifies each picture's visual mood as `normal`, `impact`, `calm`, or
`system` (`BUBBLE_FINDER = "clip-b32q-w34-sal-mood-3"`). `spoonstill-core::bubble::scene_energy`
combines visual mood with lightweight narration cues (`!`, impact verbs, quiet
pacing, bracketed `[System]` prompts) to steer three existing Recap decisions:

- **Camera moves (`shot::plan`)**: `Impact` boosts `Push` with `Ease::OutCubic`
  and cuts `Drift`; `Calm` boosts `Drift` and `Pull` (`InOutSine`); `System`
  favours steady `Push` and `Drift` over wide pans so status text stays readable.
- **Cuts (`transition::plan_with_energy`)**: `Impact` boosts `Punch` and `Whip`
  while cutting `Dissolve`; `Calm` boosts `Dissolve` (`FadeToBlack` on time-jump
  lines still takes precedence).
- **Living pictures (`Living::plan_with_energy`)**: `Impact` sets foreground
  breathing to `0.0` so action panels punch cleanly without idle float; `Calm`
  keeps gentle breathing.
- **Deliberately kept out**: floating particles, camera shake, white flashes,
  glitch/RGB-split cuts, and bundled sound effects — for D-221 and D-225's
  reason: they decorate over the artwork rather than editing it.

On the 280-scene Samir chapter, combined `SceneEnergy` classified 25 `impact`,
43 `calm`, 2 `system`, and 210 `normal` scenes (91 aimed at thought bubbles, 77
with gentle `<1°` tilt). The rendered 22-minute film (`39,572` frames,
`1319.088 s` against `1319.067 s` expected) measured **−22.8 LUFS** on both
left (`c0`) and right (`c1`) channels (`LRA 3.5 LU`) with **zero** unintended
2 s silences.

#### Four SIL OFL genre subtitle looks (`15 → 19` themes)

Bundled four SIL Open Font License 1.1 display faces (`246 KB` total) in front
of Inter and Noto Sans Devanagari (`shaped: true`), with verbatim OFL notices
in `assets/fonts/` and `THIRD-PARTY-NOTICES.md`:

- **`stranger`** (`Fraunces-BlackSoft.ttf`) — heavy serif capitals in warm ivory
  with a crimson edge and +0.02 em tracking. Cue-timed, up to two lines.
- **`storybook`** (`Fraunces-SemiBoldSoft.ttf`) — warm cream serif with an
  espresso outline; word-timed, lighting the spoken word in gold (`1.06×`).
- **`cinematic`** (`BebasNeue.ttf`) — tall condensed capitals with +0.06 em
  tracking and proportional word spacing (`space_of`); word-timed, lighting the
  spoken word in crimson (`1.08×`).
- **`system`** (`Orbitron.ttf`) — geometric tech capitals with +0.06 em tracking
  inside a translucent navy status plate (`Backdrop::Fitted`) with an
  antialiased cyan inset border and ambient cyan shadow, for LitRPG and manhwa
  system windows.

Letter tracking is applied only inside unshaped runs, so Devanagari fallback
conjuncts and matras stay intact, and the 15 existing themes keep `tracking: 0.0`
so all pinned Latin golden hashes remain byte-identical. Recap Forge's `wick`
(3-row diagonal staircase) was deliberately excluded: stacked diagonal words
occlude character faces across the lower third of 16:9 panels and crowd 9:16
frames.

#### Desktop window

- **Pre-render progress (`ProgressView::Preparing`)**: cold CLIP and Depth passes
  now stream live counts and a progress bar onto the Render screen instead of
  leaving the window at `0 of N` for ninety seconds.
- **True-aspect subtitle preview**: `#theme-canvas` now sits inside a plain
  `.preview-frame` block and sets `canvas.style.aspectRatio` from the rendered
  frame's dimensions rather than pinning `16 / 9` in CSS or letting WebKit
  Flexbox clamp `max-height` without scaling width — verified in WKWebView at
  `360×640` (`229.5×407.5` CSS px, `0.5632` vs exact `9/16 = 0.5625`).
- **Word-timed badges and keyboard navigation**: word-timed looks carry a
  `Word by word` mark in the 19-theme list; `#theme-rows` implements `listbox` /
  `option` semantics with `ArrowUp` / `ArrowDown` stepping and focus retention
  across DOM redraws; project and voice list items activate on `Enter` / `Space`;
  and `kit-dialog` and `silent-dialog` trap `Tab` focus and close on `Escape`,
  returning focus to the control that opened them.

### D-228 — D-227 checked before it shipped: a render that never returned, words that ran together, a glow read as a blow, and the memory the warm workers hold · Accepted

**Asked 2026-12-16**: test all of D-227 as a user would, fix what is wrong,
and only then release it. D-227 was written and measured by another agent;
nothing in it had been rendered by anyone else. Its checks all passed —
format, clippy, 971 tests — and the first film rendered from it never finished.

#### What held, measured again

On the same 280-scene chapter, from a copy with no cache, against the caches
the build before D-227 had left:

| Claim in D-227 | Measured here |
|---|---|
| The sharded picture pass reads what the single pass read | **280 of 280** readings identical in all eight numbers |
| The depth maps are the same | all 280 within **1 part in 65,535** of the old ones (none byte-identical: four processes of two threads round the last bit differently from one of eight) |
| A warm worker speaks what a single call spoke | the **110** lines of one sentence are byte-identical `.wav` files; the other 169 are shorter by 0.018 to 0.109 s each, 6.76 s in all, which is D-226's pause scaling at 1.1× and nothing else |
| `dilate_disc` rewritten, no pixel different | **0.0** over eight shapes and radii; 1.58 ms to 0.45 ms |
| The fast frame drawer is the slow one | its test keeps the per-pixel drawer and compares every byte |
| Cold render 702 s to 536 s | **581 s** here (pictures 72.3 s, depth 42.0 s), on a machine doing other work: 1.21× where D-227 measured 1.31× |
| Both channels carry the voice | mean **−22.7 dB** left and right, peak −4.3 dB, no silence of 1.2 s or more; **−19.8 LUFS** integrated (D-227's "−22.8 LUFS" is the mean volume in dB, not LUFS) |
| A stopped render leaves nothing | stopped at 2, 5 and 12 s: gone in 0.21, 0.27 and 0.66 s, no helper and no encoder left |

#### A render that never returned

An eight-scene film wrote all eight segments and then sat at 0% CPU for ten
minutes, until it was killed. It was in `WarmGuard::drop`, joining the thread
that drains a worker's stdout, and that worker had already exited. `lsof`
showed why: the *other* worker, still alive and waiting its turn to be told to
leave, held that pipe's far end as its file descriptor 21.

macOS has no `pipe2`. `std` makes a child's pipes with `pipe` and marks them
close-on-exec one call later, so a second thread that forks inside that window
hands its own child the first one's pipe ends. This has always been true here
— audio workers and segment workers have started children side by side since
D-044 — and never mattered, because every child was short-lived and the wait
ended when the stranger did. D-227's workers live as long as the render, and
are started together at its first two lines. One waits for the other to be
told to leave; the other is not told until the first is done with.

- **`SPAWNING`**, in `spoonstill-media::command`: one mutex held across
  `Command::spawn`, so the making of the pipes, the marking and the fork are
  one critical section. Every process this workspace starts is started there.
  `children_started_together_do_not_hold_each_others_pipes` starts eight
  `cat`s on a barrier, ends each one's input in turn and requires it to exit.
  With the lock taken out it failed **three runs of three**, at rounds 4, 2
  and 1; with it, it passes.
- **`WarmPool::leave`** now ends every worker's input before it waits for any
  of them. They leave together rather than one 50 ms grace at a time, and none
  is waited for while another could still be holding a pipe of its.
- **Twelve cold renders in a row** of the eight-scene project, each under a
  time limit: all finished, none left a helper.

#### Words that ran together

`stranger` drew *"A BOY OPENSHIS EYES, ANDABIG"*. Fraunces has a narrow space,
and an outline grows every letter by its own width on both sides — so a 0.075
edge takes 0.15 of the type size out of each gap, which was most of it.
`storybook`, with a 0.085 edge, was a little better and for the same reason no
good. Tracking did not help: it moves letters apart, and words by the same
amount.

`ThemeStyle::word_gap` is the least a space may be, as a fraction of the type
size; `0.0` leaves the font's own. `stranger` is 0.36 and `storybook` 0.34.
`cinematic` is 0.38, which is the number its word-timed gap already had
written into `render_words`; that special case is gone and the gap is now a
space no narrower than the theme allows plus the tracking either side of it —
the same figure, 0.50 of the type size. The other sixteen themes are `0.0` and
draw what they drew, as their pinned hashes say. Looked at in 16:9, 9:16 and
1:1; `system` and `cinematic` were right as D-227 left them.

The cache key of a subtitled segment was the theme's name, not its numbers, so
a segment drawn in one of these looks by a build between D-227 and this one
would have been handed back with its words still run together. No such build
was released, but test builds are used on real projects. `key_fields` now
carries `gap=` for a look that sets one; the sixteen that set none key exactly
as they did, so no film already rendered is made again.

#### A glow is not a blow

D-227 called 24 of the 280 pictures `impact`. Fourteen were — the monsters, the
explosion, the asteroid, a fighter wrapped in an aura. Ten were a boy sitting
on a bed in front of a hologram. `ACTION_LABELS` is Recap Forge's list for
*sound*, where a glow earns a shimmer, and it carries `magic` and `energy`:

| Picture | Top label |
|---|---|
| the ten hologram and status-panel scenes | `magic` 0.28 to 0.77, or `energy` 0.36 to 0.39 |
| the four aura scenes | `energy` 0.50 to 0.91 |

For the camera, `IMPACT_LABELS` is that list without `magic`, and `energy`
counts from 0.45, which is the gap between the two groups. Eleven pictures are
now `impact` and every one is action but one (a dojo with a bout behind the
speaker, `kick` 0.45). The thirteen that left are `normal`; the 24 `calm` and
2 `system` did not move, and no reading's eight numbers changed.
`BUBBLE_FINDER` is `clip-b32q-w34-sal-mood-4`, so a picture read under the old
rule is read again.

#### What the warm workers hold

A single call loads the one model it needs: about 570 MB, which is what
`Slots::count` was sized on. A warm worker has spoken a line *and* timed one,
so it holds Kokoro and Whisper both — **0.99 to 1.37 GB** each over the
280-scene render, four of them, for the whole render, beside the segment
workers D-144 sizes against 70% of the same memory. On 24 GB that is nothing.
On 8 GB it is the machine.

`warm_for_render` now takes the machine's memory, and the pool holds no more
workers than 25% of it affords at 1.4 GB each: one on 8 GB, two on 16, all
four from 23 GB. A call that finds them busy is made the way every call was
made before D-227 — its one model loaded, and gone — so nothing waits and
nothing is refused; the smaller machine spends seconds instead of memory. A
machine that will not say how much it has keeps the cores' answer: memory
narrows a pool and never widens one, as in D-144.

#### Three smaller things

- **The pipe to a worker is UTF-8 on every platform.** The requests carry
  paths. Left alone, Python reads a pipe on Windows in the ANSI code page, and
  a project under a folder with an accent in its name would never be found —
  where the single calls before D-227 passed the same path as an argument and
  found it. The worker now sets both ends to UTF-8.
- **The line reader does not stop at a bad byte.** `lines()` ends at the first
  line that is not UTF-8, and a child whose pipe is no longer read stops at
  the next full buffer. It reads bytes and converts them leniently.
- **The bar goes back to the film when the first narration is in.** The two
  reading passes fill the bar as they go, and nothing emptied it: on a cold
  30-scene render in the window it sat full under *"Measuring depth for
  living pictures — 30 of 30"* while narration was being spoken, until the
  first scene was written. A full bar is a finished render or a stuck one. The
  first `audio` event now clears it and writes *"0 of 30"*; watched on a cold
  12-scene render, frame by frame.

#### What a worker holds over time

One warm worker, 160 lines spoken and timed one after another: 1150 MB at 40
lines, 1257 at 80, 1205 at 120, **1041 at 160**, no error. It does not grow,
so the 1.4 GB the bound assumes is its ceiling and not a point on a slope.

#### In the window

On a home with no voices installed and on one with them: the list of looks
steps with the arrow keys and draws each one as it lands; the preview is the
shape of the film in 16:9 and 9:16; the install dialog keeps Tab inside itself
and closes on Escape; a cold render names each pass with its count, and its
film is 1080×1920 with the voice on both channels and no helper left behind.

**Verified:** `cargo fmt --all --check`; `cargo clippy --workspace
--all-targets -- -D warnings`; `cargo test --workspace`, **977 passed**;
`node scripts/ui-smoke.mjs apps/desktop/ui/app.js`. Six tests are new: the
pipes, the memory bound, the word gap in the style table, as drawn and in the
cache key, and the bar.

### D-229 — Master had been red for two commits: what three checks were saying, and none of it was the change · Accepted

**Asked 2026-12-16**, with a picture of the commit's checks: *"some test fail,
fix that also."* D-228 was pushed and three checks went red. Two of them had
been red since 0.1.31 was pushed on 2026-12-07, and D-225 to D-227 went onto a
red branch without anyone reading why. None of the three was caused by the
commit under it. All three were real.

#### A yanked serde

`dependency advisories` runs `cargo audit --deny warnings` (D-129), and serde,
serde_core and serde_derive 1.0.229 were yanked after the lock file was
written. `cargo update -p serde -p serde_core -p serde_derive` takes all three
to **1.0.230**; nothing else in the lock file moved, and the audit exits 0.

#### A test that rolled a different camera move on Windows

`the_lit_word_moves_on_the_frame_each_word_starts` has failed on Windows on
every run since D-220 added it: *frame 86: white 528, rows 3, white_x 319.5*,
where nothing may be drawn.

It renders captions over a black still with a white box in the middle and
counts white pixels in the band under the box. It never said how the camera
should move, so the move was seeded (D-035) — from the still's bytes, and the
still is a PNG written by whichever FFmpeg is installed. Each platform rolled
its own move. Windows rolled one that by frame 86 had carried the box's lower
edge three rows into the band: 176 pixels wide, which is the box at 1.1 times,
three times over.

Forced here with a push of 0.1 anchored at the top edge, the same frame fails
the same way on macOS. The test now names its move — a push of 0.1 at the
centre, which leaves the box's edge at row 246, sixteen above the band. The
other pixel-reading suites added since (`living`, `recap_camera`,
`transitions`) already did.

**And nothing sorted after `karaoke` had run on Windows since.** `cargo test`
stops at the first test binary that fails, so one red test hid `living`,
`recap_camera`, `transitions` and every crate after `spoonstill-media` for two
releases' worth of commits. Both CI legs now pass `--no-fail-fast`: a failure
is still a failure, and it no longer speaks for the suites behind it.

#### A gate that pinned the stand-in's length

`narration and rendering overlap` failed with *"the film is not six two-second
scenes"*: 366 frames where it wanted 360.

| Run | FFmpeg on the runner | The stand-in's 2 s MP3 | Gate |
|---|---|---|---|
| 333c1d9, 2026-11-30 | 9.0.2 | 2.000 s, 60 frames | passed |
| fc15b50, 2026-12-07 | **9.1** | 2.022 s, 61 frames | failed |
| here, by hand | 9.0.2 | 2.000 s, 60 frames | passes |

The runner installs whatever `brew` has that day, and 9.1 reads 22 ms more out
of the same file's padding. The film was right both times: six scenes, each a
frame longer. What the gate is for is that six scenes go in and six come out,
so it now counts the six `done` lines and requires the film's frames to be the
sum of theirs, and no number is written into it.

#### A voice that left the list

Run on this machine, `make gates` failed somewhere CI could not: *"could not
set a fallback voice"*. `still voices --use en-GB-RyanNeural` answered that
edge offers no such voice, and by the list it is right — 310 voices, the
British ones Hollie and Oliver. `--use` checks a name against the catalogue
wherever there is one (D-168); the runner deliberately has no voice service
(D-137), checks nothing, and stayed green.

The service still *speaks* as Ryan when asked by name: a render with
`--voice en-GB-RyanNeural` made its narration today. So it is the list that
dropped him, a render does not check the list, and only `--use` refused. A
voice the list no longer has is one to stop naming all the same.

`offered_voice` asks the product for the first voice of a locale, under a home
of its own, and hands back the name it was given where there is nothing to
ask. The gate takes its British, Australian and American voices from it. The
step that proves a voice can be set *without* the service keeps a written
name, because that step checks none. The README's `--use` example named Ryan
too, and a reader who copied it got the same refusal; it and `make demo` now
name voices the list has.

No code in the product names a voice the list lacks: all 21 of the defaults a
script can choose were checked against it. Only tests, comments and examples
named Ryan or Sonia.

#### The rule this leaves

A release is tagged from a commit whose checks are all green, and a red check
on master is read the day it turns red. Two of these were a week old.

**Verified:** `cargo audit --deny warnings`; the `karaoke` suite failing with a
top-anchored push and passing with the fix; `make gates` on this machine; the
checks on the pushed commit.

### D-230 — The README says what a reader needs, in two fifths of the words · Accepted

**Asked 2026-12-16:** *"update the readme also and make it clean, no useless
text … as if an experienced person has made it."*

It had reached 1,225 lines and 10,710 words by gaining a paragraph for every
decision and never losing one, and it had gone stale under that weight:

| It said | The tree says |
|---|---|
| *Not for: transitions and effects*, and *Transitions* on the roadmap | The Recap camera has cut with punches, whips and dissolves since D-221 |
| The window is *three screens* | Five steps: Scenes, Voice, Subtitles, Output, Render |
| A table of lines per crate adding to 37,715 of Rust | 69,500 |
| *39 shell gates* in one table and *It runs 40 checks* under another | 40 |
| The flags of `still render` | The same without `--camera`, `--living` and `--speed` |
| A project folder with `img/` and `audio/` in it | `still new` writes pictures and narration side by side at the root |
| Everything is levelled *to* −16 LUFS | Toward it, under a −1.5 dBTP ceiling: the 280-scene film spoken by Atlas measures −19.8 |
| The app updates itself *from 0.1.30* | 0.1.30 and 0.1.31 were never published; 0.1.32 is the first release that can |

It is now 657 lines and 4,382 words. What went is what a reader of a README does
not come for: a decision cited on every other line (the log is linked once,
with the order to read the documents in), nine defect histories, the benchmark
narratives `ffmpeg-findings.md` already holds, and every sentence about how a
thing used to be. What stayed is install, quick start, the guide, the two
references, troubleshooting, how it is built, and its status — with the limits
said plainly: unsigned builds, FFmpeg not bundled, four scripts drawn and no
more, one long recording still one scene.

It was then checked a line at a time against the binary and the source: every
command run, every flag read off `--help`, every default off its constant,
every quoted message found in the code. What that corrected:

- A manifest row needs *exactly* one source of sound, not at most one.
- `project.yaml` is written by `still new`, so what never writes to it is a
  render.
- The film is `out.mp4` unless told otherwise, not `film.mp4`.
- The app looks for an update every six hours, which is what `CHECK_EVERY`
  says, not *every few*.
- Living pictures need the on-computer install, like the picture reading; the
  first draft listed them as if they did not.
- `--force`, `--no-probe` and `render-scene --out` were missing from the
  reference.

The numbers `readme_claims` derives from the tree are all still stated, as
often as that test requires and no oftener.

**Verified:** `cargo test -p spoonstill-cli`, which holds the README to the
gates, the tests, the suites, the lines and the decisions that exist.

### D-231 — One silent line no longer stops the film: it is asked for again after the rest; the pictures are read while the lines are spoken; an edge-tts older than 7.4 is named · Accepted

**Asked 2026-12-19**, with this machine's logs: *"optimise this application for
windows."* The logs are `runs.csv` and `runs-previous.csv`, 2026-10-31 to
2026-12-18, from a Ryzen 7 7700X with an RTX 3060 on Windows 11.

#### What the logs said

On 2026-12-18 a 720-scene project was rendered six times between 06:01 and
09:28 and never finished. Three runs were stopped by hand. The other three
ended the same way:

| Ended | Lines that failed | How | Scenes never started |
|---|---|---|---|
| 07:17 | 083 | silence, 15 attempts over 5 minutes | 621 |
| 09:11 | 133, 149 | silence, 18 attempts over 43 minutes | 569 |
| 09:28 | 165, 174 | silence, 15 attempts over 3 minutes; 174 never answered | 542 |

117 of the 176 lines spoken that day needed more than one attempt, and the
mean was 3.8. Across both logs, **39 renders in six projects** ended with
*"N more scenes were not started"* (`dragon b` alone 17 times).

Each ending is D-174 doing what it says. Stage one stops admitting work when
a line fails, because a failure there used to be the line's, or the machine's.
This failure is neither. Lines 083, 133 and 149 were asked for again the next
morning, one at a time, three times each, with the same voice and the same
`edge-tts` 7.3.1: **nine of nine spoke on the first request.** The text is not
the cause; the service's load at that moment is.

#### A line worth asking for later goes to the back

`TtsError::NoAudio` now carries `later`. It is true only where `edge` ran out
of attempts on something transient (`gave_up`). It is false for a line that
has nothing speakable in it, a voice that refused it, a take with zero bytes,
and every Kokoro failure: a voice on this computer gives the same answer
however often it is asked.

`pool::pipeline_requeuing` takes a `Requeue`. A stage-one failure that is
`later` sends the line to the back of the queue and admission continues. When
every other line has had its turn, the line is asked for again,
`LATER_PAUSE` (30 s) after it failed, for at most `LATER_ROUNDS` (2) more
rounds. If it is still silent after that, the error is the line's own, and the
run ends naming that line alone: every other scene is already encoded, and the
next render reuses them.

What keeps this from hiding real trouble:

- **A breaker.** `later_streak` (twice the narration workers, at least eight)
  such failures in a row, with nothing spoken between, ends the run as D-174
  did. That is a service that is down, not a line it dislikes.
- **A lasting failure still stops at once.** Anything not `later` sets the
  stop flag as before.
- **Stop reaches the pause** (D-186): it is `cancel.sleep`, not a sleep.
- **"Asked again later" is said only of a line that really will be.** The
  first end-to-end run printed it three times for a line that was sent back
  twice. The message now comes from the pool, at the moment it sends a line
  back (`Requeue::requeued`).

The window shows a `retrying` event as a note, not a failure, and the CLI
prints `later  083: asked again after the other scenes`.

#### The pictures are read while the lines are spoken

The first run on 2026-12-18 spent **305.7 s reading thought bubbles and 292.3 s
measuring depth** before the first line was asked for: about ten minutes of
narration that could have been happening. `plan_cuts` now runs on its own
thread inside the render's scope and publishes into a `OnceLock`. Stage one
starts at once, and stage two waits for the cuts before its first scene.
`Planning` is a guard. If planning panics, it fills the cell with `None` and
requests a stop, so no segment worker waits for ever. Later runs that day
planned in seconds from cache, so this helps a project's first render only,
which is the one that is longest.

It saves time only when narration is the slower stage. A segment still waits
for the cuts, and before this the pool already encoded while it narrated
(D-146). Edge is asked at most two lines at a time, 1.2 s apart (D-195), so a
day like 2026-12-18 is one where narration is slower. Measured on the 48
first scenes of that project, cold, Recap camera with karaoke on NVENC, the
old build against this one, with a stand-in `edge-tts` that answers every
line with a real take after a fixed wait:

| Each line takes | Before | After | |
|---|---|---|---|
| 1.4 s (three real calls, 2026-12-19) | 135.3 s | 134.6 s | encoding is slower; nothing to gain |
| 15 s (lines that need retries) | 412.4 s | 371.4 s | the 48 pictures' planning, saved |
| Kokoro, on this computer | 170.3 s | 167.2 s | voices and pictures share the CPU |

The same film both times, 7,488 frames. At 720 pictures the planning was ten
minutes, which is what a cold render like that day's saves. The Kokoro run
held at most 12 Python processes and 3.0 GB, and the machine's free memory
went no lower than 3.8 GB of 15.2.

The bar no longer jumps to "rendering" while the pictures are still being read
and narration arrives; it reads *"Reading pictures for camera — 312 of 720; 41
narrations ready"*.

#### An edge-tts older than 7.4 is named, not replaced

The machine's private copy (D-207) was 7.3.1, and PyPI has 7.4.2. Read in the
7.4.2 source: when the service closes the connection before any audio,
`Communicate.stream` now asks again itself, twice, one second and then two
apart, inside one process. That is the event 7.3.1 reports as
`NoAudioReceived`, the "answered with silence" above. Each retry spoonstill
makes is a new Python process, measured at 0.6 to 0.8 s to start on Windows
(`edge-tts --version`; FFmpeg's is 50 ms), before it asks anything.

7.4 also adds a receive timeout. It is **not** claimed as a gain: it is 60 s,
and `speak_timeout` already stops a quiet line at 60 s plus 30 ms per
character.

So `edge::outdated` reads `--version`: the answer the check before a render
has just had, kept for it and taken once, so a render starts Python for its
version once and not twice (the stand-in's log: one `--version`, then the
line). When some line
in the render needs `edge` and the copy is older than `CURRENT_FROM` (7.4.0),
the render warns before the pool. The window then offers its existing **Update voice tool**
button once the render is over, because pip cannot replace a tool a render is
running. It never updates by itself: fetching from the network happens when
the operator presses the button (D-012, D-207). 7.4.2's CLI flags and its SRT
(`00:00:00,050 --> 00:00:01,187`) are what `edge.rs` already reads, and
D-215 already classifies `IncompleteAudio` and `ConnectionClosedBeforeAudio`.
On this machine `still voices --install` took the copy to 7.4.2, and a
four-scene render with karaoke subtitles came out right through it.

#### A test that failed on this machine's FFmpeg

`the_ffmpeg_on_this_machine_reports_a_version` wanted a version to begin with
a digit or `n`. This machine's FFmpeg says `N-128915-g3d16b774d7-20261115`:
an untagged build, as FFmpeg's own `version.sh` names one, which is what
BtbN's Windows nightlies are. The program was right, since `short_version`
keeps a banner it does not recognise whole and the version is only shown.
The test now accepts `N`, and the banner is one of the cases it reads.

#### Measured and not adopted: DirectML

With `onnxruntime-directml` 1.24.4 in a scratch venv, the depth model ran in
**88 ms on the RTX 3060** against 471 ms on four CPU threads, with identical
output (max abs difference 0, correlation 1.0). The Radeon iGPU took 1,130 ms.
The quantized CLIP model **crashed the process** on DirectML. Shipping it
would mean `onnxruntime-directml` beside the `onnxruntime` that `kokoro-onnx`
requires, in one venv (both packages provide the same module), for one of the two
models. Most of what it would save now runs while lines are spoken. It stays
here as a measured option.

#### Verified

- `pool::` 22 tests, six of them new.
  - Fix-off: with requeuing disabled, four fail. With an uninterruptible
    pause, `stop_interrupts_the_pause_before_a_retry` fails (*"Stop waited
    out the pause: 12.0s"*). With "asked again" said on every failure,
    `an_item_that_keeps_failing_is_its_failure_after_its_rounds` fails.
- `edge::` 69 tests, including `a_line_that_ran_out_of_attempts_is_worth_asking_for_later`,
  `an_edge_tts_older_than_7_4_is_said_to_be` and
  `the_version_the_check_read_is_used_once_and_only_for_its_program`, which
  fails when the kept answer is reused rather than taken.
- `ui_contract.rs` holds `OUTDATED_TOOL_MARK` in `app.js` to `OUTDATED_OPENING`
  in `edge.rs`.
- End to end, on this machine, with scenes 081 to 092 of the project above
  and a stand-in `edge-tts` that passes every call through to the real one,
  except that it answers scene 083 with silence:
  1. **Silent for 15 calls:** 083 was sent back, the other eleven were
     encoded, 083 spoke after the pause, and the 12-scene film was 60.25 s of
     H.264 and AAC that decodes without error.
  2. **Never answering:** exit 1, naming 083 alone, with no scene "not
     started": 45 calls, three rounds of 15, and 11 segments on disk.
  3. **The same project rendered again** with the stand-in answering: 11
     narrations and 11 segments reused, one call, 10 s.

### D-232 — Piper: offline voices in eight languages, chosen by licence and by ear; and what a killed render leaves is swept · Accepted

**Asked 2026-12-19:** take what SetupTTS learned about other speech engines
and bring another one to spoonstill. SetupTTS v2.3.0 has six: Kokoro, Qwen3-TTS,
Chatterbox, Apple Premium Voices, Microsoft Edge and Piper. spoonstill had two
of them.

#### Which engine, and why Piper

- **Piper fills a gap.** Kokoro reads English and Hindi and refuses every other
  line ("Choose a Microsoft voice for it"); Edge reads everything and needs the
  internet. Piper reads Spanish, French, German, Italian, Portuguese, Russian
  and Arabic on this computer, on the CPU, with a 63 MB model per voice.
- **Chatterbox and Qwen3-TTS** each need PyTorch: SetupTTS estimates 3.4 GB
  for Chatterbox on Windows before its model, and `chatterbox-tts` pins a
  NumPy older than this machine's only Python (3.12) has builds for. The
  machine this was built on had 7.2 GB free when the work began. Not taken; a
  GPU engine is a decision of its own, with its own measurements.
- **Apple Premium Voices** are macOS only, and speak through `say`, which
  spoonstill does not use.

#### Piper runs at arm's length

`piper-tts` 1.9.2 (the Open Home Foundation's maintained fork) is
**GPL-3.0-or-later**, unlike the MIT `rhasspy/piper` it replaced. spoonstill
redistributes nothing under the GPL (D-062), so Piper is placed exactly where
FFmpeg is:

- Install (`still voices --provider piper --install`, or the window's Install
  button) makes a private venv beside `runs.csv` and pip-installs
  `piper-tts>=1.9.2,<2` from PyPI, on the operator's instruction.
- Every line is one run of Piper's own program, `python -I -m piper_tts`, with
  the line in a file (D-016). Not `Scripts\piper.exe`: that is a launcher with
  a second process under it.
- The only Python spoonstill writes into the venv is `piper_fetch.py`: the
  standard library and `certifi`, no `import piper`, asserted by a test.
- The voice list — URL, size, SHA-256 — lives only in `piper.rs`; the fetcher
  reads a manifest Rust writes, so the two cannot drift. URLs are pinned to
  the Hugging Face revision measured (`f91ed70e…`), not `main`.
- Install ends by **speaking a word**: a Piper that installed and cannot run is
  found then, not on the first line of the first film.

#### Twelve voices, chosen on measurements

The catalogue has 188. Candidates were read in three passes before any was
listed:

1. **Licence, from each model card.** A film is made to be published, which
   is commercial use, and several of Piper's best-known voices are trained on
   data that does not allow it: `en_US-ryan` (CC BY-NC-SA), `en_GB-alan`
   ("Not licensed for commercial use"), the Hindi `pratham` and `priyamvada`
   (CC BY-NC-SA), `hfc_female`/`hfc_male` and `ru_RU-ruslan` (CC BY-NC-SA),
   `tr_TR-dfki` (CC BY-NC-SA), and several marked only "See URL" or
   "Unknown". Kept: public domain, CC0 and CC BY 4.0. The three CC BY voices
   say so in their note, and `THIRD-PARTY-NOTICES.md` names the credit.
2. **Intelligibility.** Every English candidate read *"The harbour was empty by
   the time we arrived. He opened his eyes, and the whole city was burning! Why
   would anyone do this?"* and Whisper `base.en` heard it back. Ten of twelve
   word for word; `norman` and `reza_ibrahim` were heard as "emptied" (WER
   0.04). Neither was taken.
3. **Gender, measured rather than read off a name.** Median pitch (YIN) of the
   same line: john 120.5 Hz, joe 98.4, mike 122.5, thorsten 115.4, davefx
   115.8, clartts 114.2 — male; ljspeech 225.0, cori 191.7, siwis 206.1,
   paola 193.4 — female. `pt_BR-faber` (153.1 Hz) and `ru_RU-dmitri`
   (183.8 Hz) are not settled by pitch, so **their gender is left blank**
   rather than guessed.

Every file was checked against the catalogue's MD5 before its SHA-256 was
pinned. Loudness needs no handling: active RMS ran −13 to −17 dBFS, and
`audio::normalize` levels every take to the same target with a linear gain.

The default for a line in Latin letters is `en_US-john-medium`; Cyrillic goes
to `ru_RU-dmitri-medium` and Arabic script to `ar_JO-clartts-medium`, by
D-158's rule. A named voice is refused for a line in a script it cannot read,
naming the one that can, as Kokoro's is. **Stated limit:** D-158 cannot tell
Spanish from English, so a Spanish project names its voice.

#### One process per line, at most six at once

Measured on the Ryzen 7 7700X (16 threads), 32 lines, a process each:
0.9 lines/s one at a time, 1.2 with two, 1.7 with four, **2.0 with six**, 1.9
with eight — ONNX Runtime already spreads one call over every core. So
`(cores / 2).clamp(1, 6)` calls at once. Loading the voice is most of a call:
0.85 s to say "Hi.", against 0.27 s a line for one process fed 32 lines. A
warm worker would be faster, and was not built: it means importing Piper into
spoonstill's own script or scraping Piper's log lines for file names. At six
at once a 720-line film is spoken in about six minutes.

On Windows each call shows as **two** processes — the venv's `python.exe` is a
redirector that starts the base interpreter — which is why twelve appear while
six run. Checked by process tree, not assumed.

#### What a killed render leaves is swept (found while testing this)

Stopping a render cleans up: 0.76 s after Ctrl-Break, with six Piper calls in
flight, none was left running and no temporary was left behind. **Killing**
it is different. One hard kill of a 720-scene Piper render left eight scripts
and six takes in `.spoonstill/cache/audio`, which nothing ever read or removed
— and the scripts are the operator's words. Edge's `atomic::partial_path`
temporaries and Kokoro's `.text-` and `.spoken.partial` files have the same
exposure; it was not Piper's alone.

- Piper names its temporaries with `atomic::partial_path`, as Edge does.
- `AudioCache::sweep_abandoned`, once at the start of every render, removes
  exactly the shapes the providers write — `partial_path` on a
  `spoken-<key>` name, Kokoro's `spoken-<key>.text-<pid>-<n>` and
  `spoken-<key>.spoken.partial`, and an alignment's
  `<kind>-<key>.align-<pid>-<n>.txt|.tsv` — never a narration, a derived
  file or a stranger's file, never one with this process's id, and never one
  touched in the last minute (`sweep_partials`' rule). `render.lock` is held.
- The test builds Edge's and Piper's names with the real `partial_path`, so a
  rename on either side fails it; a name differing only in case is tested on
  names, because Windows and macOS hold it as the same file.

#### Two more defects found on the way

- **Kokoro's word timing gave every call of one narration the same two
  files.** `stem.with_extension("txt")` replaced the `align-<pid>-<n>` tag it
  was meant to keep, so two scenes with the same line — one narration file —
  could delete each other's answer and fall back to timing by the pauses.
  `align_files` keeps the tag; its test fails on the old code (*left:
  `tts-0123456789abcdef.txt`, right: `tts-0123456789abcdef.txt`*).
- **`tts.provider: Kokoro` lost the window's speed.** `provider()` finds a
  provider by name in any case; `speed_setting` matched it exactly, so the
  speed was dropped without a word. It now compares in any case; the test
  fails on the old code.

#### The window

A third button, *On this computer (Piper)*; `PROVIDER_NAMES` now names whose
voices each local provider has; a Piper id (`en_US-john-medium`) is shown as
"John" and `describe` reads its locale from the underscore form. The pin button
treats Piper as it treats Kokoro: its names mean nothing to Edge.
`every_voice_provider_can_be_chosen_in_the_window` fails when a provider the
build has lacks a button, an option or a name, so the next provider cannot be
CLI-only by accident.

#### Verified

- `piper::` tests: pins and names, URLs built as the catalogue lays them out,
  the manifest in the fetcher's shape, voice choice by script, refusals,
  speed, an empty kit, a Python without Piper.
- Install, on this machine, through `still voices --provider piper --install`
  into an empty folder: **1 min 43 s**, 24 files, 900 MB on disk. Again on a
  complete kit: 2.5 s, nothing fetched. A voice cut to 1 MB: named (*"is
  1000000 bytes, not 63221984"*) and restored byte-identical. A voice with
  one byte flipped and its size kept: **passes the readiness check**, which
  reads sizes only, as Kokoro's does, and is replaced byte-identical by the
  next Install's digest check. Stated, not fixed: hashing 760 MB every time
  the window opens is not a readiness check.
- A 10-scene render with Piper: 51.688 s for 51.667 s expected; H.264 1080p30
  and 48 kHz stereo AAC; the log names `provider=piper; voice=en_US-john-medium;
  attempts=1` and a command with no word of the script in it. The film's own
  soundtrack, heard by Whisper: 142 words for 139, word error rate 0.10, and
  the errors are the names — "Sasook", "sure icons", "Orichumaru" for
  Sasuke, shuriken and Orochimaru, which an English voice reads as spelled.
- `--speed 1.25`: `--length-scale 0.8000 --sentence-silence 0.240`, film
  43.655 s. Rendered again at 1.0: 10 narrations from cache, **no Piper call**,
  the same 51.688 s.
- Five languages, no voice named: Arabic → clartts, Russian → dmitri, the
  Spanish, French and German lines → john, as stated above. Named Spanish
  voice on all five: both refusals reported, naming dmitri and clartts. A
  Hindi line: refused, pointing to Kokoro's voices.
- Stopped with Ctrl-Break 8.6 s into a 720-scene render, six calls in
  flight: still exited 0.76 s later, no Piper process left, no temporary
  left, no film written. Killed outright: 14 temporaries left, all in
  `partial_path` shape.
- **The 720-scene project, end to end, with Piper**, starting from that
  killed render: the sweep removed its 1,417,707 bytes first; every line
  spoke on its first attempt; the film is 4190.621 s for 4190.600 s
  expected, with subtitles and a 1,422-line `.srt`, in **858 s** on the
  Ryzen 7 7700X with NVENC; its whole soundtrack decodes without an error;
  no temporary is left in the cache.
- Word-timed (`karaoke`) subtitles over a fresh 10-scene render, once with
  Kokoro and once with Piper: 10 of 10 scenes timed by ear in each, no
  "word timing failed", no alignment file left behind.
- `cargo test --workspace --no-fail-fast`: 991 passed, 0 failed. Every new
  test was run against the code without its fix and failed:
  `two_alignments_of_one_narration_never_share_a_file`,
  `a_speed_is_said_in_each_providers_own_terms`, and
  `every_voice_provider_can_be_chosen_in_the_window` with Piper's button
  removed (*no data-provider="piper" button in index.html*).
- Not done: the window was not clicked. The Piper button, its Install and its
  voice list go through the same `provider_status`, `voices` and
  `install_tool` commands every provider uses, which the CLI exercised above.

### D-233 — A folder opens once, however often it is clicked, and stays known across restarts · Accepted

**Reported 2026-12-19 by the author, on Windows:** *"when i am trying to open
the project or open the folder it takes a lot of time"*.

#### What the log said

The author's `runs.csv` holds three bursts of `validate_project` for the
720-scene `firescale 1`: **18** reads finishing within one second at 20:23,
**7** at 20:50 and **9** at 22:12 — each one 25–55 s after the window had
started. A read of a folder that shows nothing for a while is clicked again,
and every click was a full read running beside the others.

Measured on a copy of that project (720 pictures, 720 texts):

| | time |
|---|---|
| one read, nothing remembered, machine busy rendering | 14.2–22.1 s |
| nine reads at once, as at 22:12 | **95.0 s** |
| one read, nothing remembered, machine idle, in the window | 6.9 s |

Four causes, all in the window:

1. **Coming back to the window forgot everything.** D-226's focus check
   called `load(root, true)`, and `true` cleared D-194's probe memo — so
   every click back into the window probed all 720 pictures again, from
   cold. Closing the Open dialog refocuses the window, and so does coming
   back from Explorer after *Show in Finder*.
2. **Overlapping reads could show the wrong folder.** Choosing a folder in
   the Open dialog started its read while the refocus re-read the folder
   being left; whichever finished last became `project`.
3. **Nothing stopped a second read** of the same folder from probing every
   file again beside the first.
4. **The memo died with the window,** so the first open of every session paid
   for every picture.

#### What changed

- **The focus check is an ordinary read**, which probes only files new or
  changed since (D-194's key: path, role, size, modification time), and asks
  nothing while a read is running.
- **Only the newest read changes the screen** (`loadSerial`), and a read that
  is stopped or fails after a newer one began says nothing.
- **Reads take turns** (`Session::take_read_turn`): a second read of the same
  folder waits and then answers from memory; a read of another folder stops
  the one before it, through `import::load`'s existing `Cancel` (D-186).
- **The memo is kept on disk** (`probes.tsv` beside `runs.csv`, one line per
  file, at most 50,000). Only usable answers are in it (D-194), so a picture
  that once failed is always looked at again; answers for the project just
  read whose file has since changed are dropped when it is written.
- **The four commands that open Explorer or the browser are `async`.** A
  plain Tauri command runs on the window's thread, and Explorer can take a
  second to answer; the opener plugin's own commands are `async` for that
  reason, and it initialises COM itself.
- **The busy pointer shows while a folder is read**, and the window says
  *File Explorer* and *Ctrl+Z* on Windows: three buttons said *Show in
  Finder* and the undo link said *⌘Z* on every platform.

#### Verified

- In the window, a copy of the 720-scene project opened from the command
  line: **6.9 s** with nothing remembered, then **0.5 s and 0.4 s** on the
  next two starts, window start-up included; `probes.tsv` held 720 answers.
- `scripts/ui-open-race.mjs` runs the window's own script against a page
  whose reads answer in the order the test says. Against v0.1.34's script it
  fails three ways — *an older read finishing last put C:/films/left on
  screen*, *a stopped read of a folder left behind closed the project now
  open*, *coming back to the window forgot every probe answer (fresh: true)* —
  and passes against this one. It runs in `make` and in CI.
- `reads_take_turns_and_a_read_of_a_folder_left_behind_is_stopped` fails
  with the stop removed and with the turn removed, each with its own message.
- `no_mac_only_words_reach_a_windows_window` fails naming the button when one
  is left out of the relabelling.

### D-234 — With a graphics card, more scenes at once, as many as memory free allows; Media Foundation is never chosen on its own · Accepted

> **Amended by D-254:** 4 GB is kept back beside a model on this computer.

**Asked 2026-12-19 by the author, on Windows (Ryzen 7 7700X, RTX 3060, 15.2
GB):** *"i have gpu its not using GPU automatically while rendering … which
ever is fast render it automatically switch to that and it different from
system to system"*.

#### What the log said

Every one of the author's `firescale 1` renders already used the card:
`encoder=h264_nvenc` on all ten. The card encodes; the picture — zoompan, or
a living picture drawn in Rust on one thread (D-225) — is made on the
processor, so Task Manager's default *3D* graph stays flat while the
processor runs at 97%. The last render, 720 scenes at 1440p with the Recap
camera and Kokoro's Rex, resolved **4–10 scenes a minute** while Kokoro
spoke 25–43 lines a minute: the pictures were the slow part.

#### Measured: four at once leaves the processor half idle

30 scenes of that project, every scene rendered, narration cached:

| encoder, camera, size | 4 at once | 6 | 8 |
|---|---|---|---|
| NVENC, recap, 1440p | 73.0 s, CPU 48% | 61.8 s, 61% | **54.1 s, 79%** |
| AMF, recap, 1440p | 75.6 s | — | 64.2 s |
| NVENC, classic, 1080p | 26.1 s | — | 22.4 s |
| x264, recap, 1440p | 97.8 s, CPU 84% | 94.1 s, 91%, **all 15.2 GB** | — |

D-076's cap of four was measured with x264, which threads inside each
worker, and it is right there. With a card it is not: `MAX_AUTO_JOBS_GRAPHICS`
is **8** — the number of encoder sessions a consumer NVIDIA card opens at once
on current drivers; a scene refused one is encoded on the processor (D-199).

#### The first stress run ran the machine out of memory

The full 720 scenes with eight workers: the machine ran critically low on
memory **seven seconds** after the scenes began, and the run was killed. The
30-scene runs had not shown it, because their narration was cached and
Kokoro was not running beside them. Measured per part, four workers, cold:

| part | peak |
|---|---|
| Kokoro speaking and the depth model | 2.9 GB (3.3 GB over 720 scenes) |
| a worker, NVENC, 1440p (`ffmpeg`) | 516–530 MB |
| a worker, x264, 1440p | 1342–1405 MB |
| free before starting, the author's other programs open | 7.8 of 15.2 GB |

D-144 budgets 70% of *total* memory, 10.6 GB here — more than was free.
So the count is now the lowest of three answers: the core rule, D-144's
budget, and **memory free now less a reserve** for what runs beside the
workers — 3.5 GB when a model runs on this computer (an on-computer voice, or
the Recap camera's depth), 0.5 GB otherwise. A card's worker is costed at
half of D-144's model, which is above every NVENC measurement: 375 MB at
1080p against 416 modelled, 530 at 1440p against 666, 1087 at 4K against
1378. D-144 chose total memory so that two runs would pick the same count;
the count changes no pixel (the `--jobs` gate), and the log now records what
decided it: `jobs_by=cores 8, budget 16, free 7`.

#### The encoder: measured, not guessed — and not by a quick trial

Real renders rank the encoders on this machine, every time, at both sizes:

| | 1080p (two rounds) | 1440p (two rounds) |
|---|---|---|
| NVENC | 29.4, 28.9 s | 47.7 s |
| AMF (the Ryzen's own Radeon) | 40.6, 43.7 s | 66.4, 66.2 s |
| x264 | 44.4, 45.3 s | 75.7, 77.7 s |
| Media Foundation | **46.2, 48.0 s** | **80.6, 78.4 s** |

A short self-test that each machine could run once was built and dropped:
three versions of it, the last with the real encoder settings, ranked the
encoders **in a different order from real renders every time** — AMF or
Media Foundation first, NVENC behind them. A self-test that moves a machine
onto a slower encoder is worse than none. What the measurements do support:

- **Media Foundation is never chosen on its own** (`NEVER_AUTOMATIC`). It is
  what a machine has when it has no NVIDIA, AMD or Intel encoder that works,
  and it is slower than the processor at both sizes. Such a machine now
  renders on the processor. It can still be named with `--encoder h264_mf`.
- **Media Foundation's quality was asked for backwards.** Its scale runs
  upwards; it was handed the CRF, so `crf 18` asked for quality 18: SSIM
  **0.945** against a lossless copy of a 1440p pan, where x264 measured 0.992,
  NVENC 0.993 and AMF 0.989. `crf 18` now asks for 90: SSIM 0.990.
- The card order stays NVIDIA, AMD, Intel: NVENC beat AMF by 1.39x at 1440p.

#### Verified

- **The 720 scenes, end to end**, Kokoro's Rex, Recap, `pop` subtitles,
  1440p, nothing passed on the command line about encoder or workers: the
  render chose NVENC and 7 workers (`free 7`), spoke the 536 lines not yet
  cached on the way, and finished in **2433 s** — a 3668.555 s film for
  3668.533 s expected, 2560x1440, that decodes end to end without an error;
  no scene failed, none fell back to the processor, no temporary was left,
  and memory free never went below **2.1 GB**. The author's own run of the
  same settings resolved 4–10 scenes a minute; this one 12–14 while Kokoro
  spoke and about 22 after. The reserve was raised from 3 to 3.5 GB after
  this run, because Kokoro alone reached 3.3 GB in it.
- With nothing passed, 30 scenes at 1440p: NVENC with 8 workers in 54.2 s
  (73.0 s before); `--encoder off` still 4 workers.
- `workers_fit_in_what_is_free_after_the_voice_is_kept_its_share` fails
  with the free-memory limit removed; `best_hardware_takes_the_first_usable…`
  fails with Media Foundation allowed back in; the quality test fails with
  the CRF passed through as it was.

### D-235 — The README rewritten for a first-time reader, and checked again; its demo is a real project, rendered · Accepted

**Asked 2026-12-21:** *"update the readme make it clean technical easy to
understand … NO AI slop … only explain what needed"*, and, while it was being
written, *"remake the GIF with something which is original … from this
folder, as the one you have it does not prove anything"* — pointing at the
author's 720-scene project.

#### The demo

D-134's GIF rendered abstract shapes, so that the page would show a real
render without showing anyone's pictures. It proved the pipeline runs; it did
not show what the program is for. The new one is six scenes of the author's
project — a boy builds a raft, leaves a tiger behind, is caught by a storm and
washes up on a beach — rendered with the recap camera, Kokoro's Atlas and the
`pop` subtitles. Most of that project's scenes name and show characters that
belong to other people; these six name no one and show no one a reader would
recognise, and between them they exercise what the recap camera does: the
film opening out of black, a push into a thought bubble, an action shot, a
dissolve.

The six stills and their lines are committed under `assets/demo/scenes/`
(2.3 MB), so `make demo` still rebuilds the animation from the repository
alone: `still new`, `still render`, one FFmpeg encode. `scripts/gen-demo.py`
and the GIF are gone. The recipe removes `$(DEMO_DIR)/project`, never
`$(DEMO_DIR)` itself, because `still new` refuses a folder that already holds
a project and a `DEMO_DIR` given on the command line is not ours to delete.

**AVIF, not GIF.** Every frame of a recap render moves — the camera and the
depth parallax — so a GIF finds nothing to reuse between frames:

| the whole 28.8 s film as | size |
|---|---|
| GIF, 640 px, 10 fps, 128 colours | 25.6 MB |
| GIF, 560 px, 10 fps, 192 colours | 22.3 MB |
| animated WebP, 640 px, 15 fps, quality 70 | 16.1 MB |
| **animated AVIF (SVT-AV1, CRF 34), 1024×576, 30 fps** | **2.6 MB** |

AV1 predicts between frames and neither GIF nor WebP does. The AVIF is
smaller than the 3.5 MB GIF it replaces at two and a half times its pixels and three
times its frame rate. GitHub serves it as `image/avif`, and current Chrome,
Firefox and Safari play it. `make demo` checks for `libsvtav1` before it
starts.

#### The README

Checked a line at a time against the binary and the source, then read by two
reviewers who had not written it: one holding every claim to the code, one
reading as a stranger. Each finding was checked again before it was acted on.
What was wrong in the page as it stood, most of it since before D-230:

- *"It installs both … puts `still` on your PATH … offers to fetch FFmpeg"*:
  `install.ps1` installs `still` only, never the app; `install.sh` prints the
  line to add `~/.local/bin` to `PATH` rather than adding it; both install
  FFmpeg without asking. The script avoids the unsigned-build warning on macOS
  only.
- *"Renders use a hardware encoder when `still doctor` has proved one works"*:
  a render runs the one-frame test itself (`tooling::best_graphics`, once per
  process). A render with a fresh settings folder chose NVENC with no doctor
  run. And VideoToolbox, the only candidate on a Mac, was missing from the list.
- *"`--jobs 1` and `--jobs 4` produce byte-identical films"*: the gate sets
  `SPOONSTILL_GRAPHICS=off`. With a card, a scene refused an encoder session
  falls back to the processor (D-234), so it holds for the processor only.
- *no scenes* was blamed partly on a missing FFmpeg; since D-103 that is its
  own problem and the scenes still resolve.
- The `project.yaml` block, introduced as *the defaults*, set
  `manifest: scenes.csv` — which is not a default, and makes the file
  mandatory once written. `scenes.csv` is read without the key.
- *A line that says time has passed dips to black*: it dips **or** dissolves
  (`transition::plan`). *Seven looks lit word by word*: `storyglow` is timed
  by the word and lights none.
- The quick start's `~/Pictures/trip/*.jpg` does not work in PowerShell, which
  hands `*.jpg` to a native program unexpanded; `still` answered *"skipped
  *.jpg — no such file"*. It now passes a folder, which `still new` takes in
  every shell.
- Installing any voice needs Python — 3.10 to 3.14 for Kokoro and Piper — and
  the page never said so. *"A 1000-second film"* had no source; the 500-scene
  benchmark it described was encoded on the processor, and now says so.

What the page lost: the milestone table (plan.md holds it), the per-worker
memory table, the 19-row subtitle table (two rows and `still subtitles`), and
`--force`, which does nothing. What it gained: what the program is for, that
recordings are not transcribed, how a picture of another shape is fitted, the
names `zoom_direction` and `zoom_anchor` take, the Tauri prerequisites, that
`make` on Windows means Git Bash, and that there is no Linux build. 681 lines
and 4,688 words to 547 and 3,903.

`readme_claims` loses the milestone-table test with the table, and asks for
the decision count at least once rather than exactly twice.

Not changed here, and worth a later look: `still render --help` says the recap
camera *"lands every cut with a zoom punch"*, where `transition.rs` punches
most; and `still doctor` fails on a missing Piper as *"1 thing spoonstill
needs is still missing"* though no project needs Piper, and still quotes the
1.2x desktop figure that D-234's measurements have since passed.

#### Verified

- `make demo`'s commands, run by hand on Windows (this machine has no
  `make`): 6 scenes, 28.755 s for 28.733 s expected, a 2.6 MB AVIF of 863
  frames that FFmpeg decodes. The same project rendered again: 6 narrations
  and 6 segments from the cache.
- The page as GitHub renders it, in Chrome, from a branch pushed before
  master: the AVIF loads as `image/avif` at 1024×576 and animates; all 38
  in-page links reach a heading; the 12 tables, the escaped pipes and the
  diagram render; no stray strikethrough; the external links answer 200.
- `cargo fmt --check`, `cargo clippy -p spoonstill-cli --all-targets -D
  warnings`, `cargo test -p spoonstill-cli`.

### D-236 — A film in Hindi is cut, read, subtitled and paced as Hindi; a picture goes to the scene its number names · Accepted

The author makes their films in Hindi: an English chapter is imported and cut,
its lines are translated one by one, and the pictures come back from an image
tool named by number. Everything the program knew about language was English
except the voice and the font. Read against the author's own 1,021 Hindi lines
and the 1,021 English lines they were translated from, scene for scene.

**A picture goes to the scene its own number names.** `1.jpg` never matched
`0001.txt`, because names were compared as text: a folder of 400 lines given
400 pictures became 800 scenes, half with no words and half with no picture.
And where the picture folder had gaps, pairing by position put line 501 on
picture 504 and every later line on the wrong one, in a film that reported
success. Numbers are read as numbers now. They are believed only when every
photograph has a different one, none names a scene holding another picture, and
at least one names something that is there; otherwise the old order-of-arrival
rule stands, so `301.jpg … 600.jpg` into an empty project is still numbered
from 001. A line whose picture has not come waits for it (D-193). The same
folder dropped twice brings only what is new. The window offers Undo for an
import: what came in goes to `removed/`, never deleted, and only while it is
as it was.

**The offline Hindi voices read what is written.** The pronunciation library
marks each change of language inside a line — `(en)…(hi)` — and the voice read
the marks out: `80/100` was heard as *"assi in slash hi ek sau"*. The marks are
taken off before the voice sees them, and what Hindi says another way is
written that way first: `80 बटा 100`, `+5` as *plus*, `#1` as *number*, `₹500`
as *500 rupees*, no `@` or brackets. A line opening on a bare `"..."` made 0.6 s
of noise louder than the speech, in English too; it is skipped. A trailing-off
carries on into the next Hindi word, as it does before a small letter in
English. The mood of a sentence — excited, tense, sad, shouted — is read from
Hindi words as it was from English ones. And a Hindi voice no longer refuses a
line of English or digits (*"LEVEL UP!"*, *"3... 2... 1..."*), which stopped the
whole render; it reads both.

Scored by a speech recogniser against the script, character error on the lines
this changed: status panels 0.88 → 0.29, 0.21 → 0.07, 0.20 → 0.05; fifteen
trailing-off lines 0.042 → 0.037; 41 lines taken evenly from the chapter,
Arjun 0.053 → 0.048 and Meera 0.047 → 0.048, which is no change. Much of what
is left is spelling the recogniser does its own way. Replacing the library's ड़
with a flap was tried and scored worse (0.103 against 0.059), so it stands.

**Only lines that sound different are spoken again.** A reading revision is in
the speech key for an offline voice when the line has Hindi in it or opens on a
mark with nothing to say. Every other key is the number it was, and a Microsoft
voice's never moves: those lines are the operator's allowance (D-199).

**Three to five seconds is measured in Hindi.** Lengths were estimated at
English's 16.3 characters a second. Hindi writes each vowel sign as a character
of its own and is spoken at 11.4 (25 lines, 1,880 characters, 165 s of the
author's own voice), so every estimate was 30% short and scenes ran four to
seven seconds. The 1,021 lines run together cut into 1,304 pieces before and
1,799 now.

**Hindi's small words stay with the word they belong to.** A piece, or a
subtitle, no longer opens on का, ने, में or था, nor ends on और, कि or एक; a cry
quoted inside a sentence does not end it. Clauses open on और, कि, लेकिन, जब.

**A status panel is parted between its items**, in English as in Hindi: each
`[Charm: 76/100 (+1)]` is a subtitle of its own. The colon was the only mark the
cutter could see in one, so a subtitle read *"81/100 (↑1)] [आकर्षण:"*.

**Cuts and camera hear Hindi.** Time passing, movement, impact and quiet are
read from Hindi words (`spoonstill_core::hindi`). Checked by hand against the
English of the same scenes: of 13 lines read as an impact 11 are in English
too, and 33 of 43 read as quiet. The lists leave out what is mostly figurative —
दौड़ाना is a glance, पलटना is as often a page or a retort — because a missed
whip costs nothing and a wrong one is seen. A Hindi film already rendered has
these few scenes encoded again.

**Smaller.** The subtitle preview draws the project's own first line, cut the
way the film cuts it, instead of an English sentence. A dropped voice download
carries on from where it stopped, in both helpers, and across presses of
Install; it gives up after three tries that bring nothing.

### D-237 — The picture readers hold four pictures at a time, not all of them; and a stopped render keeps the ones it read · Accepted

Found by rendering the author's 1,021 Hindi scenes, not by looking. While the
recap camera read the pictures, the processor sat 59% idle and the machine had
16.7 GB in swap: each of the four readers held about 5 GB, on a computer with
24. The helper said it decoded pictures *"two ahead"*. It had two threads doing
it, and `pool.map` hands them every picture at once and keeps every answer until
the model asks: 255 prepared pictures a reader, 20 MB each.

`ahead` keeps four. The depth model's reader had the same line and has the same
fix. The answers are the same to the byte (160 pictures, one digest); memory no
longer grows with the film.

| 1,019 pictures, 4 readers | before | after |
|---|---|---|
| held by each reader | 4.6 to 5.1 GB | 0.5 GB |
| processor idle | 59% | 0% |
| pictures a second | 2.5, falling | 3.2 to 5.2 |

Nothing smaller would have shown it: 160 pictures is 2.9 GB against 2.1, and no
slower.

**A reading is kept the moment it is made.** They were written down only when
the last picture was read, so stopping at picture 900 of 1,000 threw away 900.
The helper says each reading as it finishes and it is saved then. Stopped at 133
of 1,019, the next run read 886.

The model is 96% of the time a picture takes (8.7 of 9.1 s over 24), and four
readers of two threads, of three, or six of two take the same time, so there is
nothing else to take out of it without a different model.


#### D-236 and D-237, verified

The author's 1,021 scenes, rendered whole on an M4 Pro (24 GB) with a Hindi
voice on this computer, the recap camera and recap subtitles: exit 0 in 27
minutes, 197,524 frames, 6,584.155 s against 6,584.133 expected. The subtitle
file holds every word of the script in order, 3,647 subtitles, none overlapping
and none under half a second. Rendered again after the status-panel rule: every
narration and 1,014 segments reused, 34 s. **Not run on Windows**, where the
rules are the same code and only the tests have run.

### D-238 — Stopping a render is not failing · Accepted

Stopping a render printed `FAILED 0007: cancelled` and a 3 KB FFmpeg command
line for every scene in progress, showed the same scenes as failed in the
window, and wrote an error row for each to the activity log. Nothing had gone
wrong. D-186 fixed the last sentence of a stopped run and not the lines above.

`MediaError::was_stopped` and `AudioError::was_stopped` say which it is, asked
where the event is sent and where the row is written, so both surfaces are told
once. The run still ends with one sentence saying it was cancelled and what is
kept. M1's fifth gate now stops a whole project as well as one scene, and fails
on the build before this.

A stopped picture reader also left its half-written answers in the temporary
folder; they are removed with the rest.

### D-239 — A slide between scenes stops blurring when it lands; and what a Mac's other hardware is not good for here · Accepted

The author asked for the application to be made faster on a Mac. Every program
in a real render was timed first (40 scenes, recap camera, M4 Pro).

**The slide.** A whip blurs for its eight frames, and the blur's strength was
then set to nothing. At nothing it still worked on every frame left in the
scene. It is switched off at that moment now:

| 240 frames, FFmpeg's processor time | before | after |
|---|---|---|
| a whip | 7.6 core-s | 1.2 core-s |
| all encodes of 40 scenes, seven of them whips | 102 core-s | 86 core-s |

No frame differs, asserted at 24, 25, 30, 50 and 60 frames a second, so nothing
is encoded again. The author's film has 210 whips in 1,021 scenes. It is the
filter graph, so Windows gains it as well.

**Measured and refused**, so nobody has to again:

- **Models on the GPU or Neural Engine (CoreML).** The voice model fails to run.
  The picture reader is a quantized model CoreML does not take. The depth model,
  once ONNX Runtime has rewritten it, is twice as fast with two readers (53 ms a
  picture against 98 for four on the processor) and gives the same maps — but
  in two of five starts with several readers, one had not answered after 22 and
  40 seconds, where the others took under three. Why was not found. The compiled
  copies also reached 1.2 GB. At most a minute of a 27-minute film is not worth
  a render that may hang.
- **More from the encoder chip.** It gives 230 frames a second at 1080p however
  many scenes share it. Priority, real-time, reference frames, entropy coding,
  profile and pixel format change nothing or cost speed.
- **Joining only the transition's frames in full-resolution colour.** Another
  0.9 core-s a whip, but the rest of the scene is then a different picture.
- **Other splits of the voice's threads, or no busy waiting.** 80 to 88 lines a
  minute whichever, which is noise.

While lines are being spoken the processor is the limit; when they are all
cached the encoder chip is. Neither has slack left to take without changing
the film.

### D-240 — A picture that is not the film's shape is shown whole, on a blurred copy of itself · Accepted

Every picture was cropped to the frame. Of a 768x1376 manhwa panel in a 16:9
film that keeps 31%, and of a 4:3 one 75%. The author's other renderer,
film-maker, shows such a panel whole on a blurred, darkened copy of itself; this
is that feature here, so that one program makes both kinds of film.

**Which pictures.** Shape is judged against the frame being rendered, not
against 16:9, so a tall panel fills a Short and is a panel in a landscape film.
Within 2% (film-maker's number) the picture fills the frame as before: 1376x768,
the size nearly every picture in the author's projects has, is 0.8% off.

**Nothing changes for a picture that fills the frame.** It is drawn by the same
text and has the same key, but for a photograph stored on its side under the
living camera (below). Six of the author's pictures were rendered by 0.1.36
and by this build: the classic films are byte for byte the same, so are the recap
films with their living pictures, and this build reuses 0.1.36's segments. A
panel's key says it is one, and so does the key of a scene whose cut is drawn
from a panel.

**The backdrop** is the middle of the picture at the frame's shape, blurred on a
grid 198 pixels across the short edge, kept at 55% of its light and enlarged.
The grid makes it the same blur at every size. Against film-maker's own drawing
of three panels, once a sub-pixel difference in placement is taken out, the
panel is within 11 levels for 99% of its pixels. The backdrop is within 11 as
well, with no tint. Across a hard edge film-maker's blur is a straight ramp 42
rows long at 1080p and this one an S-curve of 32; neither shows a step. In the
author's reference film (745 shots, 510 of them tall) the backdrop keeps 0.54 of
its light, and in a film rendered here 0.547 to 0.549.

**The camera** moves the canvas as one piece, as film-maker's does. Points of
interest, thought bubbles and anchors are places in the picture and are now
turned into places on the canvas; "left" was the blur's left. A planned move
goes no closer to a panel than 1.25, film-maker's limit; a punch on the cut
still adds its own 0.10 to 0.14 on top while it lasts.

**Living pictures** move a panel's depth by Recap Forge's 0.006 for a picture
that does not fill the frame, never lean it, and fade the travel to nothing over
the outer 12% of the panel. Without the fade the edges bent by 6 pixels; with it
they stay within 0.02 while the depth moves by 6. A strip under 8% of the frame
wide has its travel cut in proportion, or it would fold over itself from about
79 pixels at 1080p.

**Turned photographs.** A phone's portrait photograph is stored sideways with an
EXIF orientation. FFmpeg turns it before any filter; `ffprobe`'s stream entry
gives the size before turning. The flat crop never noticed, because it scales to
cover whatever arrives. A rule about shape would have, and the living camera
already did: 0.1.36 read the depth and the thought bubbles of such a photograph
squashed, and cropped its canvas for the wrong shape. A still's first frame is
now read as well: 45 ms against 18 on a 2752x1536 JPEG, and 1.38 s against 1.15 to
validate 300 of the author's pictures. The window's saved sizes start again
under a new version number, and a turned photograph's depth map, reading and
living segment are saved under names of their own, so nothing made squashed is
found again.

**The size warning** (D-145) follows the same rule: a panel is enlarged only when
it is smaller than the frame both ways. A 768x1376 panel at 1080p is drawn 602
wide and is no longer called too small.

**Cost.** None at 1080p: 766 MB and 1.5 s for a four-second scene, against 769
and 1.6 cropped. At 4K a panel took 2,774 MB, which is 19 over `capacity`'s model.
0.1.36 took 2,805 on the same picture, so the model was already short there by
2%, inside the 30% a render leaves free.

`fit: crop` in `project.yaml`, `--fit crop` and the window's Output screen bring
back the crop. The default is the blur for old projects too, unlike D-153's
keys: the only films it changes are ones that were losing part of a picture.

**A test that could not fail.** The motion matrix asked that no border be black
by asking for a luma above 0. Black in a segment is 16. With the crop replaced
by a black letterbox it passed. It asks for more than 18 now, where the darkest
border of 108 sound renders reads 22, and its control is a letterbox made the
way a segment is.

**Not here:** scrolling down a long webtoon strip, and choosing the blur's
strength, its darkness or a border, which film-maker has.

### D-241 — Neighbouring lines share a request to the Edge voice service · Accepted

The service stops answering a machine after some 335 to 400 requests, at any
speed (D-195, D-199, D-213). A pace cannot avoid a count; asking fewer times can.
A render used to make one request per line. It now sends up to eight neighbouring
lines in one, each its own paragraph, and cuts the take apart.

**Where it is cut.** `edge-tts` reports when each sentence starts, and the voice
pauses before it. A piece begins at the last two quiet frames before the stated
start of its line, looked for over the 0.29 s before it, and it is cut on whole
MP3 frames, so nothing is encoded again. A take is refused, and its lines are
asked for alone, when the sentences are not the lines letter for letter, when no
silence is found where a line starts, or when a piece has no sound in it.

**Silence is judged on the decoded sound**, every sample under -55 dB. The first
rule read the frame headers for digital silence. It held for one voice and failed
on the next three: Ava breathes room noise at -76 dB between lines, and Guy and
Madhur do now and then. Over 48 joins in five voices the decoded rule found
silence within one frame of the stated start every time.

**Is it the same reading?** Twelve of the author's lines were spoken together, and
four of them alone as well: the same length and the same loudness each time, and
every cut piece decodes to the samples of the whole. Forty lines in three
English voices, sixteen of them at 0.75 and 1.5 times the speed, were given to a
recogniser that was told nothing, and each piece said its own line and no other. Hindi, Spanish and Japanese were cut and looked
at, not listened to by a recogniser: the one here knows only English.

**Is it faster?** Measured in pairs, new text, minutes apart, two requests at once
in both cases, as a multiple of playing speed:

| Voice | One line a request | Eight |
|---|---|---|
| Andrew (multilingual) | 0.30, with 9 of 15 requests hung up on and two of eight lines lost | 1.37 |
| Brian (multilingual) | 2.22 | 1.76 |
| Guy | 5.77 | 18.25 |

So it is not slower as a rule, but it can be: Brian lost a fifth. The point is the
count, and eight is where more stops helping: the service speaks a page no sooner
than its lines, and a page that fails is asked for again whole.

**Who asks.** The render tells the audio cache its lines in film order. A worker
whose line is not there takes the first eight that nobody has; one whose line is
already on its way starts the next eight, so two shares are always running, which
is what the gate lets through. When the service falters on a share, its lines rest
for 10 s, then 20, while the ones behind them go; the third time, or the first
time lines will not come apart, they are asked for alone, by the path that always
spoke them. After three groups in a row end that way the render stops sharing.
Until a share has worked nothing rests, so a machine that is offline is still
told in seconds: with every request failing, this build and 0.1.36 both asked 34
times in 40 s. A service that is refusing connections is waited out by the
share as a line waits it out (D-199); giving up there would have turned one
request into eight at the worst moment.

**On a whole film.** A copy of the author's 280-line project, Andrew, on an
afternoon when the service hung up often: 279 different lines in 76 requests, 31
shares that worked, 13 that did not and 32 lines alone, at 1.21 times playing
speed. That was before the rest and the third try. Asked again at once, four
groups had failed both of their tries, most of them within eleven seconds.

The 431-scene stress film with everything above, Brian, in one sitting: 429
different lines in 55 requests, none refused, at 2.22 times playing speed. The
recogniser heard all 429 pieces, and each was its own line. The
same film stopped at line 335 when each line was a request (D-195). What this does
not show is where the count ends now; no run here has reached it.

**The time a share is given** is the 15 minutes that is the most for any line.
The first draft gave 60 s and 0.12 s a byte. A share of 47 s of sound took 121 of
its 146, so a slower voice would have been cut off, asked again and cut off again.
`edge-tts` itself gives up on a connection that goes silent for a minute.

**Unchanged:** what is in the speech cache and its keys, so lines already spoken
are not asked for again; the pace; the voice preview; Kokoro and Piper, which run
here and have no count. This does not get round the limit. A film long enough will
still meet it, and will still wait.

### D-242 — A render tells macOS it is work somebody asked for · Accepted

macOS slows a program whose windows cannot be seen (App Nap), and nothing here
had asked it not to. A living picture is drawn inside the program (D-225), so it
was slowed with it. Found from the author's own film: 381 scenes at 4K in the
window took 2 h 17 min, at about five frames a second.

Measured on an M2 Pro with 16 GB, 24 of those scenes at 4K, narration ready:

| | Window in front | Window hidden |
|---|---|---|
| Before | 136 s, 2 workers | **259 s, 3 workers** |
| After (with D-243) | 79 s, 4 then 5 workers | **81 s, 5 workers** |

`awake::Awake` holds an `NSProcessInfo` activity from the first file read to the
end of the join. `UserInitiated` also keeps the Mac from going to sleep on its
own; the display still turns off, and a closed lid still sleeps it. Foundation
ends an activity whose token is let go of, so this is a guard with no `unsafe`.
The test asks `pmset`, not the guard.

**Not done:** Windows. It has throttling of its own (EcoQoS) and nothing here
has measured it.

### D-243 — The number of scenes drawn at once follows the memory that is free · Accepted

It was settled once, from the memory free at the start (D-234), and kept. The
same film began while the voice and other programs held most of the machine: two
workers fitted, and two ran for two hours after the voice had finished. The same
24 scenes, from a terminal, narration ready: 127 s with two workers, 95 with
three, 83 with four, **75 with five**, 77 with six.

- A render starts as many as fit, as before, and takes one more when there is
  room for one and 1 GiB besides. It gives one up when less than 512 MiB is
  free. Never more than the cores and the memory budget allow (D-144), never
  fewer than one, and five seconds between changes, so that a new worker's
  memory is in the next reading: D-234's machine died of several starting on
  one reading.
- **A worker that stops finishes its scene first.** Nothing is thrown away, and
  the film is the same whatever the count (D-077).
- `--jobs` and `SPOONSTILL_MEMORY_BUDGET_MB` are the operator's answer and are
  not adjusted.
- **The voice's models leave when the last line is spoken**, up to 2.8 GB on
  this Mac. The words are heard for the subtitles beside the speaking now, not
  while a scene is drawn, so nothing needs the models again.
- Each change is in the log and on both control surfaces.

**The whole film**, 381 scenes at 4K, recap camera, Kokoro, `reveal`, nothing
cached: **33 min 46 s**, from a terminal, against the 2 h 17 min of the render
that led here; the same 53 492 frames, no scene failed, 3.2 GB at the most. Not
one variable changed but three: the window, the worker count (five the whole
way) and what else the Mac was doing. Drawn again it encoded nothing and came
out byte for byte the same.

**Not measured:** a render giving a worker up on a machine truly short of
memory. The pool's half is tested with a stand-in reading.

### D-244 — A popping word grows away from the word before it · Accepted

In `reveal` the newest word pops in from 115%, and grew about its own middle: a
long word covered the gap to its left, and "Prime Crystals" was read as
"PrimeCrystals" for a sixth of a second. It grows from its left edge now, where
nothing is drawn yet. A `reveal` scene is drawn again once; no other look's key
has moved.

### D-245 — `lyric`: the whole line on a plate, lighting as it is said · Accepted

The author's pictures have lettering drawn into them, and every word-timed look
sets bare letters over it. `lyric` puts the line on a dark plate, whole from its
first word, grey, each word turning white as it is said and staying so. Nothing
pops, grows or moves (D-221's reasons). The grey is at least 3:1 over a white
picture, which is WCAG's bar for large type; a test computes it.

**A long line is cut to the frame it is on.** `reveal` and `lyric` hold about
forty characters. In a 9:16 film that line was shrunk to four tenths of its
size. It is cut into more lines instead and shrunk by a fifth at most. 16:9 is
unchanged.

The first draft never lit a word: `Highlight::lights` did not know of the new
field, so one picture served a whole cue. Tests that drew single pictures
passed. It was seen in the film.

### D-246 — A tall panel may be read down · Accepted

> **Amended by D-249:** only a strip of panels is read down. A tall picture that
> is one drawing is shown whole.

D-240 shows a tall picture whole, a third of a 16:9 frame wide, and left
scrolling undone. 76 of the author's 381 pictures are tall, and many hold two or
three panels one above another. The recap camera has an eighth move for them,
`scroll`: close enough to cover up to about half the frame's width, from the top
edge to the bottom.

- Only a panel 0.45 of the canvas wide or less, in a shot planned at four
  seconds or more, with no thought bubble to go to and no system panel to keep
  readable. About one such shot in five to one in three; never two together.
- **How fast.** Camera makers' rule for a pan without judder is seven seconds or
  more for a thing to cross the frame. The shot is planned from the text before
  it is spoken, and the quickest lines ran a quarter to a third short of the
  plan, so it is planned at ten: on 51 of the author's tall scenes the ten
  scrolls ran from 6.9 to 11.3 seconds a frame.
- It is spoonstill's own. The other seven moves are Recap Forge's, and a scene
  that is not a tall panel draws exactly what it drew.

### D-247 — The same pictures, drawn for less · Accepted

Profiled first, on 80 scenes of a manhwa chapter (12,808 frames at 1080p) with
the graphics card encoding and everything readable already read. FFmpeg took
most of the time, and much of what it was asked to do was not needed.

- **The vignette of a living picture.** FFmpeg worked it out again for every
  pixel of every frame, 9.5 ms of processor a frame against 3.3 for encoding it.
  It is one table now, laid on by the program that draws the frame anyway. The
  three planes of a frame are the same, bit for bit, as the filter's. That is
  checked on one frame given to both, not on two films: on Intel, FFmpeg's scaler
  leaves a picture of one colour a level off in a row here and there, and a film
  enlarges its still by one amount for `zoompan` and by another for the drawer.
- **The drawer** reads its picture sixteen pixels at a time from rows with a
  spare edge, rather than asking for each pixel whether it is outside. Same
  pixels, less than half the time.
- **A caption's edge and shadow** are grown and blurred along rows, the way
  D-130 did for a plain cue, for the looks timed by the word as well. Same
  pixels: 800 plain cues compared, and a hash of every word-timed one that did
  not change on purpose.
- **A caption is handed to FFmpeg as the box round its letters** rather than the
  whole frame's width, and D-250 packs those boxes.
- **Counting a finished scene's frames** decodes them, and no longer runs the
  filter that smooths their edges, which nothing looks at: 519 ms of processor a
  scene rather than 666. 160 damaged copies were judged alike both ways.

Medians of three runs taking turns on an M2 Pro, every narration and reading kept
and every scene drawn anew. The middle column is this decision by itself, with the
cuts, the captions and the join of 0.1.38. The last is 0.1.39, whose plain cuts
ask for less (D-249) and whose captions are packed (D-250).

| | 0.1.38 | these changes alone | 0.1.39 |
|---|---|---|---|
| Recap, no subtitles | 81.2 s | 71.2 s | **70.6 s** |
| its processor time and memory | 481 s, 1.20 GB | 245 s, 1.22 GB | **201 s, 0.76 GB** |
| Recap, `reveal` | 86.5 s | 71.2 s | **71.4 s** |
| its processor time and memory | 530 s, 1.64 GB | 266 s, 1.49 GB | **225 s, 0.96 GB** |
| its working files at their largest | 912 MB | 622 MB | **378 MB** |
| Classic, `classic` | 70.4 s | 71.4 s | **72.2 s** |
| its processor time and memory | 215 s, 1.33 GB | 200 s, 1.29 GB | **211 s, 1.30 GB** |

With the processor encoding, one run each: Recap with `reveal` 171.9 s, 143.4 s
and 131.7 s; Classic 128.7 s, 125.7 s and 126.5 s.

A whole film of 572 scenes and 50 min 40 s, Recap with `episode` at 1080p, took
14 min 13 s from nothing, reading every picture and timing every word included,
and 27 s when nothing had changed.

**What is left.** The encoder chip gives about 190 frames a second here at 1080p
however many scenes share it, so with the card encoding no engine work can take
these 80 scenes under about 67 s. That is all Classic was ever waiting for. What
it takes longer now is the film's one sound track (D-251).

### D-248 — A caption is cut where a reader would pause, and two looks for a long episode · Accepted

**Asked 2026-12-25**, for narrated comics of fifty minutes: subtitles that can be
read for a whole episode. All twenty looks were rendered over the author's
pictures and looked at first. What was wrong was shared by nearly all of them,
so that came first; the new looks came last.

**Where a line breaks.** A caption was cut where its width ran out, with a list
of words it must not end on. So *"She fed the goats three times a day"* could be
parted as *"three | times a day"*. Every place a line can be broken has a cost
now (`core::phrase`): nothing at a full stop, little at a comma, a lot between a
number and what it counts, a first name and a surname, *"the"* and its noun. One
scale cuts the cues, picks the words a look shows at once and breaks a caption
over two lines. It is lists of articles, prepositions, auxiliaries and pronouns,
and a few endings, not a grammar.

Hindi has its own lists. Its small words come after the noun, so the costliest
break is *before* them (*"मकान | की"*), and two of its words are each two: `पर` is
*"on"* after a noun and *"but"* after a comma or a verb. Of fifty-six made-up
lines `reveal` parted twelve inside a phrase (*"सारे | पहरेदार"*, *"उसकी |
बहन"*), and parts one now. *"डॉ."* no longer ends a sentence, in a caption or in a
chapter being cut.

Three things the scale alone got wrong, found by reading all of a film's
captions one after another:

- The reader that times the words often puts a comma's pause one word late, and
  the cut went where the voice was said to stop: *"When the ferry stopped,
  Orrin | walked down the ramp"*. A pause heard one word after a mark is the
  mark's.
- *"Nobody spoke a word. A cold wind / came in through the broken window."* A line
  that ends one sentence and begins the next is worse the more of it the first
  one took, and two cues are better.
- *"…in the grey winter rain | until it was done."* A few words left over at the
  end of a sentence are gone before they are read. A tail holds twenty letters
  or stays with what is before it, unless the sentence is that short.

Judged by a parser that knows none of those lists (spaCy's): how many of the
breaks fall inside a phrase, in 0.1.38 and now. First all 572 scenes of the
author's film with the words as they were heard, then 676 lines of two other
chapters.

| | between captions | between two lines | captions under 0.9 s |
|---|---|---|---|
| `classic` | 11.5% → **0** | 55.9% → **1.3%** | 0 → 0 |
| `boxed` | 12.5% → **0** | 54.3% → **1.6%** | 0 → 0 |
| `reveal` | 23.7% → **1.9%** | | 249 → 80 |
| `lyric` | 21.7% → **1.8%** | | 238 → 67 |
| `storybook` | 26.3% → **3.5%** | | 287 → 146 |
| `karaoke` | 31.5% → **17.6%** | | 1,613 → 953 |
| `pop` | 51.3% → **27.0%** | | 3,222 → 2,109 |
| `episode`, `follow` | **0.9%** | **2.7%** | 17 |
| *other chapters:* `classic` | 16.5% → **0.8%** | 57.7% → **1.1%** | 0 → 0 |
| `reveal` | 27.5% → **3.0%** | | 234 → 53 |
| `episode`, `follow` | **1.4%** | **3.9%** | 19 |

A look that shows two words at a time still parts phrases: that is what it does.
In a 9:16 film a line of `episode` holds about twenty-five letters and 18% of its
line breaks fall inside a phrase, against 55% for `classic` before.

**Words keep their places.** `karaoke`, `cinematic` and `storybook` centred the
line again every time the lit word grew, so the whole line shook. A cue's words
are laid out once, with room for the one that grows.

**Type is measured on the frame it is on.** The heavy looks held forty characters
whatever the shape and shrank them in a 9:16 film. The words are cut to the
width instead, by their own shaped widths.

**`episode`** is for watching a long film: natural case, a whole phrase on one or
two lines, a fine edge and a soft wide shadow. **`follow`** is the same caption,
and the word being said turns pale gold. It is whole from its first word,
nothing moves, and only the colour changes. The nearest look was `lyric`, which
needs a plate to be read on and greys the words still to come.

Their shadow was found by measuring. On fifteen frames of the author's film, by
WCAG's contrast between the letters and what is round them: with an ordinary
soft shadow the middle of it was 5.35 and 29% of the letters stood at less than
3:1. Spread wide and blurred wider, still with no visible box: 9.92, and 2.5%.
`classic` is 17.19 and 3.7%, `storybook` 11.07 and 11.4%.

**They keep off writing in the picture.** A caption over a sign or a status
window hides both. When the picture has lettering where the captions would go
(D-249 reads for it), that scene's captions go just above it, as a subtitler
has them above a name in the lower third. A whole scene's, never one of them,
and the cut hides the change. Only these two looks do it: the others stay where
an operator has learned they are.

At first they crossed to the top instead. In a whole film 22 scenes of 572 did,
and looking at each of them showed why not: under a panel's top edge is where
its faces are. They cross now only when above the sign would be the middle of
the picture and nothing is written at the other end. And four of the 22 had moved
for a label nobody could read, so letters less than two fifths of the captions'
own size are not stepped aside for.

**The preview is the film.** It drew its own version of a caption: the whole line
in a word-timed look, no lit word. It now cuts and draws the caption with the
film's own code, at the moment its middle word is said. A test compares the two
at every frame a caption changes, for all twenty-two looks.

**One pixel.** FFmpeg's `overlay` can only place a picture on an even row and
column of 4:2:0 video and rounds down without saying so. A caption laid out on
an odd row was burned in one pixel higher than laid out, and at coloured edges
the colour could be off by 45 levels of 255. Captions now start and end on even
rows and columns, so some captions of an older film are a pixel lower than they
were. Nothing else about a cue drawn whole has changed: 800 of them were
compared byte for byte.

The words of a script and its punctuation are never changed, in the picture or
in the `.srt`. One thing is put in: the space between two sentences typed with
none (*"He left.Nobody followed"*). 68 of the 184 scripts of one real project had
such a place, and a look that leaves quotation marks out showed *"there?Only"*.
Existing films draw their captioned scenes again once.

### D-249 — A Recap film cuts · Accepted

> **Superseded 2026-12-26 by D-254:** a scene is filmed by what is in it and what
> is said, and three cuts in ten are drawn. What stays: no pan that stops at an
> edge, heads in the frame, writing that can be read, only real strips read down.

**Asked 2026-12-25**: *"Make a clean straight cut its normal result while
retaining gentle, purposeful camera motion"*, and at most one noticeable accent
in any ten scenes. This supersedes D-221 (most cuts punch), the size of D-223's
move into a thought bubble, D-224 (Recap Forge's moves number for number) and
the keyword lists of D-227. What stays of them: moves aim at what the picture is
about, a push or a pan goes to a thought bubble when there is one, no two shots
in a row move the same way, and the grade.

**Measured first**, on 80 scenes of a manhwa chapter: 0.1.38 put an effect on all
79 cuts (48 punches, 16 whips, 10 dissolves, 5 dips to black). Two of the dips
were on lines that mention an age and a deadline; the one real jump in time got
a whip. Pans stood still, crossed at up to 1,295 pixels a second and stood still
again, because a window that reaches the picture's edge halfway stops there.

**A cut is a cut.** No filter, no frame of the scene before, nothing in the key.
The film opens out of black.

**Two accents.** A short dissolve where the story jumps in time or place, and a
small push that settles in 0.4 s where something is really struck. Never two in
ten scenes, the opening among them: the strongest of its neighbours is kept, and
the rest cut. Nothing is filled in, so a quiet film may have none. The log says
which scenes and why.

**What earns one** (`core::accent`). Time is a phrase that opens the line, *"three
weeks later"*; not an age, not *"ago"*, not a deadline or a plan (*"By the next
morning, you must have the money"*), not a memory (*"That night still haunted
her"*) and not a figure of speech (*"The day turned into a disaster"*). Or the
line before broke off on it, *"…and she locked the gate. The next morning,"*,
because the next picture is that morning. That was found on a second chapter, of
184 scenes, whose only three jumps in time were all said that way and all cut
plainly; none of the other cuts in 1,248 scenes changed. A blow needs two of three
witnesses that do not know of each other: a sound (*"Crack!"*), force that does
something to a thing (*"split the door in two"*, not *"split into groups"*), and
the kit seeing action in the picture. Without the kit there are two witnesses,
and both are needed. A keyword alone never does it: *"exploded into laughter"*
and a spell called *Thunder Crash* cut. And it has to be told of within about a
second of the cut, because that is where the push is. In the second chapter one
came two seconds into its scene, and the push was over before it.

**The camera has a speed limit, not a size** (`core::shot`): no move is planned
to go more than about 4% closer in a second, or 3.4% of the frame's width
sideways. A scene is planned from its words, so one that is said faster than
that moves a little faster: in the whole film below the quickest was 5% in a
second. On the same 80 scenes the middle shot slides at 14 pixels a second at its
quickest, where it was 144. A settle is quicker, for its 0.4 s, and a tall strip
is still read down at D-246's pace.

- `reveal` holds the whole picture until the line turns — a dash, an ellipsis, a
  colon — and then goes closer.
- `context` starts close after a blow and eases out to show what it did.
- `steady` is a picture with writing in it, held as good as still.

**A drawing keeps its head.** D-246 reads about a third of all tall pictures
down, because a tall picture may be a strip of panels. In the film this was
looked at on, none is. Seven of its 21 tall pictures were read down, five of them
a figure with the head at the top, and 37% of the picture was gone when the scene
ended, the face first. So a picture is looked at for a gutter (`core::gutter`): a
straight band from side to side, level or at a slant, nearly white or nearly
black, with drawing up against both its edges. Only a strip is read down, and one
drawing is shown whole. Of 1,064 pictures from two films 32 were found to be
panels one above another, all of them rightly, and none of the 50 tall ones. Two
square ones with a thin black gutter were missed, which costs nothing. Thirty tall
strips were put together from real panels, and all were found but the eight whose
gutter was at a slant and under ten pixels wide.

The seven, drawn again, showed the same fault made small. A closer window leaves
something out, and it left out whatever was away from the thing it went to: a tilt
to something low ended with the frame's edge through the speaker's eyes. A
detector of drawn faces (used to check this, not a part of spoonstill) found one
in 532 of the film's pictures. Four hundredths off the top of the picture cuts none of those
faces by a quarter; a tenth off the top cuts 54, and a tenth off the bottom two. So
no move takes more than 3.5% off a picture's top (`HEADROOM`), and the rest comes
off the bottom. A tilt lived on that room, so there are none; a drift is what is
left of it. Of the 80 scenes above 69 have a face in them, and 0.1.38 cut one by a
quarter or more in 13. Now it is none, there and in the whole film.

**Writing is found without the kit** (`core::lettering`): marks of one height and
one width of stroke, in a straight row, eight or more of them. The kit was asked
first and named one lettered picture of sixteen. Over the 572 pictures of the
film it finds 131, about three of them wrongly, and misses six with small or
drawn lettering. On 274 pictures by another artist it finds 28, about eight
wrongly. A mistake costs little either way: a picture held still, or a caption a
little higher than it need be. A line over or under one that was found is asked
for less, because a sign's second line is no longer chance: that is how
*"SCORE +3"* is seen, whose plus sign makes it too uneven to be believed alone.
It changes no camera, only where a caption may stand. Where it is found is saved
to the last digit. It was saved to four at first, so a caption that steps aside
for writing stood a hair away from where it had been when the film was rendered
again, and seven of the 572 scenes were drawn twice with nothing changed.

**Order.** A planned shot is the whole of what a scene's key says about its
motion, so moving a scene draws again only what the move changed, in projects
from before D-153 as well.

**On a whole film**, 572 scenes and fifty minutes: the fade it opens with, 548
cuts with nothing on them, and 23 dissolves, twenty of them for a jump in time
and five for a change of place, two being both. Four of the plain cuts land with
a settle. The closest two accents are ten scenes apart, and 45 is the longest
stretch without one. Lines in Hindi are read by the same rules, with lists of
their own.

### D-250 — A scene's captions reach FFmpeg as one small video · Accepted

**Reported 2026-12-25**, with a picture of the Render screen: one scene of 184
failed, twice, with *"Cannot allocate memory"* and thirty lines of FFmpeg's own
command running out of its card. Such a scene should simply be rendered, with
nothing for the operator to do. The machine had memory to spare.

**The limit.** A word-timed look changes its picture several times a second. The
pictures went to FFmpeg as a file of raw frames, and a `setpts` expression said
when each of them began: `0+gte(N,1)*9+gte(N,2)*7+…`, one term for each. FFmpeg
only goes so deep into an expression, and past that it answers with the error
for no memory left: 99 pictures were drawn and the hundredth was not. The scene
that failed was 8.9 seconds of quick speech under `reveal`, 102 pictures. The
longest of the other 183 had 92.

**Now** the captions of a scene are one lossless video with one frame for each
picture (`media::strip`, QuickTime's own run-length codec, 32 bits a pixel), and
the time each begins is written in the file, where a video has always kept it.
No expression, so no limit on how many words a scene may have. One input and one
`overlay` whatever the look, timed by the word or not.

Nothing about the picture changed: twelve looks, timed by the word and not,
rendered by both ways gave the same 960 segments, byte for byte. The file is
smaller too. The scene above wrote 298 MB of raw frames at 4K; the same words
are 22 MB.

- A scene's captions are drawn and packed before FFmpeg is started. They wait in
  memory until the box that holds them all is known, up to 128 MB of them, and
  whatever is past that is drawn a second time rather than kept.
- **A failure is a sentence.** *"scene 012: ffmpeg exited 244: Cannot allocate
  memory"*, and the command under *Technical details* for whoever wants it, once
  and inside its card. The command line prints both; everything is in the
  activity log as before (D-016).
- **Stop is quicker.** A drawn scene feeds FFmpeg its frames, and FFmpeg asked to
  finish politely went on waiting for them; a render that was stopped also went
  on starting new scenes and killing each. The program is stopped first now, and
  nothing new is started.
- A scene drawn again on the processor said *"the graphics card failed"* whatever
  had gone wrong. It says what did.

### D-251 — The sound of a film is one track · Accepted

**Found 2026-12-25** while checking that a 572-scene film stays in step. By its
timestamps it did, to the sample. Read the way some programs read a file, it was
17.6 seconds late by the end.

**Why.** AAC sound is packets of 1,024 samples. A scene is a whole number of
frames, never a whole number of packets, so each scene's last packet is short
and says so; and every encoder begins with a packet of silence. Joining the
scenes copied 572 short packets and 572 silent ones into one track. A player
that obeys the times in the file hears nothing wrong: Apple's does, and so does
FFmpeg when it converts the film. **Chrome counts packets instead.** On a
made-up film of sixty beeps, one a scene, Chrome played the sixtieth 1.7 seconds
late and over the wrong picture. Taking the sound out of the film first is as
late, with FFmpeg or with Apple's `afconvert` (`ffmpeg-findings.md` §15).

**Now** the narrations are encoded once, end to end, and the film gets that
track. The picture is still joined with a stream copy, and the segments keep
their own sound, so every cached segment is as good as it was and `still
render-scene` makes a file that can be played.

- **In pieces, side by side.** One encoder for fifty minutes would take 40
  seconds on one core. The track is cut into pieces of about 44 seconds, each
  encoded with a few packets of its neighbours round it, and they meet in the
  quietest moment near the cut. At all 69 joins of the 572-scene film the voice
  was silent, and in speech the track is as close to the recording as one
  encoder's: 46.2 dB against 46.4.
- **Kept** in `.spoonstill/cache/sound`, named by the narrations in their order
  and their lengths in frames; swept like the segments, with two spare.
- **Asserted.** The film must hold exactly the packets the track was written
  with, beside D-078's frames.

Measured on the real film: all 572 recordings begin 21.3 ms after their cut by
the file's zero, which is where the picture begins too, through Apple's player
and counting samples alike, with no drift from first to last. The sixty beeps
are right in Chrome, 58 of the 58 it was asked about.

Making the track adds about eight seconds to a 50-minute film the first time and
nothing when nothing changed. Every film's file is written a little differently
than before; no segment is.

### D-252 — A damaged file is replaced by the render that finds it · Accepted

**Found 2026-12-25** by damaging one of every kind of file spoonstill keeps, in
four ways each: cut in half, a third given back as zeros, filled with something
else, and emptied. Twenty-eight renders followed. Twenty-three gave the film they
should have; five did not.

- **A saved scene with a hole in it stopped the film.** Its header was whole, so
  the reuse check passed it (D-110) and the join stopped there (D-178). The scene
  was named and thrown away, and the operator was told to render again. **Now the
  same render does that**: when a join stops at a scene from an earlier render,
  every saved scene is read through once, the ones that cannot be are drawn
  again, and the film is joined again. A warning names them. Reading a scene
  through takes some sixty milliseconds, so it is done only then. A scene drawn
  a minute ago that reads no better is a failing disk, and is still an error.
- **A damaged depth map made its scene flat, for good.** The map was trusted for
  being there, the picture could not be drawn from it, and nothing ever measured
  it again. **Now a map is whole or it is measured again.** Its length says most
  of it. A stretch of zeros is found by asking its two halves about each other:
  where the grown and blurred depth is nothing, the picture's own depth is
  nothing too, which held for all 576 maps it was tried on.

All twenty-eight now give the film that was there before. Twenty-four are the
same byte for byte, with the software encoder. The four with a damaged depth map
are the same to look at: the model rounds a little differently when it reads one
picture alone than when it reads thirty side by side, so the new map is off by
one part in 65,535 in places, and of 54 million values in the scene's frames 30
change, by one level of 255.

**Not looked for:** a hole inside a narration of the right length. A narration is
checked by its length (D-190), and speech holds silences of its own.

### D-253 — What went wrong once does not stay wrong · Accepted

**Found 2026-12-25** by reading everything changed since 0.1.38 a second time,
looking only for what could go wrong. Nobody had reported any of it.

**While a film is made**

- **A bug in one scene could hang the whole render.** A worker that ended by a
  panic was never counted out, so the workers waiting for its scenes waited for
  good. However a worker ends it is counted out now, the run stops, and the panic
  is what is reported. The watch on the voice service ends the same way.
- **A living picture that could not be drawn was drawn flat, and kept.** It is
  tried twice now. If it is flat all the same the film still gets it, but under a
  name nothing looks for, so the next render draws the living one.
- **A picture changed while a damaged scene was being drawn again** (D-252) went
  into the film as it was before. The second pass is what is joined now. A
  damaged scene that could not be deleted, because a player has it open, was said
  to be gone. It is said to be there, and what to do.
- **A script of a quarter of a megabyte beside a one-second recording** took 21
  seconds and 596 MB before it was drawn. A cue of more than eight lines cannot
  be read however it is broken, so its breaks are no longer weighed: 13 seconds,
  nearly all of it cutting fifty thousand words, and 31 MB.

**In the picture**

- **A sign can move under the captions.** `episode` and `follow` kept clear of
  writing where it is in the picture, and a pan carries it an eighth of the frame.
  They keep clear of it wherever the camera takes it, with either camera.
- **A line that only talks of time to come, or of a habit or a memory, cuts**
  (D-249). None of the 1,308 lines this was tried on changed: they had no such
  opening among them, and the next film may.
- **Shots are planned for the length the scene will have.** A voice asked to read
  at 1.2 times its pace made every move that much quicker, and a silent still was
  planned at four seconds whatever it said. A shot under a second and a half goes
  less far, where it used to go faster.

**In the window**

- One project's failure, its technical details and its *Play the film* button
  stayed on the Render screen of the next project opened.
- The subtitle position a `project.yaml` asks for was never shown and never used:
  the box kept what the last project had left in it.
- A warning that turns up while a film is made (a damaged scene drawn again) was
  counted as a note *"about this project"*, on a screen that does not have it. It
  is said in full.
- A failure that quotes a line with a line break in it lost everything after the
  break, the reason with it.

Each has a test that fails without it. For the window that is
`scripts/ui-render-screen.mjs`, which runs the page's own script: one project
opened, rendered and failed, then another opened.

### D-254 — A Recap film is directed · Accepted

**Asked 2026-12-26**, of 0.1.39: *"there are only zoom in and zoom out effect …
which make the entire video like template"*. Wanted back is what the older
versions had, *"zoom in and then it goes … to the bubble"*, without a few effects
that keep repeating, and without fast ones. For both kinds of film: wide pictures
that fill the frame, and manga panels of every shape in a wide film (D-240).

This supersedes D-249's moves and its *"a cut is a cut"*, and D-223's two ways to
a bubble. What stays of D-249: no pan that stops at a picture's edge, heads in the
frame, writing that can be read, only real strips read down, and an accent only
for something the story says. What does not come back is D-221: FFmpeg's effects,
on held pictures, with hard edges, on every cut.

**Measured first.** On 120 scenes of a recap by the same author, two shots of
three in 0.1.39 were one zoom to or from one place, and all 119 cuts were bare.
The film held up as a model has 620 scenes: 22% pushes, 19% that travel from one
thing in the picture to another, 18% pans, 17% pulls, 8% tilts, 8% reveals, 8%
drifts, and something on every cut.

**Read first.** What came of it is in the code as numbers, each with its reason:

- A photograph is a wide shot that holds a close one, a face and a hand, and is
  filmed as such; every move is towards something, and what is a template to a
  viewer is one length and one move whatever is in the picture and whatever is
  said (cined.com on Burns, support.google.com/youtube/answer/1311392,
  news.ycombinator.com/item?id=48812045).
- The author's own guide says the same: travel first, for a reason that is in the
  line, and then show the whole picture; do that in three scenes of four, and
  never the same way twice running; no more than two close ones in a row.
- A pan slower than a frame's width in seven seconds does not strobe (RED's
  table), and drawn films look at one framing for 3.5 seconds, 5 to 6 at the most
  (Watanabe 2015, J-STAGE). An effect tires after five times.
- A cut inside a picture needs half as large again, or it looks like a mistake.
- A transition is cut at the peak of its movement, with both pictures going the
  same way; two flashes are never close (ITU-R BT.1702-3, WCAG 2.3.1).

**A director** (`core::direct`). It is told where the heads are, the thought
bubble, the speech balloons and whatever is written, the line, its mood and how
long it takes to say. It thinks of every shot there is room for, of eighteen
kinds: to a face, and on to what they are thinking as it is said; from the bubble
back to whoever thinks it; from one person to another; up a figure; along what is
written; from a detail out to the room; closer where a new sentence begins; a
hold, for a quiet line. Each is given what it is worth to that picture and that
line, less what it would cut off, and the best is taken. **An idea wears out**:
one used nearby counts for little, so the scene gets something else that suits it
too. Nothing is drawn from a hat. The scene with the most to gain chooses first,
so a line edited near the start does not have the rest of the film filmed again.

- **It is timed by the line.** The camera leaves a face where the sentence
  pauses, and arrives as the thought is spoken.
- **It is not hurried.** A move that lasts a whole shot goes 5% closer in a
  second or slides 5.5% of a frame; on the way from one thing to another, which
  takes a second or two, 17% and 27% at the most. A scene too short for a shot
  does not get it. Position settles before size, and both ends are eased.
- **How near** hangs on the picture: up to 2.4 times in a narrow panel, 2 in a
  full one, less when it would go soft (past 2.8 pixels for one of the
  picture's), and 1.5 where nobody was seen.

**The cuts** (`core::transition`). About seven in ten are plain. The others have a
reason that is in the story or in the two shots: time has passed, it is another
place, the camera was already going that way, it had stopped on a thought, a blow
lands, it is quiet; or there has been no drawn cut for a while. Thirteen kinds, from 0.36 to 1.1 seconds, drawn by spoonstill
from both scenes' own pictures, which both go on moving, in linear light
(`media::reel`, `media::cut`). A kind is remembered for 24 cuts, a cut beside a
drawn one needs a very good reason, and flashes are six scenes apart or more.
`--transitions off`, or the box under the camera in the window, makes every cut a
plain one.

**What it sees.**

- *With the kit* a picture is looked at once, not twice: one pass of the depth
  model, whose own features also find the heads and the thought bubbles that CLIP
  then names. Forty pictures took 58 s beside the voice, where 0.1.39 took 90, and
  the depth it finds is the same to the byte. It finds 94 to 98% of the heads and
  192 of 196 thought bubbles in three sets that were counted by hand, and moves
  from one person to another are possible because it finds all of them. The voice goes on speaking while the pictures are read. Both together hold
  up to 3.6 GB, so 4 GB is kept back for them, where it was 3.5 (D-234).
- *Without it*, speech balloons (`core::balloon`) and writing (`core::lettering`).
  Writing is now read at three sizes, because round a stroke of a sign's heading
  there is nothing but the heading: it finds 36 headings more in 381 panels, two
  of them wrongly. `episode` and `follow` keep clear of those too, with either
  camera, so such a scene is drawn again once. Nothing else about the classic
  camera changed: 48 scenes made by both versions were the same byte for byte.

**Planned from how long it will be.** Shots are chosen before anything is spoken.
A line's length is now taken from its letters, its script and its voice's pace,
which came to 61.3 minutes for a film of 61.1; a recording's is measured. When the
real length is there the shot is stretched to it.

Where in the line it pauses is worked out from the letters and the breath after a
sentence. Over 2,022 pauses in three films half were heard within 0.10 to 0.14 s
of that; *"Mr."* is not one, and the end of a quoted sentence is.

**A scene that could not be drawn is drawn once more**, alone, after the others,
when what stopped it may pass: a program that did not start, or a machine short
of memory. With one scene made to fail, the film was the same byte for byte. A
scene that fails again is reported once, at the end.

**Found by a second pair of eyes**, each with a case that showed it, and fixed:
a shot of a minute crept in until it showed a twentieth of the picture (no more
than 9% closer now, however long); a tilt on a very wide picture began on the
blur above it; the shot after a blow was hurried in scenes under 3.2 seconds;
some cuts inside a picture changed next to nothing; a passage of time was lost
where a blow beside it won.

**On whole films**

| | wide, 620 | wide, 784 | wide, 751 | wide, 720 | panels, 381 |
|---|---|---|---|---|---|
| shows the whole picture | 89% | 86% | 86% | 89% | 90% |
| the same kind of shot twice running | 0 | 0 | 0 | 0 | 0 |
| kinds in any six scenes | 5.7 | 5.7 | 5.7 | 5.7 | 5.3 |
| plain cuts | 71% | 73% | 72% | 69% | 72% |
| a face cut for over two seconds | 3 | 5 | 7 | 16 | 6 |

One line edited draws 1 to 10 scenes again at the median, and 37 of 751 at the most,
where it was one: the neighbours were chosen to go with it.

**Not done.** A long pull can begin on somebody other than the one the line
names, because nobody is told apart. Lettering whose strokes touch is not found,
and a sign with such a heading can lose the top of it on the way to its text. A
scene of one to three frames beside others drawn by x264 still stops the join,
as it did in 0.1.39: their time stamps overlap, though every frame is there. No
measurement says that a film cut like this holds its viewers longer; it is what
the author asked for, and what their own guide says.

### D-255 — A comic page is told panel by panel · Accepted

**Asked 2026-12-27**: films from wide pictures, from manhwa and manga pages, and
from both together, each directed the way an editor who knows that kind of picture
would do it.

**Measured first.** All 756 pictures of one long story were looked
at and written down before there was a finder: 645 are one drawing, 111 are a page,
nearly all of two or three panels. 0.1.40 knew only that there was a level gutter
somewhere, and only in a narrow picture. On a page it went to one face, or to the
middle, which is a gutter, and a line about three people showed one of them.

**The panels** (`core::panels`). A page is cut by straight lines, each from one
side of what it cuts to the other: rows, columns, a slant, and again inside what is
left. The lines are looked for and not the boxes, because windows, signs and status
screens are boxes too. A line is a gutter when it is one shade and one thickness
all the way and has another drawing on its other side; a dark one has to be without
a break, because every door and shelf is a dark line. What is not sure is one
picture, as before. It works on the grey picture that is read for lettering anyway,
in sums, products and square roots, so it is the same on every machine and needs no
kit.

Tuned on 286 of the pictures and then run once on the other 470:

| | one drawing, left whole | a page, cut exactly right |
|---|---|---|
| tuned on | 263 of 263 | 22 of 23 |
| not seen before | 382 of 382 | 82 of 88 |
| not seen before, after more work | 382 of 382 | 86 of 88 |

The last row is no longer unseen. One label was wrong and the finder right: two
panels with a hairline between them. A page that is missed is filmed as one picture.

**The way through a page** (`core::tour`). From one panel to the next in the order
they are read, each shown whole, or closer when nobody's head and nothing written
is cut by that.

- **It is there as the next thing is said**, near where the panel before has had
  its share of the line; a panel with a lot to read has a larger share. (It set off
  then, until D-256.)
  Which words name which panel nobody knows. On 65 of the pages the line goes
  through them in their order, and it was worked out by hand where: on the 44 of
  those that nothing was tuned on, the panel that is told is lit 86% of the time.
  On the other 46 the line names them in another order or all at once, and no
  timing would be right.
- **It slides along a row and down a column, and cuts to the next row.** A slide
  from corner to corner passes over panels that are not next.
- **A line too short for every panel** gets the rows, or the page. A page is told by
  its panels when there are 1.1 seconds for each; in the finished films the shortest
  had 0.9.
- **The voice decides.** The way is planned from an estimate; when the real length
  is there, every panel keeps its place in it and none is dropped.
- It may begin with the whole page. It does not end with it, though a published
  system does (Cao et al., TMM 2016): here that takes the light off the last panel
  while it is told.

**The panel being told is lit** (`media::light`), and the others are at 45%, along
their own edges. The blurred copy beside a page stays as dark all the time: there
are faces in it. No depth in a page, and none across the edge of a picture that is
laid over a drawing (`core::inset`): a gutter that bends is seen at once.

**What the pictures are is asked** (`artwork: auto | landscape | manhwa | manga`,
`--artwork`, and under the camera in the window). `auto` looks at every picture and
takes a page for one only where there is no doubt. `manhwa` and `manga` say that
they are pages, which lets a fainter gutter count, and which way they are read:
nothing in a picture says that, so it is never guessed. `landscape` shows every
picture as one scene. Only the Recap camera; it is not the shape of the film, which
is `aspect`.

**Captions keep off writing and then off faces.** 0.1.40 moved them away from a sign
wherever that put them, which could be a face. Where they go is now worked out along
the whole shot: clear of what is written first, then where they cover least of
anybody's face, and never away from a face alone, because a caption that jumps for a
chin is worse than one on it. No gutter
goes through them while a panel is told, and what is written in that panel is not
under them. With `episode` and `follow` some scenes are captioned elsewhere than
before, with either camera.

**Glued sentences.** 43 of the scripts have *"he said.Then"*. The voice and the
captions were right about them already; the camera took such a pair for one
sentence, and does not now. A quotation that ends on a dash keeps its closing mark.

**On whole films**, all four made from nothing with the Kokoro voice, at 1080p, by
0.1.40 and by this:

| | 6 wide | 6 mixed | 184 of the story | the other 572 |
|---|---|---|---|---|
| length | 0:29 | 0:33 | 15:05 | 47:32 |
| pages in it, as written down by hand | 0 | 1 | 28 | 83 |
| told part by part, by 0.1.40 | 0 | 0 | 0 | 0 |
| told part by part | 0 | 1 | 24 | 80 |
| shown whole, for a short line | 0 | 0 | 2 | 1 |
| filmed as one picture | 0 | 0 | 2 | 2 |
| one drawing taken for a page | 0 | 0 | 0 | 0 |
| made from nothing, seconds, before and now | 22, 20 | 21, 21 | 365, 364 | 1320, 1085 |
| peak memory, MB, before and now | 2701, 3033 | 2885, 4119 | 4250, 4494 | 4583, 4613 |

The times are of one run each on a machine that was doing other things, before
D-256, and say only that it is not slower. A second run draws nothing and is the same film, byte
for byte.

Every page was looked at as a strip of frames, all 107 of them: none is told in
the wrong order.

**Found by a second pair of eyes**, each with a case that showed it, and fixed: a
line that had time for three panels but not for the ways between them showed the
whole page and not its rows; a panel at the edge of the frame had a faint dark line
along that edge; and the log had the times that were planned, not the film's.

**A film that crops keeps the people** (`core::keep`). With `fit: crop` the same was
cut from both sides, and a picture as wide as an old television lost the top eighth
of it, with the heads: 8 scenes of 48 in a test of wide pictures. Under Recap, where
the kit saw somebody, the part that stays is the one with the heads in it, then the
writing, and no further from the middle than that takes. Classic, and every film
that does not crop, is drawn as it was, and keyed as it was.

**Captions over writing did not get better on these films.** A text reader that is
not ours, run on the pictures behind every caption of the two long ones, found
writing under 20 of 1345 where 0.1.40 had 18 of 1349: labels and signs too small, or too
odd, for the finder to see.

**Checked by** `media/tests/page.rs` on decoded frames, by gate 4j, which renders
one page the four ways, and by the window's own script.

**Not done.** The order is always the page's, never the line's. A single large figure
on a glowing ball is not found as writing, and a caption can lie on it. Lettering
that is found where there is none lifts a caption for nothing. A page whose panels
overlap, or have no gutter and no line between them, is one picture. Pages with
more than twelve panels are one picture, and with more than six are told by rows.
Real manga was not at hand: right to left was checked on made pages, and on these
read from the other side. In a picture with writing at the top and at the foot a
caption still lies on some of it. No model that finds panels was taken: the good ones
may not be shipped, and four pages of 111 are all the others could add here.

### D-256 — The camera is there as the words begin, and goes into a small picture laid over a drawing · Accepted

**Asked 2026-12-27**, with a recap film as the example: how does that one move over
its pictures?

**Measured**, on twenty minutes of it, frame by frame: 319 shots of 3.7 seconds in
the middle, nearly all plain cuts. 117 of them have a quick move inside, of 0.57
seconds in the middle, and between those the picture creeps closer by about 1.5% a
second. Two things it does were not done here.

**It arrives on the word.** Its quick moves *end* 0.07 seconds before a new caption
in the middle, and more than half of them end within 0.15 seconds of one; one in
five begins that close to one. A camera that sets off when a phrase ends gets to the
next panel while that is already being told. Ours did: on 50 panels of the pages
that nothing was tuned on, whose first word was found by hand, it was there 0.56
seconds after that word in the middle, and more than half a second late at 27.

So the way to a panel is now over the last words of the one before (`Tour::meets`),
and somewhat quicker. On the same 50 it is there 0.17 seconds *before* the word in
the middle, and more than half a second late at 12. What is left is mostly not
knowing which words name which panel: at 14 it is more than half a second early,
where it was at 4. The light goes over on the way and is there with the camera, so
the panel that is told is lit for as much of the time as before, 86%.

**It goes into the small picture.** A comic shows a hand, a face or the thing that is
being talked about in a small picture laid over the drawing. The example shows all
of it, and half-way through the line goes into the small one. Here they were only
kept from being cut (`core::inset`), and the line spoke of what nobody could make
out. Of 28 lines over such pictures, 20 speak of it in their second half.

Now a drawing with one of them is shown whole, and the camera is at the small one as
the line goes on after a pause (`ShotKind::Inset`): all of it, up to 2.6 times as
close, from a little further back when that keeps the face beside it whole. From
seven seconds on it may come out again. It does not wear out as other shots do,
because it is the picture's own, like a page.

**Which one is gone to** is decided by where it is: the only one, in a corner, and
between 0.18 and 0.6 of the picture both ways. Over the 756 pictures that has 21 of
the 51 that have one, 10 of 24 in the half it was made on and 11 of 27 in the other,
and four others: three signs and a calendar, which their lines are about. The rest
are filmed as before. In the two long films 22 scenes got one, and all of them were
looked at. Not in a line under three seconds, not when somebody outside it thinks or
says something in the drawing, and not with `artwork: landscape`, or in a panel of a
page.

**Pictures that are one drawing did not change**: the film of six wide ones used
every scene it had already drawn.

**Not taken from it.** Its pictures creep closer all the time; ours by 0.7% to 1.2% a
second, and less over something to read, which is as it was decided (D-254). It
leaves the panels beside the told one as bright as that, and the blurred copy beside
a picture too. It moves a second time in six shots of 319, so a second look at a
drawing is not missing here.

**Checked by** tests of where the camera is when a sentence begins, that a small
picture is whole for as long as the camera is there, and of what it does not come
before; and on the pictures.

**Not done.** 30 of the 51 are not found, or not alone in a corner, or too small. When
the line speaks of the small picture first, the camera is there late. In a corner at
the foot a caption can lie on the edge of it.

### D-257 — A picture's own number decides its scene, and the window shows the picture that is there · Accepted

**Reported 2026-12-28**: *"some image are getting jumbled up, like image one is
showing in at the place of image 4."*

**The films were right.** Every scene of the author's four last films was compared
with the project's pictures: each shows its own. So were three films made with
0.1.41, frame by frame. What was wrong was the project before it was rendered, and
the window's picture of it. Both were reproduced on 0.1.41 first.

**1. An import moved a picture to the next free scene.** With scenes 1 to 3 done and
4 waiting, a new `1.png` was put on scene 4, and the summary said it had been added.
D-236 believed the numbers in a drop only when every one of them fitted, and took the
order otherwise, so one odd file moved all that came after it: a picture made again,
one with no number, two with the same number, a gap in an empty project, or a name
like `scene_4.png`. Several dropped on a row went down in the order the file manager
handed them over, which on Windows begins with the one under the pointer.

Now a number that is believed is never moved on. The picture goes to the scene its
number names; if that scene has another one it is **not added**, and the summary says
which. The window then offers *Replace* for those, as one change with one Undo and
the old ones in `removed/`; the command line has `still add --replace`. `scene_4.png`
and `Image 4.png` are numbers too. `IMG_0004.jpg` is not: that is a camera counting.
Several dropped on a row go down in the order of their names, and by their numbers
when the lowest is the row they were put on.

A second batch that starts again from 1 cannot be told from the first one made anew.
It is still added at the end when no scene is waiting, as it was. While scenes wait,
guessing wrong puts pictures on the wrong lines, so it is said instead. That
replaces D-236's rule, and the test that asked for it: `a_second_batch_that_counts_
from_one_is_appended` is now two tests, one for each case.

**2. The window went on showing the picture before.** A move, a swap, a replacement
and an Undo all leave another picture under the same file name, and a webview keeps
what it has for an address. The film had picture 1 and the row showed picture 4. The
address now carries what is different about the file: its length, the moment it was
written, and on a Mac its own number on the disk.

**Checked by** six hundred random drops on half-done projects (no scene is given a
picture numbered for another, nothing that was there changes, every file is
accounted for), and one table of drops, `app/tests/drops.json`, that both the
program and the window's label are held to: what it says while pictures are held
over it is what letting go does. Each rule was taken out again, and a test failed.

**Not done.** Files put into the folder by hand are read as they are named: `1.png`
beside `001.txt` is two scenes. Taking a scene out still renumbers the ones after it,
so pictures made for the old numbers no longer fit; nothing can see that.

### D-258 — Captions that pop in and pop out, and a preview that plays them · Accepted

**Reported 2026-12-28**: *"there is no good subtitle like pop in or out."*

There were two looks that said they popped, and they went from 115% to 100% of their
size in four frames, which nobody sees. Nothing had a way out at all: every caption
was there until the next one was.

**What others do**, read before anything was drawn. The components people copy
(Remotion's *Popping Word Captions* and its TikTok template) set a few heavy words
with a thick black edge, come up from about 80% in four or five frames, light the
word being said, and just stop. The curve in common use for a spring goes past the
end by about a tenth and comes back in a quarter of a second. Way out: shorter than
the way in, faster and faster, with no spring. CapCut keeps *In* and *Out* as
separate choices. Two things argue the other way, and are why one of the six is
quiet: a study of highlighted captions (arXiv 2307.05870) found most people would
rather have plain ones for a story, and the author's own example film does not
animate its captions at all. How much longer people watch because of any of this is
claimed in many places and shown in none we found, so it is not claimed here.

**Six looks.**

| | |
|---|---|
| `bounce` | up to four white capitals spring up together; the word being said is yellow and hops |
| `wordpop` | each word springs up as it is said; then the line pops away |
| `comic` | yellow comic lettering (Bangers) at a slant, with a hard shadow, for manga and manhwa |
| `bubble` | a white speech balloon up out of the foot of the frame and back; the word said is red |
| `slam` | a red word or two at a time, very large, landing from twice the size |
| `float` | whole phrases that rise and fade in, and float off as they fade out |

They start from about half size and go past it by five to fifteen hundredths, so it
is seen at 30 frames a second.

All of them keep off writing in the picture (D-248), and what they keep off with is
all of what is drawn: the hop, both ends of the slant, and the box. At first it was
the words alone, and on a page of the author's own the box of `bubble` was over the
tops of the letters that its words had moved up for.

**A caption arrives and leaves inside its own time** (`Pose`, `Highlight::arriving`,
`Highlight::leaving`). It is on its way in on its first frame and on its way out on
its last, and the next one's first is the frame after, so two are never up at once
and there is no hole between them. The way out takes about a tenth of a second, and
never more than a third of the time the last word is up: a word said quickly is
read, not swallowed.

**The line is set once, at its full size, and that picture is moved.** The looks
before these set the type again at every size, which rounds each letter to its own
pixel: over a twentieth that is not seen, over half it shakes. Averaging is by how
solid each pixel is, or every letter would get a dark edge.

**The looks that were there did not change by a pixel**, nor did their cache keys:
5,280 lines of them, in three shapes, at three frame rates and two sizes, compared
with the version before. It caught one thing. An old pop is left on its last frame,
seven parts in ten thousand too large, because nothing was drawn after it. That was
put right by accident, and is put back: a film already made has it so.

**The window plays the look that is chosen.** Its preview was one still frame, and a
look chosen for how it moves cannot be chosen from that. It is the film's own
pictures on the film's own frames, with Pause beside it, and it stands still where
the system asks for less motion.

**Checked by** tests of each of the above, of the preview against the film on every
frame where one changes, for all 28 looks, and by eye on the author's pages, in
three shapes and in Hindi.

**Not done.** `comic`'s lettering has no Devanagari, so Hindi is set in Noto there,
slanted. The preview's words are timed by their length, not by a voice. The words
that matter in a line are not picked out by size or colour: nothing here knows which
those are.

### D-259 — A camera that tells the story plainly, and subtitles that show who is talking · Accepted

**Asked for 2026-12-28**, with a film to make it like: *"add theme and effect like
how this video made, make sure to analyse the entire video."*

**The film was measured, all of it**: 10,500 seconds, 315,000 frames, about 2,535
cuts, and every caption in it read. There was no sound in the file.

| | |
|---|---|
| cuts | half of the shots are shorter than 4.0 s; 96 in 100 are plain cuts |
| every picture | comes 1.5% closer in a second, evenly, from the first frame to the last; it never goes out again |
| a picture that is not wide | on the middle of itself, very large and out of focus, which stays where it is while the picture moves |
| a tall one | shown from the feet up to the face in two seconds |
| two panels | slide by 0.16 of the frame in half a second, as the second is told |
| a small picture on a drawing | one quick push into it |
| the other 4 in 100 | both pictures go across together (10 frames), through black (4 frames of it and 15 of light), a white flash, a picture that drops into place, one that swells, one that shakes |
| colour | the picture's own: no grade, no dark corners |
| captions | one line of capitals, still; white for what is said in quotation marks and yellow for the rest; 4 words and 22 letters at the median, 1.1 s, no gap between two |

What it does is little, and what makes it work is how seldom it does more. That is
also what D-249 and D-254 learned from the author's own complaints: effects on every
cut look like a machine made them.

**`camera: story`** is a third camera, beside `classic` and `recap`, not a change to
either. Recap films a picture as a scene; this one turns the page. All of the table
above is in `core::story`, decided for the whole film before anything is rendered.

**When it does more is decided by the line** (`core::shock`, `accent::moves_on`).
The editor of that film chose by hand, and which cuts were chosen cannot be read off
the words: a planner run over its captions found few of the same places. So nothing
is imitated there. An effect has to have a reason in the line: the story is somewhere
else, a long time has gone by, something goes off, somebody freezes, shouts or shakes.
A strong word is not enough: *would explode*, *the lake froze*, a spell with
*thunder* in its name and what somebody only says are none of them. The strongest
reason in a film is given its effect first and nothing else happens within four
scenes of it; two pictures that jump are twelve scenes apart, two fades through black
forty. On five scripts of 139 to 575 scenes that is 3 to 6 scenes in a hundred. The
log says which, and why. `--transitions off` leaves all of them out.

**A slide and a jump wait for the caption.** A caption that changes while a picture
slides is one change; a third of a second later it is two. When a caption changes is
known only once the line has been spoken, so a move that was planned within 0.35 s of
one is moved onto it then.

**The same picture for two scenes goes on from where it was**, so that the cut is not
seen.

**The background is worked out once for a scene** and every frame is laid over it. A
pixel at the picture's edge is as much picture as the picture covers of it while the
shutter is open: without that the edge crawls, because 1.5% in a second is a third of
a pixel a frame. It is drawn from the picture alone, so the canvas round the picture
is filled with the picture's own edge first, or that edge would have a dark line.

**`subtitles: dialogue`** is the 29th look (`core::dialogue`). It is told whose words
are whose by the quotation marks in the script. A quoted name (*they called it "the
long night"*) and a thought are the telling. A speech that is cut over several scenes
has a mark only in the first and the last, so up to eight scenes on either side are
read. A cue never has two voices in it, and *she said* between two speeches is up for
at least 0.45 s, taken from its neighbours. The letters are Noto Sans Black, which is
under the same licence as the other faces and is named in the notices. In Hindi it is
Noto Sans Devanagari, as in every other look.

**Nothing that is there changed.** The keys and the frames of `classic` and `recap`
and of the 28 looks are what they were, held by a Recap key taken from the code of
v0.1.42 and by whole films rendered by both.

**In the window** a project still opens on Recap when it never chose (D-226), and one
that names `story` opens on that. Under Story the Output screen offers the dialogue
subtitles with one press, because the two are chosen on two screens.

**Checked by** tests of each rule, on the plan and on rendered frames. Twenty-nine of the
rules were taken out one at a time in a copy, and each time a test failed; three did
not at first, and the tests were made to see them.

And by a film of 575 scenes on 575 pictures of the author's: 88,137 frames, 41 ms from
what was expected, made again from its cache in 26 seconds with the same bytes. A film
that was killed 23 times on the way, over 12 rounds, came out as the one that was not.

**Not done.** No depth in Story pictures: that film has none. The end of the film is a
cut, as it is there. Nobody is told apart by voice or by name: a second speaker is
white as well.
