// dredgr keeps no events: each time GET /events is up (at first, after a cut) its `ready` says how
// long ago each list changed, and `missed` that the stream fell behind.

import {BASE, events} from "./api.js";
import {headers} from "./auth.js";

const FIRST = 2000, MOST = 30_000;

const watchers = new Set();
const heard = new Map(); // list -> when a `changed` last named it
let main = null;

/** Read one stream of `path` for good: `take(name, data)` for each event, `cut()` when it ended
 * (then it is opened again after a pause). */
function stream(path, signal, {take, cut}) {
  let wait = FIRST;
  const once = async () => {
    let res = null;
    try {
      res = await fetch(new URL(path, BASE), {headers: {Accept: "text/event-stream", ...headers()}, signal,
        cache: "no-store"});
    } catch (e) {
      if (!signal?.aborted) events.dispatchEvent(new Event("unreachable"));
    }
    if (res?.ok && res.body) {
      const reader = res.body.pipeThrough(new TextDecoderStream()).getReader();
      let buf = "";
      try {
        for (;;) {
          const {value, done} = await reader.read();
          if (done) break;
          buf += value;
          for (let at = buf.indexOf("\n\n"); at >= 0; at = buf.indexOf("\n\n")) {
            const block = buf.slice(0, at);
            buf = buf.slice(at + 2);
            let name = "message";
            const data = [];
            for (const line of block.split("\n")) {
              if (line.startsWith("event:")) name = line.slice(6).trim();
              else if (line.startsWith("data:")) data.push(line.slice(5).replace(/^ /, ""));
            }
            if (!data.length) continue; // a comment: the stream's heartbeat
            if (name === "ready") wait = FIRST;
            take(name, JSON.parse(data.join("\n")));
          }
        }
      } catch (e) {}
    }
    if (signal?.aborted) return;
    cut();
    setTimeout(once, wait);
    wait = Math.min(wait * 2, MOST);
  };
  once();
}

function owe(w) {
  w.owed = true;
  if (w.busy || document.visibilityState !== "visible") return;
  clearTimeout(w.timer);
  w.timer = setTimeout(call, Math.max(0, w.last + w.least - Date.now()), w);
}

async function call(w) {
  if (!w.owed || w.signal.aborted || document.visibilityState !== "visible") return;
  w.owed = false;
  w.busy = true;
  w.last = w.from = Date.now();
  try {
    await w.run();
  } catch (e) {}
  w.busy = false;
  if (w.owed && !w.signal.aborted) owe(w);
}

document.addEventListener("visibilitychange", () => {
  if (document.visibilityState === "visible") for (const w of watchers) if (w.owed) owe(w);
});

function connect() {
  if (main) return;
  main = {up: false};
  stream("events", null, {
    take(name, data) {
      if (name === "ready") {
        // A change before this stream watched was told to no one here: whoever read that list
        // before it changed reads it again (the ages are dredgr's, so no two clocks are compared).
        const now = Date.now();
        main.up = true;
        for (const {list, ms} of data.ages) heard.set(list, now - ms);
        for (const w of watchers) if (data.missed || w.lists.some(l => (heard.get(l) ?? now) >= w.from)) owe(w);
      } else if (name === "changed") {
        const now = Date.now();
        for (const l of data.lists) heard.set(l, now);
        for (const w of watchers) if (data.lists.some(l => w.lists.includes(l))) owe(w);
      }
    },
    cut: () => { main.up = false; },
  });
}

/**
 * Call `run()` when one of `lists` (GET /events' list names: "indexers", "apps", "health", ...)
 * changed; at most once per `least` ms (a later change waits for the rest of it). `from`: when the
 * data shown was asked for (default now): a change heard since is owed at once. Ends with `signal`.
 */
export function watch(signal, lists, run, {least = 0, from = Date.now()} = {}) {
  if (signal.aborted) return;
  connect();
  const w = {signal, lists, run, least, from, last: 0, owed: false, busy: false, timer: 0};
  watchers.add(w);
  signal.addEventListener("abort", () => {
    watchers.delete(w);
    clearTimeout(w.timer);
  });
  if (main.up && lists.some(l => (heard.get(l) || 0) >= from)) owe(w);
}

/**
 * Follow the log (`GET /events?log=level`): `line(entry)` for each entry written (a LogEntry), and
 * `ready()` each time the stream is up (at first, and after a cut or falling behind): what was
 * written before may not have come, so the newest are read again.
 */
export function follow(signal, level, line, ready) {
  stream(`events?log=${encodeURIComponent(level)}`, signal, {
    take(name, data) {
      if (name === "log") line(data);
      else if (name === "ready") ready();
    },
    cut() {},
  });
}
