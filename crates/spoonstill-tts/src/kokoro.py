"""spoonstill's local voice kit (D-220): the voices made on this computer, and word timing.

Written by spoonstill into its own private environment and run by it, one command per call:

    speak   MODELS THREADS VOICE SPEED TEXT_FILE OUT_WAV   say one scene's line in one of VOICES
    align   MODELS THREADS WAV TEXT_FILE OUT_TSV           when each word of TEXT_FILE is said in WAV
    prepare MODELS                                         fetch and check the models, load them once
    look    MODELS THREADS FFMPEG LIST_FILE                what is in each picture, and how far away each part is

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
import unicodedata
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

# The image model that says what sort of moment a picture is, a fight or a quiet one: CLIP ViT-B/32's
# vision half, quantized — the very file Recap Forge uses, with the digest it pins.
VISION_FILE = ("vision_model_quantized.onnx",
               "https://huggingface.co/Xenova/clip-vit-base-patch32/resolve/main/onnx/vision_model_quantized.onnx",
               89117001, "583fd1110a514667812fee7d684952aaf82a99b959760c8d7dca7e0ab9839299")

# The model that tells near from far for the living pictures (D-225), and in which the heads and the
# thought bubbles are found (D-254): Depth Anything V2 Small,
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
# The same moods read off Hindi (D-236), so a Hindi line is performed and not only read. Matched
# against `hindi_words`, so every spelling of a word is one entry here: without the nukta (ज़ोर and
# जोर), and with the anusvara for the chandrabindu (आँसू and आंसू).
EXCITE_HI = {
    "अचानक", "एकाएक", "तुरंत", "फौरन", "धमाका", "धमाके", "धमाकेदार", "विस्फोट", "झटका", "झटके", "अविश्वसनीय",
    "नामुमकिन", "असंभव", "जबरदस्त", "जबर्दस्त", "गजब", "अद्भुत", "शानदार", "विशाल", "विशालकाय", "भीषण", "प्रचंड",
    "हमला", "हमले", "जीत", "विजय", "ताकत", "शक्ति", "लेजेंडरी", "रैंक", "कमाल", "मुक्का", "मुक्के",
}
TENSE_HI = {
    "धीरे", "धीमे", "धीमी", "चुपचाप", "फुसफुसाया", "फुसफुसाई", "फुसफुसाकर", "फुसफुसाते", "फुसफुसाहट", "खतरा", "खतरे",
    "खतरनाक", "डर", "डरा", "डरी", "डरे", "डरकर", "डरते", "डरावना", "डरावनी", "डरावने", "भय", "खौफ", "खौफनाक", "दहशत",
    "सन्नाटा", "सन्नाटे", "खामोश", "खामोशी", "चुप्पी", "अंधेरा", "अंधेरे", "अंधेरी", "ठंडा", "ठंडी", "ठंडे", "कांप", "कांपते",
    "कांपती", "कांपने", "कांपा", "कांपी", "सिहर", "सिहरन", "घूरा", "घूरते", "घूरने", "घूरकर", "चेतावनी", "सावधान",
    "सावधानी", "मनहूस",
}
SAD_HI = {
    "आंसू", "आंसुओं", "रोया", "रोई", "रोए", "रोने", "रोते", "रोती", "रोता", "रोकर", "सिसक", "सिसकते", "सिसकी", "सिसकियां",
    "बिलख", "मौत", "मृत्यु", "मृत", "लाश", "मातम", "शोक", "दुखी", "गम", "अकेलापन",
    "माफ", "माफी", "अफसोस", "पछतावा", "पछता", "अलविदा", "उदास", "उदासी",
}
SHOUT_HI = (
    "चिल्ला", "चीखा", "चीखी", "चीखे", "चीखते", "चीखकर", "चीखने", "दहाड", "गरजा", "गरजी", "गरजे", "गरजते", "गरजकर",
)
SOUND_HI = {
    "धडाम", "धम", "धम्म", "धांय", "ठांय", "भडाम", "धूम", "बूम", "टन", "टन्न", "टिंग", "डिंग", "छपाक", "सटाक", "चटाक",
    "तडाक", "कडाक", "खटाक", "फटाक", "ठक", "खट", "झन्न", "छन्न", "सर्र", "घर्र", "गुर्र", "थड",
}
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


def hindi_words(text):
    """The Hindi words of `text`, each in one spelling (D-236).

    The same word is typed with and without its nukta, and with either nasal sign, often in one
    chapter. A word here is a run of Devanagari letters and their signs: Python's own `\\b` and
    `\\w` stop at a vowel sign, which is the middle of nearly every Hindi word.
    """
    folded = unicodedata.normalize("NFD", text).replace("\u093c", "").replace("\u0901", "\u0902")
    folded = re.sub("[\u200c\u200d]", "", folded)
    return re.findall("[\u0900-\u0963\u0966-\u097f]+", folded)


def says_something(text):
    """Whether there is a letter or a digit in it: something a voice can say."""
    return any(ch.isalnum() for ch in text)


def split_sentences(text):
    text = re.sub(r"\s+", " ", text).strip()
    # Hindi has no capitals to say that a new sentence began, so a trailing-off there carries on
    # ("तुम... तुम कौन हो?"), as it does before a small letter in English. Cut off and said alone,
    # that first word was lost (D-236).
    parts = re.split(r'(?<=[.!?…।॥])(?!(?<=\.\.)\s+[ऀ-ॿ])(?!(?<=…)\s+[ऀ-ॿ])["”\']?\s+(?=["“\']?[A-Z0-9ऀ-ॿ])', text)
    out = []
    for part in parts:
        part = part.strip()
        # A line that opens on a bare "..." has nothing to say there. Asked to say it, the model
        # makes 0.6 s of noise louder than the words after it (D-236).
        if not says_something(part):
            continue
        if out and len(part) < 6 and not re.search(r"[A-Za-z]{3}", part):
            out[-1] += " " + part
        else:
            out.append(part)
    return out


def mood_of(sentence):
    words = re.findall(r"[A-Za-z'-]+", sentence)
    hindi = hindi_words(sentence)
    if words and not hindi and len(words) <= 2 and all(is_sound_word(w) for w in words):
        return "excited"  # "Whoosh." is performed, not read
    if hindi and not words and len(hindi) <= 2 and all(w in SOUND_HI for w in hindi):
        return "excited"
    said = set(hindi)
    caps = sum(1 for w in re.findall(r"[A-Za-z]{3,}", sentence) if w.isupper())
    shouted = SHOUT_VERB.search(sentence) or any(w.startswith(SHOUT_HI) for w in hindi)
    if sentence.count("!") >= 2 or caps >= 2 or (shouted and "!" in sentence):
        return "shout"
    if SAD.search(sentence) or said & SAD_HI:
        return "sad"
    if (TENSE.search(sentence) or said & TENSE_HI) and "!" not in sentence:
        return "tense"
    if "!" in sentence or EXCITE.search(sentence) or said & EXCITE_HI:
        return "excited"
    if sentence.rstrip("\"”' ").endswith("?"):
        return "question"
    return "calm"


def speakable(sentence):
    sentence = sentence.replace("—", ", ").replace(" - ", ", ").replace("...", "…")
    return re.sub(r"\*+", "", sentence).strip()


def hindi_text(sentence):
    """The signs of a game's status panel, as Hindi says them (D-236).

    The pronunciation dictionary reads a sign it has no Hindi for in English: `80/100` came out as
    "assi slash sau" and `(↑1)` as "up arrow ek". A viewer hears "assi bata sau" and "plus ek".
    """
    s = re.sub(r"\]\s*(?=\[)", "], ", sentence)
    s = re.sub(r"(?<![\d/])(\d+)\s*/\s*(?=[^\W_]+(?!\w*/))", r"\1 बटा ", s)
    s = re.sub(r"(?<=\d)/(?=\d)", " ", s).replace("/", " या ")
    s = re.sub(r"[↑⬆+]\s*(?=\d)", " प्लस ", s)
    s = re.sub(r"[↓⬇]\s*(?=\d)|(?<![^\s(\[])[-−](?=\d)", " माइनस ", s)
    s = re.sub(r"#\s*(?=\d)", " नंबर ", s)
    s = re.sub(r"₹\s*([\d,.]*\d)", r"\1 रुपये", s)
    s = re.sub(r"\$\s*([\d,.]*\d)", r"\1 डॉलर", s)
    s = re.sub(r"(\d)\s*°\s*C?\b", r"\1 डिग्री", s)
    s = s.replace("&", " और ")
    s = re.sub(r"[@#~_^|<>\[\]{}\\]", " ", s)
    s = re.sub(r"\s+", " ", s)
    return re.sub(r"\s+(?=[,.!?;:)])|(?<=\()\s+", "", s).strip()


# The pronunciation library marks a change of language inside a line — "(en)sˈɪstəm(hi)" around an
# English word in a Hindi one — and left in, the voice reads the marks aloud: "en, system, hi".
# The model's own authors take them out (misaki, `language_switch='remove-flags'`); so do we (D-236).
LANGUAGE_MARK = re.compile(r"\((?:[a-z]{2,3})(?:-[a-z0-9]+)*\)")


def sounds_of(kokoro, said, lang):
    """What the voice is told to say, in phonemes, without the library's language marks."""
    return LANGUAGE_MARK.sub("", kokoro.tokenizer.phonemize(said, lang)).strip()


def open_kokoro(models):
    import onnxruntime as rt
    from kokoro_onnx import Kokoro
    options = rt.SessionOptions()
    if threads():
        options.intra_op_num_threads = threads()
    session = rt.InferenceSession(os.path.join(models, "kokoro-v1.0.onnx"), sess_options=options,
                                  providers=["CPUExecutionProvider"])
    return Kokoro.from_session(session, os.path.join(models, "voices-v1.0.bin"))


def speak_with(kokoro, voice, speed, text_file, out_wav):
    import numpy as np
    recipe = VOICES.get(voice)
    if recipe is None:
        raise Refused(f"there is no voice called {voice!r} here; the voices are {', '.join(VOICES)}")
    with open(text_file, encoding="utf-8") as f:
        text = f.read()
    sentences = split_sentences(text)
    if not sentences:
        raise Refused("the line is empty")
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
        if recipe["lang"] == "hi":
            said = hindi_text(said)
        if mood in ("excited", "shout") and said.endswith(".") and len(said.split()) <= 2:
            said = said[:-1] + "!"
        sounds = sounds_of(kokoro, said, recipe["lang"])
        audio, rate_hz = kokoro.create(sounds, voice=colour, speed=rate, is_phonemes=True)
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
    return {"voice": voice, "seconds": round(len(samples) / SR, 3), "moods": moods}


def speak(models, voice, speed, text_file, out_wav):
    recipe = VOICES.get(voice)
    if recipe is None:
        raise Refused(f"there is no voice called {voice!r} here; the voices are {', '.join(VOICES)}")
    with open(text_file, encoding="utf-8") as f:
        if not split_sentences(f.read()):
            raise Refused("the line is empty")
    info = speak_with(open_kokoro(models), voice, speed, text_file, out_wav)
    print(json.dumps(info))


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


def open_whisper(models):
    from faster_whisper import WhisperModel
    if not os.path.isfile(os.path.join(whisper_dir(models), "model.bin")):
        raise Refused("the word timing model is not installed; press Install for the local voices")
    return WhisperModel(whisper_dir(models), device="cpu", compute_type="int8", cpu_threads=threads() or 0)


def align_with(model, wav, text_file, out_tsv):
    import difflib
    with open(text_file, encoding="utf-8") as f:
        script = f.read().split()
    if not script:
        raise Refused("the caption is empty")
    if not any(re.search(r"[A-Za-z]", w) for w in script):
        raise Refused("word timing reads English; this caption has no Latin letters")
    samples, seconds = read_wav_16k(wav)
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
    return {"words": len(script), "heard": matched}


def align(models, wav, text_file, out_tsv):
    """When each word of the script is said, from what a speech recognizer hears.

    The recognizer's words are matched to the script's in order; a script word it heard is given
    the time it heard it at, and a run of words it did not (a number written as a word and heard
    as a digit, a name it spelled another way) shares the time between its neighbours by length.
    The script's words are what is shown, so its spelling always wins.
    """
    with open(text_file, encoding="utf-8") as f:
        script = f.read().split()
    if not script:
        raise Refused("the caption is empty")
    if not any(re.search(r"[A-Za-z]", w) for w in script):
        raise Refused("word timing reads English; this caption has no Latin letters")
    info = align_with(open_whisper(models), wav, text_file, out_tsv)
    print(json.dumps(info))


# ------------------------------------------------------------------------------ pictures
# Where the heads are in a picture, and its thought bubble (D-254). The depth model begins by
# describing the picture in 37 by 37 patches (DINOv2, which knows a face from a cloud without
# being told); READER is what turns one patch's 768 numbers into ten: how sure it is of a head and
# of a bubble, and for each, where the middle is and how large. It was fitted to 2,875 of the
# author's pictures, people's heads and one monster's, and tried on each film with that film left
# out: 91 to 98 heads in a hundred found, 187 of 196 thought bubbles, and one bubble seen where
# there was none in every hundred pictures. Half-precision: 768 rows of ten, then ten to add.
PATCHES = 37
READER = (
    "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"
    "pqdjIoMgAxrKo8yiaR9dINahL54yobyMo5lZmbWuIC8nnsEf6J9Bm0gnGZ3PFoEYGilFn+mbriFXIZEf66L7H6MaZxvvkQmtYpg6np2Y2JKW"
    "p0aipRxNGYmZIae4FbuWHIlNnHekWCPNIL0fhyK8KF+R4xy1EUkbAJ+YHkWcpZn1KWqr+x4GGb+JlRjJpcEhHxdImj2u26yWGtGeSJ0noE0j"
    "U6DtmGeXjy5CsPidxhXBFxkTqZ6gFG0XbBYfLucdWBmEl3SehJ2TGIolfiBBHZijdqjsmU6YWJQ0lp0glCGEFV8ah65+rJmToaBDmDCYZpji"
    "oBKZNpzJpmWhSZtamtOa6J7spECcepn0lKMr0xzuEe4c9p6HmS8jHCLDnDaPuqYXqfSZyA0FHaofZSF2nEudKKCxrOyleRBlHPGgRphRkCWd"
    "c5Wdmg2okCeJokggV5CiF80deJnhm1KcrCEWnjePep+UCQGCkqBEHxsTyZMuKPMtKZa7iggdyx4moWug8pjikYCmwqYnGqcg6RwpHfwjDqF1"
    "HRYftSl8KtYU25cYnUSeeB3zl4kRMYaHL/6p0hScIVcINZm4GDcjciBJIHks5auCmiYkEpqQGW8i5CHcmI0VQZYao2ybFRdxlNKc3BkNJAAX"
    "TgXNn7wpqJeaHN+bZJoloc0mpB3RH1Gvqyf5nrmcKR/rG46biZxOm86abqmAJsIiWaG/Ixwi7CGYJIwTmBxvJtWhCiCNoL+WCxrAGwal+qFV"
    "oCsuqaPYkxydMR5fHYCTDJ0qnXSev6SUL6WcFh/hmDGXjCD4ELCd4Z4cpGuiwBq3GUkY2xbhFPghY5rMlU2t6in+GN8kG5w6nMuc8iNmoRag"
    "zS/zHh6jKCS6nh6gOqK2JHka6BMUqW4smZifHIWi8KBsoHyhqpsKncSqMRuLHIMY4RPAEXqY5RwIlvecAaLkqA+ciZ0KoRCfQiF0oJyUIZIk"
    "q+QunxRVIOkR6Bh8HHWKu46RnXwmEqwqFtChaJ8loJybu6Ihm0CWBSdUpjQchBRrnEmYoSITjBAgqByPpsaaZZGzo2uWTxNBIT+dJqHenBar"
    "xBVSnxgkcqGcopuf0ZsFGXWclqUKKFAbHpt7nk4WX6SyJPcb4h3JKR4tCZtZorEf4xrXo+Qgpx4fHheukakwmPaUo54IoKQlhqCHkJ2aD636"
    "KXESc6I4GKIVbiIXoYWZD5jsKpAlzpjHoSwkECOaljae/B+PGgWrYK0enr8XFCQZIxsgBZx5lGcX3S6KqO+cKRuAokSh1aHjJ38YIxPuJgsh"
    "mJxNINYdUhkFmyGhYoLbmFAv26vYHDIj05himHAY8aSFnfKf6SpypgqeCaX2H4QeyBvTkt+UapTFI/kdGRrjmxoH0Rg+oJ8fE5eslLIsUCsY"
    "HD8do548n++gqJ15m5KIRS01F52btiKKGvUd+SBFmgIYGotWo5AkoaGkmFic9JuaDb+cjpkonDeuMqkdGtWZTx6VHxEfSR/+muSPn65EK1ed"
    "f59cHHsa9SICmsSfPJhpoCodwJEwDEOeJKDeFrYJoxgeFQ6k7qIvFBkgqh6dGsmckCKjkjSZSadzJoefDhFKJTAkFKOVIOEaZBg1rLgp/5Un"
    "ITeiSaPjCQSeW5w2nVMt0p3imS+WbSEvHkghb58ymOQT9qz1JGEetyUFmS8XoCdjIwQelRz5q9GifJi+mDkcZBlhIA4gnQ1bFIkok6jTjVug"
    "CaKGpOEltR/+FvUQmptGLnIUDSYyErSOhiP8KRchziB1Kyul3BWDH7Kh5qPxoO+i1J6JnnasRycklwAdzJiJjlcn548JFlAYVqkdILgKeBxd"
    "FNUMiBvJmreSs45/rICrvSAFGskdVBvKoy4i+hoVGwkqCaKMkvYiFSRoJBYokZc+niacvSnDLCkha5I3H/kdoJrXFycTIBH3pJuo6RfCn3Eh"
    "ECGJJNGUtpvIneOZHSr3G62UPxZxnmekmyDJm8sUiagcLmocpZZGFZGXjpmAnlyY5RLfrmUckgybJTWdSqD8GeKko5d5j7mrmSzXlQaf/psH"
    "mm8grCA/kJ0c9akhqCGY5Z2kIDwiDCYkHZchkB7/o+ck1RhJmHCdd5kLIbGhg5yrDGWr/y3doHkeoxmGEGSieyCOm3uJwR4cLRGdiKKuGEEW"
    "uaOQIQ6DnhdcFzGpCZwLIMgZ+xt9o6gkSiGkIE2giSfcnAuRhSPmIRgkpiAhIsEgESrRH2iej56Gn6GeZx6BG3KZb5vuJGeqlBOMHRMeHRuA"
    "In4hMRChHeYlQpUlHI0by52amj4ga50MnE+ZiaDPptSf85yPnHCfNgOIIEgYOBlSqjEgDpWtHWEdDRXZnn8cl5CQGZiqD6Zdmd6WMpAHnoik"
    "Lxk5n8+ZRCtKJJGZOBe5CHYRLJ2qHSmct5jwJbwk4RblnSqhtp/PGb0TjxlMF4MtoiSZHTcdcJbYFV8mzgugnIKQcq0LK3sdlZpFoFqfepTY"
    "lUEaPxZXIS4oX5yvIKAa3h3ni4ghQJxFliku+Ct+Hfod1wxUFeKgeSGpmieTAihuJYOcihFBnhWUHSHLnrGeE5kdMPws7ggUlX4hWSNknG2Y"
    "3hYYGC4roCc9nW2flKAWoSqi56C7oUqhKqznLIiMfZ1LG+OYbhICI4QcIR7ZIhYvUR1XnRiV55aUprQXWpd1kVqvLZduHWMa6J2HoFsljSNU"
    "F5MTBysQGQccoxl8lcCZyijYGLEc/xzwqROdHx/qoHwbDRyBEIEhIyDMH4ytORbohwAOHR46H1cl+xaJobeeSSYhKtueJSDsGpQVeyJcIOyc"
    "vxO5I3KulxzeojAiWSHxo5QkzBxiHZiw8aTlnfcYNKH6osEcwyAyIAEYSq3zLVQZG5+zFyiRJSP7IVEeFhv6LbqgeZwtIMUcviCUmPuiFpAI"
    "k0myoa/2nYsmUqTzoZijm5XeHAAdJy6Mq3AcjJgTGiwcB6XYofiNDRQ8I/ofR5e7n0QarxrPHL0dQBrtGHCie6gsDneUFZvTkc8aQp/bHBgW"
    "vakGInMZMCAGmL2RZiBUIjMRUhmbLrShFJy9nY8hKyCBnLcRsJtpBAgsKKicAfcbkBteGKOhSJ/mm7OZDyDtrfCZHpg6IC8WfpUSHlwg+h+X"
    "q1Ksq5Njod2QdZKLAMsmvyNWIoSkfCcGoMsdAAxdlE8ltB+sGFkYQqpnKCCct5UBm3OWrh4kDymVM5FFqZCsWR5gGtCd7py8JTOitZ5snMyt"
    "lSTroIWi7Bk3EQwb9p+Jl0OWFK9QKewgz5imHfMc85JAEjoDDgw7J6OvIAd0lsqZXxeWoDch+Zk9kOsn8qtsmUUVABlrHGMdWJ4KnGecqJ2h"
    "n66dGBRAoL+hfadLHoAfjByvLqEtnR5jIxsePiCgnTsZqBFykcKq4rS7H9CijyLvI1YkMiDcIjYh5qmnIwAgnRtOGMMbigTfJMYBSxbZKEkU"
    "HRraIheTExg6GgWc0JB0F2QklauiILKlgBxKFHMd+iA7ISgfRC2sqxUJgR96jY0UdR0foo+YjZejqBeo0SCYHuWde5kUpF8mmCLKH/arkKzt"
    "Gu8T3BIKkqwjhp+Jl7KaJqjJLo6VKqMpmNGcFikmHoGZMZRuKnMgQhrmEI4YPht3He8c846UiKuthqAZHRMcoptDmjqShp+dnZyc+6C2pO2b"
    "VyPMiQ2R9hjqG0IW1YtdK5MtmBnAmg0hfx9hoQ4m+hmVHL0rrCloGbedbBUHHMiRmKhQnkGhPio/rW+OaBqiG2QQdaQFGK6fB5xvIPEgg547"
    "IkgbRBtcmmAhuhU6klurWCs/m7sjcJ3skguhHgoVG/6XJ67PqPuZASPdHyYgJSG0IUug0pv0KDGtixSPGVQhySCcJoshoxQ9G1KtLxCLByUJ"
    "4xvaF/2fB54OmsGWTjPQrVkRUh2THUMf+SUWF7SC4BharCspP5MPoQOaT5wOoViVnh4AHTepequPHJiVqpD4miOe8qAbE8eWDCgaL/kQhJU2"
    "m62cWCBgo46Xyp3FrVEtvpVJF3oarxkznFwe3JoElHWrDSPfGB8cch5CG9cZkRqnnF6diycMLhyZuyLfE8EZf6UMIroYIgyfrt2m95ognW2M"
    "zYkEJJ+i4JqglR2egqS/kPskeRy7FyqgYSRgH7cdbCZxKLMPoBgsG3kU8KOGpBWhHp5rJpYkfwv5naiUBZjQJRujVh79FRqqLShngi0jEJ00"
    "nbMekSbUHj8fJay4J3ag2KBWHQuUAp89pDGcbJ2LLCSwgxcwHbGiQqIeJAIU4xx2GGyn8KtCFvSYBJwIoJmfnJqfESkLqS3THFAa6BDIIWsh"
    "cZ7YFhWi9ZguK/uhP5qpENmhFKKsGNscQZ7LmOsdFikKHo+gNaENoOSh0BTbnOSZSi1OLbyZFiOqFpCJs5uVGgScdZjTK4eqsiC3HoOZBB0v"
    "pCefip0dnGerchtxlUIgLpyxmn2QCSb2HZcfmKtFHDSYlaUOobmgAJ4JoOQTtpGrKhChk5nDmbsJkpVnmDqicZ6unvOodSicl7kiaYotmTwf"
    "KCcNH7kdkTB3KJwd5R/aIcUhAqKvJR2aWgvmK0cjYR2cGW0dPh8BmEikEJ8vm4ibf6vdlZCec5w7nE+hFRj0FiKE+DCUqpydd51PEgyYEKEi"
    "I50fTR3wKX+qVpiHIlWTeZTjmOQVfZ95nCsq4qP6lKIOUyAKICsYQiKMGLcYtyxSJMYc1pzJHNAWLaD9npmcaRXVrZgt5RxEpMyd258apf6k"
    "HpsWm5Sp8qRokV4J+A7MGqQjwiQdGacaKy8TJQ6bURGLHGceDCBaoTMcQwdfLCWvz5UMm3eTjJS6oPilEJn4nUkwjSrYG9IaOgGwlI6hbx6s"
    "lY0Wly5oITAij6XvICsWpRoKI7qWxxpBKrEpKBU+nIqdcZ7ZmnAZNBn+B44e7yt9lx0iR56jnEAlSqdJjBOapiQ9Js0eHxokGWYaxqL6plWh"
    "6qLOKDIsuh6jm+YWGAzvnL6eLp1FmqcrVaxQksAft6Fbo5cdHB5lE62TIa4GomkcpqELnsOfMJqGosOe6Z2zLuOrBZyzn6yfZqDYHx6bbCPX"
    "ICmuXyorjYWcDpssjmCg7aEZoKeeMKxWKxQT+yA0GliYiaEOISqbRQoXHlAuEB9fG7+ZugarJyalUZ6tni0weSlmnDYhIhv/GwKeEyKCIVsg"
    "SLFdKrGT2qFGmkSb9yTwH3AgNB+/rBQsR5zAmaoTqhtVpwEiwhKNGSQsByhQHgUbwBpKGs0RmCOsFOMfNKYuqUgQjhoFoQGitaPUlg+cipw5"
    "LYIt8pqsHbGYgZxSI4yiu52fCnEpCS2VE1mZIJWPFdkZWptxnMKXwC8PpgaYORxYjVQY9RnamAcR5g5gmlEVIxigIGSeF5x4JCqbkJvSmVIt"
    "yywsltkdWxhQGN2kXaUDEnqXS6q4LO0YT6MeIW0h3qH1EeyXTpn8m7epVR7hHLYYLBaKmCeS8ZBhm3QlDawbFTqfzA07EmuiCo5GlveaxCmq"
    "n2ccc5qsoE2gxSKTID2gs55IMT8sD5g8k7qYIJagod6JEhuPmJopvKV2jd4VxJ0gm9MhbaGSnUacjSM3Fx0TVI/5mlybQSImn0GWFJlbLNqi"
    "KQ4EIeWf8poBpTak/KGvnM+igSrhmOgWgp95nBGish22nNCcqp4WpHOZR6XDngeh9B1VH2Edah1Yr3GmpaE6HFEehxplpNcVsBJvmDGoP6kJ"
    "meshWxOHmCiP6h2JGbEbJqqspoyZKaAZHVsYeyBRnoqLtpdyq5WrkZ03nu2jyaEDHpmQpJ9inRercqXsmSCgjx9bHYshxaNgnhSeK6GLKjOg"
    "vyFJm1gIeCIRpRuh1Z+Oraqoh5fNGOKV1ZYOoTwg2woIF5ktbSTfIqyZ9RyEHZ+ldqHcDTubu6slrDAXAJvXmJSW7CF8oDaI+BUFrcCsTxfi"
    "mCQgwiB7oCMegSP1Hisk1CzlGBmjLp9JnHal4KHlGVmXLa44JcEWiyQvnXKbjaPFHAsXKRhCqzMgsKBCIaqathmDoa6bEZu8mTUpayUtIX4d"
    "kaFbn5Oh+hKDkiaceKwsJWqbUKCBJygnch1zo3UdwYgwFjgk5RyRmpoJNBM2HsGht5oQmSklLKQynm4e+BKQB3wbjiOKFCkbTiekIGMZ05Gr"
    "iIUYF50cpIWaw5zXIdYvoZoRHjMi3CNoJ+Mkvhy6HpOY0p9LEOIaqhFWF38fdSMhGdIVb8YwyMYsuJwUvjW8JTNAtEW6vLc="
)

# What the edges of a picture usually look like to that model. What is left when it is taken away
# says where the picture is set, and two pictures that differ in it are set in different places.
PLACE_MEAN = (
    "O8C9Pvw4djlNO2avIrvGuBK4GTz1OeIru7JpODg8ELhpu2O//zvqvCQqtrucLj7BBriHOAc84zirPjy5arkKpWi1Ebh8PaSzzTg9POU0SC5a"
    "NT48yrF6PJiwWLxcvZi67TzMuZg6KDloLLa5+7trPnM0vDsKOGK9vDt+NEW4oS9LuUw+/DhRN6dD7bm2vbivWLmCvHA8/jELuxA2OLnJwQm3"
    "A7GIJFwuiLflNLO9lbkfvYI8HT/+uV84Rbk9Ncy4FTwrvA6wxbwYtsAj/zb5tk42fjW7Nv20rT2asyU8+rpaNWKzxDgBvi28iC5yMdE03jpB"
    "u/k1KDzcPYo4rDnfuSU8lDthuLA8WDmSMAc5WTwQuSo8QLnCN9S7/b14MOC5cbVnvKC4PzpvN8ms/jicN+AtNUApvnTAXj0AuFAtEa+WOL6z"
    "S7nsNFRA57mrtJa8iDDFrAwz3y5aPLU+QbdEvXu6ODFwvB5DLjUnPaekpTPpOD88jD0UL662KDKfsjky7jBKt2O0CzpYoPy6fLmYq9O2LbnZ"
    "Pfw85LSpOkIvyaNpPtqUIj3zuMy6+DHPuDQ8B7w1vms1H0OfOO+7Y7jyOgU6ArfipDctZLxFuJgwyLSqqpi2Rbp8tF84qrU8O6U4TT1Hut+x"
    "V7WePL87qrH8taW9aLT8Nt47Dzcjq3OkWromNd03mDKlOnU6/bZxw2u03Tfmtpe9sLeCLR26kjoNqA6sqjq7OPKztbxqOFHFarkovYEtWjgL"
    "JmM/kDl0NqS0FrDsszS98axkNaE4aiITuki5ejjgNac5PjW9Nhq5M7D5P0475zYBOQa1XTNOPMktqkLeuze31zdsN927EruiNKO4cjvishg+"
    "U77lr8o4UbfYMBu7bDolOg0937vzrum7DD34JvWnlDr5OgO67ju8vZ6ysz1CNlo2KDhFPdeuQzsAOG+9SjVKuMev1jZdQIc66KlKNMU9ZLyl"
    "MgO5u7FYO8evOb0hulk69DhuOUc8GDvEOWG4SbWqwFq98jdAPNMr"
)
PLACE_NUMBERS = 32

CLIP_MEAN = (0.48145466, 0.4578275, 0.40821073)
CLIP_STD = (0.26862954, 0.26130258, 0.27577711)


SCENE_KEYS = ('punch', 'kick', 'slap', 'sword', 'explosion', 'energy', 'magic', 'system', 'monster', 'laser', 'dog', 'crash', 'glass', 'fall', 'run', 'gun', 'money', 'phone', 'car', 'door', 'crowd', 'shock', 'cry', 'scared', 'water', 'bird', 'paper', 'typing', 'camera', 'bed_forest', 'bed_market', 'bed_night', 'bed_rain', 'bed_fire', 'bed_city', 'bed_restaurant', 'bed_wind', 'calm_talk', 'calm_face', 'calm_stand', 'calm_eat', 'calm_room', 'calm_walk', 'calm_game', 'calm_think')
SCENE_PROMPTS = (
    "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"
    "KlEilFlUJQ0TH5Hl9JBQWY6TF1t+hf4P/WSE7Q=="
)

ACTION_LABELS = frozenset((
    "punch", "kick", "slap", "sword", "explosion", "energy", "laser", "monster", "crash", "magic",
))
# What makes a picture an impact for the camera. ACTION_LABELS is Recap Forge's list for *sound*,
# where a glow earns a shimmer; for the camera a glow is not a blow. Measured on the 280-scene
# chapter (D-228): with "magic" counted and "energy" accepted at 0.35, ten of the 24 pictures
# called impact were a boy sitting still in front of a hologram ("magic" 0.28 to 0.77, "energy"
# 0.36 to 0.39), while the four of a fighter wrapped in an aura read "energy" at 0.50 to 0.91.
IMPACT_LABELS = ACTION_LABELS - {"magic"}
ENERGY_FLOOR = 0.45
CALM_LABELS = frozenset((
    "calm_talk", "calm_face", "calm_stand", "calm_eat",
    "calm_room", "calm_walk", "calm_game", "calm_think",
))


def scene_prompts():
    import base64
    import zlib
    import numpy as np
    raw = zlib.decompress(base64.b64decode("".join(SCENE_PROMPTS)))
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


def ahead(pool, work, items, most=4):
    """`work` done on each item by the pool's threads, a few items ahead of whoever is asking.

    `pool.map` takes every item at once and keeps every answer until it is asked for: 255 pictures
    ready for the model were 5 GB in each of four processes, on a machine with 24 (D-237).
    """
    import collections
    waiting = collections.deque()
    for item in items:
        waiting.append(pool.submit(work, item))
        if len(waiting) >= most:
            yield waiting.popleft().result()
    while waiting:
        yield waiting.popleft().result()


def horiz_max(p, reach):
    """Exact horizontal sliding-window maximum of radius `reach` via O(log reach) doubling shifts."""
    import numpy as np
    if reach == 0:
        return p
    w_out = p.shape[1] - 2 * reach
    span = 2 * reach + 1
    cur = p
    step = 1
    covered = 1
    while covered * 2 <= span:
        cur = np.maximum(cur[:, :-step], cur[:, step:])
        covered *= 2
        step *= 2
    rem = span - covered
    if rem > 0:
        cur = np.maximum(cur[:, :-rem], cur[:, rem:])
    return cur[:, :w_out]


def dilate_disc(img, r):
    """Grey dilation by a disc of radius r, decomposed into unique horizontal chords."""
    import numpy as np
    h, w = img.shape
    p = np.pad(img, r, mode="edge")
    reaches = {}
    dy_reach = []
    for dy in range(-r, r + 1):
        reach = int(round(r * ((r * r - dy * dy) / (r * r)) ** 0.5))
        dy_reach.append((dy, reach))
        if reach not in reaches:
            pad_left = r - reach
            reaches[reach] = horiz_max(p[:, pad_left:pad_left + w + 2 * reach], reach)
    out = img.copy()
    for dy, reach in dy_reach:
        np.maximum(out, reaches[reach][r + dy:r + dy + h], out=out)
    return out


def opened(data, names):
    """A model file's bytes, with some of what it works out on the way handed back beside its answer.

    An ONNX file is a protobuf message: its field 7 is the graph, whose field 12 is an output, whose
    field 1 is its name. The names are added at the graph's end, which needs no library to do.
    """
    def number(at):
        value = shift = 0
        while True:
            byte = data[at]
            at += 1
            value |= (byte & 127) << shift
            shift += 7
            if byte < 128:
                return value, at

    def written(value):
        out = bytearray()
        while value > 127:
            out.append(value & 127 | 128)
            value >>= 7
        out.append(value)
        return bytes(out)

    at = 0
    while at < len(data):
        start = at
        tag, at = number(at)
        if tag & 7 == 2:
            size, body = number(at)
            if tag >> 3 == 7:
                more = b"".join(b"\x62" + written(len(name) + 2) + b"\x0a" + written(len(name)) + name.encode()
                                for name in names)
                view = memoryview(data)
                return b"".join((view[:start], written(tag), written(size + len(more)),
                                 view[body:body + size], more, view[body + size:]))
            at = body + size
        elif tag & 7 == 0:
            _, at = number(at)
        else:
            at += 4 if tag & 7 == 5 else 8
    raise Refused("the depth model is not a model")


def reader():
    """READER as its two tables, PLACE_MEAN, and the 32 directions a place is measured in, each a
    row of signs that never changes."""
    import base64
    import numpy as np
    table = np.frombuffer(base64.b64decode("".join(READER)), "<f2").astype(np.float32)
    mean = np.frombuffer(base64.b64decode("".join(PLACE_MEAN)), "<f2").astype(np.float32)
    bits = b"".join(hashlib.sha256(b"place%d" % i).digest() for i in range(len(mean) * PLACE_NUMBERS // 256))
    signs = np.unpackbits(np.frombuffer(bits, np.uint8)).reshape(len(mean), PLACE_NUMBERS)
    return table[:-10].reshape(-1, 10), table[-10:], mean, signs.astype(np.float32) * 2 - 1


def found(answers, of, least):
    """The things of one sort in a picture, as [sure, left, top, right, bottom] in fractions of it.

    Every patch that is more sure than not says where the thing it is part of has its middle and how
    large it is. Patches that say the same are one thing: they are counted together, the most agreed
    on first, and what it covers is not looked at again. How sure is how sure they are, less when
    there are too few of them for a thing that size.
    """
    import numpy as np
    at = 2 + 4 * of
    sure = 1 / (1 + np.exp(-answers[:, of]))
    mine = np.flatnonzero(sure > 0.5)
    if not len(mine):
        return []
    px, py = (mine % PATCHES + 0.5) / PATCHES, (mine // PATCHES + 0.5) / PATCHES
    x, y = px + 0.1 * answers[mine, at], py + 0.1 * answers[mine, at + 1]
    wide, high = np.exp(np.clip(answers[mine, at + 2:at + 4], -4.5, 0)).T
    sure = sure[mine]
    agree = ((np.abs(x[:, None] - x) < 0.3 * wide[:, None]) & (np.abs(y[:, None] - y) < 0.3 * high[:, None]))
    left, things = np.ones(len(mine), bool), []
    while left.any():
        votes = (agree * (sure * left)).sum(1) * left
        one = agree[votes.argmax()] & left
        share = sure[one] / sure[one].sum()
        cx, cy, w, h = (float((v[one] * share).sum()) for v in (x, y, wide, high))
        patches = max(1.0, 0.6 * 0.785 * w * h * PATCHES * PATCHES)
        score = min(1.0, float(votes.max()) / patches) * float(sure[one].mean())
        inside = (np.abs(px - cx) < (w + 1 / PATCHES) / 2) & (np.abs(py - cy) < (h + 1 / PATCHES) / 2)
        left &= ~(one | inside)
        if score >= least:
            things.append([score] + [min(1.0, max(0.0, v)) for v in (cx - w / 2, cy - h / 2, cx + w / 2, cy + h / 2)])
    return things


def look(models, ffmpeg, list_file):
    """Everything the camera wants to know of each picture, in one look at it (D-254).

    LIST_FILE holds one `picture<TAB>map file<TAB>width<TAB>height` a line. For each, as soon as it is
    known, one line is printed: `{"step": 1}`, then the line's number from 0, then

        mood     what CLIP sees in the whole of it: impact, calm, system or normal
        points   its two points of interest (D-224), as four fractions
        bubble   its thought bubble, `sure/left/top/right/bottom`, or `-`
        heads    the same for each head, `;` between them, or `-`
        place    where it is set, 32 signed bytes in hex, or `-`

    tab-separated. A picture that cannot be read answers its number and nothing else. A model that
    was never installed leaves its own part empty.

    The map file is Recap Forge's living picture (D-225): how near each part of the picture is, 1 the
    nearest. Its `depth.estimate` — the whole picture squeezed to 518 square, ImageNet's mean and
    spread, the model, then stretched between its 1st and 99.5th percentiles — and its
    `_load_depth` — the near parts grown by 1.2% of the width so a character moves as one piece,
    then blurred by 1.4% — done once here rather than on every render. It is `SSDEPTH1`, the map's
    width and height (u32), the processed map (u16 a value, rows top down), then the unprocessed map
    averaged down to 64 by 64, which is where Recap Forge reads the subject's depth from.

    The pictures are decoded a few ahead on their own threads, so the models never wait for one.
    """
    import concurrent.futures
    import numpy as np
    import onnxruntime as ort

    def session(model):
        options = ort.SessionOptions()
        options.intra_op_num_threads = THREADS[0]
        options.inter_op_num_threads = 1
        options.graph_optimization_level = ort.GraphOptimizationLevel.ORT_ENABLE_ALL
        return ort.InferenceSession(model, options, providers=["CPUExecutionProvider"])

    depth_file, vision_file = (os.path.join(models, own[0]) for own in (DEPTH_FILE, VISION_FILE))
    depth = vision = None
    if os.path.exists(depth_file):
        with open(depth_file, "rb") as f:
            depth = session(opened(f.read(), ["pretrained_norm_1_2", "pretrained_norm_1_3"]))
    if os.path.exists(vision_file):
        vision = session(vision_file)
        s_prompts = scene_prompts()
    table, add, usual, signs = reader()
    edge = np.ones((PATCHES, PATCHES), bool)
    edge[8:, 8:29] = False

    def visual_mood(batch):
        names = [o.name for o in vision.get_outputs()]
        seen = vision.run(None, {vision.get_inputs()[0].name: batch})
        ev = seen[names.index("image_embeds") if "image_embeds" in names else 0]
        ev = ev / np.linalg.norm(ev, axis=1, keepdims=True)
        logits = 100.0 * (ev @ s_prompts.T)
        sp = np.exp(logits - logits.max(axis=1, keepdims=True))
        sp = sp / sp.sum(axis=1, keepdims=True)
        max_probs = dict(zip(SCENE_KEYS, sp.max(axis=0)))
        mean_probs = dict(zip(SCENE_KEYS, sp.mean(axis=0)))
        top_k, top_p = max(max_probs.items(), key=lambda kv: kv[1])
        calm_max = max(max_probs[k] for k in CALM_LABELS)
        calm_mean = sum(mean_probs[k] for k in CALM_LABELS)
        act_max_sum = sum(max_probs[k] for k in ACTION_LABELS)
        act_mean_sum = sum(mean_probs[k] for k in ACTION_LABELS)
        if top_k == "system" and top_p >= 0.35 and top_p >= calm_max + 0.12:
            return "system"
        if top_k == "energy":
            sure = top_p >= ENERGY_FLOOR
        else:
            sure = top_p >= 0.35 or (act_max_sum >= 0.60 and top_p >= 0.25)
        if top_k in IMPACT_LABELS and sure and top_p >= calm_max + 0.12:
            return "impact"
        if calm_mean >= 0.48 and act_mean_sum < 0.20 and max_probs["system"] < 0.20:
            return "calm"
        return "normal"

    def prepared(entry):
        at, (path, out_file, width, height) = entry
        width, height = int(width), int(height)
        rgb = picture(ffmpeg, path, DEPTH_SIZE, DEPTH_SIZE)
        if rgb is None:
            return at, out_file, width, height, None, None, None
        x = (rgb - np.array([0.485, 0.456, 0.406], np.float32)) / np.array([0.229, 0.224, 0.225], np.float32)
        x = x.transpose(2, 0, 1)[None].astype(np.float32)
        views = None
        if vision is not None:
            W, H = ((672, max(64, round(672 * height / width))) if width >= height
                    else (max(64, round(672 * width / height)), 672))
            img = picture(ffmpeg, path, W, H)
            short = min(W, H)
            across = [0, (W - short) // 2, W - short] if W > H * 1.15 else [(W - short) // 2]
            down = (H - short) // 2
            if img is not None:
                views = np.stack([square(img[down:down + short, v:v + short], 224) for v in across])
                views = (views - np.array(CLIP_MEAN, np.float32)) / np.array(CLIP_STD, np.float32)
                views = views.transpose(0, 3, 1, 2).astype(np.float32)
        return at, out_file, width, height, interest(ffmpeg, path), x, views

    def keep_map(d, out_file, width, height):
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

    def told(thing):
        return "/".join(f"{v:.4f}" for v in thing)

    with open(list_file, encoding="utf-8") as f:
        wanted = [line.rstrip("\n").split("\t") for line in f if line.strip()]
    done = 0
    with concurrent.futures.ThreadPoolExecutor(max_workers=2) as pool:
        for at, out_file, width, height, points, x, views in ahead(pool, prepared, enumerate(wanted)):
            if x is None:
                print('{"step": 1}', at, sep="\t", flush=True)
                continue
            bubble, heads, place = "-", "-", "-"
            if depth is not None:
                d, early, late = depth.run(None, {depth.get_inputs()[0].name: x})
                keep_map(d[0].astype(np.float64), out_file, width, height)
                answers = np.concatenate([early[0, 1:], late[0, 1:]], axis=1) @ table + add
                bubbles = sorted(found(answers, 1, 0.55), key=lambda b: -b[0] * (b[3] - b[1]))[:1]
                # A head in the bubble is what somebody is thinking of, and not somebody here.
                people = [h for h in found(answers, 0, 0.45)
                          if not any(b[1] < (h[1] + h[3]) / 2 < b[3] and b[2] < (h[2] + h[4]) / 2 < b[4] for b in bubbles)]
                bubble = told(bubbles[0]) if bubbles else "-"
                heads = ";".join(told(h) for h in people) or "-"
                v = (late[0, 1:].reshape(PATCHES, PATCHES, -1)[edge].mean(0) - usual) @ signs
                place = np.round(v / (np.linalg.norm(v) + 1e-9) * 127).astype(np.int8).tobytes().hex()
            mood = visual_mood(views) if views is not None else "normal"
            (ax, ay), (bx, by) = points
            print('{"step": 1}', at, mood, f"{ax:.4f}\t{ay:.4f}\t{bx:.4f}\t{by:.4f}", bubble, heads, place,
                  sep="\t", flush=True)
            done += 1
    print(json.dumps({"pictures": done}), flush=True)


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


def context():
    import ssl
    try:
        import certifi
        return ssl.create_default_context(cafile=certifi.where())
    except ImportError:
        return ssl.create_default_context()


# Between one dropped connection and the next try.
PAUSE = [3.0]


def fetch(url, path, size, sha):
    import http.client
    import time
    import urllib.error
    import urllib.request
    name = os.path.basename(path)
    if os.path.exists(path) and os.path.getsize(path) == size and sha256_of(path) == sha:
        print(f"{name}: already here", flush=True)
        return
    # What arrived before a connection dropped is kept, and the next try — or
    # the next press of Install — asks for the rest of it (D-236). The digest
    # is of the whole file either way.
    partial = path + ".partial"
    got = os.path.getsize(partial) if os.path.exists(partial) else 0
    if got > size:
        got = 0
    step, stuck = -1, 0
    while got < size:
        before = got
        request = urllib.request.Request(url, headers={"User-Agent": "spoonstill"})
        if got:
            request.add_header("Range", f"bytes={got}-")
        try:
            with urllib.request.urlopen(request, timeout=60, context=context()) as r:
                if got and r.status != 206:
                    got = before = 0  # this server only sends the whole file
                with open(partial, "ab" if got else "wb") as f:
                    while got <= size:
                        block = r.read(1 << 18)
                        if not block:
                            break
                        f.write(block)
                        got += len(block)
                        if got * 10 // size > step:
                            step = got * 10 // size
                            print(f"{name}: {min(100, got * 100 // size)}%", flush=True)
            why = "the connection closed early"
        except (OSError, http.client.HTTPException) as err:
            if isinstance(err, urllib.error.HTTPError) and err.code < 500:
                raise Refused(f"could not download {name}: {err}")
            why = err
        if got < size:
            # A connection that is getting somewhere is worth staying with.
            stuck = 0 if got > before else stuck + 1
            if stuck == 3:
                raise Refused(f"could not download {name}: {why}")
            time.sleep(PAUSE[0])
    if os.path.getsize(partial) != size or sha256_of(partial) != sha:
        os.remove(partial)
        raise Refused(f"{name} arrived damaged (wrong size or checksum); install again")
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


def worker(models):
    """Render-scoped pipe worker: keeps Kokoro and Whisper loaded across scenes of one render,
    exiting immediately on stdin EOF so a finished or stopped render never leaves a process."""
    # The requests are UTF-8 whatever this machine's code page is. Left alone, a pipe on Windows is
    # read in the ANSI one, and a project in a folder with an accent in its name is never found.
    sys.stdin.reconfigure(encoding="utf-8")
    sys.stdout.reconfigure(encoding="utf-8", errors="replace")
    kokoro_model = None
    whisper_model = None
    for raw in sys.stdin:
        line = raw.rstrip("\r\n")
        if not line:
            continue
        parts = line.split("\t")
        cmd = parts[0]
        try:
            if cmd == "speak" and len(parts) == 5:
                if kokoro_model is None:
                    kokoro_model = open_kokoro(models)
                speak_with(kokoro_model, parts[1], float(parts[2]), parts[3], parts[4])
                print("ok", flush=True)
            elif cmd == "align" and len(parts) == 4:
                if whisper_model is None:
                    whisper_model = open_whisper(models)
                align_with(whisper_model, parts[1], parts[2], parts[3])
                print("ok", flush=True)
            else:
                print(f"err\tunknown worker command {cmd!r}", flush=True)
        except Refused as refusal:
            msg = " ".join(str(refusal).splitlines()).replace("\t", " ")
            print(f"err\t{msg}", flush=True)
        except Exception as err:
            msg = " ".join(f"{type(err).__name__}: {err}".splitlines()).replace("\t", " ")
            print(f"err\t{msg}", flush=True)


def main(argv):
    command, args = (argv[1], argv[2:]) if len(argv) > 1 else ("", [])
    try:
        if command == "speak" and len(args) == 6:
            THREADS[0] = int(args[1])
            speak(args[0], args[2], float(args[3]), args[4], args[5])
        elif command == "align" and len(args) == 5:
            THREADS[0] = int(args[1])
            align(args[0], args[2], args[3], args[4])
        elif command == "worker" and len(args) == 2:
            THREADS[0] = int(args[1])
            worker(args[0])
        elif command == "prepare" and len(args) == 1:
            prepare(args[0])
        elif command == "look" and len(args) == 4:
            THREADS[0] = int(args[1])
            look(args[0], args[2], args[3])
        else:
            raise Refused(f"unknown command {' '.join(argv[1:])!r}")
    except Refused as refusal:
        print(f"spoonstill voice kit: {refusal}", file=sys.stderr)
        return 2
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
