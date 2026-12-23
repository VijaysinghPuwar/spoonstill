//! The two Python helpers the offline voices run on (D-236), run by a real
//! Python with no voice model and no network.
//!
//! Their rules are Python because the voices are, and nothing here checked
//! them: a Hindi line with a status panel in it was read *"assi en slash hi
//! sau"* and every test in the project was green.

use std::process::Command;

/// The rules, applied to lines whose reading was measured wrong. `Sounds`
/// stands in for the pronunciation library, whose answers below were copied
/// from it.
const CHECK: &str = r#"
import importlib.util, sys
sys.dont_write_bytecode = True
spec = importlib.util.spec_from_file_location("kit", sys.argv[1])
kit = importlib.util.module_from_spec(spec)
spec.loader.exec_module(kit)

def same(got, want):
    if got != want:
        sys.exit(f"got  {got!r}\nwant {want!r}")

# The library's language marks are taken out, and a real aside in brackets is not.
class Sounds:
    class tokenizer:
        @staticmethod
        def phonemize(text, lang):
            return text
for said, want in (
    ("ˈʌssi (en)slˈaʃ(hi) ˈeːksˈɔː", "ˈʌssi slˈaʃ ˈeːksˈɔː"),
    ("ðə (hi)nəmˈʌsteː(en-us) sˈaɪn", "ðə nəmˈʌsteː sˈaɪn"),
    ("lˈʌki (nˈɔrməl)", "lˈʌki (nˈɔrməl)"),
):
    same(kit.sounds_of(Sounds, said, "hi"), want)

# A status panel, a name in a group chat, a price: said the way Hindi says them.
for written, want in (
    ("[शक्ति: 80/100] [ज्ञान: 61/मैक्स (↑24)]", "शक्ति: 80 बटा 100, ज्ञान: 61 बटा मैक्स (प्लस 24)"),
    ("सर: @वीर, सुनो!", "सर: वीर, सुनो!"),
    ("हाँ/नहीं", "हाँ या नहीं"),
    ("तारीख़ 12/05/2026", "तारीख़ 12 05 2026"),
    ("-5 डिग्री, #1 गिल्ड, ₹500", "माइनस 5 डिग्री, नंबर 1 गिल्ड, 500 रुपये"),
    ("तीन-चार लोग, 3-4 दिन", "तीन-चार लोग, 3-4 दिन"),
    ("वो चुपचाप बैठा रहा।", "वो चुपचाप बैठा रहा।"),
):
    same(kit.hindi_text(written), want)

# A bare "..." is not said; a trailing-off carries on unless a quotation ends at it.
same(kit.split_sentences('"..." वो रुका।'), ["वो रुका।"])
same(kit.split_sentences('"..." He sighed.'), ["He sighed."])
same(kit.split_sentences('"..."'), [])
same(kit.split_sentences('तुम... तुम कौन हो? वो चुप रहा।'), ["तुम... तुम कौन हो?", "वो चुप रहा।"])
same(kit.split_sentences('"ठीक है..." उसने कहा।'), ['"ठीक है...', "उसने कहा।"])
same(kit.split_sentences("He left... and came back. Then he sat."), ["He left... and came back.", "Then he sat."])

# The mood of a Hindi sentence, in either spelling.
for line, want in (
    ("अचानक दरवाज़ा खुला।", "excited"),
    ("धड़ाम।", "excited"),
    ("वो ज़ोर से चिल्लाया!", "shout"),
    ("उसकी आँखों में आँसू थे।", "sad"),
    ("उसकी आंखों में आंसू थे।", "sad"),
    ("कमरे में सन्नाटा था।", "tense"),
    ("तुम कौन हो?", "question"),
    ("वो कमरे में आया।", "calm"),
    ("Suddenly the door opened.", "excited"),
    ("He walked in.", "calm"),
):
    same((line, kit.mood_of(line)), (line, want))

# Every word is listed in the one spelling it is compared in.
for name in ("EXCITE_HI", "TENSE_HI", "SAD_HI", "SHOUT_HI", "SOUND_HI"):
    for word in getattr(kit, name):
        same((name, kit.hindi_words(word)), (name, [word]))
# Work done ahead of the model stays a few items ahead of it (D-237), in order.
import concurrent.futures, threading
made, asked, most, lock = 0, 0, 0, threading.Lock()
def make(n):
    global made, most
    with lock:
        made += 1
        most = max(most, made - asked)
    return n * n
with concurrent.futures.ThreadPoolExecutor(max_workers=2) as pool:
    answers = []
    for answer in kit.ahead(pool, make, range(500)):
        answers.append(answer)
        with lock:
            asked += 1
same(answers, [n * n for n in range(500)])
if most > 5:
    sys.exit(f"{most} prepared pictures were held at once")
print("read")
"#;

/// A server on this machine that drops the connection part-way, the way a slow
/// line does, and what is made of it. `argv[2]` is an empty folder.
const FETCH: &str = r#"
import hashlib, http.server, importlib.util, os, sys, threading
sys.dont_write_bytecode = True
spec = importlib.util.spec_from_file_location("kit", sys.argv[1])
kit = importlib.util.module_from_spec(spec)
spec.loader.exec_module(kit)
kit.PAUSE[0] = 0.0

FILE = bytes(range(256)) * 8192  # 2 MiB
SHA = hashlib.sha256(FILE).hexdigest()
sent, asked, ranges, drops = 0, 0, True, 0

class Server(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        global sent, asked, drops
        asked += 1
        if self.path == "/missing":
            return self.send_error(404)
        start = 0
        if ranges and "Range" in self.headers:
            start = int(self.headers["Range"].split("=")[1].rstrip("-"))
        body = FILE[start:]
        self.send_response(206 if start else 200)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        if drops:
            drops -= 1
            body = body[:self.server.before_drop]
        self.wfile.write(body)
        sent += len(body)
        self.close_connection = True

    def log_message(self, *args):
        pass

server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Server)
server.before_drop = 600_000
threading.Thread(target=server.serve_forever, daemon=True).start()
here = f"http://127.0.0.1:{server.server_port}/"

def get(name, url="voice", sha=SHA):
    global sent, asked
    sent = asked = 0
    path = os.path.join(sys.argv[2], name)
    try:
        kit.fetch(here + url, path, len(FILE), sha)
    except kit.Refused as refusal:
        return str(refusal)
    assert open(path, "rb").read() == FILE
    assert not os.path.exists(path + ".partial")
    return "ok"

def check(what, held):
    if not held:
        sys.exit(f"{what}: asked {asked} times, sent {sent} of {len(FILE)}")

check("a clean download", get("clean") == "ok" and asked == 1)
check("already here", get("clean") == "ok" and asked == 0)
drops = 3
check("three drops", get("dropped") == "ok" and asked == 4 and sent == len(FILE))
# Nothing arriving at all is given up on, and what had arrived is kept for the
# next press of Install.
drops, server.before_drop = 1, 600_000
open(os.path.join(sys.argv[2], "later.partial"), "wb").write(FILE[:1_500_000])
check("the next install", get("later") == "ok" and sent == len(FILE) - 1_500_000)
drops, server.before_drop = 99, 0
why = get("dead")
check(why, why.startswith("could not download dead: ") and asked == 3)
# A server that cannot resume sends the whole file again, and it is not joined on.
drops, server.before_drop, ranges = 1, 600_000, False
check("no ranges", get("whole") == "ok" and asked == 2)
ranges = True
why = get("gone", "missing")
check(why, "404" in why and asked == 1)
why = get("damaged", sha="0" * 64)
check(why, "arrived damaged" in why and not os.path.exists(os.path.join(sys.argv[2], "damaged.partial")))
print("fetched")
"#;

fn python() -> &'static str {
    ["python3", "python"]
        .into_iter()
        .find(|name| {
            Command::new(name)
                .arg("--version")
                .output()
                .is_ok_and(|out| {
                    out.status.success()
                        && String::from_utf8_lossy(&out.stdout).starts_with("Python 3")
                })
        })
        .expect("no Python 3 on this machine, and the helpers under test are Python")
}

/// Run a check against one helper; it prints `done` when every line holds.
fn run(check: &str, helper: &str, folder: &str, done: &str) {
    let out = Command::new(python())
        .args(["-I", "-X", "utf8", "-c", check, helper, folder])
        .output()
        .expect("python starts");
    let said = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success() && said.lines().last() == Some(done),
        "{said}{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

const KOKORO: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/src/kokoro.py");
const PIPER: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/src/piper_fetch.py");

#[test]
fn the_offline_voices_are_told_to_read_hindi_the_way_it_is_said() {
    run(CHECK, KOKORO, "", "read");
}

/// Kokoro is 850 MB to fetch, and a connection that dropped near the end started
/// the file again from nothing.
#[test]
fn a_dropped_download_carries_on_from_where_it_stopped() {
    for (name, helper) in [("kokoro", KOKORO), ("piper", PIPER)] {
        let folder =
            std::env::temp_dir().join(format!("spoonstill-fetch-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).expect("a folder");
        run(FETCH, helper, folder.to_str().expect("utf-8"), "fetched");
        let _ = std::fs::remove_dir_all(&folder);
    }
}
