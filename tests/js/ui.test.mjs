import assert from "node:assert/strict";
import fs from "node:fs";
import { test } from "node:test";
import vm from "node:vm";

const ui = new URL("../../crates/mdm-server/ui/", import.meta.url);
const read = (path) => fs.readFileSync(new URL(path, ui), "utf8");

/** Load api.js in a page; `meta` is the token the server put there. */
function page({ meta, stored, typed, status = 200 } = {}) {
  const store = new Map(stored ? [["mdm-token", stored]] : []);
  const requests = [];
  const sandbox = {
    document: { querySelector: () => (meta ? { content: meta } : null) },
    window: { prompt: () => typed },
    localStorage: {
      getItem: (key) => store.get(key) ?? null,
      setItem: (key, value) => store.set(key, value),
      removeItem: (key) => store.delete(key),
    },
    location: { protocol: "http:", host: "127.0.0.1:5757" },
    fetch: async (path, options) => (requests.push({ path, ...options }), { status }),
    WebSocket: class {
      constructor(url, protocols) {
        Object.assign(this, { url, protocols });
      }
    },
  };
  vm.createContext(sandbox);
  vm.runInContext(read("api.js"), sandbox);
  return { sandbox, store, requests };
}

test("the page's own token is used and never stored", async () => {
  const { sandbox, store, requests } = page({ meta: "abc" });
  await sandbox.api("/api/jobs", { method: "POST", headers: { "content-type": "application/json" } });
  assert.deepEqual({ ...requests[0].headers }, { "content-type": "application/json", authorization: "Bearer abc" });
  assert.equal(store.size, 0);
  const socket = sandbox.apiEvents();
  assert.equal(socket.url, "ws://127.0.0.1:5757/api/events");
  assert.deepEqual([...socket.protocols], ["mdm", "abc"]);
});

test("a wrong typed token is forgotten", async () => {
  const { sandbox, store } = page({ typed: " wrong ", status: 401 });
  assert.equal(store.get("mdm-token"), "wrong");
  await sandbox.api("/api/jobs");
  assert.equal(store.size, 0);
});

test("every API call carries the token", () => {
  assert.doesNotMatch(read("app.js"), /\bfetch\(\s*[`"']\/api/);
  assert.doesNotMatch(read("app.js"), /new WebSocket/);
});

test("pages have no inline scripts, which the CSP would block", () => {
  const html = read("index.html");
  assert.doesNotMatch(html, /<script(?![^>]*\bsrc=)/);
  assert.doesNotMatch(html, /\son[a-z]+="/);
  assert.match(html, /<!--mdm-token-->/);
});

test("download hosts are not reported to an icon service", () => {
  assert.doesNotMatch(read("app.js"), /icons\.duckduckgo|s2\/favicons/);
});
