// A picture is shown, dropped and replaced where it belongs (D-257).
//
// The window's script runs as it is, against a page that remembers what is
// written into each element. Asserted:
//
// 1. A row's picture is asked for at an address that changes when the picture
//    does, and stays when it does not. After two pictures changed places the
//    window went on showing each where it had been.
// 2. What the label says while pictures are held over a row is what letting go
//    does: every row of the table `picture::fill` is tested against.
// 3. A picture that was left alone, because its scene has another one, is
//    offered as a replacement, and that is what the button asks for.
import { readFileSync } from "node:fs";
import vm from "node:vm";

const anything = () =>
  new Proxy(function () {}, {
    get: (_, key) =>
      key === Symbol.toPrimitive ? () => "" : key === "then" ? undefined : anything(),
    apply: () => anything(),
    construct: () => anything(),
    set: () => true,
  });

// Something on the page that keeps what is written into it.
const made = () => {
  const own = {
    textContent: "", value: "", hidden: false, options: [], heard: {},
    addEventListener: (what, then) => { own.heard[what] = then; },
    appendChild: (child) => { own.options.push(child); },
    // What is inside it, by the selector it is looked for with: the same one
    // each time, so what the script writes there can be read back.
    inside: new Map(),
    querySelector: (what) => {
      if (!own.inside.has(what)) own.inside.set(what, made());
      return own.inside.get(what);
    },
  };
  return new Proxy(function () {}, {
    get: (_, key) => (key in own ? own[key] : anything()[key]),
    set: (_, key, value) => {
      if (key === "innerHTML") own.options = [];
      own[key] = value;
      return true;
    },
  });
};
const elements = new Map();
const element = (id) => {
  if (!elements.has(id)) elements.set(id, made());
  return elements.get(id);
};


let project = null;
let added = null;
let asked = null;
const invoke = async (command, args) => {
  if (command === "initial_project") return null;
  if (command === "validate_project") return project;
  if (command === "resolve_output") return "/films/out.mp4";
  if (command === "voice_choice") return { voice: "", said: "Chosen by the script" };
  if (command === "output_formats") return { aspects: [], sizes: [] };
  if (command === "ffmpeg_status") return { ready: true };
  if (command === "add_media") return added;
  if (command === "replace_pictures") { asked = args; return "1 picture put on scene 001."; }
  return [];
};

const kept = new Map();
const context = {
  window: {
    __TAURI__: {
      core: { invoke, Channel: class {}, convertFileSrc: (path) => path },
      event: { listen: async () => () => {} },
    },
    devicePixelRatio: 2,
    addEventListener() {},
    matchMedia: () => ({ matches: false, addEventListener() {} }),
  },
  document: new Proxy({}, {
    get: (_, key) =>
      key === "getElementById" ? element
        : key === "createElement" ? made
          : anything()[key],
  }),
  localStorage: {
    getItem: (key) => kept.get(key) ?? null,
    setItem: (key, value) => kept.set(key, String(value)),
  },
  navigator: { userAgent: "Macintosh", platform: "MacIntel" },
  requestAnimationFrame: (fn) => setTimeout(fn, 0),
  setTimeout,
  clearTimeout,
  setInterval: () => 0,
  clearInterval() {},
  innerHeight: 800,
  CSS: { escape: (text) => text },
  getComputedStyle: () => ({ lineHeight: "20" }),
  console,
  Promise,
  Date,
};
context.globalThis = context;

const [, , script, table] = process.argv;
vm.runInNewContext(
  `${readFileSync(script, "utf8")}
;globalThis.__page = {
  load, addMedia,
  plan: (id, paths) => { dragPaths = paths; return dropPlan(id); },
};`,
  context,
  { filename: script },
);
const { load, addMedia, plan } = context.__page;
const settle = () => new Promise((done) => setTimeout(done, 20));
const failures = [];
const expect = (ok, said) => ok || failures.push(said);
const scene = (id, version) => ({
  id, position: Number(id), index: Number(id) - 1, source: "file", image: `${id}.png`, narration: "",
  audio: "", image_path: `/films/a/${id}.png`, image_version: version,
});
const film = (done, waiting) => ({
  root: "/films/a", name: "a", convention: true, empty: false, problems: [], camera: "recap",
  artwork: "auto", subtitle_placement: "bottom", subtitle_file: false, aspect: "16:9", fit: "blur",
  scenes: done,
  waiting: waiting.map((id) => ({ id, position: Number(id), narration: "words", audio: "" })),
});
await settle();

const addresses = async (one, four) => {
  project = film([scene("001", one), scene("004", four)], []);
  await load("/films/a");
  await settle();
  return element("rows").options.map((row) => String(row.querySelector(".thumb").src));
};
const first = await addresses("aa", "bb");
const swapped = await addresses("bb", "aa");
const still = await addresses("bb", "aa");
expect(first.length === 2 && first.every((at) => at.startsWith("/films/a/")), `the rows ask for ${first}`);
expect(first[0] !== swapped[0] && first[1] !== swapped[1],
  `two pictures changed places and are still asked for at ${swapped}`);
expect(String(swapped) === String(still), `nothing changed, and ${swapped} became ${still}`);

for (const drop of JSON.parse(readFileSync(table, "utf8"))) {
  project = film(drop.done.map((id) => scene(id, "aa")), drop.waiting);
  await load("/films/a");
  await settle();
  const { ok, goes, says } = plan(drop.on, drop.files.map((name) => `/in/${name}`));
  expect(ok === (drop.goes !== null), `${drop.say}: the label says "${says}"`);
  if (drop.goes && goes) {
    expect(String([...goes].sort()) === String([...drop.goes].sort()),
      `${drop.say}: the label means scenes ${goes}, and they go to ${drop.goes}`);
  }
}

const held = [{ path: "/in/1.png", scene: "001" }];
added = { summary: "1 photo not added", skipped: [], waiting: 0, changed: false, held };
await addMedia(["/in/1.png"]);
const offered = element("status").options.find((child) => child.textContent.includes("Replace"));
expect(offered !== undefined, "a picture was left alone and nothing offers to replace the old one");
offered?.heard.click();
await settle();
expect(asked?.root === "/films/a" && JSON.stringify(asked.pictures) === JSON.stringify(held),
  `Replace asked for ${JSON.stringify(asked)}`);

if (failures.length > 0) {
  for (const failure of failures) console.error(`  ${failure}`);
  process.exit(1);
}
console.log("  a picture is shown, dropped and replaced where it belongs: OK");
