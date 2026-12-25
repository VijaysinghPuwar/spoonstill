// Render one project, watch it fail, and open another (D-253).
//
// The window's script runs as it is, against a page that remembers what is
// written into each element. Asserted:
//
// 1. A project opens with its own subtitle position, and is rendered with it.
//    The box used to keep what the last project had left in it.
// 2. A warning the project already shows is counted. One that turns up while
//    the film is being made is said, because no other screen has it.
// 3. A failure belongs to its project: opening another clears it away.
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

const elements = new Map();
const element = (id) => {
  if (!elements.has(id)) {
    const own = { textContent: "", value: "", hidden: false };
    elements.set(id, new Proxy(function () {}, {
      get: (_, key) => (key in own ? own[key] : anything()[key]),
      set: (_, key, value) => ((own[key] = value), true),
    }));
  }
  return elements.get(id);
};

const note = "2 of 4 pictures are smaller than the frame";
const view = (root, subtitle_placement) => ({
  root,
  name: root,
  subtitle_placement,
  subtitle_file: false,
  empty: false,
  scenes: [{ id: "001", source: "file" }],
  waiting: [],
  problems: [{ severity: "warning", message: note }],
});
const projects = {
  "/films/one": view("/films/one", "top"),
  "/films/two": view("/films/two", "bottom"),
};

let rendering = null;
const invoke = async (command, args) => {
  if (command === "initial_project") return null;
  if (command === "validate_project") return projects[args.path];
  if (command === "resolve_output") return "/films/out.mp4";
  if (command === "voice_choice") return { voice: "", said: "Chosen by the script" };
  if (command === "output_formats") return { aspects: [], sizes: [] };
  if (command === "ffmpeg_status") return { ready: true };
  if (command === "render_project") {
    return new Promise((_, fail) => {
      rendering = { request: args.request, say: args.onProgress.onmessage, fail };
    });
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
    matchMedia: () => ({ matches: false, addEventListener() {} }),
  },
  document: new Proxy({}, {
    get: (_, key) => (key === "getElementById" ? element : anything()[key]),
  }),
  localStorage: { getItem: () => null, setItem() {} },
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
const shown = (id) => String(element(id).textContent);
await settle();
const before = "Nothing has been rendered in this window yet.";

await load("/films/one");
expect(element("subs-position").value === "top",
  `the project's captions are at the top and the box says "${element("subs-position").value}"`);

const finished = render();
await settle();
if (rendering === null) {
  console.error("  the Render button started nothing");
  process.exit(1);
}
expect(rendering.request.subtitlePosition === "top",
  `it was rendered with the captions at the ${rendering.request.subtitlePosition}`);

rendering.say({ kind: "warned", detail: note });
expect(shown("live-note").startsWith("1 note about this project"),
  `a note the project shows was drawn as "${shown("live-note")}"`);
const again = "the saved video of scene 001 is damaged, so it is being drawn again";
rendering.say({ kind: "warned", detail: again });
expect(shown("live-note") === again, `a damaged scene was drawn as "${shown("live-note")}"`);

rendering.fail({ said: "1 scene failed to render", detail: "ffmpeg -i 001.png" });
await finished;
expect(shown("progress-line") === "1 scene failed to render" && !element("stopped").hidden,
  `the failure was drawn as "${shown("progress-line")}"`);

await load("/films/one");
expect(!element("stopped").hidden, "reading the same project again hid why its render failed");

await load("/films/two");
expect(element("stopped").hidden === true && shown("progress-line") === before,
  `the next project opened on the last one's failure: "${shown("progress-line")}"`);
expect(element("subs-position").value === "bottom",
  `the next project opened with the last one's position, ${element("subs-position").value}`);

if (failures.length > 0) {
  for (const failure of failures) console.error(`  ${failure}`);
  process.exit(1);
}
console.log("  a render belongs to its project: OK");
