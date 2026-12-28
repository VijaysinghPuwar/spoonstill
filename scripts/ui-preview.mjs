// Choose a subtitle look and watch its preview play (D-258).
//
// The window's script runs as it is, with a clock turned by hand and a canvas
// that writes down what is drawn on it. What it is sent is the file a test of
// the window's own Rust writes the same bytes into, so the two cannot come to
// disagree about what is in them. Asserted:
//
// 1. The still preview is there first, and then every picture goes up on its
//    own frame, over the photograph, in its place — off the edge included —
//    and it starts again at the end.
// 2. Paused, nothing is drawn; played again, it goes on from where it was, and
//    at the same speed however quickly the two were pressed.
// 3. A preview asked for later is never drawn over by an earlier one, and one
//    whose screen has been left stops.
// 4. A system asked for less motion is shown the still one, and "Play".
import { readFileSync } from "node:fs";
import vm from "node:vm";

const [script, bytes] = process.argv.slice(2);
const source = readFileSync(script, "utf8");
const hex = readFileSync(bytes, "utf8").replace(/\s/g, "");
const sent = Uint8Array.from(hex.match(/../g), (byte) => parseInt(byte, 16)).buffer;
const failures = [];
const expect = (ok, said) => ok || failures.push(said);

const anything = () =>
  new Proxy(function () {}, {
    get: (_, key) =>
      key === Symbol.toPrimitive ? () => "" : key === "then" ? undefined : anything(),
    apply: () => anything(),
    construct: () => anything(),
    set: () => true,
  });

// One page, with its own clock.
async function page(lessMotion) {
  const drawn = [];
  const canvas = (id) => {
    const own = { id, width: 0, height: 0, style: {}, holds: "" };
    own.getContext = () => ({
      putImageData: (image) => {
        own.holds = `${image.width}x${image.height}:${image.data[0]}`;
        if (id) drawn.push(`still ${own.holds}`);
      },
      drawImage: (image, x, y) => drawn.push(`${image.holds}@${x},${y}`),
    });
    return own;
  };
  const elements = new Map();
  const element = (id) => {
    if (!elements.has(id)) {
      const own = id === "theme-canvas"
        ? canvas(id)
        : { textContent: "", value: "", hidden: false, pressed: null };
      own.addEventListener = (kind, act) => kind === "click" && (own.pressed = act);
      elements.set(id, new Proxy(function () {}, {
        get: (_, key) => (key in own ? own[key] : anything()[key]),
        set: (_, key, value) => ((own[key] = value), true),
      }));
    }
    return elements.get(id);
  };
  let waiting = [];
  const asked = [];
  let answer = async () => sent;
  const still = new Uint8Array(new Uint32Array([1, 1, 0xff000007]).buffer).buffer;
  const invoke = async (command, args) => {
    if (command === "initial_project") return null;
    if (command === "subtitle_preview") return still;
    if (command === "subtitle_motion") {
      asked.push(args);
      return answer();
    }
    return [];
  };
  const context = {
    window: {
      __TAURI__: {
        core: { invoke, Channel: class {}, convertFileSrc: (path) => path },
        event: { listen: async () => () => {} },
      },
      devicePixelRatio: 2,
      addEventListener() {},
      matchMedia: (query) => ({
        matches: lessMotion && query.includes("reduced-motion"),
        addEventListener() {},
      }),
    },
    document: new Proxy({}, {
      get: (_, key) =>
        key === "getElementById" ? element
          : key === "createElement" ? (kind) => (kind === "canvas" ? canvas("") : anything())
            : anything()[key],
    }),
    localStorage: { getItem: () => null, setItem() {} },
    navigator: { userAgent: "Macintosh", platform: "MacIntel" },
    requestAnimationFrame: (fn) => waiting.push(fn),
    setTimeout: (fn) => setTimeout(fn, 0),
    clearTimeout,
    setInterval: () => 0,
    clearInterval() {},
    innerHeight: 800,
    CSS: { escape: (text) => text },
    getComputedStyle: () => ({ lineHeight: "20" }),
    ImageData: class {
      constructor(data, width, height) {
        Object.assign(this, { data, width, height });
      }
    },
    console,
    Promise,
    Date,
  };
  context.globalThis = context;
  vm.runInNewContext(
    `${source}
;globalThis.__page = {
  draw: () => drawPreview(),
  choose: () => { project = { scenes: [], problems: [] }; chosenSubtitles = true; chosenTheme = "bounce"; },
  off: () => { chosenSubtitles = false; },
};`,
    context,
    { filename: script },
  );
  const settle = () => new Promise((done) => setTimeout(done, 25));
  await settle();
  waiting = [];
  let now = 1000;
  return {
    ...context.__page,
    element,
    drawn,
    asked,
    settle,
    answers: (own) => (answer = own),
    press: () => element("subs-play").pressed(),
    // Turn the clock on, a screen's refresh at a time.
    play(milliseconds, step = 10) {
      for (const end = now + milliseconds; now < end; now += step) {
        const due = waiting;
        waiting = [];
        for (const act of due) act(now);
      }
      return drawn.splice(0).filter((one) => !one.startsWith("still"));
    },
  };
}

const same = (got, want, said) =>
  expect(JSON.stringify(got) === JSON.stringify(want), `${said}: ${JSON.stringify(got)}`);

// What the file says: ten frames a second, twelve frames, the photograph 9; at
// frame 2 a picture 20 at (-1, 3), at frame 5 a picture 30 at (2, 1), and
// nothing from frame 8.
const bare = "2x1:9@0,0";
const first = [bare, "1x1:20@-1,3"];
const second = [bare, "1x2:30@2,1"];

const one = await page(false);
one.choose();
await one.draw();
same(one.drawn.splice(0), ["still 1x1:7"], "the still preview was not there first");
expect(one.element("subs-play").textContent === "Pause", "a preview that plays offers Pause");
expect(one.asked[0].theme === "bounce", `it asked for "${one.asked[0].theme}"`);
same(one.play(195), [bare], "before the first caption");
same(one.play(300), first, "from frame 2");
same(one.play(300), second, "from frame 5");
same(one.play(400), [bare], "from frame 8, with nothing up");
same(one.play(400), [bare, ...first], "it did not start again");

// Paused and played within one frame, it has one player: 100 ms is a frame.
one.press();
expect(one.element("subs-play").textContent === "Play", "a paused preview offers Play");
same(one.play(3000), [], "paused, it drew");
one.press();
one.press();
one.press();
same(one.play(100), [], "it did not go on from where it was");
same(one.play(200), second, "played again, it is not at its own speed");

// Left, it stops.
one.element("pane-subtitles").hidden = true;
same(one.play(3000), [], "it drew on a screen nobody is on");
one.element("pane-subtitles").hidden = false;
same(one.play(3000), [], "it went on by itself after its screen was left");

// An answer that comes after the next question is not drawn.
let late;
one.answers(() => new Promise((done) => (late = done)));
const slow = one.draw();
await one.settle();
one.answers(async () => {
  throw new Error("no such look");
});
await one.draw();
late(sent);
await slow;
same(one.play(3000), [], "an earlier preview was drawn over a later one");

// No subtitles: nothing to play, and nothing to press.
const before = one.asked.length;
one.off();
await one.draw();
expect(one.asked.length === before && one.element("subs-play").hidden === true,
  "with no subtitles there was something to play");

const calm = await page(true);
calm.choose();
await calm.draw();
same(calm.drawn.splice(0), ["still 1x1:7"], "with less motion asked for");
expect(calm.asked.length === 0 && calm.element("subs-play").textContent === "Play",
  "a system asked for less motion was sent a preview that plays");
calm.press();
await calm.settle();
same(calm.play(295).slice(0, 1), [bare], "Play played nothing");

if (failures.length > 0) {
  for (const failure of failures) console.error(`  ${failure}`);
  process.exit(1);
}
