// Run with: node --test "tests/js/*.test.mjs"
// The scripts run unchanged in a sandbox with a fake `chrome` and `fetch`.
import assert from "node:assert/strict";
import fs from "node:fs";
import { test } from "node:test";
import vm from "node:vm";

const root = new URL("../../", import.meta.url);
const read = (path) => fs.readFileSync(new URL(path, root), "utf8");

const event = () => {
  const listeners = [];
  return { addListener: (fn) => listeners.push(fn), listeners };
};

/** Load background.js. `server(method, path, init)` answers for mDm; null means it is not running. */
function background({ server = () => null, settings = {}, cookies = [], local = {}, tabDialog = false } = {}) {
  const calls = { requests: [], cancelled: [], downloads: [], windows: [], notifications: [], cookieQueries: [] };
  const area = (data) => ({
    data,
    get: async (keys) =>
      typeof keys === "string" ? (keys in data ? { [keys]: data[keys] } : {}) : { ...keys, ...data },
    set: async (values) => void Object.assign(data, values),
    setAccessLevel: async () => {},
  });
  const chrome = {
    storage: { sync: area({ ...settings }), local: area({ ...local }), session: area({}), onChanged: event() },
    runtime: {
      id: "mdm-extension",
      getURL: (path) => `chrome-extension://mdm-extension/${path}`,
      onInstalled: event(),
      onMessage: event(),
    },
    downloads: {
      onDeterminingFilename: event(),
      cancel: async (id) => void calls.cancelled.push(id),
      erase: async () => {},
      download: async (options) => void calls.downloads.push(options.url),
    },
    contextMenus: { onClicked: event(), removeAll: () => {}, create: () => {} },
    webRequest: { onHeadersReceived: event() },
    tabs: {
      onUpdated: event(),
      onRemoved: event(),
      query: async () => [{ id: 1 }],
      sendMessage: async () => {
        if (!tabDialog) throw new Error("no receiver");
        return { ok: true };
      },
      create: async () => ({}),
    },
    windows: { get: async () => null, getLastFocused: async () => null, create: async (w) => (calls.windows.push(w.url), {}) },
    action: { setBadgeText: async () => {}, setBadgeBackgroundColor: async () => {} },
    notifications: { create: (_id, options) => calls.notifications.push(options) },
    cookies: { getAll: async (query) => (calls.cookieQueries.push(query), cookies) },
  };
  const fetch = async (url, init = {}) => {
    const path = String(url).replace("http://127.0.0.1:5757", "");
    calls.requests.push({ path, ...init });
    const answer = server(init.method || "GET", path, init);
    if (!answer) throw new TypeError("Failed to fetch");
    const [status, body, headers = { "content-type": "application/octet-stream" }] = answer;
    return new Response(typeof body === "string" ? body : JSON.stringify(body), { status, headers });
  };
  const sandbox = { importScripts: (file) => vm.runInContext(read(`extension/${file}`), sandbox), chrome, fetch, console: { ...console, warn() {} }, URL, URLSearchParams, AbortSignal, AbortController, setTimeout, clearTimeout };
  vm.createContext(sandbox);
  vm.runInContext(read("extension/background.js"), sandbox);

  const send = (message, sender = {}) =>
    new Promise((resolve) => {
      const full = { id: "mdm-extension", url: "https://page.example/", ...sender };
      const handled = chrome.runtime.onMessage.listeners[0](message, full, resolve);
      if (!handled) resolve(undefined);
    });
  /** Resolves when the browser is told to go on. */
  const browserDownload = (item) =>
    new Promise((resolve) => {
      const waits = chrome.downloads.onDeterminingFilename.listeners[0]({ id: 7, ...item }, resolve);
      if (!waits) resolve();
    });
  return { calls, chrome, send, browserDownload, sandbox };
}

const TOKEN = "t".repeat(64);
/** A running mDm that accepts only TOKEN. */
const mdm = (extra = () => null) => (method, path, init) => {
  if (path.startsWith("https:")) return extra(method, path, init) || [200, "PK"];
  if (path === "/api/health") return [200, { app: "mdm", version: "1", queued: 0, running: 0 }];
  if (path === "/api/pair") return [200, { token: TOKEN }];
  if (init.headers?.Authorization !== `Bearer ${TOKEN}`) return [401, "token"];
  return extra(method, path, init) || [200, { id: "job" }];
};
const zip = { url: "https://a.example/file.zip", filename: "file.zip" };

test("a browser download goes on when mDm is not running", async () => {
  const { calls, browserDownload } = background();
  await browserDownload(zip);
  assert.deepEqual(calls.cancelled, []);
  assert.deepEqual(calls.windows, []);
});

test("another program on the port is not mistaken for mDm", async () => {
  const { calls, browserDownload } = background({ server: () => [200, { status: "ok" }] });
  await browserDownload(zip);
  assert.deepEqual(calls.cancelled, []);
});

test("a browser download goes on when mDm refuses the job", async () => {
  const server = mdm((method, path) => path === "/api/jobs" && [400, "bad folder"]);
  const { calls, browserDownload } = background({ server, settings: { showDownloadDialog: false } });
  await browserDownload(zip);
  assert.deepEqual(calls.cancelled, []);
  assert.equal(calls.notifications[0].message, "bad folder");
});

test("the browser's copy is cancelled once mDm has the job", async () => {
  const { calls, browserDownload } = background({ server: mdm(), settings: { showDownloadDialog: false } });
  await browserDownload(zip);
  assert.deepEqual(calls.cancelled, [7]);
  const job = calls.requests.find((r) => r.path === "/api/jobs");
  assert.equal(JSON.parse(job.body).url, zip.url);
});

test("the dialog opens for a captured download", async () => {
  const { calls, browserDownload } = background({ server: mdm() });
  await browserDownload(zip);
  assert.equal(calls.windows.length, 1);
  assert.equal(new URL(calls.windows[0]).searchParams.get("url"), zip.url);
  assert.deepEqual(calls.cancelled, [7]);
});

test("a switched-off capture is respected right after the worker starts", async () => {
  const { calls, browserDownload } = background({ server: mdm(), settings: { interceptDownloads: false } });
  await browserDownload(zip);
  assert.deepEqual(calls.cancelled, []);
});

test("a stopped link click falls back to the browser", async () => {
  const { calls, send } = background();
  // The page follows the link itself …
  const res = await send({ action: "INTERCEPT_LINK_CLICK", payload: { url: zip.url, filename: "" } });
  assert.equal(res.open, true);
  // … unless that would show the file instead of saving it.
  await send({ action: "INTERCEPT_LINK_CLICK", payload: { url: zip.url, filename: "", download: true } });
  assert.deepEqual(calls.downloads, [zip.url]);
  assert.deepEqual(calls.notifications, [], "not a word on every click while mDm is off");
});

test("the token is fetched, stored and renewed", async () => {
  const first = background({ server: mdm() });
  assert.equal((await first.send({ action: "SEND_TO_MDM", payload: { url: zip.url } })).ok, true);
  assert.equal(first.chrome.storage.local.data.apiToken, TOKEN);

  const stale = background({ server: mdm(), local: { apiToken: "old" } });
  assert.equal((await stale.send({ action: "SEND_TO_MDM", payload: { url: zip.url } })).ok, true);
  assert.equal(stale.chrome.storage.local.data.apiToken, TOKEN);
});

test("a server that hands out no token asks for one", async () => {
  const server = (method, path) => path === "/api/health" ? [200, { app: "mdm" }] : path === "/api/pair" ? [403, "no"] : [401, "no"];
  const res = await background({ server }).send({ action: "SEND_TO_MDM", payload: { url: zip.url } });
  assert.equal(res.ok, false);
  assert.match(res.error, /access token/);
});

test("web pages reach neither settings, jobs nor the whole configuration", async () => {
  const server = mdm((method, path) => path === "/api/config" && [200, { output_dir: "D:/dl", proxy: "http://user:pw@p" }]);
  const { send } = background({ server });
  for (const action of ["SAVE_SETTINGS", "GET_SETTINGS", "GET_ACTIVE_JOBS", "GET_TAB_MEDIA", "OPEN_APP", "toString"]) {
    assert.equal(await send({ action, settings: {} }), undefined, action);
  }
  assert.deepEqual({ ...(await send({ action: "GET_CONFIG" })).config }, { output_dir: "D:/dl" });
  assert.equal(await send({ action: "CHECK_STATUS" }, { id: "other-extension" }), undefined);
  const popup = { url: "chrome-extension://mdm-extension/popup.html" };
  assert.equal((await send({ action: "GET_SETTINGS" }, popup)).ok, true);
});

test("only the cookies for the link are sent, and only for media jobs", async () => {
  const cookies = [
    { domain: ".a.example", hostOnly: false, path: "/", secure: true, expirationDate: 5.4, name: "n", value: "v" },
    { domain: "a.example", hostOnly: true, path: "/", secure: false, name: "bad", value: "x\ty" },
  ];
  const { calls, send } = background({ server: mdm(), cookies });
  await send({ action: "SEND_TO_MDM", payload: { url: "https://a.example/watch", kind: "video" } });
  await send({ action: "SEND_TO_MDM", payload: { url: zip.url, kind: "direct" } });
  assert.deepEqual(calls.cookieQueries.map((q) => ({ ...q })), [{ url: "https://a.example/watch" }]);
  const [video, direct] = calls.requests.filter((r) => r.path === "/api/jobs").map((r) => JSON.parse(r.body));
  assert.equal(video.cookies, "# Netscape HTTP Cookie File\n.a.example\tTRUE\t/\tTRUE\t5\tn\tv");
  assert.equal(direct.cookies, undefined);
});

test("download later adds a paused job in one request", async () => {
  const { calls, send } = background({ server: mdm() });
  await send({ action: "SEND_TO_MDM", payload: { url: zip.url, kind: "direct", downloadLater: true } });
  const jobs = calls.requests.filter((r) => r.path.startsWith("/api/jobs"));
  assert.equal(jobs.length, 1);
  assert.equal(JSON.parse(jobs[0].body).paused, true);
});

test("what is there already is only added again when it is meant", async () => {
  const known = { id: "a-1", state: "done", url: zip.url, output_path: "C:/secret/file.zip" };
  const server = mdm((method, path, init) => path === "/api/jobs" && JSON.parse(init.body).check_duplicate && [409, { error: "x", duplicate: known }]);
  const { calls, send } = background({ server });
  const res = await send({ action: "SEND_TO_MDM", payload: { url: zip.url, kind: "direct", check: true } });
  assert.equal(res.ok, false);
  // Nothing more about the user's files reaches the page.
  assert.deepEqual({ ...res.duplicate }, { id: "a-1", finished: true });
  assert.equal((await send({ action: "SEND_TO_MDM", payload: { url: zip.url, kind: "direct" } })).ok, true);

  assert.equal((await send({ action: "SHOW_FILE", id: "a-1" })).ok, true);
  assert.equal(calls.requests.at(-1).path, "/api/jobs/a-1/open-folder");
  const n = calls.requests.length;
  assert.equal((await send({ action: "SHOW_FILE", id: "../config" })).ok, false);
  assert.equal(calls.requests.length, n);
});

test("the colour is the one of the app", async () => {
  let color = "#3b82f6";
  let running = true;
  const app = mdm((_method, path) => path === "/api/config" && [200, { output_dir: "D:/dl", accent_color: color }]);
  const server = (method, path, init) => {
    if (path.startsWith("chrome-extension:")) return [200, "/* css */"];
    return running ? app(method, path, init) : null;
  };
  const { chrome, send } = background({ server });
  const css = async (file) => (await send({ action: "GET_STYLE", file })).css;
  assert.match(await css("dialog.css"), /^\/\* css \*\/[^]*--accent: #3b82f6;/);
  assert.match(await css("content.css"), /--accent: #3b82f6;/);
  color = "#10b981";
  assert.match(await css("dialog.css"), /--accent: #10b981;/, "changed in the app meanwhile");
  running = false;
  assert.match(await css("dialog.css"), /--accent: #10b981;/, "still known");
  assert.equal(chrome.storage.local.data.accent, "#10b981");
  // Restarted without the app; only its own windows may ask directly.
  const later = background({ server, local: { accent: "#10b981" } });
  const own = { url: "chrome-extension://mdm-extension/popup.html" };
  assert.equal((await later.send({ action: "GET_ACCENT" }, own)).accent, "#10b981");
  assert.equal(await later.send({ action: "GET_ACCENT" }), undefined);
  // Nothing else than a colour gets into the style sheet.
  running = true;
  color = "red;} * { display: none";
  assert.match(await css("dialog.css"), /--accent: #10b981;/);
});

test("text in the accent colour can be read", () => {
  const { sandbox } = background();
  const { accentCss } = sandbox.Mdm;
  const light = (hex) => {
    const [r, g, b] = [1, 3, 5].map((i) => parseInt(hex.slice(i, i + 2), 16) / 255).map((v) => (v <= 0.04045 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4));
    return 0.2126 * r + 0.7152 * g + 0.0722 * b + 0.05;
  };
  const contrast = (a, b) => Math.max(light(a), light(b)) / Math.min(light(a), light(b));
  for (const color of ["#e8934a", "#3b82f6", "#000000", "#ffffff", "#ffff00", "#0000ff", "#7f7f7f", "#abc"]) {
    const [dark, bright] = [...accentCss(color).matchAll(/--accent-text: (#\w{6})/g)].map((m) => m[1]);
    const accent = /--accent: (#\w{6})/.exec(accentCss(color))[1];
    const on = /--on-accent: (#\w{6})/.exec(accentCss(color))[1];
    assert.ok(contrast(dark, "#1b202a") >= 4.5 && contrast(bright, "#f4f6f9") >= 4.5 && contrast(on, accent) >= 4.2, color);
  }
  assert.equal(accentCss("blue"), "");
  assert.equal(accentCss(undefined), "");
});

test("unsafe addresses are refused", async () => {
  const { calls, send } = background({ server: mdm() });
  for (const url of ["javascript:alert(1)", "file:///etc/passwd", "blob:https://a/1", ""]) {
    assert.equal((await send({ action: "SEND_TO_MDM", payload: { url } })).ok, false, url);
  }
  assert.deepEqual(calls.requests, []);
});

test("links are found in selected text", () => {
  const { sandbox } = background();
  const url = (text) => sandbox.urlFromText(text);
  assert.equal(url("see (https://a.example/x.zip)."), "https://a.example/x.zip");
  assert.equal(url("a.example/x.zip"), "https://a.example/x.zip");
  assert.equal(url("just some words"), "");
  assert.equal(url("word"), "");
});

test("a badly encoded file name does not break anything", () => {
  const { sandbox } = background();
  assert.equal(sandbox.Mdm.safeDecode("100%.zip"), "100%.zip");
  assert.equal(sandbox.Mdm.safeDecode("a%20b"), "a b");
});

test("media found on a page is bounded and survives a worker restart", async () => {
  const { chrome, send, sandbox } = background();
  const seen = chrome.webRequest.onHeadersReceived.listeners[0];
  for (let i = 0; i < 150; i += 1) {
    seen({ tabId: 3, method: "GET", url: `https://a.example/${i}.mp4`, responseHeaders: [] });
  }
  const popup = { url: "chrome-extension://mdm-extension/popup.html" };
  assert.equal((await send({ action: "GET_TAB_MEDIA", tabId: 3 }, popup)).items.length, 100);
  await new Promise((resolve) => sandbox.setTimeout(resolve, 400));
  assert.equal(chrome.storage.session.data.tabMedia[0][1].length, 100);
});

const jobsOf = (calls) => calls.requests.filter((r) => r.path === "/api/jobs").map((r) => JSON.parse(r.body));

test("what only the browser may fetch stays in the browser", async () => {
  for (const answer of [[403, "no"], [200, "<form>login</form>", { "content-type": "text/html" }]]) {
    const server = mdm((_method, path) => path === zip.url && answer);
    const { calls, send, browserDownload } = background({ server, settings: { showDownloadDialog: false } });
    await browserDownload({ ...zip, mime: "application/zip" });
    assert.deepEqual(calls.cancelled, []);
    assert.equal((await send({ action: "INTERCEPT_LINK_CLICK", payload: { url: zip.url } })).open, true);
    assert.deepEqual(jobsOf(calls), []);
    const asked = calls.requests.find((r) => r.path === zip.url);
    assert.equal(asked.credentials, "omit", "asked for like mDm would");
  }
});

test("links get the kind they need", async () => {
  const types = {
    "https://a.example/watch": { "content-type": "text/html; charset=utf-8" },
    "https://a.example/get?id=5": { "content-type": "application/zip", "content-disposition": "attachment" },
  };
  const server = mdm((_method, path) => types[path] && [200, "x", types[path]]);
  const { calls, send } = background({ server });
  const urls = ["https://www.youtube.com/watch?v=1", "https://a.example/watch", "https://a.example/get?id=5", "https://a.example/a.pdf", "https://a.example/a.torrent", "magnet:?xt=urn:btih:1"];
  for (const url of urls) await send({ action: "SEND_TO_MDM", payload: { url } });
  assert.deepEqual(jobsOf(calls).map((j) => j.kind), ["video", "video", "direct", "direct", undefined, undefined]);
});

test("a file is never named after a page or a script", async () => {
  const { calls, send } = background({ server: mdm() });
  for (const [title, named] of [["get", false], ["What is this?", false], ["real.zip", false], ["my name", true]]) {
    await send({ action: "SEND_TO_MDM", payload: { url: "https://a.example/get", kind: "direct", title, named } });
  }
  assert.deepEqual(jobsOf(calls).map((j) => j.title), [undefined, undefined, "real.zip", "my name"]);
});

test("names from the server", () => {
  const { sandbox } = background();
  const name = sandbox.nameFromDisposition;
  assert.equal(name('attachment; filename="a; b.zip"'), "a; b.zip");
  assert.equal(name("attachment; filename=x.zip; size=3"), "x.zip");
  assert.equal(name("attachment; filename=x.zip; filename*=UTF-8''%C3%A4.zip"), "ä.zip");
  assert.equal(name("inline"), "");
});

test("another address of mDm is used and gets its own key", async () => {
  const { calls, chrome, send } = background({ local: { apiToken: TOKEN } });
  const popup = { url: "chrome-extension://mdm-extension/popup.html" };
  const save = (address) => send({ action: "SAVE_SETTINGS", address }, popup);
  assert.equal((await save("ftp://x")).ok, false);
  assert.equal((await save("a b")).ok, false);
  assert.equal((await save("http://user:pw@host")).ok, false);
  assert.equal((await save("127.0.0.1:5757")).ok, true);
  assert.equal(chrome.storage.local.data.apiToken, TOKEN, "nothing has changed");
  assert.equal((await save("127.0.0.1:6000/")).ok, true);
  assert.equal(chrome.storage.local.data.apiToken, "");
  await send({ action: "CHECK_STATUS" });
  assert.equal(calls.requests.at(-1).path, "http://127.0.0.1:6000/api/health");
});

test("only whole media is listed, with its whole size, until the page changes", async () => {
  const { chrome, send } = background();
  const seen = (url, headers = {}) =>
    chrome.webRequest.onHeadersReceived.listeners[0]({
      tabId: 3, method: "GET", url, statusCode: 206,
      responseHeaders: Object.entries(headers).map(([name, value]) => ({ name, value })),
    });
  seen("https://a.example/live.m3u8", { "Content-Type": "application/x-mpegURL" });
  seen("https://a.example/seg-1.ts", { "Content-Type": "video/mp2t" });
  seen("https://a.example/seg-1.m4s", { "Content-Type": "video/iso.segment" });
  seen("https://r1.googlevideo.com/videoplayback?x=1", { "Content-Type": "video/mp4" });
  seen("https://a.example/wiki/song.ogg", { "Content-Type": "text/html" });
  seen("https://a.example/clip.mp4", { "Content-Type": "video/mp4", "Content-Length": "50000", "Content-Range": "bytes 0-49999/9000000" });
  const popup = { url: "chrome-extension://mdm-extension/popup.html" };
  const list = async () => Array.from((await send({ action: "GET_TAB_MEDIA", tabId: 3 }, popup)).items, (i) => `${i.label} ${i.size}`);
  assert.deepEqual(await list(), ["HLS 0", "MP4 9000000"]);
  chrome.tabs.onUpdated.listeners[0](3, { status: "loading", url: "https://b.example/" }, {});
  assert.deepEqual(await list(), []);
});

test("all files the extension names exist, and all it has are used", () => {
  const manifest = JSON.parse(read("extension/manifest.json"));
  const html = ["popup.html", "dialog.html"].map((f) => read(`extension/${f}`)).join();
  const used = new Set([
    "manifest.json", "popup.html", "dialog.html", "background.js", "content.css",
    ...manifest.content_scripts.flatMap((c) => c.js),
    ...[...html.matchAll(/(?:src|href)="([^"]+)"/g)].map((m) => m[1]),
  ]);
  const files = fs.readdirSync(new URL("extension/", root)).filter((f) => f !== "icons");
  assert.deepEqual([...used].sort(), files.sort());
});

test("versions agree", () => {
  const version = read("Cargo.toml").match(/^version = "(.+)"/m)[1];
  assert.equal(JSON.parse(read("extension/manifest.json")).version_name, version);
});
