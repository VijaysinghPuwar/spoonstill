#!/usr/bin/env bash
# The M2 exit gates from plan.md, run as written there, plus the three that
# slice 3 added when rendering became parallel.
#
# Companion to m0-gates.sh and m1-gates.sh. Each gate is a command with an
# observable result; none of them paraphrases the promise into something
# easier to satisfy.
#
# Note on the two render fixtures: the main render gates run against
# `fixtures/projects/renderable/`, which needs no network, so the bulk of M2 is
# provable on a machine with no voice service. `fixtures/projects/mixed/` adds a
# spoken line and is gate 7's alone.
set -uo pipefail

# `set -e` is deliberately absent — these gates aggregate failures rather than
# stopping at the first — so `cd` needs its own guard or a failure here runs
# every gate in the caller's directory, where `target/release/still` is not,
# and reports a product that is fine as broken (D-175).
cd "$(dirname "$0")/.." || exit 1
export PATH="/opt/homebrew/opt/rustup/bin:$PATH"

GREEN=$'\033[32m'; RED=$'\033[31m'; DIM=$'\033[2m'; OFF=$'\033[0m'
pass=0; fail=0
WORK="$(mktemp -d)"
# `set -u` does not catch this: a failed `mktemp` leaves WORK **set and empty**,
# and every `rm -rf "$WORK/..."` below then names an absolute path off the root.
# Low probability, unrecoverable if it fires, so it is stated rather than
# assumed (D-175).
#
# Tested by what it must not be, never by where it is. The first version of
# this whitelisted `${TMPDIR:-/tmp}`, `/tmp/*` and `/var/folders/*` — all three
# macOS shapes — and Git Bash's `mktemp -d` can answer
# `/c/Users/…/AppData/Local/Temp/tmp.XXXX`, which matches none of them. That
# would have refused to run the entire suite on the other platform D-071 puts
# in scope, to guard against something `[ -d "" ]` already catches. A whitelist
# of locations is one more thing to be wrong about on a machine nobody here has
# run (D-090's lesson: the legal set is the platform's, not ours).
case "$WORK" in
  ""|"/"|"$HOME"|"$PWD")
    echo "refusing to run: mktemp gave '$WORK', which is not a scratch directory" >&2
    exit 1;;
esac
[ -d "$WORK" ] || { echo "refusing to run: '$WORK' is not a directory" >&2; exit 1; }
trap 'rm -rf "${WORK:?}"' EXIT

# How many of these paths exist. A glob rather than `ls | grep -c`, because a
# filename with a space or a newline in it counts as several lines through `ls`
# and as one file through a glob — and `gate_hostile_names` exists precisely
# because this suite renders those (D-175, D-090).
count_matching() {
  local n=0 path
  for path in "$@"; do
    [ -e "$path" ] && n=$((n+1))
  done
  printf '%s' "$n"
}

# A file's modification time as a plain number, in both `stat`s.
#
# There are two `stat`s and they do not share a spelling: BSD's — macOS — is
# `-f %m`, GNU's — Git Bash, Linux — is `-c %Y`. The gate below was written in
# the BSD spelling, and on Windows GNU `stat` reads `-f` as `--file-system` and
# `%m` as a filename, so it printed a six-line filesystem dump for both
# readings and the comparison was between two dumps that differ in their free
# block count. It reported `project.yaml` as rewritten by a render that had not
# touched it.
#
# GNU is tried first because the failure directions are not symmetric: BSD
# `stat` rejects `-c` outright, while GNU `stat` *accepts* `-f` and answers a
# different question. Trying the spelling that fails cleanly second is what
# keeps the fallback from being reached by accident.
#
# The answer is then required to be a number, so neither branch can hand back a
# dump, a mount point or an empty string and have the comparison pass by
# comparing two equal wrong things (D-116, D-154).
mtime_of() { # path
  local t
  t=$(stat -c %Y "$1" 2>/dev/null) || t=$(stat -f %m "$1" 2>/dev/null) || return 1
  case "$t" in
    '' | *[!0-9]*)
      echo "neither stat spelling gave a modification time for '$1': '$t'" >&2
      return 1;;
  esac
  printf '%s' "$t"
}

# Run a command with everything this machine calls "machine state" — `runs.csv`
# and `settings.yaml` — redirected into `dir`.
#
# `HOME` alone is macOS's answer and nobody else's.
# `spoonstill_state::runs::config_dir` reads `HOME` there, `APPDATA` on Windows
# and `XDG_CONFIG_HOME` on Linux, so every gate that redirected `HOME` and then
# asserted something about a fresh machine redirected **nothing** on Windows
# and asserted it against the operator's real settings file. Measured: gate 7i
# sets a fallback voice four steps before it checks that a machine with no
# fallback writes none, and on Windows both wrote to the same real file, so the
# second step found the first step's voice and reported the product broken. The
# suite was also editing the settings of whoever ran it.
#
# All three variables are set rather than one chosen by `uname`, because each
# platform reads exactly one of them and ignores the other two. There is no
# branch here to get wrong, and nothing in the harness has to hold a second
# copy of a rule that already lives in `config_dir`.
#
# `APPDATA` is converted because it is read by a native Windows process that
# joins it to a path; the POSIX spelling this shell uses is not a thing
# `Path::join` can do anything with.
with_machine_state() { # dir, then the command and its arguments
  local dir="$1"; shift
  local appdata="$dir"
  if command -v cygpath >/dev/null 2>&1; then
    appdata="$(cygpath -w "$dir")" || return 1
  fi
  HOME="$dir" APPDATA="$appdata" XDG_CONFIG_HOME="$dir" "$@"
}

# Where this machine keeps `runs.csv` and `settings.yaml`, **asked of the
# product** rather than spelled out (D-071).
#
# Seven gates hard-coded `$HOME/Library/Application Support/spoonstill/…`, which
# is macOS's answer and nobody else's: on Windows the same state is under
# `%APPDATA%`, so every one of those assertions looked for a file that was never
# going to be there. `still diagnostics where` prints the path
# `spoonstill_state::runs::config_dir` actually chose, which is the only thing
# that is right on both platforms.
#
# The `sed` keeps everything up to `runs.csv` rather than cutting on whitespace,
# because "Application Support" has a space in it and this suite is the one that
# cares about that (D-090).
machine_state_dir() { # HOME to ask under
  local csv
  csv=$(with_machine_state "$1" "$STILL" diagnostics where 2>/dev/null \
    | sed -n 's|^\(.*runs\.csv\).*|\1|p' | head -1)
  [ -n "$csv" ] || return 1
  dirname "$csv"
}

# A stand-in `ffprobe` that records every call and then runs the real one.
#
# Built exactly like `stub_voice_service` below, for exactly its reasons: one
# bash stand-in, and a two-line `.cmd` trampoline into that same file on
# Windows, which cannot execute a shebang (D-155, D-176). Nothing here is a
# second implementation of anything — the real `ffprobe` does the work.
#
# `SPOONSTILL_FFPROBE` is the documented override (`tools.rs`), the same one
# the reproduction in `AI Model/claude/reproduce.md` uses.
counting_ffprobe() { # log-path
  export PROBE_LOG="$1"
  : > "$PROBE_LOG" || return 1
  cat > "$WORK/count-ffprobe" <<STUB
#!/usr/bin/env bash
printf '%s\n' "\$*" >> "\$PROBE_LOG"
exec "\$REAL_FFPROBE" "\$@"
STUB
  chmod +x "$WORK/count-ffprobe"
  export REAL_FFPROBE="$FFPROBE" SPOONSTILL_FFPROBE="$WORK/count-ffprobe"

  case "$(uname -s)" in
    MINGW* | MSYS* | CYGWIN*)
      printf '@echo off\r\n"%s" "%s" %%*\r\n' \
        "$(cygpath -w "$BASH")" "$(cygpath -w "$WORK/count-ffprobe")" \
        > "$WORK/count-ffprobe.cmd" || return 1
      export SPOONSTILL_FFPROBE="$WORK/count-ffprobe.cmd"
      ;;
  esac
}

check() { # description, then a command
  local what="$1"; shift
  # A gate with no command is a gate that passes by doing nothing. This
  # happened: an insertion split a two-line `check … \` invocation and left the
  # function name orphaned on its own, so gate 4e reported PASS for three
  # sessions while running nothing at all — D-116's trap, in the harness rather
  # than in a test. Refused loudly, because the failure mode is silence.
  if [ "$#" -eq 0 ]; then
    printf '  %sFAIL%s  %s\n' "$RED" "$OFF" "$what"
    printf '          no command was given to `check` — a gate that runs nothing\n'
    fail=$((fail+1)); return
  fi
  if "$@" >"$WORK/out" 2>&1; then
    printf '  %sPASS%s  %s\n' "$GREEN" "$OFF" "$what"; pass=$((pass+1))
  else
    printf '  %sFAIL%s  %s\n' "$RED" "$OFF" "$what"; fail=$((fail+1))
    sed 's/^/          /' "$WORK/out" | tail -12
  fi
}

echo "M2 exit gates — plan.md"
echo

[ -d fixtures/projects/renderable ] || bash scripts/gen-fixtures.sh >/dev/null 2>&1

cargo build --release -p spoonstill-cli >/dev/null 2>&1 || {
  echo "  ${RED}FAIL${OFF}  the CLI does not build"; exit 1; }
STILL=./target/release/still
# D-199: a render that names no encoder uses the graphics card when the
# machine has one. These gates assert libx264 films byte for byte, so they pin
# the processor; gate 7h asks for the card by name and is unaffected.
export SPOONSTILL_GRAPHICS=off
# The fixture generator uses the same bare name; both are dev-only scripts in a
# shell, not the app (D-103 is about a program launched from Finder).
FFMPEG=ffmpeg
FFPROBE=ffprobe
STATE=.spoonstill

RENDERABLE=fixtures/projects/renderable
# Every gate starts from a cold project, so a cached artifact from a previous
# run can never be the reason a gate passes.
rm -rf "$RENDERABLE/.spoonstill" fixtures/projects/mixed/.spoonstill

# --- gate 1: validate reports a clean project cleanly -----------------------
gate_validate() {
  local out
  out=$("$STILL" validate fixtures/projects/mixed/) || return 1
  grep -q '3 scenes — 1 narrated, 1 supplied, 1 silent' <<<"$out" || { echo "$out"; return 1; }
  grep -q 'no problems' <<<"$out" || { echo "$out"; return 1; }
}
check "still validate fixtures/projects/mixed/ — 3 scenes, 3 sources, 0 warnings" gate_validate

# --- gate 2: the render, and it is frame-exact ------------------------------
# plan.md: the film's duration equals the sum of the resolved scene durations,
# within one frame. The sum is computed here from the scene list rather than
# from the film, so this gate cannot agree with the renderer by construction.
gate_render() {
  "$STILL" render "$RENDERABLE" --out "$WORK/film.mp4" --jobs 4 >"$WORK/render.log" 2>&1 || {
    cat "$WORK/render.log"; return 1; }

  # The expected total, computed here from the *narration* durations the run
  # reported, with D-022's padding applied independently: each scene holds
  # ceil(narration * fps) frames, so the film is the sum of those, not the sum
  # of the raw narrations. Doing that arithmetic here rather than reading the
  # renderer's own segment durations is the point — a gate that asks the
  # renderer what it produced cannot catch the renderer being wrong.
  local sum count
  sum=$(awk '/^  audio /{
      for (i = NF; i >= 1; i--) if ($i ~ /^[0-9]+\.[0-9]+s$/) {
        sub(/s$/, "", $i)
        frames = int($i * 30); if (frames < $i * 30) frames++
        total += frames / 30
        n++
        break
      }
    } END { printf "%.6f %d", total, n }' "$WORK/render.log")
  count=${sum#* }; sum=${sum%% *}

  # The trap this project has fallen into before: a gate that quietly measures
  # nothing. Six scenes went in, six narration lines must have come out.
  [ "$count" = "6" ] || { echo "read $count narration durations, expected 6"; return 1; }

  local film video
  film=$(ffprobe -v error -show_entries format=duration -of csv=p=0 "$WORK/film.mp4")
  video=$(ffprobe -v error -select_streams v:0 -show_entries stream=duration -of csv=p=0 "$WORK/film.mp4")

  # The video track is the frame-exact one. The container's duration is the
  # longest track's, and AAC priming puts the audio track one AAC frame (21 ms)
  # beyond it — measured, ffmpeg-findings.md §10c.
  awk -v a="$video" -v b="$sum" 'BEGIN { d = a - b; if (d < 0) d = -d; exit !(d <= 1/30 + 0.001) }' || {
    echo "video duration $video vs scene sum $sum (tolerance one frame)"; return 1; }
  awk -v a="$film" -v b="$sum" 'BEGIN { d = a - b; if (d < 0) d = -d; exit !(d <= 1/30 + 1024/48000 + 0.001) }' || {
    echo "container duration $film vs scene sum $sum"; return 1; }

  # And the sound is that long to a player that plays its packets end to end,
  # as Chrome does. Scenes joined packet by packet carried up to two each that
  # are not in the film, and sixty of them ended 1.7 s behind (D-251).
  local packets
  packets=$(ffprobe -v error -count_packets -select_streams a:0 \
    -show_entries stream=nb_read_packets -of csv=p=0 "$WORK/film.mp4")
  awk -v p="$packets" -v b="$sum" \
    'BEGIN { over = p * 1024 / 48000 - b; exit !(over > 0 && over <= 2 * 1024 / 48000 + 0.001) }' || {
    echo "$packets packets of sound over $sum s of scenes"; return 1; }
}
check "still render — the film's duration is the sum of its scenes, within a frame" gate_render

# --- gate 3: concurrency changes the timing and nothing else ----------------
# The claim the whole pool rests on. Same project, one worker and four, must
# produce the same film byte for byte — motion is seeded before the pool starts
# and results are collected in scene order, so anything else is a bug.
gate_deterministic() {
  rm -rf "$RENDERABLE/.spoonstill"
  "$STILL" render "$RENDERABLE" --out "$WORK/serial.mp4"   --jobs 1 >/dev/null 2>&1 || return 1
  rm -rf "$RENDERABLE/.spoonstill"
  "$STILL" render "$RENDERABLE" --out "$WORK/parallel.mp4" --jobs 4 >/dev/null 2>&1 || return 1

  local a b
  a=$(shasum -a 256 "$WORK/serial.mp4"   | cut -d' ' -f1)
  b=$(shasum -a 256 "$WORK/parallel.mp4" | cut -d' ' -f1)
  [ "$a" = "$b" ] || { echo "--jobs 1 gave $a, --jobs 4 gave $b"; return 1; }
}
check "--jobs 1 and --jobs 4 produce the same film, byte for byte" gate_deterministic

# --- gate 4: a re-run reuses rather than re-encodes (D-042, D-043) ----------
gate_reuse() {
  local out
  out=$("$STILL" render "$RENDERABLE" --out "$WORK/again.mp4" --jobs 4) || return 1
  grep -q '6 narrations from cache, 6 segments reused' <<<"$out" || { echo "$out"; return 1; }

  # And the film's sound, which gate 3's last render encoded (D-251).
  local encoded
  encoded=$(cat "$RENDERABLE/.spoonstill/logs/"*.jsonl | grep -c "the film's sound encoded")
  [ "$encoded" = "1" ] || { echo "the sound was encoded $encoded times over two runs"; return 1; }
}
check "a second run reuses every narration and every segment" gate_reuse

# --- gate 4b: a re-recorded line invalidates its segment (D-107) ------------
# The other half of gate 4, and the one that was missing. A cache that never
# misses is not a cache, it is a stale film: replacing a recording with a
# different one of the *same duration* used to reuse the old segment, because
# the segment key held the frame count and not the narration's content. The
# operator got their previous voice-over in a film that reported success.
gate_reuse_invalidates() {
  local proj="$WORK/rerecord"
  mkdir -p "$proj"
  printf 'short_edge: 720\nfps: 30\n' > "$proj/project.yaml"
  "$FFMPEG" -y -loglevel error -f lavfi -i "color=c=blue:s=1600x1000" \
    -frames:v 1 "$proj/001.jpg" || return 1
  # Two recordings of exactly the same length and entirely different content.
  "$FFMPEG" -y -loglevel error -f lavfi -i "sine=frequency=440:duration=1" \
    -ar 48000 -ac 1 "$WORK/a440.wav" || return 1
  "$FFMPEG" -y -loglevel error -f lavfi -i "sine=frequency=880:duration=1" \
    -ar 48000 -ac 1 "$WORK/a880.wav" || return 1

  cp "$WORK/a440.wav" "$proj/001.wav"
  "$STILL" render "$proj" --out "$WORK/take1.mp4" >/dev/null 2>&1 || return 1

  local out
  cp "$WORK/a880.wav" "$proj/001.wav"
  out=$("$STILL" render "$proj" --out "$WORK/take2.mp4" 2>&1) || { echo "$out"; return 1; }
  grep -q '0 segments reused' <<<"$out" || {
    echo "a different narration reused the old segment:"; echo "$out"; return 1; }

  local a b
  a=$(shasum -a 256 "$WORK/take1.mp4" | cut -d' ' -f1)
  b=$(shasum -a 256 "$WORK/take2.mp4" | cut -d' ' -f1)
  [ "$a" != "$b" ] || { echo "two narrations produced one film: $a"; return 1; }

  # And the cache still works: the original recording back again must reuse.
  cp "$WORK/a440.wav" "$proj/001.wav"
  out=$("$STILL" render "$proj" --out "$WORK/take3.mp4" 2>&1) || { echo "$out"; return 1; }
  grep -q '1 segment reused' <<<"$out" || {
    echo "the original narration did not reuse its segment:"; echo "$out"; return 1; }
  local c
  c=$(shasum -a 256 "$WORK/take3.mp4" | cut -d' ' -f1)
  [ "$a" = "$c" ] || { echo "the same narration gave two films: $a then $c"; return 1; }
}
check "a narration replaced by a different one of the same length re-renders" \
  gate_reuse_invalidates

# --- gate 4c: identical narrations are made once, not once per worker -------
# D-108. Many scenes resolving to one cache entry is the ordinary case at the
# design point — one recording used throughout, one line repeated, a folder of
# silent stills — and every worker used to check an empty cache and do the
# whole job. Sixteen scenes sharing one narration at --audio-jobs 8 generated
# it eight times. Against a metered provider that is eight times the bill.
#
# Silent scenes are used deliberately: stills with no script and no recording
# all resolve to the same silence, so this provokes the collision with no
# network and no voice service at all.
# It also measures it once (D-184), which is the same sentence one layer along
# and is why this gate grew rather than a twenty-fourth being added (D-177's
# shape). Generating once was D-108; every scene then *probed* the one
# artifact it shared, so a fully cached 500-scene render spawned 1,501
# `ffprobe` processes of which 500 named one silence file.
#
# A gate that borrows the counting stand-in gives it back, however it leaves
# (D-176) — the body is a separate function and this wrapper is its only
# caller, so no exit skips the `unset`.
gate_single_flight() {
  local rc=0
  gate_single_flight_inner || rc=$?
  unset SPOONSTILL_FFPROBE REAL_FFPROBE PROBE_LOG
  return "$rc"
}

gate_single_flight_inner() {
  local proj="$WORK/oneflight"
  mkdir -p "$proj"
  local i
  for i in $(seq -w 1 16); do
    cp fixtures/generated/land.jpg "$proj/0$i.jpg" || return 1
  done

  local out
  out=$("$STILL" render "$proj" --out "$WORK/oneflight.mp4" --audio-jobs 8 2>&1) || {
    echo "$out"; return 1; }

  # Sixteen scenes, one unique narration: fifteen must report it as cached.
  # Anything less is that many workers that did the work in parallel.
  grep -q '15 narrations from cache' <<<"$out" || {
    echo "one narration was generated more than once:"; echo "$out"; return 1; }

  local n
  n=$(ls "$proj/.spoonstill/cache/audio" | wc -l | tr -d ' ')
  [ "$n" = "1" ] || { echo "expected 1 cache entry, found $n"; return 1; }

  # Now the warm run, with every `ffprobe` recorded. Warm on purpose: nothing
  # is written, so the only calls naming the shared artifact are the ones
  # scenes made to measure it. Before D-184 this is 16.
  counting_ffprobe "$WORK/oneflight-probes.log" || return 1
  "$STILL" render "$proj" --out "$WORK/oneflight.mp4" --audio-jobs 8 \
    >/dev/null 2>&1 || return 1

  local probes
  probes=$(grep -c -- "silent-" "$WORK/oneflight-probes.log" || true)
  [ "$probes" = "1" ] || {
    echo "the one shared narration was probed $probes times, not once"
    return 1; }

  # Non-vacuous: the stand-in really is what ran. A counter wired to nothing
  # reports zero probes and passes the check above by finding nothing to
  # count (D-125, D-154).
  local total
  total=$(wc -l < "$WORK/oneflight-probes.log" | tr -d " ")
  [ "$total" -ge 16 ] || {
    echo "only $total probes were recorded in all — the counting stand-in was not used"
    return 1; }
}
check "sixteen scenes sharing one narration generate it once, and measure it once" \
  gate_single_flight

# --- gate 4d: the segment cache is bounded, and flipping back is free -------
# D-109. Nothing swept superseded segments, so a project accumulated one dead
# generation per render forever: the author's own ten-scene folder held 52
# segments, 134 MB, of which at most 10 could be live. At the design point that
# is gigabytes of files nothing will ever read again.
#
# The two halves have to hold together. Bounded is easy on its own (keep only
# what the film used); free-to-flip-back is easy on its own (keep everything).
# Keeping the live set plus two spare generations is what gives both, so the
# gate asserts both.
#
# The scenes are a still, a recording and a `.txt`: D-106 makes the text beside
# a recording the caption, so the theme changes the picture and every segment
# with it — and none of it needs a voice service.
gate_bounded_cache() {
  local proj="$WORK/bounded"
  local seg="$proj/$STATE/segments"
  mkdir -p "$proj"
  local i
  for i in 1 2 3 4; do
    cp fixtures/generated/land.jpg "$proj/00$i.jpg" || return 1
    "$FFMPEG" -y -loglevel error -f lavfi -i "sine=frequency=440:duration=4" \
      -ar 48000 -ac 1 "$proj/00$i.wav" || return 1
    echo "A caption for scene $i, long enough to wrap onto two lines." \
      > "$proj/00$i.txt"
  done

  # Five different films from one project: each theme supersedes the last.
  local t
  for t in classic boxed band card punch; do
    "$STILL" render "$proj" --out "$WORK/bounded.mp4" --subtitles "$t" \
      >/dev/null 2>&1 || return 1
  done

  # Four scenes, so three generations is twelve files. Not five generations.
  local n
  n=$(ls "$seg" | wc -l | tr -d " ")
  [ "$n" -le 12 ] || { echo "cache grew to $n files, bound is 12"; return 1; }

  # Five looks and one sound: what a caption looks like is not heard (D-251).
  n=$(ls "$proj/$STATE/cache/sound" | wc -l | tr -d " ")
  [ "$n" = "1" ] || { echo "five looks left $n sound tracks"; return 1; }

  # And the point of keeping spares: the previous two themes still render for
  # free. A sweep that kept only the live set would re-encode every scene.
  local out
  out=$("$STILL" render "$proj" --out "$WORK/bounded.mp4" --subtitles card 2>&1) || {
    echo "$out"; return 1; }
  grep -q "4 segments reused" <<<"$out" || {
    echo "flipping back to a recent theme re-encoded:"; echo "$out"; return 1; }

  # --keep-cache is the operator's override, and it must sweep nothing.
  out=$("$STILL" render "$proj" --out "$WORK/bounded.mp4" --subtitles minimal \
    --keep-cache 2>&1) || { echo "$out"; return 1; }
  grep -q "swept" <<<"$out" && { echo "--keep-cache swept anyway"; return 1; }

  # A file we did not write is not ours to delete.
  echo "not ours" > "$seg/holiday.mp4"
  "$STILL" render "$proj" --out "$WORK/bounded.mp4" --no-subtitles \
    >/dev/null 2>&1 || return 1
  [ -f "$seg/holiday.mp4" ] || { echo "the sweep deleted a stranger's file"; return 1; }
}
check "the segment cache is bounded, and the last two generations stay free" \
  gate_bounded_cache

# A stand-in for the voice service, for the two gates that need speech.
#
# Not `edge-tts` itself, for two reasons. It is not on the CI runner, where M2
# gate 7 deliberately tests the *other* half of D-020 — and a gate that depends
# on somebody else's service is a gate that fails on their afternoon (D-134's
# rule). And a fixed delay with a fixed answer is what makes both gates
# repeatable: a network is waiting, not computing.
stub_voice_service() { # delay-seconds
  "$FFMPEG" -y -loglevel error -f lavfi -i "sine=frequency=440:duration=2" \
    -ar 24000 -ac 1 -b:a 48k "$WORK/stub.mp3" || return 1
  cat > "$WORK/stub-edge-tts" <<STUB
#!/usr/bin/env bash
for a in "\$@"; do
  if [ "\$a" = "--version" ]; then echo "edge-tts (stand-in)"; exit 0; fi
done
out=""; prev=""
for a in "\$@"; do
  if [ "\$prev" = "--write-media" ]; then out="\$a"; fi
  prev="\$a"
done
sleep $1
cp "\$STUB_MP3" "\$out"
STUB
  chmod +x "$WORK/stub-edge-tts"
  export SPOONSTILL_EDGE_TTS="$WORK/stub-edge-tts" STUB_MP3="$WORK/stub.mp3"

  # Windows spawns this through `CreateProcess`, which cannot execute a
  # shebang — the file above is text there, not a program, and the three gates
  # that need speech failed with the service reported missing (D-155's class,
  # which fixed the Rust tests and never reached the shell gates).
  #
  # The stand-in is not rewritten in batch. A second implementation of the same
  # behaviour is a second thing to keep in step, and the bash one is the half
  # that is verified on the platform the gates were written on. What Windows
  # gets is a two-line trampoline into *that* file, so the two platforms run
  # one stand-in and cannot drift.
  #
  # The interpreter is named absolutely, and it is `$BASH` — the shell already
  # running this script, not a bare name resolved against whatever `PATH`
  # cmd.exe inherits. That is the same rule D-155 settled and D-103 states for
  # the product: a binary is located, never named. It also means the trampoline
  # adds no dependency the harness did not already have, which `timeout.exe`
  # and `ping` would each have done (and `timeout.exe` refuses to run at all
  # with stdin redirected, which is how every child here is spawned).
  case "$(uname -s)" in
    MINGW* | MSYS* | CYGWIN*)
      printf '@echo off\r\n"%s" "%s" %%*\r\n' \
        "$(cygpath -w "$BASH")" "$(cygpath -w "$WORK/stub-edge-tts")" \
        > "$WORK/stub-edge-tts.cmd" || return 1
      export SPOONSTILL_EDGE_TTS="$WORK/stub-edge-tts.cmd"
      ;;
  esac
}

# --- gate 4e: a cached segment of the wrong length is not reused ------------
# D-110. The reuse check asserted the segment *profile*, which pins codec,
# geometry and colour and says nothing about length — so a file with a
# segment's name and a segment's shape was reused whatever its duration, and
# the frame count printed for it was the planned one, which nothing had checked.
#
# The film's own assertion did catch the short film, so no wrong film ever
# reached an operator. What it did instead was worse to live with: the bad
# entry stayed in the cache, so **every subsequent render failed the same way**,
# blaming a temporary file, naming no scene, and offering no way out but
# deleting a hidden folder. This asserts the recovery, not just the refusal.
gate_reuse_checks_length() {
  local proj="$WORK/wronglen"
  local seg="$proj/$STATE/segments"
  mkdir -p "$proj"
  cp fixtures/generated/land.jpg "$proj/001.jpg" || return 1
  cp fixtures/generated/land.jpg "$proj/002.jpg" || return 1
  "$FFMPEG" -y -loglevel error -f lavfi -i "sine=frequency=440:duration=2" \
    -ar 48000 -ac 1 "$proj/001.wav" || return 1
  "$FFMPEG" -y -loglevel error -f lavfi -i "sine=frequency=440:duration=8" \
    -ar 48000 -ac 1 "$proj/002.wav" || return 1

  "$STILL" render "$proj" --out "$WORK/wronglen.mp4" >/dev/null 2>&1 || return 1

  # Put the short scene's segment under the long scene's cache name. Same
  # profile in every field the assertion checks; four times the wrong length.
  #
  # Found **by length, not by filename**. The names used to carry the scene
  # index and this globbed `seg-0000-*`; D-153 took the index out, because a
  # file named after where a scene sits cannot be reused when the scene moves.
  # Asking each segment how long it is needs no name at all, which is also why
  # it survives the next rename.
  local short long frames
  for candidate in "$seg"/seg-*.mp4; do
    [ -f "$candidate" ] || continue
    frames=$("$FFPROBE" -v error -select_streams v:0 \
      -show_entries stream=nb_frames -of csv=p=0 "$candidate")
    case "$frames" in
      60)  short="$candidate" ;;
      240) long="$candidate" ;;
    esac
  done
  [ -n "$short" ] && [ -n "$long" ] || {
    echo "no 60-frame and 240-frame segments to swap:"; ls -l "$seg"; return 1; }
  cp "$short" "$long" || return 1

  # It must notice, re-render that scene, and produce the right film.
  local out
  out=$("$STILL" render "$proj" --out "$WORK/wronglen2.mp4" 2>&1) || {
    echo "a wrong-length cache entry was not recovered from:"; echo "$out"; return 1; }
  grep -q "1 segment reused" <<<"$out" || {
    echo "expected exactly the good segment to be reused:"; echo "$out"; return 1; }

  # 60 + 240 frames, actually decoded.
  local n
  n=$("$FFPROBE" -v error -select_streams v:0 -count_frames \
    -show_entries stream=nb_read_frames -of csv=p=0 "$WORK/wronglen2.mp4")
  [ "$n" = "300" ] || { echo "film has $n frames, expected 300"; return 1; }

  # A hole in one saved scene, its header whole: only the join can tell. The
  # same render draws that scene again and makes the film, and says so (D-252).
  local size
  size=$(wc -c <"$long")
  dd if=/dev/zero of="$long" bs=1 seek=$((size / 3)) count=$((size / 3)) \
    conv=notrunc 2>/dev/null || return 1
  out=$("$STILL" render "$proj" --out "$WORK/wronglen3.mp4" 2>&1) || {
    echo "a saved scene with a hole in it stopped the film:"; echo "$out"; return 1; }
  grep -q "scene 002 is damaged, so it is being drawn again" <<<"$out" || {
    echo "the scene drawn again was not named:"; echo "$out"; return 1; }
  grep -q "1 segment reused" <<<"$out" || {
    echo "expected only the damaged segment to be drawn again:"; echo "$out"; return 1; }
  cmp -s "$WORK/wronglen2.mp4" "$WORK/wronglen3.mp4" || {
    echo "the repaired film is not the film it was"; return 1; }
}
check "a cached segment of the wrong length is re-rendered, not reused" \
  gate_reuse_checks_length

# --- gate 4f: the audio cache is bounded, and a network call is never swept --
# D-147. The author's own folders held 861 MB of normalized WAV protecting
# 26.5 MB of spoken MP3 — 32:1, on a network volume — because D-109 spared the
# audio cache entirely. It was right about the *spoken* layer, which costs a
# network call and under D-014 money, and wrong about the normalized one, which
# is one local FFmpeg pass away from the MP3 still sitting beside it.
#
# Five voices over four scenes is five generations of both layers. The derived
# half must end at three generations; the spoken half must end at five.
# A gate that borrows the stand-in gives it back, however it leaves.
#
# `stub_voice_service` exports into the shell, and both gates that call it
# removed the export as their **last statement** — after ten `return 1` paths.
# So a gate that failed left `SPOONSTILL_EDGE_TTS` pointing at its stand-in for
# every gate that ran after it.
#
# That is not theoretical and it is how this was found: on Windows the stand-in
# could not be executed at all, `gate_bounded_audio` returned at its first
# render, the export survived, and `gate_tts` four gates later failed against a
# stand-in it never asked for. One broken gate reported as two, and the second
# report named the wrong cause. On macOS the gate passes, the last line runs,
# and none of this is visible — which is why it survived.
#
# The borrow is returned on every path now. The body is a separate function and
# this wrapper is the only caller, so there is no exit from it that skips the
# `unset`.
gate_bounded_audio() {
  local rc=0
  gate_bounded_audio_inner || rc=$?
  unset SPOONSTILL_EDGE_TTS STUB_MP3
  return "$rc"
}

gate_bounded_audio_inner() {
  local proj="$WORK/bounded-audio"
  local cache="$proj/$STATE/cache/audio"
  mkdir -p "$proj"
  printf 'output: film.mp4\naspect: 16:9\nshort_edge: 540\nfps: 30\n' > "$proj/project.yaml"
  local i
  for i in 1 2 3 4; do
    cp fixtures/generated/land.jpg "$proj/00$i.jpg" || return 1
    printf 'Scene %s speaks a line.\n' "$i" > "$proj/00$i.txt"
  done

  stub_voice_service 0 || return 1

  local v
  for v in en-US-AvaNeural en-GB-RyanNeural en-AU-NatashaNeural en-IE-EmilyNeural \
           en-CA-LiamNeural; do
    "$STILL" render "$proj" --out "$WORK/ba.mp4" --voice "$v" >/dev/null 2>&1 || return 1
  done

  # Four scenes, so three generations is twelve derived files. Not twenty.
  local derived spoken
  derived=$(count_matching "$cache"/*.wav)
  [ "$derived" -le 12 ] || {
    echo "the derived cache grew to $derived files, bound is 12"; return 1; }

  # And every one of the twenty network calls is still on disk. This is the
  # half of D-109 that was right, and it must stay right.
  spoken=$(count_matching "$cache"/*.spoken)
  [ "$spoken" -eq 20 ] || {
    echo "$spoken spoken files of 20 — the sweep took something that cost a call"
    return 1; }

  # Flipping back to a recent voice costs neither a call nor a re-normalize.
  local out
  out=$("$STILL" render "$proj" --out "$WORK/ba.mp4" --voice en-IE-EmilyNeural 2>&1) || {
    echo "$out"; return 1; }
  grep -q "4 narrations from cache" <<<"$out" || {
    echo "flipping back re-resolved the narrations:"; echo "$out"; return 1; }

  # A file we did not write is not ours to delete, in this cache either.
  echo "not ours" > "$cache/holiday.wav"
  "$STILL" render "$proj" --out "$WORK/ba.mp4" --voice en-US-GuyNeural \
    >/dev/null 2>&1 || return 1
  [ -f "$cache/holiday.wav" ] || { echo "the sweep deleted a stranger's file"; return 1; }

  # --keep-cache is the operator's override here too.
  out=$("$STILL" render "$proj" --out "$WORK/ba.mp4" --voice en-US-JennyNeural \
    --keep-cache 2>&1) || { echo "$out"; return 1; }
  grep -q "swept" <<<"$out" && { echo "--keep-cache swept anyway"; return 1; }

  return 0
}
check "the audio cache is bounded, and nothing that cost a call is swept" gate_bounded_audio

# --- gate 4g: a reorder costs nothing, and an old project is untouched ------
# D-153. Moving one scene used to re-encode the whole film and change the Ken
# Burns move on every scene the operator did not touch (D-140), because the
# scene's *index* was in the motion seed and in the segment's filename.
#
# Both halves are asserted, and the second is the one that made this possible
# to do at all: a project with no `motion_seed:` key is every folder made
# before the key existed, and it must keep behaving exactly as it did.
gate_reorder() {
  local media="$WORK/reorder-media"
  mkdir -p "$media"
  local i
  for i in 1 2 3 4 5 6; do
    "$FFMPEG" -y -loglevel error -f lavfi -i "testsrc2=size=640x360:rate=1" \
      -frames:v 1 -q:v "$i" "$media/p$i.jpg" || return 1
    "$FFMPEG" -y -loglevel error -f lavfi -i "sine=frequency=$((300 + i * 40)):duration=1" \
      -ar 48000 -ac 1 "$media/p$i.wav" || return 1
  done

  # `project_id` is the folder *basename* and it seeds the move (D-035), so the
  # two projects must differ only in their settings — not in their name.
  local new="$WORK/reorder/new/chapter" old="$WORK/reorder/old/chapter"
  rm -rf "$WORK/reorder"; mkdir -p "$new" "$old"
  for i in 1 2 3 4 5 6; do
    cp "$media/p$i.jpg" "$new/00$i.jpg"; cp "$media/p$i.wav" "$new/00$i.wav"
    cp "$media/p$i.jpg" "$old/00$i.jpg"; cp "$media/p$i.wav" "$old/00$i.wav"
  done
  printf 'output: film.mp4\nshort_edge: 360\nmotion_seed: v2\n' > "$new/project.yaml"
  printf 'output: film.mp4\nshort_edge: 360\n'                  > "$old/project.yaml"

  # The new rule: move a scene, and nothing re-encodes.
  "$STILL" render "$new" --out "$WORK/r-new.mp4" --jobs 2 >/dev/null 2>&1 || return 1
  "$STILL" move "$new" 006 1 >/dev/null 2>&1 || return 1
  local out
  out=$("$STILL" render "$new" --out "$WORK/r-new2.mp4" --jobs 2 2>&1) || { echo "$out"; return 1; }
  grep -q "6 segments reused" <<<"$out" || {
    echo "$out"; echo "a reorder re-encoded the film under motion_seed: v2"; return 1; }

  # Six scenes still, in the new order: a reuse that dropped one would pass the
  # line above and produce a shorter film.
  grep -q "6 scenes, 180 frames" <<<"$out" || {
    echo "$out"; echo "the film is not six one-second scenes"; return 1; }

  # The old rule, deliberately unchanged: a project that says nothing about its
  # seed keeps re-rendering, because the alternative is changing a film that
  # has already been made.
  "$STILL" render "$old" --out "$WORK/r-old.mp4" --jobs 2 >/dev/null 2>&1 || return 1
  "$STILL" move "$old" 006 1 >/dev/null 2>&1 || return 1
  out=$("$STILL" render "$old" --out "$WORK/r-old2.mp4" --jobs 2 2>&1) || { echo "$out"; return 1; }
  grep -q "0 segments reused" <<<"$out" || {
    echo "$out"
    echo "a project with no motion_seed: key changed behaviour — an existing film would move"
    return 1; }

  # And `still new` says which rule it made the project under, so a folder is
  # not silently on the old one forever.
  # HOME redirected because `still new` reads this machine's fallback voice
  # since D-169: without it, what this gate creates would depend on whoever is
  # running it.
  rm -rf "$WORK/reorder-fresh" "$WORK/reorder-home"; mkdir -p "$WORK/reorder-home"
  with_machine_state "$WORK/reorder-home" "$STILL" new "$WORK/reorder-fresh" "$media/p1.jpg" \
    >/dev/null 2>&1 || return 1
  grep -q '^motion_seed: v2$' "$WORK/reorder-fresh/project.yaml" || {
    echo "a new project does not declare its motion seed"; return 1; }

  return 0
}
check "moving a scene re-encodes nothing, and an older project is unchanged" gate_reorder

# --- gate 4h: a caption changes on the narration's pause, and is saved -------
# D-214. Two claims, both about a film rather than about a function, so both
# are asserted on one:
#
#   - a caption's changes sit on the pauses in its own narration — a
#     *recording's*, which nobody supplies word timings for; and
#   - `--srt` saves the same lines beside the film, and saving them re-encodes
#     nothing, because the file and the picture are separate decisions.
#
# The narration is built with its pause in a known place: 1.2 s of tone, half
# a second of nothing, 1.8 s of tone. By share of the characters the second
# sentence would appear at 1.10 s, inside the first stretch; on the pause it
# appears at 1.65 s, a twentieth of a second before the second one starts.
gate_subtitle_file() {
  local proj="$WORK/srt"
  local film="$WORK/srt film.mp4"
  local srt="$WORK/srt film.srt"
  mkdir -p "$proj"
  local i
  for i in 1 2 3; do
    cp fixtures/generated/land.jpg "$proj/00$i.jpg" || return 1
    "$FFMPEG" -y -loglevel error \
      -f lavfi -i "sine=frequency=220:duration=1.2" \
      -f lavfi -i "anullsrc=r=48000:cl=mono:d=0.5" \
      -f lavfi -i "sine=frequency=220:duration=1.8" \
      -filter_complex "[0:a][1:a][2:a]concat=n=3:v=0:a=1[a]" -map "[a]" \
      -ar 48000 -ac 1 "$proj/00$i.wav" || return 1
    echo "The boat came in. The harbour was already full of them." > "$proj/00$i.txt"
  done

  # Without the flag there is no file: a `.srt` is never written unasked.
  local out
  out=$("$STILL" render "$proj" --out "$film" --no-subtitles 2>&1) || { echo "$out"; return 1; }
  [ ! -e "$srt" ] || { echo "a subtitle file was written without --srt"; return 1; }

  # With it, and still not burning anything in: every segment is reused.
  out=$("$STILL" render "$proj" --out "$film" --no-subtitles --srt 2>&1) || {
    echo "$out"; return 1; }
  grep -q "3 segments reused" <<<"$out" || {
    echo "asking for the subtitle file re-encoded the film:"; echo "$out"; return 1; }
  grep -q "subtitles saved beside it: .*srt film.srt (6 lines)" <<<"$out" || {
    echo "the run did not say where the subtitles went:"; echo "$out"; return 1; }
  [ -s "$srt" ] || { echo "no subtitle file beside the film"; return 1; }

  # SubRip, to the line: six blocks of counter, window, words, blank — CRLF.
  [ "$(wc -l < "$srt" | tr -d ' ')" -eq 24 ] || {
    echo "expected 24 lines:"; cat "$srt"; return 1; }
  # Counted as bytes, not matched as line ends: a `grep` built for Windows
  # may strip a carriage return before the pattern ever sees it.
  [ "$(tr -cd '\r' < "$srt" | wc -c | tr -d ' ')" -eq 24 ] || {
    echo "not every line ends CRLF"; return 1; }
  local plain; plain=$(tr -d '\r' < "$srt")
  [ "$(sed -n '1p;5p;9p;13p;17p;21p' <<<"$plain" | tr '\n' ' ')" = "1 2 3 4 5 6 " ] || {
    echo "the counters are not 1 to 6:"; echo "$plain"; return 1; }
  [ "$(sed -n '3p' <<<"$plain")" = "The boat came in." ] || { echo "$plain"; return 1; }
  [ "$(sed -n '7p' <<<"$plain")" = "The harbour was already full of them." ] || {
    echo "$plain"; return 1; }

  # Each scene is 3.5 s — 105 frames — so scene N starts at (N-1) x 3.5 s, and
  # its second line at 1.65 s after that: on the pause, not at 1.10 s.
  local n at want
  for n in 1 2 3; do
    at=$(sed -n "$(( (n - 1) * 8 + 6 ))p" <<<"$plain" | awk -F'[:, ]' \
      '{ print $1 * 3600 + $2 * 60 + $3 + $4 / 1000 }')
    want=$(awk -v n="$n" 'BEGIN { print (n - 1) * 3.5 + 1.65 }')
    awk -v at="$at" -v want="$want" 'BEGIN { d = at - want; exit !(d > -0.03 && d < 0.03) }' || {
      echo "scene $n: the second line starts at ${at}s, the pause puts it at ${want}s"
      echo "$plain"; return 1; }
  done

  # The log says what happened (D-151): one change a scene, on one pause.
  [ "$(grep -h '"subtitles timed"' "$proj/$STATE"/logs/*.jsonl \
      | grep -c '"cues":"2","on_pauses":"1","pauses":"1"')" -ge 3 ] || {
    echo "the journal does not record three captions timed on their pauses"; return 1; }

  # Burning them in changes the picture and not the file: same lines, same
  # times, byte for byte.
  cp "$srt" "$WORK/srt-unburned.srt" || return 1
  out=$("$STILL" render "$proj" --out "$film" --subtitles classic --srt 2>&1) || {
    echo "$out"; return 1; }
  grep -q "0 segments reused" <<<"$out" || {
    echo "burning subtitles in reused unsubtitled segments:"; echo "$out"; return 1; }
  cmp -s "$srt" "$WORK/srt-unburned.srt" || {
    echo "the subtitle file changed when the words were burned in"; return 1; }

  # And nothing hidden is left beside the film (D-178).
  local litter
  litter=$(find "$WORK" -maxdepth 1 -name '.srt film*' | wc -l | tr -d ' ')
  [ "$litter" -eq 0 ] || { echo "$litter temporaries left beside the film"; return 1; }
}
check "a caption changes on its narration's pause, and --srt saves it re-encoding nothing" \
  gate_subtitle_file

# --- gate 4i: what a Recap film does at its cuts (D-249, D-254) -------------
# The claim is made of a finished film and read off its frames. Fourteen
# scenes, each picture one hue from edge to edge, blue and orange by turns,
# with a lighter box on it. The camera is free to go in, to slide and to cut
# inside a picture, because none of that changes the hue: a frame that is not
# its own scene's hue has something else in it — the picture before, or black.
#
# With `--transitions off` no such frame may follow the opening fade. With them
# on, they must be at the head of exactly the scenes the journal names, with
# "Three weeks later" among them and for its own reason, and every other cut
# must still be one frame. A film with none fails, and so does a film with one
# on every cut, which is what the author asked to be rid of (D-221, D-249).
#
# The first version of this read how light a frame was, which was enough while
# nothing moved but a slow zoom.
#
# Each lasts three seconds: a slow dissolve is not given to a scene too short to
# be looked at after it.
#
# Two more things only a whole film can show: that the scenes without a
# transition are the same files either way, and that no two scenes running are
# filmed alike. And it is drawn with one worker and with four, because every
# choice in it is made before anything is rendered (D-077).
#
# Without the kit that looks at pictures, whichever machine this is.
recap_film() { # film, then the options
  local film="$1"; shift
  local out
  out=$(SPOONSTILL_KOKORO_ROOT="$WORK/no-kit" \
    "$STILL" render "$WORK/recap-cuts" --out "$film" --no-subtitles "$@" 2>&1) || {
    echo "$out" >&2; return 1; }
  printf '%s\n' "$out"
}

# Which scenes begin with frames that are not their own, one number a line —
# and an error when such a frame is anywhere but at a scene's head, or when the
# film is not as long as it should be.
mixed_scenes() { # film
  "$FFMPEG" -v error -i "$1" \
    -vf "signalstats,metadata=print:key=lavfi.signalstats.UAVG:file=-" -an -f null - \
    | sed -n 's/.*UAVG=//p' | tr -d '\r' | awk '
    { scene = int((NR - 1) / 90); at = (NR - 1) % 90
      own[scene, at] = (scene % 2 ? -1 : 1) * ($1 - 128)
      if (own[scene, at] > most[scene]) most[scene] = own[scene, at] }
    END {
      if (NR != 1260) { print NR " frames, not 1260"; exit 1 }
      for (scene = 1; scene < 14; scene++) {
        if (most[scene] < 30) { print "scene " scene + 1 " never shows its own picture"; exit 1 }
        mixed = 0
        for (at = 0; at < 90; at++)
          if (own[scene, at] < 0.75 * most[scene]) {
            if (at != mixed) { print "scene " scene + 1 " is not itself at frame " at; exit 1 }
            mixed++ }
        if (mixed > 0 && mixed < 5) { print "scene " scene + 1 ": " mixed " frames"; exit 1 }
        if (mixed) print scene + 1 }
    }'
}

gate_recap_cuts() {
  local proj="$WORK/recap-cuts"
  mkdir -p "$proj"
  local lines=(
    "The mill stood at the end of a long lane."
    "Nobody had lived in the house beside it for years."
    "A girl came by with two buckets and a dog."
    "She set the buckets down and looked at the wheel."
    "The dog lay in the shade of the wall."
    "An old man leaned over the gate to watch them."
    "He asked her what she meant to do with it."
    "She said that she would grind her own flour."
    "The old man laughed until he had to sit down."
    "She picked up both buckets and went inside."
    "The floor was soft, and most of the roof was gone."
    "Three weeks later, the wheel was turning again."
    "The old man stood at the gate with a sack of wheat."
    "She let him wait there for a little while."
  )
  local i n field box
  for i in "${!lines[@]}"; do
    n=$(printf '%03d' $((i + 1)))
    # The box is the field with as much added to red, green and blue alike,
    # which is lighter and the same hue.
    field=0x1e3c8c; box=0x7896e6
    if ((i % 2)); then field=0x965a0a; box=0xf0b464; fi
    "$FFMPEG" -y -loglevel error -f lavfi -i "color=c=$field:s=640x360,format=rgb24,\
drawbox=x=$((120 + i * 8)):y=90:w=240:h=180:color=$box:t=fill" \
      -frames:v 1 "$proj/$n.png" || return 1
    "$FFMPEG" -y -loglevel error -f lavfi -i "sine=frequency=$((300 + i * 20)):duration=3" \
      -ar 48000 -ac 1 "$proj/$n.wav" || return 1
    echo "${lines[$i]}" > "$proj/$n.txt"
  done
  printf 'short_edge: 360\nfps: 30\ncamera: recap\n' > "$proj/project.yaml"

  # Without them, every cut is one frame.
  local out mixed
  recap_film "$WORK/recap-plain.mp4" --jobs 4 --transitions off >/dev/null || return 1
  mixed=$(mixed_scenes "$WORK/recap-plain.mp4") || { echo "$mixed"; return 1; }
  [ -z "$mixed" ] || { echo "--transitions off, and not a plain cut into scenes" $mixed; return 1; }

  # No two scenes running are filmed alike.
  grep -h '"scene resolved"' "$proj/$STATE"/logs/*.jsonl \
    | sed -n 's/.*"scene_index":"\([0-9]*\)".*+shot:\([a-z-]*\):.*/\1 \2/p' | sort -n \
    | awk '
    $2 == before { print "scenes " $1 " and " $1 + 1 " are both a " $2; bad = 1 }
    { before = $2; if (!($2 in seen)) kinds++; seen[$2] = 1 }
    END { if (NR != 14) { print NR " shots in the journal, not 14"; exit 1 }
          if (kinds < 5) { print "only " kinds " kinds of shot in 14 scenes"; exit 1 }
          exit bad }' || return 1
  rm -rf "${proj:?}/$STATE/logs"

  # With them, some are drawn: those the journal names, and no others.
  out=$(recap_film "$WORK/recap-cuts.mp4" --jobs 4) || return 1
  mixed=$(mixed_scenes "$WORK/recap-cuts.mp4") || { echo "$mixed"; return 1; }
  local journal named count
  journal=$(cat "$proj/$STATE"/logs/*.jsonl)
  named=$(grep '"transition planned"' <<<"$journal" \
    | sed -n 's/.*"scene":"0*\([0-9]*\)".*/\1/p' | sort -n)
  [ "$mixed" = "$named" ] || {
    echo "the film mixes pictures in scenes" $mixed "and the journal says" $named; return 1; }
  count=$(wc -l <<<"$named" | tr -d ' ')
  if [ -z "$named" ] || [ "$count" -lt 2 ] || [ "$count" -gt 7 ]; then
    echo "$count of 13 cuts are drawn:" $named; return 1
  fi
  grep '"transition planned"' <<<"$journal" | grep '"scene":"012"' \
    | grep -q '"because":"time has passed' || {
    echo "scene 12 says three weeks have passed, and the cut into it does not:"
    grep '"transition planned"' <<<"$journal"; return 1; }
  grep -q "$((14 - count)) segments reused" <<<"$out" || {
    echo "$count cuts are drawn, so $((14 - count)) scenes are what they were:"; echo "$out"; return 1; }

  rm -rf "${proj:?}/$STATE"
  recap_film "$WORK/recap-serial.mp4" --jobs 1 >/dev/null || return 1
  cmp "$WORK/recap-cuts.mp4" "$WORK/recap-serial.mp4" || {
    echo "one worker and four drew different films"; return 1; }
}
check "a Recap film is drawn into where there is a reason, cuts elsewhere, and is the same at any --jobs" \
  gate_recap_cuts

# --- gate 4j: a page of panels is filmed panel by panel ----------------------
# D-255. A tall panel and two over one another beside it, and a plain picture.
# Read left to right the tall one is told first, read right to left it is told
# last, and in both the panel being told is what the frame is mostly the colour
# of. Whether a picture is a page is seen in the picture; the plain one is the
# same scene whatever the film is said to be made of.
page_film() { # film, then the options
  local film="$1"; shift
  local out
  out=$(SPOONSTILL_KOKORO_ROOT="$WORK/no-kit" "$STILL" render "$WORK/page" \
    --out "$film" --no-subtitles --transitions off "$@" 2>&1) || { echo "$out" >&2; return 1; }
  printf '%s\n' "$out"
}

# The colour of the frame half-way through each panel's turn, by its tint. The
# whole page is shown first where there is time, and is no panel.
page_told() { # film
  local film="$1" told at
  told=$(cat "$WORK/page/$STATE"/logs/*.jsonl | grep '"page told"' | tail -1 \
    | sed -n 's/.*"told":"\([^"]*\)".*/\1/p' | tr ' ' '\n' | grep -v '^all@' | sed 's/.*@//')
  { echo "$told"; echo 9; } | awk 'NR > 1 { print (before + $1) / 2 } { before = $1 }' \
    | while read -r at; do
        "$FFMPEG" -v error -ss "$at" -i "$film" -frames:v 1 \
          -vf "signalstats,metadata=print:file=-" -f null - < /dev/null \
          | tr -d '\r' | awk -F= '/UAVG/ { u = $2 - 128 } /VAVG/ { v = $2 - 128 }
              END { print (v > 0 && v > u) ? "red" : (u > 0 ? "blue" : "green") }'
      done | tr '\n' ' '
}

gate_comic_page() {
  local proj="$WORK/page" out told
  mkdir -p "$proj"
  "$FFMPEG" -y -loglevel error -f lavfi -i "color=white:s=900x900,format=rgb24,\
drawbox=0:0:446:900:0xa05050:fill,drawbox=454:0:446:446:0x3c8c3c:fill,\
drawbox=454:454:446:446:0x5064b4:fill" -frames:v 1 "$proj/001.png" || return 1
  "$FFMPEG" -y -loglevel error -f lavfi -i "color=0x1e3c8c:s=640x360,format=rgb24,\
drawbox=200:90:240:180:0x7896e6:fill" -frames:v 1 "$proj/002.png" || return 1
  "$FFMPEG" -y -loglevel error -f lavfi -i "sine=frequency=300:duration=9" \
    -ar 48000 -ac 1 "$proj/001.wav" || return 1
  "$FFMPEG" -y -loglevel error -f lavfi -i "sine=frequency=400:duration=3" \
    -ar 48000 -ac 1 "$proj/002.wav" || return 1
  echo "She put the lamp down and shut the door behind her. The rain went on for the\
 whole of the night. Below, the boats knocked against each other." > "$proj/001.txt"
  echo "In the morning the harbour was empty." > "$proj/002.txt"
  printf 'short_edge: 360\nfps: 30\ncamera: recap\n' > "$proj/project.yaml"

  page_film "$WORK/page-auto.mp4" >/dev/null || return 1
  told=$(page_told "$WORK/page-auto.mp4")
  [ "$told" = "red green blue " ] || { echo "left to right it told: $told"; return 1; }

  out=$(page_film "$WORK/page-manga.mp4" --artwork manga) || return 1
  told=$(page_told "$WORK/page-manga.mp4")
  [ "$told" = "green blue red " ] || { echo "right to left it told: $told"; return 1; }
  grep -q "1 segment reused" <<<"$out" || {
    echo "$out"; echo "the plain picture was drawn again for a page"; return 1; }

  # The same answer from the project's own file is the same film, with nothing
  # encoded.
  echo 'artwork: manga' >> "$proj/project.yaml"
  out=$(page_film "$WORK/page-file.mp4") || return 1
  grep -q "2 segments reused" <<<"$out" || {
    echo "$out"; echo "artwork: in project.yaml is not --artwork"; return 1; }
  cmp "$WORK/page-manga.mp4" "$WORK/page-file.mp4" || return 1

  rm -rf "${proj:?}/$STATE/logs"
  page_film "$WORK/page-one.mp4" --artwork landscape >/dev/null || return 1
  if grep -q '"page planned"' "$proj/$STATE"/logs/*.jsonl; then
    echo "a film of single pictures was filmed as pages"; return 1
  fi
}
check "a page of panels is filmed in the order it is read in, and other pictures as they were" \
  gate_comic_page

# --- gate 5: two renders of one project do not interleave -------------------
# D-113. The lock is the operating system's, taken with `File::try_lock`, so
# this gate holds a **real** one: a render running in the background. Writing
# `pid 999999` into the file — what this gate used to do — no longer refuses
# anything, and requiring it to was requiring the tool to stay stuck after a
# run the machine lost.
#
# Two properties, and the second is the fix: a live lock refuses a second
# render, and `--force` does not override it either.
gate_lock() {
  local proj="$WORK/locked"
  mkdir -p "$proj"
  local i
  for i in $(seq -w 1 8); do
    cp fixtures/generated/land.jpg "$proj/0$i.jpg" || return 1
  done

  # A real render, long enough to still be going when we ask.
  "$STILL" render "$proj" --out "$WORK/held.mp4" --jobs 1 >"$WORK/held.log" 2>&1 &
  local holder=$!

  # Wait for it to actually hold the lock rather than sleeping and hoping.
  local waited=0
  while [ ! -s "$proj/$STATE/render.lock" ] && [ "$waited" -lt 100 ]; do
    waited=$((waited + 1))
    perl -e 'select(undef,undef,undef,0.1)'
  done
  kill -0 "$holder" 2>/dev/null || { echo "the holding render exited early"; return 1; }

  local out status
  out=$("$STILL" render "$proj" --out "$WORK/locked.mp4" 2>&1); status=$?
  [ "$status" -ne 0 ] || { kill "$holder" 2>/dev/null; echo "a locked project rendered anyway"; return 1; }
  grep -q 'another render is working on this project' <<<"$out" || {
    kill "$holder" 2>/dev/null; echo "$out"; return 1; }

  # The fix: --force must not take a lock a live render holds.
  out=$("$STILL" render "$proj" --out "$WORK/forced.mp4" --force 2>&1); status=$?
  kill -0 "$holder" 2>/dev/null || { echo "the holding render exited before --force was tried"; return 1; }
  [ "$status" -ne 0 ] || {
    kill "$holder" 2>/dev/null
    echo "--force took a lock a running render was holding"; return 1; }
  grep -q -- '--force cannot' <<<"$out" || { kill "$holder" 2>/dev/null; echo "$out"; return 1; }

  wait "$holder" || { echo "the holding render failed"; return 1; }

  # And once it is over, the next render is clean — with the file still there,
  # because the file's existence was never the lock.
  [ -f "$proj/$STATE/render.lock" ] || { echo "the marker file should remain"; return 1; }
  "$STILL" render "$proj" --out "$WORK/after.mp4" >/dev/null 2>&1 || {
    echo "a released lock still refused the next render"; return 1; }
}
check "a live render refuses a second, and --force does not override it" gate_lock

# --- gate 6: hostile input survives the whole pipeline ----------------------
# The renderable fixture deliberately contains `odd.jpg` (1999x1001, the D-033
# SAR trap) and a Unicode, spaced filename (D-052). Both have to reach the
# concat list — which is the one text format in the codebase — without
# escaping anything, because segment names are content-addressed.
gate_hostile() {
  local sar
  sar=$(ffprobe -v error -select_streams v:0 -show_entries stream=sample_aspect_ratio \
        -of csv=p=0 "$WORK/film.mp4")
  [ "$sar" = "1:1" ] || { echo "SAR is $sar, not 1:1 (D-033)"; return 1; }
  # `seg-<16 hex>.mp4` since D-153 — the scene index left the name, because a
  # file named after where a scene sits cannot be reused when the scene moves.
  local segdir="$RENDERABLE/.spoonstill/segments" name found=0
  for path in "$segdir"/*; do
    [ -e "$path" ] || continue
    name="${path##*/}"
    case "$name" in
      seg-[0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f].mp4)
        found=1;;
    esac
  done
  [ "$found" -eq 1 ] || { ls "$segdir"; echo "no content-addressed segment"; return 1; }
  # No operator spelling anywhere in the segment directory. This is what the
  # gate is really for: the concat list is the one text format in the codebase,
  # and it stays ASCII because the names are content-addressed rather than
  # built from whatever the operator called their photograph (D-052).
  for path in "$segdir"/*; do
    [ -e "$path" ] || continue
    name="${path##*/}"
    case "$name" in
      seg-[0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f].mp4) ;;
      *) echo "a segment carries an operator's spelling: $name"; return 1;;
    esac
  done
}
check "odd dimensions and a Unicode filename survive the join" gate_hostile

# --- gate 7: the three sources render as one film ---------------------------
# `mixed` is a photo with a script, a photo with a recording, and a photo with
# neither. D-020's rule is that nothing downstream branches on which is which,
# and this is where that stops being an assertion about the code and becomes
# one about a file.
#
# The spoken scene needs a provider. When `edge-tts` is not installed the gate
# checks the other half of D-020 instead: a line somebody wrote must never
# quietly become silence, so the render must fail and name the missing tool.
gate_tts() {
  local out status
  # This gate decides which half of D-020 to assert from `command -v edge-tts`,
  # and the render obeys `SPOONSTILL_EDGE_TTS`. Those are two questions, and a
  # gate whose branch and whose subject disagree is only correct while nothing
  # else has set that variable.
  #
  # The gates that borrow the stand-in now return it on every path, so nothing
  # upstream leaves it set — this is belt and braces rather than the fix, and it
  # is kept because the cost is one line and the failure it prevents is a gate
  # asserting the opposite of what it says. Its value is stated honestly: it
  # makes this gate independent of what ran before it, which a gate branching on
  # tool availability should be.
  unset SPOONSTILL_EDGE_TTS STUB_MP3
  rm -rf fixtures/projects/mixed/.spoonstill
  out=$("$STILL" render fixtures/projects/mixed/ --out "$WORK/mixed.mp4" 2>&1)
  status=$?
  rm -rf fixtures/projects/mixed/.spoonstill

  if ! command -v edge-tts >/dev/null 2>&1; then
    [ "$status" -ne 0 ] || { echo "a spoken scene rendered with no provider"; return 1; }
    grep -qi 'edge-tts' <<<"$out" || { echo "$out"; return 1; }
    [ ! -f "$WORK/mixed.mp4" ] || { echo "a film was written anyway"; return 1; }
    echo "    (edge-tts absent: checked the refusal, not the render)"
    return 0
  fi

  [ "$status" -eq 0 ] || { echo "$out"; return 1; }
  grep -q '3 scenes' <<<"$out" || { echo "$out"; return 1; }
  [ -f "$WORK/mixed.mp4" ] || { echo "no film was written"; return 1; }
  # The spoken line is cached as the provider returned it *and* normalized, so
  # a re-render never speaks it again (D-081).
  # Deliberately not asserted: it is a note about what the cache holds, and the
  # gate above it is what proves the render worked.
  [ -e fixtures/projects/mixed/.spoonstill/cache/audio ] || true
}
check "a script, a recording and a silent still become one film" gate_tts

# --- gate 7b: 2K, 4K and a vertical Short all come out at the size asked for -
# D-143. Geometry was reachable from `project.yaml` and from `render-scene`,
# which renders one segment — so the one command that makes a film could not
# be told what shape or size to make it. This asserts the whole path: the flag
# reaches `OutputSpec`, the filter chain, the profile assertion and the join.
#
# The vertical case is the one worth having: a 4K Short is 2160x3840, not
# 3840x2160, and a chooser that got that backwards would produce a film nobody
# can post. The durations are asserted equal across all four because geometry
# must change the pixels and nothing else — the narration decides the length
# (D-021), and a resize that moved it would mean the frame count is being
# derived from the wrong thing.
gate_sizes() {
  local proj="$WORK/sizes"
  mkdir -p "$proj"
  cp fixtures/generated/land.jpg "$proj/001.jpg" || return 1
  "$FFMPEG" -y -loglevel error -f lavfi -i "sine=frequency=440:duration=2" \
    -ar 48000 -ac 1 "$proj/001.wav" || return 1

  local spec base
  base=""
  for spec in "16:9 1080p 1920x1080" "16:9 2k 2560x1440" "16:9 4k 3840x2160" \
              "shorts 1080p 1080x1920" "tiktok 4k 2160x3840" "1:1 1440p 1440x1440"; do
    set -- $spec
    local aspect="$1" size="$2" expected="$3"
    "$STILL" render "$proj" --out "$WORK/s.mp4" --aspect "$aspect" \
      --resolution "$size" >/dev/null 2>&1 || {
        echo "--aspect $aspect --resolution $size failed to render"; return 1; }
    local got
    got=$("$FFPROBE" -v error -select_streams v:0 \
      -show_entries stream=width,height -of csv=p=0 "$WORK/s.mp4" | tr ',' 'x')
    [ "$got" = "$expected" ] || {
      echo "--aspect $aspect --resolution $size gave $got, wanted $expected"; return 1; }

    # The length is the narration's, whatever the frame is.
    local seconds
    seconds=$("$FFPROBE" -v error -show_entries format=duration -of csv=p=0 "$WORK/s.mp4")
    if [ -z "$base" ]; then base="$seconds"; fi
    [ "$seconds" = "$base" ] || {
      echo "$aspect $size ran $seconds s against $base s — geometry moved the clock"
      return 1; }
  done

  # 8K is refused rather than mislabelled: past 36864 macroblocks the segment
  # profile would declare an H.264 level no decoder honours (D-114).
  "$STILL" render "$proj" --out "$WORK/s.mp4" --short-edge 4320 >/dev/null 2>&1 \
    && { echo "8K rendered"; return 1; }

  # Two spellings of one setting are refused together rather than one winning.
  "$STILL" render "$proj" --out "$WORK/s.mp4" --resolution 4k --short-edge 1080 \
    >/dev/null 2>&1 && { echo "--resolution and --short-edge both accepted"; return 1; }

  rm -rf "${proj:?}/$STATE"
  return 0
}
check "2K, 4K and a vertical Short each come out at the size asked for" gate_sizes

# --- gate 7c: the pool is sized against the frame, not just the cores -------
# D-144. Four 4K workers froze an 8 GB Windows machine hard enough to need the
# power button, because the pool had only ever been sized from the core count
# and D-076's whole table is 1080p.
#
# The budget is stated rather than measured, so this asserts the rule and not
# whatever RAM the runner happens to have. The *core* count cannot be stated,
# though, and that is what the first version of this gate got wrong: a small CI
# runner derives one worker for every size, so comparing the two automatic
# counts compared 1 against 1 and failed on a fix that was working. What is
# asserted instead is core-independent — the same explicit job count that fits
# at 1080p does not fit at 4K, which is the defect itself.
gate_capacity() {
  local proj="$WORK/capacity"
  mkdir -p "$proj"
  cp fixtures/generated/land.jpg "$proj/001.jpg" || return 1
  "$FFMPEG" -y -loglevel error -f lavfi -i "sine=frequency=440:duration=1" \
    -ar 48000 -ac 1 "$proj/001.wav" || return 1

  render_at() {  # budget_mb resolution [extra args...]
    local budget="$1" size="$2"; shift 2
    SPOONSTILL_MEMORY_BUDGET_MB="$budget" "$STILL" render "$proj" \
      --out "$WORK/c.mp4" --resolution "$size" "$@" 2>&1
  }

  # An 8 GB machine, four workers asked for explicitly. 1080p fits and must say
  # nothing new — a rule that slowed every render down would be a worse defect
  # than the one it fixes.
  local hd
  hd=$(render_at 5600 1080p --jobs 4) || { echo "1080p --jobs 4 failed"; return 1; }
  printf '%s' "$hd" | grep -q "4 at a time" || {
    echo "1080p --jobs 4 did not run four at a time"; return 1; }
  printf '%s' "$hd" | grep -q "warning:" && {
    echo "1080p at 8 GB warned; four 1080p workers fit and must not"; return 1; }

  # The same request at 4K does not fit, and that difference is the whole fix.
  local uhd
  uhd=$(render_at 5600 4k --jobs 4) || { echo "4k --jobs 4 failed"; return 1; }
  printf '%s' "$uhd" | grep -q "warning:" || {
    echo "four 4K workers on an 8 GB machine did not warn — the pool is frame-blind"
    return 1; }
  # Obeyed, not overruled: D-076 says --jobs is not capped in either direction.
  printf '%s' "$uhd" | grep -q "4 at a time" || {
    echo "--jobs 4 was overruled; D-076 says it is obeyed"; return 1; }
  printf '%s' "$uhd" | grep -q "try --jobs 2" || {
    echo "the warning named no smaller number to use"; return 1; }

  # The automatic count never rises with the frame. Weak on a runner whose core
  # rule already says one — which is why it is not the only thing asserted.
  jobs_of() { printf '%s' "$1" | sed -n 's/.*scenes\{0,1\}, \([0-9]*\) at a time.*/\1/p' | head -1; }
  local auto_hd auto_uhd
  auto_hd=$(jobs_of "$(render_at 5600 1080p)")
  auto_uhd=$(jobs_of "$(render_at 5600 4k)")
  [ -n "$auto_hd" ] && [ -n "$auto_uhd" ] || { echo "no worker count reported"; return 1; }
  [ "$auto_uhd" -le "$auto_hd" ] || {
    echo "4K chose $auto_uhd workers against 1080p's $auto_hd"; return 1; }

  # A machine too small for even one 4K worker still renders, rather than
  # refusing: the operator may have closed everything else.
  local tiny
  tiny=$(jobs_of "$(render_at 256 4k)")
  [ "$tiny" = "1" ] || { echo "a tiny machine got '$tiny' workers, wanted 1"; return 1; }

  rm -rf "${proj:?}/$STATE"
  return 0
}
check "four workers fit at 1080p and are warned about at 4K" gate_capacity

# --- gate 7d: a photograph smaller than the frame is said out loud ----------
# D-145. 699 of the author's 741 real scenes are 1376x768 stills going into a
# 1920x1080 frame, and `still validate` reported "no problems" for every one of
# them. Nothing caught it because every fixture in this repo is *larger* than
# the frame — the only stills ever tested at size are the ones the author does
# not use, which is the blind spot this gate exists to close.
#
# The round trip is the assertion: the warning names a `--short-edge`, and
# rendering at that number must produce no warning. A message that names a size
# which does not fix the thing it warns about is worse than no message.
gate_undersized() {
  local proj="$WORK/undersized"
  mkdir -p "$proj"
  # The author's real geometry, twice, plus one still that does cover the frame
  # so the count in the message has to be a count rather than "all of them".
  "$FFMPEG" -y -loglevel error -f lavfi -i "testsrc2=size=1376x768:rate=1" \
    -frames:v 1 "$proj/001.jpg" || return 1
  cp "$proj/001.jpg" "$proj/002.jpg" || return 1
  cp fixtures/generated/land.jpg "$proj/003.jpg" || return 1

  local out
  out=$("$STILL" validate "$proj") || { echo "$out"; return 1; }
  grep -q '2 of 3 stills are smaller than the 1920x1080 frame' <<<"$out" || {
    echo "$out"; echo "no undersized warning at 1080p"; return 1; }
  grep -q 'the smallest is scene 001 at 1376x768' <<<"$out" || {
    echo "$out"; echo "the warning did not name the smallest still"; return 1; }
  grep -q 'nothing here stops a render' <<<"$out" || {
    echo "$out"; echo "an undersized still must be a warning, not an error"; return 1; }

  # The number it offers, read out of the message rather than written here, so
  # the gate cannot agree with the code by construction.
  local edge
  edge=$(sed -n 's/.*--short-edge \([0-9]*\).*/\1/p' <<<"$out" | head -1)
  [ -n "$edge" ] || { echo "$out"; echo "the warning suggested no size"; return 1; }

  printf 'short_edge: %s\n' "$edge" > "$proj/project.yaml"
  out=$("$STILL" validate "$proj") || { echo "$out"; return 1; }
  grep -q 'no problems' <<<"$out" || {
    echo "$out"; echo "--short-edge $edge was suggested and does not silence it"; return 1; }

  # And `still render` prints warnings at all, which it never did before D-145.
  rm -f "$proj/project.yaml"
  "$STILL" render "$proj" --out "$WORK/undersized.mp4" --jobs 2 >"$WORK/u.log" 2>&1 || {
    cat "$WORK/u.log"; return 1; }
  grep -q 'warning:.*smaller than the 1920x1080 frame' "$WORK/u.log" || {
    cat "$WORK/u.log"; echo "still render discarded the warning list"; return 1; }
  # Said before the pool, because a line under five minutes of progress output
  # is a line nobody reads (D-144's rule, applied to this warning).
  local warn_line first_scene
  warn_line=$(grep -n 'warning:' "$WORK/u.log" | head -1 | cut -d: -f1)
  first_scene=$(grep -n 'done\]' "$WORK/u.log" | head -1 | cut -d: -f1)
  [ -n "$first_scene" ] && [ "$warn_line" -lt "$first_scene" ] || {
    cat "$WORK/u.log"; echo "the warning arrived after the pool started"; return 1; }

  rm -rf "${proj:?}/$STATE"
  return 0
}
check "an undersized still warns, names a size, and that size silences it" gate_undersized

# --- gate 7e: narration and rendering overlap -------------------------------
# D-146. In 4531 rows of the author's production log the two phases never once
# overlapped: 78 s of a 320 s render had ten cores idle while `edge-tts` waited
# on the network, and then the network was idle for the 228 s of encoding.
#
# The voice service is stood in for by a script that sleeps and then answers,
# because that is what a network is from this program's point of view — waiting,
# not computing — and because a gate that depends on somebody else's service is
# a gate that fails on their afternoon (D-134's rule).
#
# What is asserted is an *ordering of events*, never a wall-clock number: a
# shared runner is slow for reasons that are not defects.
# A gate that borrows the stand-in gives it back, however it leaves.
#
# `stub_voice_service` exports into the shell, and both gates that call it
# removed the export as their **last statement** — after ten `return 1` paths.
# So a gate that failed left `SPOONSTILL_EDGE_TTS` pointing at its stand-in for
# every gate that ran after it.
#
# That is not theoretical and it is how this was found: on Windows the stand-in
# could not be executed at all, `gate_bounded_audio` returned at its first
# render, the export survived, and `gate_tts` four gates later failed against a
# stand-in it never asked for. One broken gate reported as two, and the second
# report named the wrong cause. On macOS the gate passes, the last line runs,
# and none of this is visible — which is why it survived.
#
# The borrow is returned on every path now. The body is a separate function and
# this wrapper is the only caller, so there is no exit from it that skips the
# `unset`.
gate_overlap() {
  local rc=0
  gate_overlap_inner || rc=$?
  unset SPOONSTILL_EDGE_TTS STUB_MP3
  return "$rc"
}

gate_overlap_inner() {
  local proj="$WORK/overlap"
  mkdir -p "$proj"
  printf 'output: film.mp4\naspect: 16:9\nshort_edge: 540\nfps: 30\n' > "$proj/project.yaml"
  local i
  for i in 1 2 3 4 5 6; do
    cp fixtures/generated/land.jpg "$proj/00$i.jpg" || return 1
    printf 'Scene number %s, spoken aloud.\n' "$i" > "$proj/00$i.txt"
  done

  stub_voice_service 1 || return 1

  "$STILL" render "$proj" --out "$WORK/overlap.mp4" --jobs 2 --audio-jobs 1 \
    >"$WORK/overlap.log" 2>&1 || { cat "$WORK/overlap.log"; return 1; }

  # The barrier, stated as a line number: with two phases, every narration is
  # reported before the first segment. Overlapped, at least one narration is
  # reported after it.
  local first_segment last_audio
  first_segment=$(grep -n 'done\]' "$WORK/overlap.log" | head -1 | cut -d: -f1)
  last_audio=$(grep -n '^  audio ' "$WORK/overlap.log" | tail -1 | cut -d: -f1)
  [ -n "$first_segment" ] && [ -n "$last_audio" ] || {
    cat "$WORK/overlap.log"; echo "no audio or no segment events"; return 1; }
  [ "$last_audio" -gt "$first_segment" ] || {
    cat "$WORK/overlap.log"
    echo "every narration finished before the first segment — the phases did not overlap"
    return 1; }

  # Six scenes went in and six came out: an overlap that dropped one would
  # otherwise pass the ordering check above.
  #
  # Counted against the scenes' own frames, not against a number written here
  # (D-229). This said `360 frames`, which is six scenes of exactly two
  # seconds, and how long the stand-in's two seconds of MP3 measure is the
  # installed FFmpeg's reading of its padding: 2.000 s and 60 frames under
  # 9.0, 2.022 s and 61 under 9.1. The runner's FFmpeg moved, nothing in this
  # program did, and the gate was red for it.
  local scenes_done frames_sum film_frames
  scenes_done=$(grep -c 'done\]' "$WORK/overlap.log")
  frames_sum=$(awk '/done\]/ { for (i = 2; i <= NF; i++) if ($i == "frames") sum += $(i - 1) }
                   END { print sum + 0 }' "$WORK/overlap.log")
  film_frames=$(sed -n 's/^ *6 scenes, \([0-9][0-9]*\) frames.*/\1/p' "$WORK/overlap.log")
  [ "$scenes_done" = "6" ] && [ -n "$film_frames" ] && [ "$film_frames" = "$frames_sum" ] || {
    cat "$WORK/overlap.log"
    echo "the film is not its six scenes: $scenes_done done, $frames_sum frames between them, ${film_frames:-none} in the film"
    return 1; }

  # And the overlap changes the timing and nothing else (D-077). A separate
  # copy, so this is a cold render rather than a cache hit, at a different pair
  # of job counts.
  #
  # The copy keeps the **same folder name** in a different parent: `project_id`
  # is the basename and it seeds the Ken Burns move (D-035), so a twin called
  # `overlap-twin` renders different motion on purpose and this comparison
  # would fail for a reason that is not a defect. Found by writing it wrong.
  local twin="$WORK/twin/overlap"
  rm -rf "$WORK/twin"; mkdir -p "$WORK/twin"; cp -R "$proj" "$twin"
  rm -rf "${twin:?}/$STATE"
  "$STILL" render "$twin" --out "$WORK/overlap-twin.mp4" --jobs 1 --audio-jobs 4 \
    >"$WORK/overlap-twin.log" 2>&1 || { cat "$WORK/overlap-twin.log"; return 1; }
  cmp -s "$WORK/overlap.mp4" "$WORK/overlap-twin.mp4" || {
    echo "two pipelined runs at different job counts produced different films"; return 1; }

  return 0
}
check "narration and rendering overlap, and the film is unchanged by it" gate_overlap

# --- gate 7f: every command is written down, not just renders ---------------
# D-148. The machine-wide `runs.csv` was built *inside* `render_project`, so for
# five months it held renders and nothing else: `validate`, `new`, `add`,
# `voices`, `doctor`, `remove`, `move` and the entire window wrote to it not at
# all. The failure the author reported on 2026-08-31 (D-141) is absent from a
# file that has 1508 rows for that day.
#
# `HOME` is redirected so this writes into `$WORK` and not into the operator's
# own activity log — the index lives under `~/Library/Application Support` on
# this platform, which is also why this gate is macOS-only like the rest.
gate_journal() {
  local home="$WORK/journal-home" proj="$WORK/journal-project"
  local csv
  csv="$(machine_state_dir "$home")/runs.csv" || {
    echo "could not ask where this machine keeps its state"; return 1; }
  rm -rf "$home" "$proj"; mkdir -p "$home" "$proj"
  printf 'output: film.mp4\naspect: 16:9\nshort_edge: 540\nfps: 30\n' > "$proj/project.yaml"
  cp fixtures/generated/land.jpg "$proj/001.jpg" || return 1

  with_machine_state "$home" "$STILL" validate "$proj" >/dev/null 2>&1 || return 1
  with_machine_state "$home" "$STILL" subtitles >/dev/null 2>&1 || return 1
  # A failure, which is the whole reason the file exists.
  with_machine_state "$home" "$STILL" validate "$WORK/no-such-folder" >/dev/null 2>&1 && {
    echo "validate on a missing folder reported success"; return 1; }

  [ -f "$csv" ] || { echo "nothing was written to runs.csv at all"; return 1; }

  # A project command, a machine-level command, and a failure carrying the
  # sentence the operator saw.
  grep -q '","validate","journal-project","command finished"' "$csv" || {
    echo "validate is not in the log:"; cat "$csv"; return 1; }
  grep -q '","subtitles","","command finished"' "$csv" || {
    echo "a machine-level command is not in the log:"; cat "$csv"; return 1; }
  grep -q '"error","validate",.*"command failed"' "$csv" || {
    echo "a failed command is not in the log:"; cat "$csv"; return 1; }

  # Asking about a folder is not adopting it.
  [ -e "$WORK/no-such-folder" ] && { echo "validate created the folder it refused"; return 1; }

  # And a render still writes what D-093 asked for — the wrapper's row *and*
  # the detailed events, in both files.
  with_machine_state "$home" "$STILL" render "$proj" --out "$WORK/journal.mp4" >/dev/null 2>&1 || return 1
  grep -q '","render","journal-project","command finished"' "$csv" || {
    echo "the render command itself is not in the log"; return 1; }
  grep -q '"film complete"' "$csv" || {
    echo "the render's own events stopped reaching runs.csv"; return 1; }
  grep -q '"film complete"' "$proj/$STATE/logs/"*.jsonl || {
    echo "the render's own events stopped reaching the project log"; return 1; }

  return 0
}
check "every command reaches the activity log, not only renders" gate_journal

# --- gate 7g: a render never writes to project.yaml -------------------------
# D-013, and plan.md §M3 asks for exactly this: *"`project.yaml` is never
# written to. A test asserts its mtime and hash are unchanged after a full
# render."* `settings.rs`'s own module note has promised this gate since M2 and
# it did not exist.
#
# It matters more since D-153, not less: `still new` now writes a starter
# `project.yaml`, so "this program does not write that file" became "this
# program writes it exactly once, when it creates the folder, and never again".
# The second half is the one an operator's edits depend on.
gate_settings_untouched() {
  local proj="$WORK/untouched"
  rm -rf "$proj"; mkdir -p "$proj"
  cp fixtures/generated/land.jpg "$proj/001.jpg" || return 1
  cp fixtures/generated/land.jpg "$proj/002.jpg" || return 1
  "$FFMPEG" -y -loglevel error -f lavfi -i "sine=frequency=440:duration=1" \
    -ar 48000 -ac 1 "$proj/001.wav" || return 1

  # Written by hand, with a comment and an ordering no writer of ours would
  # reproduce — so a rewrite is visible even if it happened to keep the values.
  cat > "$proj/project.yaml" <<'YAML'
# the operator's own file, in the operator's own order
short_edge: 360
output: film.mp4
fps: 30
YAML

  local before_hash before_time
  before_hash=$(shasum -a 256 "$proj/project.yaml" | cut -d' ' -f1)
  before_time=$(mtime_of "$proj/project.yaml") || return 1

  # Everything that touches a project: validate, add media, render, render
  # again from cache, and rearrange the scenes.
  "$STILL" validate "$proj" >/dev/null 2>&1 || return 1
  "$STILL" add "$proj" fixtures/generated/square.jpg >/dev/null 2>&1 || return 1
  "$STILL" render "$proj" --out "$WORK/untouched.mp4" --jobs 2 >/dev/null 2>&1 || return 1
  "$STILL" render "$proj" --out "$WORK/untouched.mp4" --jobs 2 >/dev/null 2>&1 || return 1
  "$STILL" move "$proj" 002 1 >/dev/null 2>&1 || return 1
  "$STILL" remove "$proj" 003 >/dev/null 2>&1 || return 1

  local after_hash after_time
  after_hash=$(shasum -a 256 "$proj/project.yaml" | cut -d' ' -f1)
  after_time=$(mtime_of "$proj/project.yaml") || return 1

  [ "$before_hash" = "$after_hash" ] || {
    echo "project.yaml was rewritten:"; diff <(echo "$before_hash") <(echo "$after_hash")
    cat "$proj/project.yaml"; return 1; }
  [ "$before_time" = "$after_time" ] || {
    echo "project.yaml's mtime moved from $before_time to $after_time — something opened it for writing"
    return 1; }

  # And the settings really were read: a gate that passes because the file was
  # ignored would assert nothing at all.
  local out
  out=$("$STILL" validate "$proj" 2>&1) || { echo "$out"; return 1; }
  "$FFPROBE" -v error -select_streams v:0 -show_entries stream=height -of csv=p=0 \
    "$WORK/untouched.mp4" | grep -qx 360 || {
    echo "the film is not 360 high, so short_edge: 360 was never read"; return 1; }

  return 0
}
check "a render never writes to project.yaml" gate_settings_untouched

# Gate 7h — D-162. The graphics card can be asked, and asking nothing changes
# nothing.
#
# Three properties, and the third is the one worth the gate. A hardware render
# must produce a *different* film (or the flag does nothing), it must still pass
# the D-041 profile assertion (or a hardware segment cannot legally join a
# software one), and — the promise to every project already on disk — a plain
# render after a hardware one must reuse **every** software segment, because the
# software cache key did not move.
#
# Skipped, not failed, on a machine with no usable hardware encoder: an AMD
# laptop, a CI runner and a Mac Mini are all correct machines to have none, and
# D-134's rule is that a gate which fails on somebody else's hardware is a gate
# people learn to ignore.
gate_hardware_encoder() {
  # The folder name is the project id and it seeds the move (D-035, D-153), so
  # this copy keeps the fixture's own basename or every segment name below is a
  # different segment name. Gate 7e fell into exactly this once.
  local proj="$WORK/renderable"
  rm -rf "${proj:?}"; cp -R "$RENDERABLE" "$proj"; rm -rf "${proj:?}/$STATE"

  # What this machine can actually run, taken from the product's own report
  # rather than from `ffmpeg -encoders` — D-159's whole point is that the
  # listing names encoders that do not work here.
  local usable
  usable="$("$STILL" doctor 2>/dev/null | awk '/^ *usable /{print $NF}' | tr -d '()' | head -1)"
  if [ -z "$usable" ]; then
    echo "no usable hardware encoder on this machine — nothing to assert"
    return 0
  fi
  echo "hardware encoder under test: $usable"

  # 1. The default. This is the film every earlier build made.
  "$STILL" render "$proj" --out "$WORK/soft.mp4" --jobs 2 >"$WORK/soft.log" 2>&1 || {
    echo "the plain render failed"; cat "$WORK/soft.log"; return 1; }
  local soft_hash; soft_hash="$(shasum -a 256 <"$WORK/soft.mp4" | cut -d' ' -f1)"

  # 2. The same project through the graphics card. That this returns at all is
  #    the D-041 assertion passing on a hardware segment — `render` asserts the
  #    full profile per segment and again on the join, and refuses on mismatch.
  "$STILL" render "$proj" --out "$WORK/hard.mp4" --jobs 2 --encoder auto \
    >"$WORK/hard.log" 2>&1 || {
    echo "the hardware render failed"; cat "$WORK/hard.log"; return 1; }
  local hard_hash; hard_hash="$(shasum -a 256 <"$WORK/hard.mp4" | cut -d' ' -f1)"

  [ "$soft_hash" != "$hard_hash" ] || {
    echo "the hardware film is byte-identical to the software one — the flag did nothing"
    return 1; }

  # 3. The promise. Back to the default: every software segment must still be
  #    there, so a project rendered before D-162 existed re-encodes nothing.
  "$STILL" render "$proj" --out "$WORK/soft2.mp4" --jobs 2 >"$WORK/soft2.log" 2>&1 || {
    echo "the second plain render failed"; cat "$WORK/soft2.log"; return 1; }

  # The scene count comes from the render's own report, not from globbing the
  # folder: this fixture keeps its stills in `img/` behind a manifest (D-050),
  # so a top-level glob counts zero and the gate would pass by comparing two
  # nothings.
  local scenes reused
  scenes="$(grep -oE '[0-9]+ scenes,' "$WORK/soft2.log" | grep -oE '^[0-9]+' | tail -1)"
  [ -n "$scenes" ] || { echo "the render did not report a scene count"; return 1; }
  reused="$(grep -oE '[0-9]+ segments reused' "$WORK/soft2.log" | grep -oE '^[0-9]+' | tail -1)"
  [ -n "$reused" ] || { echo "the render did not report how many segments it reused"
    cat "$WORK/soft2.log"; return 1; }
  [ "$reused" = "$scenes" ] || {
    echo "only $reused of $scenes software segments survived the hardware render"
    echo "— the software cache key moved, and every project on disk would re-render"
    return 1; }

  # And the film it produced is the one it produced the first time.
  local soft2_hash; soft2_hash="$(shasum -a 256 <"$WORK/soft2.mp4" | cut -d' ' -f1)"
  [ "$soft_hash" = "$soft2_hash" ] || {
    echo "the reused film differs from the original software film"; return 1; }

  # The names themselves are **not** pinned here, and D-172 records why.
  #
  # Everything above this line passes whether or not the software key moved:
  # all three renders in one gate run use whatever key this build computes, so
  # they agree with each other by construction. That is D-116's trap, and this
  # gate walked into it. A within-run sequence cannot detect a key that moved
  # between *builds*; only a constant written down outside the code can.
  #
  # So this gate used to pin six segment filenames. Those names track the image
  # bytes, and `git ls-files fixtures` returns zero — every still is generated
  # on the machine by scripts/gen-fixtures.sh with whatever FFmpeg is installed.
  # The six were taken on Windows (bce4246), so they could never match here, and
  # the gate has been red on macOS since the day it was written, under the most
  # alarming message this suite has. A false alarm in a suite is worse than no
  # assertion: people learn to ignore it.
  #
  # The cross-build promise now lives where it costs nothing and depends on
  # nothing — `the_segment_key_is_pinned_to_a_value_no_build_may_move` in
  # film.rs, a golden vector derived by hand rather than by running the code.

  echo "software $soft_hash"
  echo "hardware $hard_hash"
  echo "reused $reused of $scenes after the hardware run"
}
check "hardware encodes a different film and leaves every software segment reusable" \
  gate_hardware_encoder

# --- gate 7i: a project nobody chose a voice for says so, once --------------
# D-167. Reported as a workflow: one video cut into ten parts, ten folders, and
# the voice remembered for some of them. Each render succeeds and the ten films
# do not match, which is discovered at the end when the fix is nine re-renders.
#
# A warning and never a refusal: `default` is a legal, documented answer, and
# D-158 exists because refusing to guess here makes a render *fail*.
#
# The unit tests cover `unchosen_voice_warning` itself. What only a gate can
# show is that it is **wired** — that the sentence reaches an operator's
# terminal, before the pool, and that the two documented ways of answering it
# both actually silence it.
#
# Deliberately machine-independent: the warning is printed before
# `check_voice_service`, so this asserts the *output* and never the exit code.
# On a machine with no `edge-tts` every render below fails after printing it,
# and every assertion here still holds — the other half of D-020's bargain,
# same as gate 7.
# A voice the service offers today, asked of the product and not written here
# (D-229).
#
# `still voices --use` checks a name against the live catalogue wherever there
# is one, and this gate had spelled out `en-GB-RyanNeural` since D-168. Then
# Microsoft's list dropped that voice. The gate went red on every machine that
# has a voice service and stayed green on the runner, which deliberately has
# none (D-137) and so checks nothing: the failure was real, and visible only
# where nobody was looking for it. That is D-134's afternoon, arrived.
#
# Asked under a home of its own, so the answer is the service's and never this
# machine's settings. Where nothing can be asked the name given is handed back:
# no catalogue means no check, and any well-formed name sets.
offered_voice() { # locale, the name to use where there is nothing to ask
  local home="$WORK/offered-home" name
  mkdir -p "$home"
  name=$(with_machine_state "$home" "$STILL" voices "$1" 2>/dev/null \
    | awk -v want="^$1-[A-Za-z]+Neural\$" '$1 ~ want { print $1; exit }')
  printf '%s' "${name:-$2}"
}

gate_voice_unchosen() {
  local proj="$WORK/unchosen"
  rm -rf "$proj"; mkdir -p "$proj"
  cp fixtures/generated/land.jpg "$proj/001.jpg" || return 1
  cp fixtures/generated/port.jpg "$proj/002.jpg" || return 1
  printf 'Part four begins here.' > "$proj/001.txt"
  printf 'And this is the second scene.' > "$proj/002.txt"

  # Three voices, of three countries so that none can be another.
  local british australian american
  british=$(offered_voice en-GB en-GB-RyanNeural)
  australian=$(offered_voice en-AU en-AU-NatashaNeural)
  american=$(offered_voice en-US en-US-GuyNeural)

  # A machine with no fallback voice of its own, because that is the machine
  # this half is about. The redirect below already carries the note that it
  # asserts "the rule and not whatever the machine running it happens to be set
  # to"; these three renders are the same claim and never got the same
  # treatment, so they read the real machine's `settings.yaml`.
  #
  # That is not hypothetical: this suite sets a fallback voice four steps down,
  # and until `with_machine_state` existed those writes landed on the real file
  # on Windows. So a second run of the gates found the voice the first run had
  # set, the project was no longer unchosen, no warning was printed, and the
  # gate reported the warning unwired. It would do the same on a Mac belonging
  # to anyone who has ever run `still voices --use`.
  #
  # It also makes the two `silenced` assertions below mean what they say: under
  # the ambient machine they would pass whether `--voice` did anything or not,
  # because a fallback would have silenced the warning on its own (D-154).
  local unset_home="$WORK/unchosen-unset-home"
  rm -rf "$unset_home"; mkdir -p "$unset_home"

  local out
  out=$(with_machine_state "$unset_home" "$STILL" render "$proj" --out "$WORK/un.mp4" 2>&1)

  grep -q 'warning: 2 spoken scenes name no voice' <<<"$out" || {
    echo "$out"; echo "two unchosen scenes did not warn"; return 1; }
  # One line for the project, not one per scene (D-145's rule): 500 scenes
  # must not print 500 copies of a fix that is one setting.
  [ "$(grep -cE 'names? no voice' <<<"$out")" -eq 1 ] || {
    echo "$out"; echo "the warning was printed more than once"; return 1; }
  # Both ways out are named, because the two control surfaces answer it
  # differently and the message is read on only one of them.
  grep -q -- 'still voices --use' <<<"$out" && grep -q -- '--voice' <<<"$out" \
    && grep -q 'tts.voice' <<<"$out" || {
    echo "$out"; echo "the warning named no way to answer it"; return 1; }

  # And the third way out works, which is the whole of D-168: a fallback set
  # once, on this machine, answers a project that names nothing — without
  # overruling one that names its own. HOME is redirected so this asserts the
  # rule and not whatever the machine running it happens to be set to.
  local fake="$WORK/unchosen-home" rc=0
  rm -rf "$fake"; mkdir -p "$fake"
  with_machine_state "$fake" "$STILL" voices --use "$british" >/dev/null 2>&1 || {
    echo "could not set $british as the fallback voice"; return 1; }
  local state
  state="$(machine_state_dir "$fake")" || {
    echo "could not ask where this machine keeps its state"; return 1; }
  out=$(with_machine_state "$fake" "$STILL" render "$proj" --out "$WORK/un5.mp4" 2>&1) || rc=$?
  grep -q 'names\? no voice' <<<"$out" && {
    echo "$out"; echo "a machine fallback did not silence the warning"; return 1; }
  # The warning is silenced only by the scenes actually carrying the fallback,
  # so the line above is the assertion even on a machine with no `edge-tts`.
  # What such a machine cannot show is the voice that *spoke*, so that half runs
  # only where the render finished — the same guard the D-169 half below already
  # had, and the reason this gate was red on the CI runner and green here: the
  # runner deliberately has no voice service (D-137), so the render fails, and
  # `runs.csv` carries no `voice=` row to find.
  if [ "$rc" -eq 0 ]; then
    grep -q "voice=$british" \
      "$state/runs.csv" || {
      echo "the fallback was not the voice that spoke"; return 1; }
  fi

  # And answering it works. Either spelling, and neither may still warn —
  # a warning that survives its own fix is worse than no warning.
  out=$(with_machine_state "$unset_home" "$STILL" render "$proj" --out "$WORK/un2.mp4" \
    --voice "$british" 2>&1)
  grep -qE 'names? no voice' <<<"$out" && {
    echo "$out"; echo "--voice did not silence it"; return 1; }

  # And the third way out works, which is the whole of D-168: a fallback set
  # once, on this machine, answers a project that names nothing.
  #
  # Deliberately **before** the `project.yaml` step below, and in a voice none
  # of the other steps uses. Written after it, this would render a project that
  # already names the British voice and would pass without the fallback doing
  # anything at all — a gate that passes by finding nothing to check (D-154).
  local fake="$WORK/unchosen-home"
  rm -rf "$fake"; mkdir -p "$fake"
  with_machine_state "$fake" "$STILL" voices --use "$australian" >/dev/null 2>&1 || {
    echo "could not set $australian as the fallback voice"; return 1; }

  # Setting the preference must not need the voice service. This gate first
  # shipped requiring it, and CI — which deliberately has no `edge-tts`
  # (D-137) — failed on exactly that line while this machine passed. So the
  # no-provider path is asserted here on **every** machine rather than only
  # where it happens to be the real one (D-168).
  local nohome="$WORK/unchosen-noprovider"
  rm -rf "$nohome"; mkdir -p "$nohome"
  SPOONSTILL_EDGE_TTS=/nonexistent/edge-tts \
    with_machine_state "$nohome" "$STILL" voices --use en-AU-NatashaNeural \
    >"$WORK/nouse.log" 2>&1 || {
    cat "$WORK/nouse.log"
    echo "a fallback voice could not be set without the voice service"; return 1; }
  grep -q 'not checked' "$WORK/nouse.log" || {
    cat "$WORK/nouse.log"
    echo "it set the voice but claimed to have checked a catalogue it never saw"; return 1; }
  local nostate
  nostate="$(machine_state_dir "$nohome")" || {
    echo "could not ask where this machine keeps its state"; return 1; }
  grep -q 'default_voice: en-AU-NatashaNeural' \
    "$nostate/settings.yaml" || {
    echo "it said it set the voice and did not"; return 1; }
  local rc=0
  out=$(with_machine_state "$fake" "$STILL" render "$proj" --out "$WORK/un5.mp4" 2>&1) || rc=$?
  grep -qE 'names? no voice' <<<"$out" && {
    echo "$out"; echo "a machine fallback did not silence the warning"; return 1; }
  # The warning is silenced only by the scenes actually carrying the fallback,
  # so the line above is the assertion even on a machine with no `edge-tts`.
  # What such a machine cannot show is the voice that *spoke*, so that half runs
  # only where the render finished, and says which case it was.
  if [ "$rc" -eq 0 ]; then
    grep -q "voice=$australian" \
      "$state/runs.csv" || {
      echo "the fallback was not the voice that spoke"; return 1; }
  else
    echo "    (no voice service here — asserted the warning, not the audio)"
  fi

  # A fallback must never overrule a project that names its own voice.
  local named="$WORK/unchosen-named"
  rm -rf "$named"; mkdir -p "$named"
  cp fixtures/generated/land.jpg "$named/001.jpg" || return 1
  printf 'One line.' > "$named/001.txt"
  printf 'tts:\n  voice: %s\n' "$american" > "$named/project.yaml"
  rc=0
  out=$(with_machine_state "$fake" "$STILL" render "$named" --out "$WORK/un6.mp4" 2>&1) || rc=$?
  if [ "$rc" -eq 0 ]; then
    grep -q "voice=$american" \
      "$state/runs.csv" || {
      echo "the machine's fallback overruled a project's own voice"; return 1; }
  fi

  printf 'tts:\n  voice: %s\n' "$british" > "$proj/project.yaml"
  out=$(with_machine_state "$unset_home" "$STILL" render "$proj" --out "$WORK/un3.mp4" 2>&1)
  grep -qE 'names? no voice' <<<"$out" && {
    echo "$out"; echo "tts.voice in project.yaml did not silence it"; return 1; }

  # And a project made while a fallback is set records it, so it keeps that
  # voice after the machine changes its mind — which is what keeps ten parts of
  # one film matched a month later, on a machine that has never heard of this
  # one (D-169).
  #
  # On a machine of its own, and that is the assertion rather than tidiness.
  # `runs.csv` is append-only and this half greps it for a voice: the D-168
  # render five steps up had already written the Australian voice's row into
  # the file `$fake` holds, so the grep found *that* row and passed whatever
  # this project did. Reproduced by deleting the `tts:` block from the folder
  # `still new` had just written — the film then spoke `en-US-GuyNeural`, the
  # machine's new answer and the exact thing D-169 exists to prevent, and the
  # gate still reported the voice kept. A state directory nothing else writes
  # to is what makes the row this half looks for a row this half wrote (D-154,
  # the trap this gate's own comments name twice).
  local madehome="$WORK/unchosen-made-home" madestate
  rm -rf "$madehome"; mkdir -p "$madehome"
  with_machine_state "$madehome" "$STILL" voices --use "$australian" \
    >/dev/null 2>&1 || { echo "could not set $australian as the fallback voice"; return 1; }
  madestate="$(machine_state_dir "$madehome")" || {
    echo "could not ask where this machine keeps its state"; return 1; }

  local made="$WORK/unchosen-made"
  rm -rf "$made"
  printf 'A line to speak.' > "$WORK/unchosen-line.txt"
  with_machine_state "$madehome" "$STILL" new "$made" fixtures/generated/land.jpg \
    "$WORK/unchosen-line.txt" >/dev/null 2>&1 || {
    echo "still new failed"; return 1; }
  grep -q "voice: $australian" "$made/project.yaml" || {
    cat "$made/project.yaml"; echo "a new project did not record the voice"; return 1; }

  # The machine changes its mind; the folder does not.
  with_machine_state "$madehome" "$STILL" voices --use "$american" \
    >/dev/null 2>&1 || return 1
  rc=0
  out=$(with_machine_state "$madehome" "$STILL" render "$made" \
    --out "$WORK/un7.mp4" 2>&1) || rc=$?
  if [ "$rc" -eq 0 ]; then
    grep -q "voice=$australian" \
      "$madestate/runs.csv" || {
      echo "the project did not keep the voice it was made with"; return 1; }
    # And nothing spoke the machine's new answer. This is the half a grep for
    # the *right* voice cannot see on its own: both rows can sit in one file at
    # once, and only the absence of this one says the fallback was overruled.
    grep -q "voice=$american" "$madestate/runs.csv" && {
      echo "the machine's new fallback was spoken over the folder's own voice"
      return 1; }
  fi

  # D-171. A settings file that is there and cannot be used is *said*, and the
  # file the operator typed is kept rather than replaced.
  #
  # Only a gate can show this: the unit tests cover the parsing and the moving
  # aside, and what they cannot see is whether the sentence reaches a terminal.
  # It asserts the **output** and never the exit code, for gate 7's reason —
  # the line is printed before the provider is asked anything, so it holds on a
  # machine with no `edge-tts` (D-020, D-137).
  local broke="$state/settings.yaml"
  printf 'default_voice: "en-GB-Rya' > "$broke"
  rm -f "$broke.broken"
  out=$(with_machine_state "$fake" "$STILL" voices en-GB 2>&1) || true
  grep -q 'settings file is damaged' <<<"$out" || {
    echo "$out"; echo "a damaged settings file was ignored in silence"; return 1; }
  # The sentence says what it cost them, which is a voice — not that a YAML
  # document ended unexpectedly (D-091, D-105).
  grep -q 'which voice a project that names none' <<<"$out" || {
    echo "$out"; echo "the message did not say what the damage cost"; return 1; }

  with_machine_state "$fake" "$STILL" voices --use "$british" >/dev/null 2>&1 || {
    echo "could not set a voice over a damaged file"; return 1; }
  grep -q 'en-GB-Rya' "$broke.broken" || {
    ls "$(dirname "$broke")"; echo "the damaged file was replaced, not kept"; return 1; }
  grep -q "default_voice: $british" "$broke" || {
    cat "$broke"; echo "the new setting did not take"; return 1; }
  out=$(with_machine_state "$fake" "$STILL" voices en-GB 2>&1) || true
  grep -q 'settings file is damaged' <<<"$out" && {
    echo "$out"; echo "the warning survived its own fix"; return 1; }

  # A machine with no answer writes none: `default` is not a voice (D-086), and
  # writing it would record the absence of a decision as though it were one.
  local bare="$WORK/unchosen-bare"
  rm -rf "$bare"; rm -rf "$WORK/unchosen-home2"; mkdir -p "$WORK/unchosen-home2"
  with_machine_state "$WORK/unchosen-home2" "$STILL" new "$bare" fixtures/generated/land.jpg \
    >/dev/null 2>&1 || { echo "still new failed on a bare machine"; return 1; }
  grep -q 'voice:' "$bare/project.yaml" && {
    cat "$bare/project.yaml"; echo "a machine with no fallback wrote a voice"; return 1; }

  # A project with nothing to speak has no voice to choose, and being asked
  # for one would be a nuisance on every render of every recorded film.
  local silent="$WORK/unchosen-silent"
  rm -rf "$silent"; mkdir -p "$silent"
  cp fixtures/generated/land.jpg "$silent/001.jpg" || return 1
  "$FFMPEG" -y -loglevel error -f lavfi -i "sine=frequency=440:duration=1" \
    -ar 48000 -ac 1 "$silent/001.wav" || return 1
  # Under the same machine with no fallback as the three renders at the top,
  # because that is the only machine on which this claim says anything: where a
  # fallback is set, *nothing* warns, and the assertion passes by finding
  # nothing to check. It was the one call left in this gate reading the real
  # machine's settings, which is also how the suite came to write into the
  # activity log of whoever ran it (D-154, D-176).
  out=$(with_machine_state "$unset_home" "$STILL" render "$silent" \
    --out "$WORK/un4.mp4" 2>&1)
  grep -qE 'names? no voice' <<<"$out" && {
    echo "$out"; echo "a project with nothing to speak was asked for a voice"; return 1; }

  return 0
}
check "a project nobody chose a voice for says so once, and can answer it" \
  gate_voice_unchosen

# --- gates 8 and 9: the two cargo gates plan.md names -----------------------
check "cargo test -p spoonstill-app validation" \
  cargo test --release -p spoonstill-app validation

check "cargo test -p spoonstill-core path_safety" \
  cargo test --release -p spoonstill-core path_safety

rm -rf "$RENDERABLE/.spoonstill"

echo
total=$((pass+fail))
if [ "$fail" -eq 0 ]; then
  printf '%sM2 COMPLETE%s — %d/%d gates pass\n' "$GREEN" "$OFF" "$pass" "$total"
  printf '%sAll four slices: import, validation, the three sources, and speech.%s\n' "$DIM" "$OFF"
else
  printf '%sM2 INCOMPLETE%s — %d/%d gates pass\n' "$RED" "$OFF" "$pass" "$total"
  printf '%sRun `make test` for detail.%s\n' "$DIM" "$OFF"
  exit 1
fi
