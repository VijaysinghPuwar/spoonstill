// Say what a project's pictures are, render it, and come back to it (D-255).
//
// The window's script runs as it is, against a page that remembers what is
// written into each element, and a storage that remembers what is kept in it.
// Asserted:
//
// 1. A project opens on its own answer, and until another is chosen a render is
//    asked for with none, so that `project.yaml` decides.
// 2. A chosen one is what is rendered, is said beside the render button, and is
//    still chosen when the project is opened again.
// 3. It is that project's only, and the button that resets the Output screen
//    forgets it.
// 4. The Classic camera is not asked, because it reads no pages.
// 5. The Story camera is asked, has effects to switch off and no depth, and
//    offers the subtitles that go with it until they are the ones chosen. A
//    project that names it opens on it (D-259).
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

const view = (root, artwork, camera = "recap") => ({
  root,
  name: root,
  camera,
  artwork,
  subtitle_placement: "bottom",
  subtitle_file: false,
  empty: false,
  scenes: [{ id: "001", source: "file" }],
  waiting: [],
  problems: [],
});
const projects = {
  "/films/plain": view("/films/plain", "auto"),
  "/films/manga": view("/films/manga", "manga"),
  "/films/story": view("/films/story", "auto", "story"),
  "/films/classic": view("/films/classic", "auto", "classic"),
};
const named = (...names) => names.map((id) => ({ id, description: `all about ${id}` }));

let asked = null;
const invoke = async (command, args) => {
  if (command === "initial_project") return null;
  if (command === "validate_project") return projects[args.path];
  if (command === "resolve_output") return "/films/out.mp4";
  if (command === "voice_choice") return { voice: "", said: "Chosen by the script" };
  if (command === "output_formats") return { aspects: [], sizes: [] };
  if (command === "ffmpeg_status") return { ready: true };
  if (command === "cameras") return named("classic", "recap", "story");
  if (command === "artworks") return named("auto", "landscape", "manhwa", "manga");
  // Nothing is drawn on a page that is not there.
  if (command === "subtitle_preview") throw new Error("no canvas here");
  if (command === "render_project") {
    asked = args.request;
    return { scenes: 1, duration: 1, reused_segments: 0, reused_audio: 0, path: "/films/out.mp4" };
  }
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

const script = process.argv[2];
vm.runInNewContext(
  `${readFileSync(script, "utf8")}\n;globalThis.__page = { load, render };`,
  context,
  { filename: script },
);
const { load, render } = context.__page;
const settle = () => new Promise((done) => setTimeout(done, 20));
const failures = [];
const expect = (ok, said) => ok || failures.push(said);
const open = async (root) => { await load(root); await settle(); };
const rendered = async () => { asked = null; await render(); await settle(); return asked?.artwork; };
const choose = (id, what) => { element(id).value = what; element(id).heard.change(); };
const look = () => String(element("rail-look").textContent);
await settle();

await open("/films/plain");
expect(element("out-artwork").options.length === 4,
  `the menu has ${element("out-artwork").options.length} answers`);
expect(element("out-artwork").value === "auto", `opened on "${element("out-artwork").value}"`);
expect(element("out-artwork-note").textContent === "all about auto",
  `what it does is "${element("out-artwork-note").textContent}"`);
expect(await rendered() === null, `an answer nobody gave was sent: ${asked?.artwork}`);

choose("out-artwork", "manhwa");
expect(look().includes("manhwa"), `chosen, and the rail says "${look()}"`);
expect(await rendered() === "manhwa", `manhwa was chosen and ${asked?.artwork} was rendered`);

await open("/films/manga");
expect(element("out-artwork").value === "manga",
  `a project of manga opened on "${element("out-artwork").value}"`);
expect(await rendered() === null, `the last project's answer was sent: ${asked?.artwork}`);
expect(look().includes("manga"), `a project of manga, and the rail says "${look()}"`);

await open("/films/plain");
expect(element("out-artwork").value === "manhwa",
  `opened again on "${element("out-artwork").value}"`);
expect(await rendered() === "manhwa", `opened again, ${asked?.artwork} was rendered`);

choose("out-camera", "classic");
expect(element("out-artwork-row").hidden === true, "the Classic camera is asked what the pictures are");
expect(!look().includes("manhwa"), `the Classic camera, and the rail says "${look()}"`);
choose("out-camera", "recap");
expect(element("out-artwork-row").hidden === false, "the Recap camera is not asked");

element("out-default").heard.click();
await settle();
expect(element("out-artwork").value === "auto" && await rendered() === null,
  `reset, and still on "${element("out-artwork").value}"`);

const shown = (id) => element(id).hidden === false;
await open("/films/story");
expect(element("out-camera").value === "story",
  `a project of the Story camera opened on "${element("out-camera").value}"`);
expect(look().includes("Story camera"), `the Story camera, and the rail says "${look()}"`);
expect(shown("out-artwork-row") && shown("out-transitions-row"), "a Story film has pages and effects");
expect(!shown("out-living-row"), "a Story film is offered depth it does not have");
expect(element("out-transitions-said").textContent.startsWith("Effects"),
  `its effects are called "${element("out-transitions-said").textContent}"`);
expect(shown("out-pair"), "the subtitles that go with it are not offered");
element("out-pair").heard.click();
expect(!shown("out-pair"), "they are chosen, and offered still");
expect(look().startsWith("dialogue"), `they are chosen, and the rail says "${look()}"`);
await rendered();
expect(asked?.subtitleTheme === "dialogue" && asked?.subtitles === true,
  `they are chosen, and ${asked?.subtitleTheme} was rendered`);
expect((asked?.camera ?? null) === null, `the project's own camera was sent as "${asked?.camera}"`);
choose("out-camera", "recap");
expect(shown("out-living-row") && !shown("out-pair"), "the Recap camera has the Story camera's rows");
expect(element("out-transitions-said").textContent.startsWith("Transitions"), "and its words");
await open("/films/classic");
expect(element("out-camera").value === "recap", "a project that never chose opens on Recap (D-226)");

if (failures.length > 0) {
  for (const failure of failures) console.error(`  ${failure}`);
  process.exit(1);
}
console.log("  what a project's pictures are is asked, kept and sent: OK");
