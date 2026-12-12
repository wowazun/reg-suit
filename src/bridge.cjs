// One process per CLI invocation so plugin instances survive across steps.
// Reserve stdout for responses. Plugin logging goes to the parent's stderr.
const readline = require("node:readline");
const send = process.stdout.write.bind(process.stdout);
process.stdout.write = process.stderr.write.bind(process.stderr);
const holders = new Map();
let context;
let questions;

function logger(name) {
  const log = (...args) => { if (!context.quiet) console.error("[" + name + "]", ...args); };
  const noop = () => {};
  const progress = { start: noop, stop: noop, increment: noop, update: noop };
  return {
    info: log, warn: log, error: log, verbose: context.verbose ? log : noop,
    colors: new Proxy({}, { get: () => String }),
    getSpinner: () => progress, getProgressBar: () => progress,
  };
}

async function dispatch({method, name, role, value}) {
  if (method === "load") {
    context = value;
    const roles = {};
    for (const id of Object.keys(context.plugins)) {
      const factory = require(id);
      const holder = typeof factory.default === "function" ? factory.default() : factory();
      holders.set(id, holder);
      roles[id] = ["keyGenerator", "publisher", "notifier"].filter(k => holder[k]);
    }
    return roles;
  }
  const holder = holders.get(name);
  const options = { coreConfig: context.coreConfig, workingDirs: context.workingDirs,
    noEmit: context.noEmit, logger: logger(name), options: context.plugins[name] };
  if (method === "questions") {
    questions = holder.preparer?.inquire() || [];
    return questions.length;
  }
  if (method === "question") {
    const q = questions[value.index];
    const evaluate = v => typeof v === "function" ? v(value.answers) : v;
    if (q.when !== undefined && !(await evaluate(q.when))) return null;
    return {name:q.name, type:q.type, message:await evaluate(q.message), default:await evaluate(q.default)};
  }
  if (method === "prepare") return holder.preparer?.prepare({...options, options:value}) ?? {};
  const plugin = holder[role];
  if (method === "init") { await plugin.init(options); return; }
  const result = await plugin[method](value);
  if (method === "publish") return result?.reportUrl;
  if (role === "keyGenerator") return result;
}

(async () => {
  for await (const line of readline.createInterface({input:process.stdin})) {
    try {
      const result = await dispatch(JSON.parse(line));
      send(JSON.stringify({result}) + "\n");
    } catch (err) {
      send(JSON.stringify({error: String(err?.message || err)}) + "\n");
    }
  }
  process.exit(0);
})();
