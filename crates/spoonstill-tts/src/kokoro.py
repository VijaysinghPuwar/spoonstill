"""spoonstill's local voice kit (D-220): the voices made on this computer, and word timing.

Written by spoonstill into its own private environment and run by it, one command per call:

    speak   MODELS THREADS VOICE SPEED TEXT_FILE OUT_WAV   say one scene's line in one of VOICES
    align   MODELS THREADS WAV TEXT_FILE OUT_TSV           when each word of TEXT_FILE is said in WAV
    prepare MODELS                                         fetch and check the models, load them once
    bubbles MODELS THREADS FFMPEG LIST_FILE OUT_TSV        each picture's thought bubble, and its points of interest
    depth   MODELS THREADS FFMPEG LIST_FILE                how far away each part of each picture is

THREADS is how many cores one call may use; spoonstill runs several calls at once and divides the
machine between them. Only `prepare` touches the network: the word-timing model is fetched into
MODELS/whisper-base.en and read from there, never from a hub.

Nothing here is a server: every call loads what it needs, does one thing and exits, so a render
that is stopped leaves no process behind. Loading is cheap next to the work (measured: 0.3 s for
the voice model, 0.4 s for the word-timing one). Errors are one line on stderr and a non-zero exit;
spoonstill shows that line to the operator.

The voices are blends of Kokoro-82M's voice styles (Apache-2.0) with a mood read off every
sentence: the mood nudges the speed, mixes in an energetic or a soft partner colour, sets the
loudness and the pause after the sentence. They were designed for the author's Recap Forge and
are reproduced here recipe for recipe, so a line sounds the same in both programs.
"""
import hashlib
import json
import os
import re
import sys
import wave

KOKORO_FILES = {
    # name: (url, size in bytes, sha256). The sizes are the release's own; the digests were
    # taken from those downloads, because the release publishes none.
    "kokoro-v1.0.onnx": (
        "https://github.com/thewh1teagle/kokoro-onnx/releases/download/model-files-v1.0/kokoro-v1.0.onnx",
        325532387, "7d5df8ecf7d4b1878015a32686053fd0eebe2bc377234608764cc0ef3636a6c5"),
    "voices-v1.0.bin": (
        "https://github.com/thewh1teagle/kokoro-onnx/releases/download/model-files-v1.0/voices-v1.0.bin",
        28214398, "bca610b8308e8d99f32e6fe4197e7ec01679264efed0cac9140fe9c29f1fbf7d"),
}
WHISPER = "base.en"
SR = 24000

# The image model that finds thought bubbles (D-223): CLIP ViT-B/32's vision half, quantized —
# the very file Recap Forge uses, with the digest it pins.
VISION_FILE = ("vision_model_quantized.onnx",
               "https://huggingface.co/Xenova/clip-vit-base-patch32/resolve/main/onnx/vision_model_quantized.onnx",
               89117001, "583fd1110a514667812fee7d684952aaf82a99b959760c8d7dca7e0ab9839299")

# The model that tells near from far for the living pictures (D-225): Depth Anything V2 Small,
# Apache-2.0, the ONNX build Recap Forge downloads, with the digest it pins.
DEPTH_FILE = ("depth_anything_v2_vits.onnx",
              "https://github.com/fabio-sim/Depth-Anything-ONNX/releases/download/v2.0.0/"
              "depth_anything_v2_vits.onnx",
              99373606, "d2b11a11c1d4a12b47608fa65a17ee9a4c605b55ee1730c8e3b526304f2562be")
DEPTH_SIZE = 518
DEPTH_MAP_WIDTH = 640

# name -> recipe: the blend, the partner colours a mood mixes in, the language and the pace.
VOICES = {
    "Atlas": {"mix": {"am_michael": 0.50, "bm_fable": 0.30, "am_eric": 0.20},
              "energetic": {"am_michael": 0.6, "am_fenrir": 0.4}, "soft": {"bm_fable": 0.6, "am_michael": 0.4},
              "lang": "en-us", "speed": 1.05},
    "Kai": {"mix": {"am_fenrir": 0.50, "am_eric": 0.30, "am_liam": 0.20},
            "energetic": {"am_fenrir": 0.7, "am_eric": 0.3}, "soft": {"am_fenrir": 0.5, "am_michael": 0.5},
            "lang": "en-us", "speed": 1.14},
    "Nova": {"mix": {"af_heart": 0.60, "af_bella": 0.20, "af_aoede": 0.20},
             "energetic": {"af_sarah": 0.5, "af_kore": 0.5}, "soft": {"af_nicole": 0.6, "af_heart": 0.4},
             "lang": "en-us", "speed": 1.08},
    "Rex": {"mix": {"am_onyx": 0.45, "am_michael": 0.35, "bm_george": 0.20},
            "energetic": {"am_fenrir": 0.5, "am_onyx": 0.5}, "soft": {"bm_george": 0.6, "am_onyx": 0.4},
            "lang": "en-us", "speed": 1.0},
    "Leo": {"mix": {"am_puck": 0.55, "am_fenrir": 0.25, "am_echo": 0.20},
            "energetic": {"am_puck": 0.7, "am_fenrir": 0.3}, "soft": {"am_puck": 0.5, "am_michael": 0.5},
            "lang": "en-us", "speed": 1.12},
    "Arthur": {"mix": {"bm_george": 0.50, "bm_fable": 0.35, "bm_lewis": 0.15},
               "energetic": {"bm_fable": 0.6, "bm_george": 0.4}, "soft": {"bm_george": 0.7, "bm_lewis": 0.3},
               "lang": "en-gb", "speed": 1.06},
    "Luna": {"mix": {"af_nicole": 0.50, "af_heart": 0.30, "af_sky": 0.20},
             "energetic": {"af_heart": 0.6, "af_nicole": 0.4}, "soft": {"af_nicole": 0.8, "af_sky": 0.2},
             "lang": "en-us", "speed": 1.02},
    "Aria": {"mix": {"af_bella": 0.55, "af_kore": 0.25, "af_heart": 0.20},
             "energetic": {"af_bella": 0.6, "af_sarah": 0.4}, "soft": {"af_heart": 0.7, "af_bella": 0.3},
             "lang": "en-us", "speed": 1.12},
    "Elena": {"mix": {"bf_emma": 0.60, "bf_isabella": 0.30, "bf_alice": 0.10},
              "energetic": {"bf_emma": 0.6, "bf_isabella": 0.4}, "soft": {"bf_emma": 0.7, "bf_lily": 0.3},
              "lang": "en-gb", "speed": 1.06},
    "Arjun": {"mix": {"hm_omega": 0.60, "hm_psi": 0.40},
              "energetic": {"hm_omega": 0.8, "hm_psi": 0.2}, "soft": {"hm_psi": 0.6, "hm_omega": 0.4},
              "lang": "hi", "speed": 1.05},
    "Vikram": {"mix": {"hm_psi": 0.55, "hm_omega": 0.20, "am_onyx": 0.25},
               "energetic": {"hm_psi": 0.7, "hm_omega": 0.3}, "soft": {"hm_psi": 0.6, "am_onyx": 0.4},
               "lang": "hi", "speed": 0.98},
    "Meera": {"mix": {"hf_alpha": 0.55, "hf_beta": 0.45},
              "energetic": {"hf_beta": 0.6, "hf_alpha": 0.4}, "soft": {"hf_alpha": 0.8, "hf_beta": 0.2},
              "lang": "hi", "speed": 1.02},
    "Kabir": {"mix": {"hm_omega": 0.60, "am_fenrir": 0.25, "am_puck": 0.15},
              "energetic": {"hm_omega": 0.6, "am_fenrir": 0.4}, "soft": {"hm_omega": 0.8, "am_puck": 0.2},
              "lang": "hi", "speed": 1.12},
    "Anaya": {"mix": {"hf_beta": 0.60, "af_bella": 0.25, "af_heart": 0.15},
              "energetic": {"hf_beta": 0.6, "af_bella": 0.4}, "soft": {"hf_beta": 0.7, "af_heart": 0.3},
              "lang": "hi", "speed": 1.08},
    "Kavya": {"mix": {"hf_alpha": 0.65, "af_nicole": 0.35},
              "energetic": {"hf_alpha": 0.7, "af_heart": 0.3}, "soft": {"hf_alpha": 0.6, "af_nicole": 0.4},
              "lang": "hi", "speed": 1.0},
}

# mood -> (speed factor, partner colour, partner weight, gain dB, pause after the sentence in seconds)
MOODS = {
    "shout": (1.06, "energetic", 0.35, 1.5, 0.20),
    "excited": (1.05, "energetic", 0.25, 1.0, 0.20),
    "question": (1.00, "energetic", 0.10, 0.0, 0.26),
    "tense": (0.95, "soft", 0.20, -1.0, 0.36),
    "sad": (0.92, "soft", 0.35, -1.5, 0.42),
    "calm": (1.00, None, 0.0, 0.0, 0.26),
}
EXCITE = re.compile(r"\b(suddenly|boom|burst|exploded?|shocked?|incredible|impossible|unbelievable|insane|"
                    r"power|roar\w*|slam\w*|smash\w*|attack\w*|strik\w*|level up|rank|legendary|victory|won|"
                    r"faster|instantly|wild|crazy|amazing|huge|massive)\b", re.I)
TENSE = re.compile(r"\b(slowly|quietly|whisper\w*|danger\w*|fear\w*|afraid|dread|cold|silence|silent|dark\w*|"
                   r"trembl\w*|shiver\w*|creep\w*|ominous|stared|glared|warning|careful)\b", re.I)
SAD = re.compile(r"\b(tears?|cried|cry|crying|sob\w*|died|dead|death|grief|sorrow\w*|alone|lonely|"
                 r"sorry|regret\w*|lost|goodbye|mourn\w*|heartbroken)\b", re.I)
SHOUT_VERB = re.compile(r"\b(shouted|yelled|screamed|roared|bellowed|cried out)\b", re.I)
SOUND_WORDS = {
    "whoosh", "woosh", "swoosh", "swish", "fwoosh", "chomp", "munch", "gulp", "crunch", "slurp", "boom", "bang",
    "crash", "slam", "thud", "thump", "wham", "bam", "pow", "whack", "smack", "crack", "snap", "clang", "clank",
    "ding", "zap", "roar", "rumble", "sizzle", "splash", "poof", "thwack", "kaboom", "screech", "growl", "click",
    "clack", "rip", "shing", "shwing", "swing", "whirr", "buzz", "hiss", "drip", "tap", "knock", "boing", "pop",
    "ka-boom", "ba-dum", "thunk", "clap", "creak", "rattle", "vroom", "ting", "plop", "squish", "tsk",
}


class Refused(Exception):
    """A failure with a sentence an operator can act on."""


THREADS = [0]


def threads():
    return THREADS[0] or None


def whisper_dir(models):
    return os.path.join(models, "whisper-" + WHISPER)


# ------------------------------------------------------------------------------------- speech
def is_sound_word(word):
    bare = re.sub(r"[^\w'-]", "", word).lower().replace("-", "")
    return bare in SOUND_WORDS or bool(re.fullmatch(r"([a-z])\1{2,}|(?:ha){2,}|(?:he){2,}", bare))


def split_sentences(text):
    text = re.sub(r"\s+", " ", text).strip()
    parts = re.split(r'(?<=[.!?…।॥])["”\']?\s+(?=["“\']?[A-Z0-9ऀ-ॿ])', text)
    out = []
    for part in parts:
        part = part.strip()
        if not part:
            continue
        if out and len(part) < 6 and not re.search(r"[A-Za-z]{3}", part):
            out[-1] += " " + part
        else:
            out.append(part)
    return out


def mood_of(sentence):
    words = re.findall(r"[A-Za-z'-]+", sentence)
    if words and len(words) <= 2 and all(is_sound_word(w) for w in words):
        return "excited"  # "Whoosh." is performed, not read
    caps = sum(1 for w in re.findall(r"[A-Za-z]{3,}", sentence) if w.isupper())
    if sentence.count("!") >= 2 or caps >= 2 or (SHOUT_VERB.search(sentence) and "!" in sentence):
        return "shout"
    if SAD.search(sentence):
        return "sad"
    if TENSE.search(sentence) and "!" not in sentence:
        return "tense"
    if "!" in sentence or EXCITE.search(sentence):
        return "excited"
    if sentence.rstrip("\"”' ").endswith("?"):
        return "question"
    return "calm"


def speakable(sentence):
    sentence = sentence.replace("—", ", ").replace(" - ", ", ").replace("...", "…")
    return re.sub(r"\*+", "", sentence).strip()


def open_kokoro(models):
    import onnxruntime as rt
    from kokoro_onnx import Kokoro
    options = rt.SessionOptions()
    if threads():
        options.intra_op_num_threads = threads()
    session = rt.InferenceSession(os.path.join(models, "kokoro-v1.0.onnx"), sess_options=options,
                                  providers=["CPUExecutionProvider"])
    return Kokoro.from_session(session, os.path.join(models, "voices-v1.0.bin"))


def speak(models, voice, speed, text_file, out_wav):
    import numpy as np
    recipe = VOICES.get(voice)
    if recipe is None:
        raise Refused(f"there is no voice called {voice!r} here; the voices are {', '.join(VOICES)}")
    with open(text_file, encoding="utf-8") as f:
        text = f.read()
    sentences = split_sentences(text)
    if not sentences:
        raise Refused("the line is empty")
    kokoro = open_kokoro(models)
    styles = {}

    def style(blend):
        key = json.dumps(blend, sort_keys=True)
        if key not in styles:
            total = sum(blend.values())
            styles[key] = sum(w * kokoro.get_voice_style(v) for v, w in blend.items()) / total
        return styles[key]

    pieces, moods = [], []
    for index, sentence in enumerate(sentences):
        mood = mood_of(sentence)
        pace, partner, weight, gain, pause = MOODS[mood]
        colour = style(recipe["mix"])
        if partner and weight > 0:
            colour = colour * (1 - weight) + style(recipe[partner]) * weight
        rate = float(np.clip(recipe["speed"] * speed * pace, 0.6, 1.6))
        said = speakable(sentence)
        if mood in ("excited", "shout") and said.endswith(".") and len(said.split()) <= 2:
            said = said[:-1] + "!"
        audio, rate_hz = kokoro.create(said, voice=colour, speed=rate, lang=recipe["lang"])
        audio = np.asarray(audio, dtype=np.float32)
        if rate_hz != SR:
            raise Refused(f"the voice model spoke at {rate_hz} Hz, not {SR}")
        # The model's own silence is trimmed so the pauses below are exactly what the mood says.
        threshold = max(1e-3, float(np.abs(audio).max(initial=0.0)) * 0.02)
        loud = np.nonzero(np.abs(audio) > threshold)[0]
        if len(loud) == 0:
            continue
        audio = audio[max(0, loud[0] - int(0.02 * SR)): loud[-1] + int(0.04 * SR)]
        pieces.append(audio * (10 ** (gain / 20)))
        moods.append(mood)
        if index < len(sentences) - 1:
            # The pause keeps time with the chosen speed (D-226): a line asked
            # for at 1.1x is a line read 1.1x faster, its breaths included.
            pieces.append(np.zeros(int(pause / speed * SR), np.float32))
    if not pieces:
        raise Refused("the voice model produced only silence for this line")
    samples = np.concatenate(pieces)
    samples = samples / (float(np.abs(samples).max()) or 1.0) * 0.89
    partial = out_wav + ".partial"
    with wave.open(partial, "wb") as w:
        w.setnchannels(1)
        w.setsampwidth(2)
        w.setframerate(SR)
        w.writeframes((np.clip(samples, -1, 1) * 32767).astype("<i2").tobytes())
    os.replace(partial, out_wav)
    print(json.dumps({"voice": voice, "seconds": round(len(samples) / SR, 3), "moods": moods}))


# ------------------------------------------------------------------------------------- timing
def read_wav_16k(path):
    """Mono float samples at 16 kHz, from the PCM WAV spoonstill normalizes every narration to."""
    import numpy as np
    with wave.open(path, "rb") as w:
        channels, width, rate, count = w.getnchannels(), w.getsampwidth(), w.getframerate(), w.getnframes()
        raw = w.readframes(count)
    if width != 2:
        raise Refused(f"{path} is {8 * width}-bit; word timing reads 16-bit PCM")
    x = np.frombuffer(raw, "<i2").astype(np.float32) / 32768.0
    x = x.reshape(-1, channels).mean(axis=1)
    if rate % 16000 == 0:
        step = rate // 16000
        x = x[: len(x) // step * step].reshape(-1, step).mean(axis=1)
    else:
        t = np.arange(0, len(x) / rate, 1 / 16000)
        x = np.interp(t, np.arange(len(x)) / rate, x).astype(np.float32)
    return x.astype(np.float32), len(x) / 16000


def token(word):
    return re.sub(r"[^\w]", "", word.lower())


def align(models, wav, text_file, out_tsv):
    """When each word of the script is said, from what a speech recognizer hears.

    The recognizer's words are matched to the script's in order; a script word it heard is given
    the time it heard it at, and a run of words it did not (a number written as a word and heard
    as a digit, a name it spelled another way) shares the time between its neighbours by length.
    The script's words are what is shown, so its spelling always wins.
    """
    import difflib
    from faster_whisper import WhisperModel
    with open(text_file, encoding="utf-8") as f:
        script = f.read().split()
    if not script:
        raise Refused("the caption is empty")
    if not any(re.search(r"[A-Za-z]", w) for w in script):
        raise Refused("word timing reads English; this caption has no Latin letters")
    samples, seconds = read_wav_16k(wav)
    if not os.path.isfile(os.path.join(whisper_dir(models), "model.bin")):
        raise Refused("the word timing model is not installed; press Install for the local voices")
    model = WhisperModel(whisper_dir(models), device="cpu", compute_type="int8", cpu_threads=threads() or 0)
    segments, _ = model.transcribe(samples, language="en", word_timestamps=True, beam_size=5,
                                   condition_on_previous_text=False, vad_filter=False)
    heard = [(w.word.strip(), float(w.start), float(w.end)) for s in segments for w in (s.words or [])
             if w.word.strip()]
    times = [None] * len(script)
    matcher = difflib.SequenceMatcher(None, [token(w) for w in script], [token(h[0]) for h in heard],
                                      autojunk=False)
    matched = 0
    for block in matcher.get_matching_blocks():
        for k in range(block.size):
            _, start, end = heard[block.b + k]
            times[block.a + k] = [start, end]
            matched += 1
    # Fill the runs nobody heard, by length, between the times either side of them.
    first = heard[0][1] if heard else 0.0
    last = heard[-1][2] if heard else seconds
    index = 0
    while index < len(script):
        if times[index] is not None:
            index += 1
            continue
        run_end = index
        while run_end < len(script) and times[run_end] is None:
            run_end += 1
        lo = times[index - 1][1] if index > 0 else first
        hi = times[run_end][0] if run_end < len(script) else last
        hi = max(hi, lo)
        weights = [max(1, len(token(w))) for w in script[index:run_end]]
        total, clock = sum(weights), lo
        for k, weight in enumerate(weights):
            share = (hi - lo) * weight / total
            times[index + k] = [clock, clock + share]
            clock += share
        index = run_end
    # Never backwards: a recognizer can put two words on one instant.
    for k in range(1, len(times)):
        if times[k][0] < times[k - 1][0]:
            times[k][0] = times[k - 1][0]
        times[k][1] = max(times[k][1], times[k][0])
    # One line a word, `start<TAB>end<TAB>word`: the script was split on whitespace, so no word
    # holds a tab or a newline, and the reader needs no JSON parser.
    partial = out_tsv + ".partial"
    with open(partial, "w", encoding="utf-8") as f:
        f.write(f"# heard {matched} of {len(script)} by {WHISPER}\n")
        for word, (start, end) in zip(script, times):
            f.write(f"{start:.3f}\t{end:.3f}\t{word}\n")
    os.replace(partial, out_tsv)
    print(json.dumps({"words": len(script), "heard": matched}))


# ------------------------------------------------------------------------------- bubbles
# What a window of a picture is compared with (D-223): CLIP's text embeddings of two phrasings of a
# thought bubble and of the thirteen things it was most often mistaken for in the Samir chapter,
# computed once with CLIP's text half and kept here as float16, so the text model is never needed.
BUBBLE_POSITIVE = 2   # the first two rows
BUBBLE_PROMPTS = (
    "fSaVofscGCKlo66mT6UqsBOfIyb4nAQDoSIroyedMQ0TpZGeeaRKJOsnqZoqmRmbXpgcpT8kMaPlpJSj1SRbptih/R/BnJcY"
    "YaCDHzeeoJ5jKmek4qR7JgElbCVDIwUhmSCjmc6hGKVQJVipXCMto94e5yO7nN+n4Cghmh0hJhvHoqalkh0fIGUlGx3QJTEc"
    "JKNxnuuiyxhtnK6l9iScpacYJideoRcoSpqZoUGh1KSupdqWE6Ggnjax2if0p5kdwpatGZMMwKSvJI0kEitxGAGoW41pJTek"
    "DR4CJuodViAPoM+ZA6LCodiidiaIGqgo5Q+IrMEnOiEupB+owCOCH+ob6J0DEDGkLBfXOJEeLyNmGyCmMBfil2Kg659tJbig"
    "1B+xHfqhvpz7ns0Zwh2ul/EoaiPGH7Ahuh1KIKikbhWVoyCRASLpIAsmgqPwnCmluyULpJajsBoJKEwSORHHH6uosKV1o42m"
    "Ux4RHbYkeyPyJCCq8qMwjtOkB53io7ugK57vmWEW1w7AKHkRVp4Go88n5KHGpaQZTR+EGAkdPw2Xo8qnEiK5JK4fFg2wH8eh"
    "uh1tn6ImyKsfJDKp9qDhJeAmDqLiICWhGqWVnSsRfiR6GAae8CY/lDohGyUrn3ilbJQ2HV8lRSIWpK2cqKOpIJwjQyVznHmY"
    "oqTkH+KkHykkkocoW53FoO+c4h8+pDCY6qElmQ0hraJ6oBaf1R1RFG2hpqVcjowbhyLOJDaeeZKFI4onNCYHgvuddyEHpQ2c"
    "7x/BHXGNP6TvJvYh6CEFlhehCpSWnjAhJyVFEOQkUR0bIEgkfBYHJaKkDaWHJEGc2DhRFEQZi6XdpguVTKhSJPUbVSaemYMe"
    "FSiJHSIn9xnNqDy0OpxKGEQVk5x4JN6QfaWInhQlhpR7pRKc8J8IJeEkaSASHauSqaTDIG4hSKSUIgakzxYaJm+k4hkEHdMi"
    "OqSbqGEhoSLzJ0ok3J06JaqhM5xuJCUP+iR9FSEg95aXG5Yd66jBpxgYD6cEmEojLaXcJbSh/RtNGJ4k8iWwIE+iwB06ICkl"
    "ORX/pYqoiBkRJwgl1ZQ0IKcmLaYoHNQL3CQkmCIdbB8eGN+VoZ0vHHkf6phPovYotRPHI1Yf+6P1F0Ge7x6dJcIkSynxIc+d"
    "K6i2KrGDHxjFocOhSqQynpKoZaknH8ebGppEIQ8cAqo3mc0i/ifgHDUk9h8vpLuhnaSDJsoYCxQhpLWbdxnaJxaldJiemiKm"
    "S6C2n1ofjiMwIQelwiLPnEsfLKIxpI8lw6SFqYUltZwkmSGnhiMnnZ2gJZ7pmQooMZ0xKsIfgyMYIXIiBByaooOoGJwro34n"
    "nSjzoTqdo5SfpACs7Y5Yos8Il6CNH3gmUCLCqQGkOK7inlYlFyJiGEEsV6iGJNcmrqM3mZwghioyIvkohySkJX0YcaqNoQ8i"
    "TyURqNEJXqWAobEj26TRpQof3KYmFRepFibKIr2ZPyz7JFwnsSKjkdMQdiFHmnWkUJ5XDXUgZal6J08e4Sg/qaMqR6AmGZEn"
    "dqaLoP2kxCkaKlkmnSGbo0ye3hcZqIcquSlGpN6cpCFtJlAn+KVTLJKk94nWoveqeqtQp8scfatvr3EpxaipHNIm6BnfIoAm"
    "N5z5IV0nS5oHHMMkXaWiIpEndimSIFmhOKJjCw2fg6PLmoAVbaJZI9mchK0iJeOlMiELp98k5B8LqVSgDKVLqCqnkzg1ptYl"
    "ricroqKgsKWmoDSjXyiQHBYhm6IZoFsl+B0IqJEmH6KBIpcUuiMkJQUkAp2soGYl1h0hKLkhWqXsoQmgySOQolsn16QYJtqo"
    "GyRSoqYm7iS9qWwfnKMBqDqlVCc6GhIj0iHRlIckFplNHDOlHyAlJ8QeqCBEF+onQSzBJE6kIqiVIS0cLpxUntQjoSgcj9Mp"
    "qqIKI7ggLiuvJuogwySin1Eh5iH/LBisNCjQqHIc6Si/JqKkfKBjqXObpCFDH00oEKPbDukhJyl0G5Ka26P8p0QlnZ3QJf8e"
    "c6ajpY6RkiegI0oikJtxpVwkKyLapQgmKwzMJHujC5ymGi8o/iDupYmYOBhyGkinGJ3uKK2kmKNXJKimQycnHPghTSaknOKk"
    "VYaOJ5YpaaH7G9EehZ9eJ7EjkKewHuulvig6JCMZpqWip0IhQxxppisbwCTPIqSipaWTpZgr3xmfoX6leyijoJI4hJpfIvsX"
    "dqKQIrulDyqgkjYoZSJ+JKMpeia5KCGgqiGqsTwevp5xmugh+SAnoSqpFKVtJbwjbqYRI6kk8w+SHRAXMaXZJACnS6F8IaOe"
    "46bkJOOkAibOpvsqlyFXCnUg7adrJnqcNaHkII4jiybHocIffpzLnhok0iL+Hbmh1B5SHLqpZKmDohCjzqagmxikd5UpqKok"
    "uqDcJe6if6U1pNofqSawG2Yis6T/pAqkxCmaKeWi86eDIRWqi5pxoZ8lhyYKoVYlSJKOjAahxSRLJnKkPKSRJGQhKhiIKOGp"
    "n6ENqx+h6SDRIK4ngCKdJdOgvShOo8Qj9qWBEcifNibBIgmoZROZkTmkVh7Yp0GoCBiBKNApECC/JTYkMicbqLulAycDFLUf"
    "HaoOphWR5R0RqpIotpnTqhcl8w/EIWwoNiiWEw0m/ZxTJ9Kh+ZyzKM2pFq09KMiZSCXknlcTzRO2pfwedp2rJtYoQiz4KJ4Z"
    "0yELIBwgIiT3ok6ocJ+VH60oVSh5lFCoFKdGobglRKULpq6iRSYYGtueFqktqBmw7qUHKlYhzx1AIBWeXSa9KOgkkSFToFaW"
    "4ClSIjWlhxsDH5cdWSNrHbGlIyO8pbSiORtQGZao0SClIz0hzqgqH2am66jXH0wqMR2yJMwou561JhYjMaDZn5ck2psqolkk"
    "laY0ojyn/qTqKFKpqiIDlEYnP6dKpZSoiCkuoGwp4ihTHAAnT6CnqPoYeKnbH3Wf+6CXI7QbrChWpCuooJhJGf8mvCHZGvyi"
    "k7AXKGynIiCaJ9se6JZSquWhSaKdlZYhoZ4jG5GbMSiWnGYpaKX7ovmkMyOiqKGiCajVJVoYVBf9JSKq0JwVpg8o1CSZGHAj"
    "eKdmHZYf9iKZl5Q4u6eLo7Gps6niJEukUJ1/JRCkfCP4nxYiDJ0doMIeLBzWpfao06WRHAAlpSZTGD4lSJxlnxEppA8yKDso"
    "RajtJa6cspnnIWkhJCUeoYokUaKkFvCkLqvLIPifTCUtJcAYeaaOqG0XPKVIIMEkPqQIqSki56Z2mUml2R6qmzokkCV7JHOo"
    "aJxnpcknpyASmyqmYaWloN6e/SPeIacnF4IuKIWkvSAjnNihU6ZsncahYaXOojMoCCjhpBgoL5G/J90lyCGMpNwWkZu7KW0p"
    "lCTGIkupq6gUKHgsCKqcoiCkW548KdulbijJKMGkAiX/osEp16b8IRedTxyuIdyQGyZqo2KPSaPxI2olzCkSGAukehkcoMeg"
    "JiTxpMUl/Jw+IKKp8imJneklySISpx+Q3SrbJpso5Kdjo1egl6YjoBYnIyFWqJAmY6gxGsybwqrfHXkQ5agJIqeoiaCqpRmh"
    "DCaepZqZhp2SOL0iYh6rINyWlZ44Jj6cuyR2KU8q0iK3ohMktCMZKSYoiLJqpBufviEVJ/UkVJdLJBQmRRrLqQKbGqE7GQ0V"
    "LSgvml6Y6Z/3qV+mw6FtnOKpb6DpI+6TxqBJJICp9B5QIh2nCSeiKISfD6GXnJGmCKJqmFMhDKlpJOYhmJW+oqGmbCU0pIEZ"
    "qaKAnc4lOaUZIimjJZjhJHUZy6CnpBgot5g2K96m156qJTilkSeaK9KkK6VGis0SWSWko1QooKA7IoWeTCbmHmKYkijkJt4i"
    "5aDameOklp0zJMOlgpn/mRAnYCK5ndmIXiInIZ8iZ5ppqMImkSuhHMYm/RLQpfEbrSRYqFsktp/coFUlzZSEm6Qlrp0jIh8P"
    "raXfJEcl8ygSKSylxhA3JVIeiaZ9JYao/CaKFfMoQ6JklCgiQh9apMmg8ad9n5qosKLDKRuocR99oMmqgyl6o1Mgv6asKGmo"
    "pCl5pb4ighufJKsuAaBcJ/ahcQ4Epfck3SD3o7gkmaD+oFmoBB4UnMuko6jZoXelWCP8JZ4itRxhnv6URKj9rckh0JxfHjqn"
    "WKL2opGjgyoMpJ8g/SG1pSUkl5znKcAmo6UdKNIknaTQmHEi16VAICKfriO9IbiiF5tQJbEVLh/wmHOd6KgUKXcnHSPvlQOk"
    "dyS5IKSkLKVLJDwYZqOQCxOoxoQKIHcgNiWxpSCg+R0WI4GeeKYiHUAo4qY7J0uepaKvEEKpLyQ0J6GEsY1mqS+nE6Y+qCgn"
    "CyNFIa2MKawlodWd5iffIaKwI5PCp5QnXJ9BHhEct6RwEHiiwyPzmXmoz6AXoSKcrRw0KwYkv5+jIA2f4SIYnkUjcShQoEol"
    "cKQMrO8nGqKgJ3eoS6LMnJOoXpnwo38isyW7ONyntqEGIDSsZyaVICmf+hi2pF0hcKH5HjgeaaNuqAeiIxhLqNOk4SQMHY4d"
    "5yMNJ+moRKKRpQQigiPsIx6riaXGIr4YdSA5oRElzxslo0smlKk2KsaqVJhvI5Wn/iMoIfWlMyZqJZmpzSjQJNUcNCChIVkc"
    "8Ry6H0mn1yPtnIUg4imvJQqhTppjpAQktqL4qBQn+R5MGDukrChsKCoiI6hfI1kiGRvrJXqbgaKfnZWgNad6GzIfhqWnqG6a"
    "dx0HnMcdE54IHXohCyrVKT6W0qHUqHylNCY2I6ukDCCioiqmQiBGnYQkKSjHkOGngylzKLIlLyZopFYiESDMJWyinSi1Gk2Y"
    "K6F6nIAjMiGkphcityGVJYQjm6AcpkgjriUmJ3Ek8SP1Jd+dCSliKOqkGCLFI4ygtKWeIaKgHhzJIYimEKi/ojmrYaOxlmel"
    "K5vRmBwgsZZWKNOiDKYRIrUgCKThJVQhvjhpqImlJ52Cp9KjuyCkJtgZRSr0KZMiz6VbIQIkzCEqpIqyg5zhJtoooBlIoq6c"
    "5CNyJxogMx1BH7oo7SMtoZ+dyKAPndkXNSFpogEKWiQmKpAaXh5Jo/sihh2Yo6UWPqchp/ih5SZKpRsPqCLTJCwkRaVqoD6i"
    "dKebJfKnn6LInSweKBNEooimGqFgH6+kLaFFqoOoqo3vJqGjD6iDG/6d+STRo3iiSCcKm4qllybUJiMjDRmmGuAkv6JxJqcc"
    "Gh7yonicaiWupkUhN6E6IKieiKQGovqZoChKnHMbMZ/9nHKfsJj0JJckZiYpnk2ZuacnJGkmX6TQp3EiXR8HqFmjeqajI64k"
    "PJ9vJk6oE6kXIcChbR89o4kkM6RLIYiYYqGlIBwoQqj/HcYjAZ+GJR4sBJ3gJoioJJj9IfmgdKX4mX8ljqUIDL2a1iFFJSsl"
    "ahn4qvwnm41qHXajjyQSnKYYj6keH2yX6ySVKySpWCj+GhGWg6SMI8YnCaitqYmlqaQnHhWkS4C2pJmnJqWXJLaq0B7IKBMl"
    "dhBMoYqiOKvCICGkDiTKo+4nH6MkozKoMRRxI98ZQCn+JHAmNSYSqDaRHqm0pvaUcqImJOEkQ6jGJpgiyaoPKOaX0iQCpIIj"
    "xqDCoeUnaS1OJMgjaKNfJSEhqyu7oqUkIp2gHG4rcyAQrKkn46dgpWgYOqyQIjEjdCMQJjmeRCIYHRulFSSQqdek1CJTIy+n"
    "PiY0GFEgA6y0lE4lfqf2qhepLhQqH7UU1iHsJp8imCUrrvIpZKY8IRgpjimujw2mXaH3IPcn1aSyqdSdq5v6hpwnbCOWna6r"
    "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"
    "VyksprQp4ahInosouqQwqU4gEKnNoPyoPqhmIbwlTaRmJH2qyiInGTqhAKG7JhmoLiUAJRggGh8BltssXygFqhYbKhkMqNKc"
    "SY6gmCWfJCQSHUkjkCKzKH0iPaRjp4GmyZ0qIZgmBybODo6lIpw1r9Wm4imCpJGoKaO9lioiQxsiptWfJJhrkWcp5aQOKAii"
    "mqn6Bzknz6MMpgMhAhiboKIZzB8Lq+anHyNUpf6fwab5oFakkICuHcEmrCLGpKoj9yFMJJ0gKROvJAul/JqOhPqlpSX9pMkh"
    "2aScoJshjxXipb8keCYfo0IXOoygpG2kbB2ZmvunbSWAJZAjECCeon2nF6H1HaoqUB2gHtYkuqVipJmlSSJ6ndewDhzpoKol"
    "TihWJDYoiaVRJciVYyttIeSm2aC4GxUejSH2IoiIpSRNpyIq96IUpnEk0aCPGJ8kiyMwp6SkoCNlH7iohqhYo2mfkCUIoGgk"
    "jKawOJShwpXJoqGkeB01mDigfxQIofYpXaXpGp8moqZFmdoiiCYNpRchTxQdo+qlhaDcpMIhVpkapQUcM6WvptKmhhmqICWk"
    "YiK2o8Uh6iMEl2GagiTRJvGiRSALIomiViBYJ7waHBSPqQIRkhkTogAAxZ4qHsAcCqkbpgaddRt9KcwlMaMMmvupCxzAJ/oc"
    "pYjVohycs5/VoJGeHSYAKD0kMx/VoPSYaSTPmLslrRKkomsf1KPuoF8hxKX4JoMmJae0F40Z2KAcJWGaeCZfK4kgrh8rlvqe"
    "lx2KI8qgIiQOIIsqlqiHqN0dzBmnnDon5Z7RJ4cl3CTOJw6knJi1KM4kAij9J1AhDaljm6OS3qJ+pXQcuBq3IZscraXanTch"
    "QR6EJTIkIxX7JomiLyZ3HR6kIZmXnCod8ZDnkZkhA6O4KW0qb6ZBELemQSTplRMhBKizn1CWLigAIx6k/Rg6nBQjExfJpW0o"
    "rjhTmVucUidNIUIm9SkXI5IpbyiuJ+Ki3ScqoWOiVqiBpGSynacZJ88k2KY0oHCiP5MZJPmipp4UHkMeKyR5o4whTaTvnict"
    "UCU+I+EpSacyIvMkdKQBHXSfVCCWp5woq6tspWUmLSejGNGhBiinGDuiPagZHm6SsBjZJXUQLCexosiiyKczHwIWqQXfJcyn"
    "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"
    "OqSnIM8mkKFom1+mcqEPKGch5aQuJfEfAyFZniMafKRqJfQhD55/ko6bf6EmHi+lYByuJPwloiRSJwYomCSbou4eJaNgofUT"
    "55rZnXgYdKMqm/AjXCShpGaZJZ3cGvihWCR1IicdQRh7Jp8mtZo8oNiQYKJMJCsjWZXYHksjy5CnoLCmzSU1pLyhYiC4qUKk"
    "v5mxICekBiJTJxulZKV5oXOZgJ48phydDiYSprAVEanmOLwkaKC6IL2l4KJ3IEcgxCn1KBkktyAWIQsehR3jqFghDrTjohCb"
    "2CeKHH+X0aSKpWAmOiSnIv0jiaAEoBWhwSRQppgoEyU4piEjUBgzJAegkhy/pQQkBKGEG0QWeJkQpcalG5pqnXYiP5wQKRSS"
    "OyJzHMOjuiAXoECkM52HJR2lmCSQqXck1KcjohyhE5pXJUmkmRFHJNMErqWaJIseb6CFHnCMrB3coL4c4aTqKeqeWoGfgokm"
    "8KQXo7QZQqO1Geeh3SBdpE8cSyf+nSqjVCQ1JSsoDxqaHC+NAxdfHzuYH6YeptWY2xxQIZ2cvKT2pDKmYyQpIN4cVaFgpkAd"
    "qaIOJfSaC6NMoLAkc6ZzoEsgkSQvpdwhbRayG3Sf6Z+nKH8j1Rimov+JGCAqoDYexijzo14Y6aRRJO4hkiAro4+MKaLHnfgg"
    "YCW5nAoojSMun6msKiBOE+mejKDGoVkk5SWTJnmn7hQipNkoCxmgGjUg6pKoJIQcBpfOof+jpiTfnFgjvKGDoIWlyavHpPwn"
    "gJglpKidsCHYIqqmA6cQrYQW+iCEIfKnOx9poIIjmBx1KiknbaA+CmssNSeYpnCmbqZkoask0CZfp7gc0CYIqNekipBcnnWd"
    "7aIqpSmgCqDXonUaT6FfLGUkuyn1lPEk5SLyIkeoWqEjJ/OlSaZko3ChCqLTJSWisCnUodsmXadGFGqoE6JsmSylPSfxIied"
    "xx70oC+nUyhjKfwi2qXoqEaioybhoaEcoBxMFdQmAaRxpvClmKFrIL6wAyhenZsdsqC9nvYm+SQ8IAMpaSkaJSapvKQhFi2k"
    "oZ3gIVSUa6GonCmW7CC8o8Ml6yGGo6WlDKpHqxydx6mMJuarFKQLppaeLSlcIeGj0aWyOB8hV5STqMWoYZ5LpcCeYic/puWm"
    "0KVTIHWnK6TapLeowJ2IpdUomJ4aF+2miyTUopCkTqBapv+igh4Jp8mmvJTCHLCl7iK5qHwh9qF9pDqVhp5zIoCdfCDHE2Uj"
    "Fh5PJSWhKqV1qIshBp+ap0ClGBzHIsMhTSkLnGYqGBrwI0MmEKGNmHAcXqM+o/MouZzypa6fjaRinyKdKyqDJSoo4if5H4KZ"
    "TiHVF2QotKVXISYg/6Nzitmmdad+F5AfdJuWoBgXfigqmaagWCe1IfOZW6dIpzIk9iT/p7YewCB/poGn4pwMINyhAqWDJBmo"
    "xCrloMSm8qKTpdeePqAoo0knzqXvGDyh66QCIQ4paiiyHV+k2aidpr4mp5/PqFoaKCuqKDkhU6DnGRMeoCnQHiSkvhFpp+iT"
    "nST/qj0ozKJ1KRmW7pH0omyksyR0JHuQoyDgntufyKIBHC4gtxvEFeQmaKeCnSQnsjikoPqh3ihzotWhgSSMotcnIShvJYAo"
    "VKfxnbMbrqTOHq2yORsXKDmdrafxHAcfiCY4J6oiy6WIpEmjjhmDnTmkGJhsoSQp1JhOl8OgHqAcIZImfSYCJiicEKEoIc4h"
    "2CKip4eqApNkGxmoLo5koTWatCacpquk2Z4CJICkaKMinY4de6wDJOudBaWBJIUk3aUuI36neiYzpxwdjhlyHjkirhRIFesn"
    "Vh+6HemgjiquJ4UoG6AjHFAY4aOxJjSne6FhJkoXkBRsFaQlP6edo7+heyBgn36lriRJorsmlZvOi4cAOab8Ig2b/ycLqbMe"
    "PaGIJ8uoYihsGf6i1aGrpdWoPqXann+gXp6XoTepA6izonacIyVtpDIgWKTBlEsnPKQfmwQc2ahjIHUhZpXBoeIXFSJkJCyh"
    "nKOMJSyhQ4wZIEIfbiSjJx+k6SCGoZsq6STtqugcGiRoqLilWyEEJBYkE6RzI08VvRjNKxadtKL/JIokgSQ6JsYkJhlvqOEn"
    "jCm7IcAe5KT1p0OomwtPonUjA5PcI7UhWR44p5WmXq4+mHEk25gbIBkcDparFQMhwicQJuqmO5QLLFAdxSODolSpZyDhI30o"
    "F6nnIzQolaSWqX8C/ZY8qZqcjBu3IPyho6WaoskkNyizJG4qAaCHJWAkvyNYoG+l3yLVn0OjgqUMnBIkkaVfnbsq46GMKHoj"
    "xx1fpdwUdSAMoUwdgyThn2AeOZJWo44hnSjPlTGlpaSjn4ci2aJGKkGblI+YIOKoipV0pA0ZcaD1sHmdSCNvH44Y3xxUJwoh"
    "9CW7HhApESS2pMGhOSK2BDiPaqTXJGMlQCe3JfElXKfFoOeXAqXMoC+eBanBotqkq6JCqFkifx6ckyAo7B++oK6l2zj0HqGj"
    "CJ5gp2knS6U1mCch+aUPKJmkdx/QpgkhQKhYGyckiCNhJvUSpKKOpJygk5yNpmGjSagBoRQdpqJ4JLCg75qznQsiSaRQkrMg"
    "NKYKmPug/SfFmMIfSSUpm4IkFCf2FyaZS6hbIPSf+6SOn96hdiVmodig0JkCovwiMBCrIsec+aReJQGl1aM4JMWbqZlnpFCf"
    "xiCAFdgqnCgeHy0g9CRGIIai0qCHJK+mYpwvmHmkCQ1xpKyURZ7jHoMkCKIhpIskoJ5bpGsnbR+vkeygWpt3n9kY/BtuHZoc"
    "WaidpwyoyCMbpSoi8gZqIKQqXyN8oH8cRZsppZSQ76AmJ8+gZSXupB+oOB/IKLMfwSGrJqSflKgXKHmmgKC6JXco1xtKI2Gk"
    "TiGtnAMnoCF4GCscN6aiHj+lnaUOJeihlB7ZIeejxKQSp8aaKZ8OooslVKAOlWwhHaRkBA2cz5wnJbqg9xrmoNo4PKJcolwq"
    "nqj/ogApzhn3JUAmJSV0KIuirSDKm8sbP48fs8UWECh1HTmkwKMxJ5ClOCVwo9WcYiYEIN4nIx+pILybpxDsJqYlHY33od0g"
    "+CDnIwSg3idlJSajZaK1IEcl56bVqEYZTRv6oLslVRmSIScjLKEGHEqZAiC5IN0ejCFDHLapgiaqo+khEiQ3puclGKWSHFsl"
    "RqEgImiiqRpSJZoh1R9QKSChaZiCoicqFSitIZIkkSKghxcN5iRLouaeLyQzJdwfgqKIKDmm3CAmn/GheRt+IwweciJDHyUi"
    "IiCLFHKgdBD6HHkm/KS3osONCSGLnFAo4KMiptel9aFDpUCa66UOou+kGqOwqTml6Rt1j/CkOAT8IMElLp/VJVYmBx91oJqo"
    "xCWRnqqe+5ysJwilDSg9HRkhex62JDWceiLiouIguyhDnkakJ4cPKjad+quaIb4hAqSQHYsmHyT6JBikgqR7IO2hEilfHZcg"
    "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"
    "UigWIoiYTCRqIn8XnSO0KAUimSKbJWyWS4qHJOMk0CNbqBcoTKPUqsApeStbH/4bV6gwFuUQsR9rpECh4igaqdmmtqjAJVug"
    "aSbkpBuhL6pkp7gbC5BiqGsmMSnhpFsitaBfpRUh1yKJKJMlTKnmIy+q4x9oJ9uoeyAap++mIiXoI8OSJh9jJTaoBZgfpWqR"
    "7KQFpImmmCSdJnebjSmcJIOc35mPpMcg1ijXojQpXalVpPGk+akUqU2kG6CBKiSoE6iUJQsmRaTkqAskUSIlrIssw6aVqcio"
    "DIQCq1SoXqgKp74qXyrQJOQh1yDaqb2eyiX1HpMoLiiqGGagriSIKfOVOSibJI2laKApKCQsnBovEqgnqx4ypeejA6Kmo4ob"
    "kKlbrKUnNagmHFmgfiZtI3SpwqRHI8KqBKLZKXIdJyzDKLSZLigmK/oofqrplHAm7SzIJH8fTyR/qKsfmh3MKLmiQhnxAuia"
    "xSH/HYikYK+aH7ol06QFpWWd8SRRoRqhSyJCoS2lw6jEKYOgSSGgInqf8qc8ISWkk5mrI9Qam6dvlVykHJcOJqag8CbnmoMh"
    "5COIpa2keaTiJSYk76QfI5whnCEIGjqjaCZTpQUgTCRroGskS6VMonQlaKWNKDWgqqcxqFmk86Vfo+icVBYlpW2kgCpUp3Yk"
    "riT2JRonLiRRoh6iEicxIRohWqACqK6mgaNrnRopVR1OsCEo0SU/J/YcxqJqI3+ri5bdHqMsNZzzqDQeICRJJpmkN45nIkKl"
    "yRg/JsEnIiaqpL4YCZyJoBkl3aSDJBepnyiTIGioyqgoJKgjQCFfFs+i0ThWE2KiNaDAm7CgVZOwJHsWWyCsISekTCUNpz0j"
    "EqYsKLOjBCTYljuihCIgoWKmR4iCHPsjpxoun0eZriAfINsiE5mmpx+awiW1JTapeprxoJCogh/oqOOkE6X2ARon0RafpGOj"
    "HhqepHCgmKPHpD2kx4mPqF6hRiIinUipuZwJKDUdQKjKIbck1BspH9Knk6UxIleffSBFo/ccJSYFpHwjKBd/or+ocp1ynSef"
    "dKIZp3ShoiVCH0GaOyUTjNCe7p0IKMwl6KKbJc4YbSaIG3QgA5jdpzkkniNXqA+csRz4p6AlHak1HaqYk6jiogccEaTylxOb"
    "9SRrpIsnN55+IAQhRqRYIbuhFaHnKA+o3yXDnN8YGaPgHJ2mxySQJG+gM5/wJRYlXRaoJT8ntSS/nvooPSflokKNzhuSIWyl"
    "GqejISOqdafppSsq8qQUJKyo8Z3WopEn8xqCHZ6koyjHIo4avpRJnNA4XSRqHMsniyKnIjGShCBsKCUqYiZ8IFekqyJ9HJwn"
    "cZ0IsjOZgSO9I8MkIiJNCnKmkZmrJ62mvaQIpWKdmZ/aJqipaRFepdYf4ab9HIYiYZ4UIcgXfh7gni4iM4RGJbmiEaPNlasg"
    "sqAApiqk0pi0ot4kpRx9JBallihsmyUi4qmzIh8XBaDCG80VPKSkHAei352GqFgfIplxH++jYCWhlOaeVZJEJDsoT6GFpcgo"
    "myD8mIanGyKlJXqaf6bOpWImnRyXKLqe/ZzxjM8pJSRmqeiojqI6KWak85ispGWqqyQSpXycZaYlJXqdr6aKleqn0JAgJWMm"
    "AygppRWgqShVqNSej5lkoTqe8B3zHlSl+aLfJD8kgJ9wp4wlxySvpewkshxyJ6WovpnAoxigZCWRJlqmJiFADKyjDyigo32j"
    "ayJ2qSUeKCO2IxYmuBhtnl0VLqvcoHUdSKFNHe4hD4xRJlyeBCaMI5Umfy0inqgkDyN5HYCpiJ53IR8lniUSCzIgqyAQp1wm"
    "aaqkqO4hpR/MISkh/R/rmPecyqRlH2CtNaCiJnycep9YJBGlcJ6fnBgf2yV7plidvixRpE4nCQ7Loi0lcxvaoA2URSpOnomm"
    "KSGen66j3agfpFaZ8qGbCOGiNaJJpAWXticejY0mQqeBozcZ8SLyGoAcoqZ9nqWhGJ8MmRIhHKfRIAioQx6jp3WlMJjnli0J"
    "NKEFot6g1Z0VJGeioZ0JoHIpBienpyEkbJ9OnFai8Sgbo0Qcw5yqpMagpCRwJTmaqq+BK9ejhCCXHP8lipCnqSoj9Rc/KEae"
    "BqQ6pzmlXyMunjOYr58ioMKaJRddokolKp8PKIUk6x/WIf2khSYzprQiU6B6qs2RCyT8KLMlEyjoD884KJs3HRie+alDpj6d"
    "ViS/HC6oximBoFicDiDPpPCo0KaomCuZDybyKGGaWqVons8i66BJpNulhCTLqFSgaqL3HocoZaZcoJSfaygXI7efQhyKpdEm"
    "LqOdp0kdJKTCIikoUqWfpdmgLiF2F/ioTZ4KI+IcRiQ/pY+iRp5TGAQepZ75nASo+acKqOKVbAIZmvqnxh91nK4ZFKZLKpYb"
    "3yd+J7UhMaG6G/OkwJ7VoVQoNCRpHCkWMKXCDr4kw6Tfpt2iCyBDJCyhfREwKJYqkBlQoxmjIajbFdokHaTmJIul+iosGRQi"
    "cKdqqeGgLyV+mWMoMiQ3H8wnNhlqKMEpVyRGoByhGyjbnROhzCo/o9ahUyOWpaOdbh2+pISj6qQlpJObciZPnJ0l85pGoy4j"
    "AKjdK0eZVCYEINKkySR8o5wZa5oDp6moNaXuJX6UN6MhJ4KkA5ZeFHWlXagWn7Ig2SK3FHSg55/OOIQdBymLGrOYpqjLnmuc"
    "fiWsKNQlj5lOp1AhZxbxoTualLFwpCEiYB2eoeElwheGnc8etyO5JXCbqKASE9OeDif8H+YllSKOIEyjvhw6oVcceyQZrCaj"
    "mqWWKDonBygZqkKpjKQIJfekzJGUFAkgHqh0m3GidqKsqFScup8hJuOnqqUeoB8rZaJrKAskUKUqI7Gi5KNEIeKkmh6Opjcn"
    "GyEeG0igByksE0kdb6eLKSGl4J2Zo0YkEqKmpKShAZ5UHDGlWp/splOkxChlJKsp5B3IoGYgqSjgpq0dlqQEqvukpJcxpIsg"
    "myDBHTUlQ6m4IEgeu6CfnAihvaGAIReeqqUFINOhoKChJJ0d3CHDqY4iESQ9pCcbeKCMKmUmryMmJQafjqHCJSserBzyFsEp"
    "hiY9p7sXBJ9EpNckNyGdqbYk3JtaJlyh4KUtKKwdaiSvocKrqiJ2oZsmxaFOI+eibCHspBchBqA4IhgtNiScI3Wh7B3WIV4d"
    "kx02pU6koStDJvSJuyAGkfok+KmKouqp"
)
CLIP_MEAN = (0.48145466, 0.4578275, 0.40821073)
CLIP_STD = (0.26862954, 0.26130258, 0.27577711)


def bubble_prompts():
    import base64
    import numpy as np
    raw = base64.b64decode("".join(BUBBLE_PROMPTS))
    return np.frombuffer(raw, "<f2").astype(np.float32).reshape(-1, 512)


def picture(ffmpeg, path, w, h, flags="bicubic"):
    import subprocess
    import numpy as np
    done = subprocess.run([ffmpeg, "-v", "error", "-i", path, "-vf", f"scale={w}:{h}:flags={flags}", "-frames:v", "1",
                           "-f", "rawvideo", "-pix_fmt", "rgb24", "-"], capture_output=True)
    if done.returncode != 0 or len(done.stdout) != w * h * 3:
        return None
    return np.frombuffer(done.stdout, np.uint8).reshape(h, w, 3).astype(np.float32) / 255.0


def square(img, size):
    import numpy as np
    h, w, _ = img.shape
    ys = (np.arange(size) + 0.5) * h / size - 0.5
    xs = (np.arange(size) + 0.5) * w / size - 0.5
    y0 = np.clip(np.floor(ys).astype(int), 0, h - 1)
    x0 = np.clip(np.floor(xs).astype(int), 0, w - 1)
    y1, x1 = np.clip(y0 + 1, 0, h - 1), np.clip(x0 + 1, 0, w - 1)
    fy, fx = (ys - np.floor(ys))[:, None, None], (xs - np.floor(xs))[None, :, None]
    top = img[y0][:, x0] * (1 - fx) + img[y0][:, x1] * fx
    bottom = img[y1][:, x0] * (1 - fx) + img[y1][:, x1] * fx
    return top * (1 - fy) + bottom * fy


def blur_gauss(img, sigma):
    """OpenCV's GaussianBlur for a float image: its kernel size, reflected border."""
    import numpy as np
    k = int(round(sigma * 4 * 2 + 1)) | 1
    r = k // 2
    x = np.arange(-r, r + 1)
    g = np.exp(-x ** 2 / (2 * sigma ** 2))
    g /= g.sum()
    p = np.pad(img, ((r, r), (0, 0)), mode="reflect")
    img = sum(g[i] * p[i:i + img.shape[0]] for i in range(k))
    p = np.pad(img, ((0, 0), (r, r)), mode="reflect")
    return sum(g[i] * p[:, i:i + img.shape[1]] for i in range(k))


def interest(ffmpeg, path):
    """Recap Forge's saliency_points (D-224), ported from OpenCV to numpy: two points of interest by
    spectral-residual saliency, colour and a centre bias, as fractions across and down. Checked
    against the author's reference film: for its nine pushes and pulls these points predict the
    measured window to within 0.01 of the picture."""
    import numpy as np
    rgb = picture(ffmpeg, path, 96, 54, "area")
    if rgb is None:
        return (0.5, 0.5), (0.5, 0.5)
    rgb = rgb.astype(np.float64) * 255.0
    gray = 0.299 * rgb[..., 0] + 0.587 * rgb[..., 1] + 0.114 * rgb[..., 2]
    f = np.fft.fft2(gray)
    log_amp = np.log(np.abs(f) + 1e-6)
    padded = np.pad(log_amp, 1, mode="reflect")
    box = sum(padded[dy:dy + 54, dx:dx + 96] for dy in range(3) for dx in range(3)) / 9.0
    sal = np.abs(np.fft.ifft2(np.exp(log_amp - box + 1j * np.angle(f)))) ** 2
    sal = blur_gauss(sal, 3)
    high, low = rgb.max(2), rgb.min(2)
    sat = blur_gauss(np.where(high > 0, (high - low) / np.maximum(high, 1e-9), 0.0), 3)
    sal = sal / (sal.max() + 1e-6) * 0.7 + sat * 0.3
    yy, xx = np.mgrid[0:54, 0:96]
    sal *= 0.45 + 0.55 * np.exp(-(((xx - 48) / 40.0) ** 2 + ((yy - 25) / 26.0) ** 2))
    y1, x1 = np.unravel_index(np.argmax(sal), sal.shape)
    sal[(xx - x1) ** 2 + (yy - y1) ** 2 <= 26 ** 2] = 0
    y2, x2 = np.unravel_index(np.argmax(sal), sal.shape)
    return (x1 / 95.0, y1 / 53.0), (x2 / 95.0, y2 / 53.0)


def bubbles(models, ffmpeg, list_file, out_tsv):
    """For each picture: how sure CLIP is that it holds a thought bubble, where the bubble is, and
    how far apart two independent guesses at that place landed. spoonstill decides what to do with
    the numbers; they are written plain so a person can read them too.

    Windows at two sizes (62% and 42% of the short side) cover the picture; each is scored against
    BUBBLE_PROMPTS. The sureness is the best of the large windows. The place is the peak of the
    windows' scores spread over the picture, with the bottom half counting for less — thought
    bubbles sit above heads. The large and the small windows each find a peak on their own as well,
    and the distance between those two is how much to trust the place.
    """
    import numpy as np
    import onnxruntime as ort
    options = ort.SessionOptions()
    options.intra_op_num_threads = THREADS[0]
    options.inter_op_num_threads = 1
    vision = ort.InferenceSession(os.path.join(models, VISION_FILE[0]), options,
                                  providers=["CPUExecutionProvider"])
    prompts = bubble_prompts()
    mean, std = np.array(CLIP_MEAN, np.float32), np.array(CLIP_STD, np.float32)

    def scores(crops):
        x = ((np.stack(crops) - mean) / std).transpose(0, 3, 1, 2).astype(np.float32)
        out = vision.run(None, {vision.get_inputs()[0].name: x})
        named = {o.name: v for o, v in zip(vision.get_outputs(), out)}
        e = named.get("image_embeds", out[0])
        e = e / np.linalg.norm(e, axis=1, keepdims=True)
        logits = 100.0 * (e @ prompts.T)
        logits -= logits.max(axis=1, keepdims=True)
        p = np.exp(logits)
        return p[:, :BUBBLE_POSITIVE].sum(1) / p.sum(1)

    with open(list_file, encoding="utf-8") as f:
        wanted = [line.rstrip("\n").split("\t") for line in f if line.strip()]
    partial = out_tsv + ".partial"
    with open(partial, "w", encoding="utf-8") as out:
        for path, width, height in wanted:
            width, height = int(width), int(height)
            # The long side at 672, the picture's own shape kept.
            if width >= height:
                W, H = 672, max(64, round(672 * height / width))
            else:
                W, H = max(64, round(672 * width / height)), 672
            img = picture(ffmpeg, path, W, H)
            if img is None:
                out.write(f"{path}\t-1\t0.5\t0.5\t9\t0.5\t0.5\t0.5\t0.5\n")
                continue
            (ax, ay), (bx, by) = interest(ffmpeg, path)
            short = min(W, H)
            boxes, crops = [], []
            for fraction, along, across in ((0.62, 5, 2), (0.42, 8, 3)):
                side = int(short * fraction)
                nx, ny = (along, across) if W >= H else (across, along)
                for cy in np.linspace(side / 2, H - side / 2, ny):
                    for cx in np.linspace(side / 2, W - side / 2, nx):
                        x0, y0 = int(cx - side / 2), int(cy - side / 2)
                        crops.append(square(img[y0:y0 + side, x0:x0 + side], 224))
                        boxes.append((x0, y0, side))
            p = scores(crops)
            large = 10
            rows = np.linspace(0, 1, H)[:, None]
            prior = np.clip(1.0 - 0.6 * np.maximum(rows - 0.5, 0) / 0.5, 0.4, 1.0)

            def peak(chosen):
                heat = np.zeros((H, W), np.float32)
                cover = np.zeros((H, W), np.float32)
                for i in chosen:
                    x0, y0, side = boxes[i]
                    heat[y0:y0 + side, x0:x0 + side] += p[i]
                    cover[y0:y0 + side, x0:x0 + side] += 1
                heat = heat / np.maximum(cover, 1) * prior
                ys, xs = np.nonzero(heat >= 0.85 * heat.max())
                return xs.mean() / W, ys.mean() / H

            x, y = peak(range(len(boxes)))
            big, small = peak(range(large)), peak(range(large, len(boxes)))
            apart = ((big[0] - small[0]) * W / H) ** 2 + (big[1] - small[1]) ** 2
            out.write(f"{path}\t{float(p[:large].max()):.4f}\t{x:.4f}\t{y:.4f}\t{apart ** 0.5:.4f}"
                      f"\t{ax:.4f}\t{ay:.4f}\t{bx:.4f}\t{by:.4f}\n")
    os.replace(partial, out_tsv)
    print(json.dumps({"pictures": len(wanted)}))


def dilate_disc(img, r):
    """Grey dilation by a disc of radius r (OpenCV's elliptical element of side 2r+1)."""
    import numpy as np
    h, w = img.shape
    p = np.pad(img, r, mode="edge")
    out = img.copy()
    for dy in range(-r, r + 1):
        # OpenCV's MORPH_ELLIPSE, row by row.
        reach = int(round(r * ((r * r - dy * dy) / (r * r)) ** 0.5))
        for dx in range(-reach, reach + 1):
            np.maximum(out, p[r + dy:r + dy + h, r + dx:r + dx + w], out=out)
    return out


def depth(models, ffmpeg, list_file):
    """Recap Forge's living pictures (D-225): for each picture, how near each part of it is, 1 the
    nearest. Its `depth.estimate` — the whole picture squeezed to 518 square, ImageNet's mean and
    spread, the model, then stretched between its 1st and 99.5th percentiles — and its
    `_load_depth` — the near parts grown by 1.2% of the width so a character moves as one piece,
    then blurred by 1.4% — done once here rather than on every render.

    LIST_FILE holds one `picture<TAB>out file` a line. Each out file is `SSDEPTH1`, the map's
    width and height (u32), the processed map (u16 a value, rows top down), then the unprocessed
    map averaged down to 64 by 64, which is where Recap Forge reads the subject's depth from."""
    import numpy as np
    import onnxruntime as ort
    options = ort.SessionOptions()
    options.intra_op_num_threads = THREADS[0]
    options.inter_op_num_threads = 1
    model = ort.InferenceSession(os.path.join(models, DEPTH_FILE[0]), options,
                                 providers=["CPUExecutionProvider"])
    name = model.get_inputs()[0].name
    mean = np.array([0.485, 0.456, 0.406], np.float32)
    std = np.array([0.229, 0.224, 0.225], np.float32)
    with open(list_file, encoding="utf-8") as f:
        wanted = [line.rstrip("\n").split("\t") for line in f if line.strip()]
    done = 0
    for path, out_file, width, height in wanted:
        width, height = int(width), int(height)
        rgb = picture(ffmpeg, path, DEPTH_SIZE, DEPTH_SIZE)
        if rgb is None:
            continue
        x = ((rgb - mean) / std).transpose(2, 0, 1)[None].astype(np.float32)
        d = model.run(None, {name: x})[0][0].astype(np.float64)
        lo, hi = np.percentile(d, 1), np.percentile(d, 99.5)
        d = np.clip((d - lo) / max(1e-6, hi - lo), 0, 1)[:, :, None]
        mw = DEPTH_MAP_WIDTH
        mh = max(8, round(mw * height / max(1, width)))
        full = square_to(d, mh, mw)[:, :, 0]
        # The subject's depth: Recap Forge averages the full-size map down to 64 by 64.
        grid = square_to(d, 64 * 8, 64 * 8)[:, :, 0].reshape(64, 8, 64, 8).mean(axis=(1, 3))
        r = max(1, int(0.012 * mw))
        near = blur_gauss(dilate_disc(full, r), max(1.0, 0.014 * mw))
        partial = out_file + ".partial"
        with open(partial, "wb") as out:
            out.write(b"SSDEPTH1")
            out.write(np.array([mw, mh], "<u4").tobytes())
            out.write(np.round(np.clip(near, 0, 1) * 65535).astype("<u2").tobytes())
            out.write(np.round(np.clip(grid, 0, 1) * 65535).astype("<u2").tobytes())
        os.replace(partial, out_file)
        done += 1
    print(json.dumps({"pictures": done}))


def square_to(img, h, w):
    """Bilinear resize of an (H, W, C) float picture to (h, w), pixel centres aligned."""
    import numpy as np
    H, W, _ = img.shape
    ys = np.clip((np.arange(h) + 0.5) * H / h - 0.5, 0, H - 1)
    xs = np.clip((np.arange(w) + 0.5) * W / w - 0.5, 0, W - 1)
    y0, x0 = np.floor(ys).astype(int), np.floor(xs).astype(int)
    y1, x1 = np.minimum(y0 + 1, H - 1), np.minimum(x0 + 1, W - 1)
    fy, fx = (ys - y0)[:, None, None], (xs - x0)[None, :, None]
    top = img[y0][:, x0] * (1 - fx) + img[y0][:, x1] * fx
    bottom = img[y1][:, x0] * (1 - fx) + img[y1][:, x1] * fx
    return top * (1 - fy) + bottom * fy


# ------------------------------------------------------------------------------------- setup
def sha256_of(path):
    digest = hashlib.sha256()
    with open(path, "rb") as f:
        for block in iter(lambda: f.read(1 << 20), b""):
            digest.update(block)
    return digest.hexdigest()


def fetch(url, path, size, sha):
    import urllib.request
    import ssl
    if os.path.exists(path) and os.path.getsize(path) == size and sha256_of(path) == sha:
        print(f"{os.path.basename(path)}: already here", flush=True)
        return
    try:
        import certifi
        context = ssl.create_default_context(cafile=certifi.where())
    except ImportError:
        context = ssl.create_default_context()
    partial = path + ".partial"
    got, step = 0, -1
    with urllib.request.urlopen(url, timeout=120, context=context) as r, open(partial, "wb") as f:
        while True:
            block = r.read(1 << 20)
            if not block:
                break
            f.write(block)
            got += len(block)
            if got * 10 // size > step:
                step = got * 10 // size
                print(f"{os.path.basename(path)}: {min(100, got * 100 // size)}%", flush=True)
    if os.path.getsize(partial) != size or sha256_of(partial) != sha:
        os.remove(partial)
        raise Refused(f"{os.path.basename(path)} arrived damaged (wrong size or checksum); install again")
    os.replace(partial, path)


def prepare(models):
    os.makedirs(models, exist_ok=True)
    for name, (url, size, sha) in KOKORO_FILES.items():
        fetch(url, os.path.join(models, name), size, sha)
    fetch(VISION_FILE[1], os.path.join(models, VISION_FILE[0]), VISION_FILE[2], VISION_FILE[3])
    fetch(DEPTH_FILE[1], os.path.join(models, DEPTH_FILE[0]), DEPTH_FILE[2], DEPTH_FILE[3])
    from faster_whisper import WhisperModel
    from faster_whisper.utils import download_model
    download_model(WHISPER, output_dir=whisper_dir(models))
    WhisperModel(whisper_dir(models), device="cpu", compute_type="int8")
    print(f"word timing model {WHISPER}: ready", flush=True)
    kokoro = open_kokoro(models)
    missing = sorted({v for r in VOICES.values() for k in ("mix", "energetic", "soft") for v in r[k]}
                     - set(kokoro.get_voices()))
    if missing:
        raise Refused(f"the voice file lacks {', '.join(missing)}")
    print(f"voices: {len(VOICES)} ready", flush=True)


def main(argv):
    command, args = (argv[1], argv[2:]) if len(argv) > 1 else ("", [])
    try:
        if command == "speak" and len(args) == 6:
            THREADS[0] = int(args[1])
            speak(args[0], args[2], float(args[3]), args[4], args[5])
        elif command == "align" and len(args) == 5:
            THREADS[0] = int(args[1])
            align(args[0], args[2], args[3], args[4])
        elif command == "prepare" and len(args) == 1:
            prepare(args[0])
        elif command == "bubbles" and len(args) == 5:
            THREADS[0] = int(args[1])
            bubbles(args[0], args[2], args[3], args[4])
        elif command == "depth" and len(args) == 4:
            THREADS[0] = int(args[1])
            depth(args[0], args[2], args[3])
        else:
            raise Refused(f"unknown command {' '.join(argv[1:])!r}")
    except Refused as refusal:
        print(f"spoonstill voice kit: {refusal}", file=sys.stderr)
        return 2
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
