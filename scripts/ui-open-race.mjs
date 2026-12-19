// Open two folders over each other, and click back into the window while one
// is being read (D-233).
//
// The window's script runs as it is, against a stand-in page whose
// `validate_project` answers only when this script says so, in whatever order
// it says. Three things are asserted:
//
// 1. An older read that finishes last does not put its folder back on screen.
//    It did: choosing a folder in the Open dialog refocused the window, the
//    refocus re-read the folder being left, and whichever read finished last
//    was the project shown.
// 2. An older read that fails last — Rust stops a read of a folder nobody is
//    waiting for, and it answers "cancelled" — does not close the project now
//    open.
// 3. Coming back to the window while a folder is being read asks for nothing,
//    and coming back later asks for an ordinary read, not one that forgets
//    every probe answer and reads all 720 pictures again.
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

const reads = [];
const focus = [];
const invoke = async (command, args) => {
  // No folder named on the command line: the page starts on Home.
  if (command === "initial_project") return null;
  if (command !== "validate_project") return [];
  return new Promise((answer, fail) => reads.push({ args, answer, fail }));
};
const view = (root) => ({ root, name: root, empty: true, scenes: [], waiting: [], problems: [] });

const context = {
  window: {
    __TAURI__: {
      core: { invoke, Channel: class {}, convertFileSrc: (path) => path },
      event: { listen: async () => () => {} },
    },
    devicePixelRatio: 2,
    addEventListener: (name, handler) => name === "focus" && focus.push(handler),
    matchMedia: () => ({ matches: false, addEventListener() {} }),
  },
  document: anything(),
  localStorage: { getItem: () => null, setItem() {} },
  navigator: { userAgent: "Windows", platform: "Win32" },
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
const source = readFileSync(script, "utf8");
vm.runInNewContext(
  `${source}\n;globalThis.__race = { load, project: () => project };`,
  context,
  { filename: script },
);
const { load, project } = context.__race;
const settle = () => new Promise((done) => setTimeout(done, 20));
const failures = [];
const expect = (ok, said) => ok || failures.push(said);
await settle();
expect(reads.length === 0, `the page read ${reads.length} folders before any was opened`);

// 1. Two folders, the first one answering last.
const first = load("C:/films/left");
const second = load("C:/films/chosen");
reads[1].answer(view("C:/films/chosen"));
await second;
reads[0].answer(view("C:/films/left"));
await first;
expect(project()?.root === "C:/films/chosen",
  `an older read finishing last put ${project()?.root} on screen instead of the folder chosen`);

// 2. The same, the first one stopped.
const third = load("C:/films/left");
const fourth = load("C:/films/chosen");
reads[3].answer(view("C:/films/chosen"));
await fourth;
reads[2].fail("cancelled — opening another folder");
await third;
expect(project()?.root === "C:/films/chosen",
  `a stopped read of a folder left behind closed the project now open (${project()?.root})`);

// 3. The window comes back to the front during a read, then after it.
expect(focus.length === 1, `expected one focus handler, found ${focus.length}`);
const asked = reads.length;
const fifth = load("C:/films/chosen");
focus[0]();
await settle();
expect(reads.length === asked + 1,
  `coming back to the window during a read asked for ${reads.length - asked - 1} more`);
reads[asked].answer(view("C:/films/chosen"));
await fifth;
focus[0]();
await settle();
const again = reads[asked + 1];
expect(again !== undefined, "coming back to the window after a read asked for nothing");
expect(again && !again.args.fresh,
  "coming back to the window forgot every probe answer (fresh: true)");
again?.answer(view("C:/films/chosen"));
await settle();

if (failures.length > 0) {
  for (const failure of failures) console.error(`  ${failure}`);
  process.exit(1);
}
console.log("  opening folders over each other: OK");
