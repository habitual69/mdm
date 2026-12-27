// mDm (Media Download Manager) — Background Service Worker
"use strict";

importScripts("shared.js");

const DEFAULT_BASE = "http://127.0.0.1:5757";

const OFFLINE_ERROR = "mDm is not running. Start the mDm app and try again.";
const TOKEN_ERROR = "mDm refused the connection. Enter the access token in the extension settings.";

const isHttpUrl = (url) => /^https?:\/\//i.test(String(url || ""));
const isDownloadUrl = (url) => /^(https?|ftp):\/\/|^magnet:\?/i.test(String(url || "").trim());
const { safeDecode, extensionOf, groupOf, nameFromUrl } = Mdm;

// --- mDm API ----------------------------------------------------------------
// Every call carries the app's access token. The app hands it out to browser
// extensions through /api/pair; when it listens on the network it does not,
// and the user pastes the token into the settings.

// The token must not be readable from content scripts.
chrome.storage.local.setAccessLevel?.({ accessLevel: "TRUSTED_CONTEXTS" });

/// Where the app listens; another port can be set in the popup.
async function mdmBase() {
  const { apiBase } = await chrome.storage.local.get("apiBase");
  return apiBase || DEFAULT_BASE;
}

/// "localhost:6000" -> "http://localhost:6000"; "" for the usual place; null if it is no address.
function parseBase(text) {
  const raw = String(text || "").trim();
  if (!raw) return "";
  try {
    const url = new URL(/^[a-z]+:\/\//i.test(raw) ? raw : `http://${raw}`);
    if (!["http:", "https:"].includes(url.protocol) || url.username || url.password) return null;
    if (!/^[\w.:[\]-]+$/.test(url.hostname)) return null; // Chrome takes "a b" for a name
    return url.origin === DEFAULT_BASE ? "" : url.origin;
  } catch {
    return null;
  }
}

async function pairToken(base) {
  const res = await fetch(`${base}/api/pair`, { signal: AbortSignal.timeout(5000) });
  if (!res.ok) throw new Error(TOKEN_ERROR);
  const { token } = await res.json();
  await chrome.storage.local.set({ apiToken: token });
  return token;
}

async function mdmFetch(path, { method = "GET", body, timeout = 10000 } = {}) {
  const base = await mdmBase();
  const send = (token) =>
    fetch(base + path, {
      method,
      headers: {
        Authorization: `Bearer ${token}`,
        ...(body === undefined ? {} : { "Content-Type": "application/json" }),
      },
      body: body === undefined ? undefined : JSON.stringify(body),
      signal: AbortSignal.timeout(timeout),
    });
  const { apiToken } = await chrome.storage.local.get("apiToken");
  const res = await send(apiToken || (await pairToken(base)));
  // The token changes when the app's data folder is reset.
  return res.status === 401 ? send(await pairToken(base)) : res;
}

function apiError(err) {
  return err?.message === TOKEN_ERROR ? TOKEN_ERROR : OFFLINE_ERROR;
}

// --- Settings ----------------------------------------------------------------

let settings = { ...Mdm.DEFAULTS };
let captureExtensions = Mdm.parseExtensions(settings.captureExtensions);

function useSettings(values) {
  settings = { ...settings, ...values };
  captureExtensions = Mdm.parseExtensions(settings.captureExtensions);
}

// The worker is restarted for every event: wait for this before using the
// settings, or the defaults apply.
const settingsReady = chrome.storage.sync
  .get(Mdm.DEFAULTS)
  .then(useSettings)
  .catch((err) => console.warn("[mDm] Could not load settings:", err));

chrome.storage.onChanged.addListener((changes, area) => {
  if (area !== "sync") return;
  for (const [key, { newValue }] of Object.entries(changes)) {
    if (Object.hasOwn(Mdm.DEFAULTS, key)) useSettings({ [key]: newValue ?? Mdm.DEFAULTS[key] });
  }
});

// --- The accent colour of the app ----------------------------------------------

let accent = "#e8934a";
const accentReady = chrome.storage.local
  .get("accent")
  .then((saved) => void (accent = saved.accent || accent))
  .catch(() => {});

async function getConfig() {
  const res = await mdmFetch("/api/config");
  if (!res.ok) return null;
  const config = await res.json();
  if (config.accent_color !== accent && Mdm.accentCss(config.accent_color)) {
    accent = config.accent_color;
    await chrome.storage.local.set({ accent });
  }
  return config;
}

/// The last known one when the app does not answer at once.
async function currentAccent() {
  await accentReady;
  await Promise.race([getConfig().catch(() => {}), new Promise((done) => setTimeout(done, 500))]);
  return accent;
}

// --- What a link leads to ------------------------------------------------------

function nameFromDisposition(header) {
  const text = String(header || "");
  const encoded = /filename\*\s*=\s*[\w-]*'[^']*'([^;]+)/i.exec(text);
  if (encoded) return safeDecode(encoded[1].trim());
  const plain = /filename\s*=\s*(?:"([^"]*)"|([^;]+))/i.exec(text);
  return plain ? safeDecode((plain[1] ?? plain[2]).trim()) : "";
}

/// Ask for the link the way mDm will: without the browser's logins. Only the
/// start is requested, and some servers refuse HEAD, so this is a GET.
async function inspect(url) {
  if (!isHttpUrl(url)) return { reached: false };
  const stop = new AbortController();
  const timer = setTimeout(() => stop.abort(), 6000);
  try {
    const res = await fetch(url, {
      credentials: "omit",
      cache: "no-store",
      headers: { Range: "bytes=0-0" },
      signal: stop.signal,
    });
    const type = (res.headers.get("content-type") || "").toLowerCase();
    const total = /\/(\d+)$/.exec(res.headers.get("content-range") || "");
    return {
      reached: true,
      ok: res.ok,
      html: /text\/html|application\/xhtml/.test(type),
      type,
      size: total ? Number(total[1]) : res.status === 206 ? 0 : Number(res.headers.get("content-length")) || 0,
      filename: nameFromDisposition(res.headers.get("content-disposition")),
    };
  } catch {
    return { reached: false };
  } finally {
    clearTimeout(timer);
    stop.abort(); // the rest of the file is not wanted
  }
}

/// "video" for a page with a player, "direct" for a file, "" to let mDm decide.
function kindOf(url, info) {
  if (!isHttpUrl(url)) return "";
  if (Mdm.isMediaSite(url)) return "video";
  const group = groupOf(nameFromUrl(url));
  if (group === "magnet") return "";
  if (/\.(m3u8|mpd)$/i.test(nameFromUrl(url)) || /mpegurl|dash\+xml/.test(info?.type || "")) return "video";
  if (info?.ok) return info.html ? "video" : "direct";
  return group ? "direct" : "";
}

/// The same for a link that is taken for a file. mDm opens torrents itself.
function fileKind(url, info) {
  return kindOf(url, info) || (groupOf(nameFromUrl(url)) === "magnet" ? "" : "direct");
}

/// Known endings and sites need no question to the server.
async function detectKind(url) {
  return kindOf(url) || kindOf(url, await inspect(url));
}

/// Resolves to true once the dialog is on screen.
async function openDownloadDialog({ url, filename, title, size, kind, format, referrer, windowId, tabId }) {
  const payload = {
    url: url || "",
    filename: filename || "",
    title: title || "",
    size: size || 0,
    kind: kind || "",
    format: format || "",
    referrer: referrer || "",
  };

  if (await showDialogInTab(tabId, payload)) return true;
  return openDialogWindow(payload, windowId);
}

async function showDialogInTab(tabId, payload) {
  try {
    // Browser-level interception has no tab id: use the tab the user sees.
    const id = tabId ?? (await chrome.tabs.query({ active: true, lastFocusedWindow: true }))[0]?.id;
    if (id == null) return false;
    const res = await chrome.tabs.sendMessage(id, { action: "SHOW_DOWNLOAD_DIALOG", payload }, { frameId: 0 });
    return !!res?.ok;
  } catch {
    return false; // restricted page: no content script there
  }
}

async function openDialogWindow(payload, windowId) {
  const url = chrome.runtime.getURL("dialog.html?" + new URLSearchParams(payload));
  const width = 520;
  const height = 480;
  try {
    const near =
      (windowId && (await chrome.windows.get(windowId).catch(() => null))) ||
      (await chrome.windows.getLastFocused().catch(() => null));
    let left = 200;
    let top = 150;
    if (typeof near?.left === "number" && typeof near.width === "number") {
      left = Math.max(0, Math.round(near.left + (near.width - width) / 2));
      top = Math.max(0, Math.round(near.top + (near.height - height) / 2));
    }
    return !!(await chrome.windows.create({ url, type: "popup", width, height, left, top, focused: true }));
  } catch (err) {
    console.warn("[mDm] Popup window failed, using a tab:", err);
    return chrome.tabs.create({ url }).then(() => true, () => false);
  }
}

// Styles for what the page script shows. They live in a shadow root, so the
// page's own styles and these do not touch each other.
const STYLES = ["content.css", "dialog.css"];
async function getStyle(file) {
  if (!STYLES.includes(file)) return { ok: false };
  const [res, color] = await Promise.all([fetch(chrome.runtime.getURL(file)), currentAccent()]);
  return { ok: true, css: (await res.text()) + Mdm.accentCss(color) };
}

// --- Browser downloads -----------------------------------------------------------
// The browser's copy is cancelled only once mDm has the job (or its dialog is
// open); otherwise the browser keeps it.
chrome.downloads.onDeterminingFilename.addListener((item, suggest) => {
  // Started by this extension as a fallback.
  if (item.byExtensionId === chrome.runtime.id) return false;
  interceptDownload(item)
    .catch((err) => {
      console.warn("[mDm] Interception failed:", err);
      return false;
    })
    .then(async (taken) => {
      if (taken) {
        await chrome.downloads.cancel(item.id).catch(() => {});
        await chrome.downloads.erase({ id: item.id }).catch(() => {});
      }
      suggest();
    });
  return true; // suggest() is called later
});

const FILE_TYPES = ["x-msdownload", "zip", "x-7z-compressed", "x-rar-compressed", "vnd.rar"].map((t) => `application/${t}`);

function shouldCapture(item) {
  const ext = extensionOf(item.filename) || extensionOf(nameFromUrl(item.finalUrl || item.url));
  return captureExtensions.has(ext) || FILE_TYPES.includes((item.mime || "").toLowerCase());
}

/// Resolves to true when mDm has taken the download.
async function interceptDownload(item) {
  await settingsReady;
  const url = item.finalUrl || item.url;
  if (!settings.interceptDownloads || !isHttpUrl(url) || !shouldCapture(item)) return false;
  if (!(await checkMdmHealth()).connected) return false;

  // Behind a login only the browser gets the file; mDm would get an error or
  // the login page.
  const info = await inspect(url);
  if (info.reached && (!info.ok || (info.html && !/html/i.test(item.mime || "")))) return false;

  const filename = String(item.filename || "").split(/[\\/]/).pop();
  const size = item.fileSize > 0 ? item.fileSize : info.size || 0;
  const kind = groupOf(filename) === "magnet" ? "" : "direct";
  const job = { url, filename, size, kind, referrer: item.referrer || "" };
  if (settings.showDownloadDialog && (await openDownloadDialog(job))) return true;

  const res = await sendDownloadToMdm({ url, title: filename, kind });
  if (res.ok) showNotification("Downloading with mDm", filename || url);
  else showNotification("Downloading in the browser instead", res.error);
  return res.ok;
}

/// A link click the page script has stopped. `open: true` tells it to follow
/// the link after all.
async function downloadLink({ url, filename, download }, tab) {
  await settingsReady;
  if (!isDownloadUrl(url)) return { ok: false, open: true };
  const browser = async () => {
    // Links marked as download would be shown instead when simply followed.
    if (!download || !isHttpUrl(url)) return { ok: true, open: true };
    await chrome.downloads.download({ url });
    return { ok: true };
  };
  if (!(await checkMdmHealth()).connected) return browser();
  // Many addresses that end like a file are pages about it ("…/blob/a.pdf").
  const info = await inspect(url);
  if (info.reached && (!info.ok || info.html)) return browser();

  const name = filename || info.filename || nameFromUrl(url);
  const kind = fileKind(url, info);
  if (settings.showDownloadDialog) {
    const job = { url, filename: name, size: info.size || 0, kind, referrer: tab?.url || "", windowId: tab?.windowId, tabId: tab?.id };
    if (await openDownloadDialog(job)) return { ok: true, shown: true };
  }
  const res = await sendDownloadToMdm({ url, title: name, kind });
  if (res.ok) return { ok: true, name };
  await chrome.downloads.download({ url });
  showNotification("Downloading in the browser instead", res.error);
  return { ok: true };
}

/// Something the user pointed at: show the dialog, or add it right away.
async function startDownload(job) {
  await settingsReady;
  if (!isDownloadUrl(job.url)) return { ok: false, error: "This link cannot be downloaded." };
  if (settings.showDownloadDialog && (await openDownloadDialog(job))) return { ok: true, shown: true };
  return sendDownloadToMdm({ ...job, title: job.filename || job.title });
}

// --- Context Menus ---------------------------------------------------------

chrome.runtime.onInstalled.addListener(() => {
  setupContextMenus();
});

function setupContextMenus() {
  chrome.contextMenus.removeAll(() => {
    chrome.contextMenus.create({
      id: "mdm_download_link",
      title: "Download link with mDm",
      contexts: ["link"],
    });
    chrome.contextMenus.create({
      id: "mdm_download_media",
      title: "Download with mDm",
      contexts: ["video", "audio", "image"],
    });
    chrome.contextMenus.create({
      id: "mdm_download_selection",
      title: "Download “%s” with mDm",
      contexts: ["selection"],
    });
    chrome.contextMenus.create({
      id: "mdm_download_page",
      title: "Download the video on this page with mDm",
      contexts: ["page"],
    });
  });
}

/// The first link in a piece of selected text, or "".
function urlFromText(text) {
  const link = String(text || "").match(/(?:https?|ftp):\/\/[^\s<>"']+|magnet:\?[^\s<>"']+/i);
  if (link) return link[0].replace(/[).,;!?]+$/, "");
  const word = String(text || "").trim();
  return /^[a-z0-9-]+(\.[a-z0-9-]+)*\.[a-z]{2,}(:\d+)?(\/\S*)?$/i.test(word) ? `https://${word}` : "";
}

function contextMenuTarget(info) {
  switch (info.menuItemId) {
    case "mdm_download_link":
      return { url: info.linkUrl };
    case "mdm_download_media":
      if (isHttpUrl(info.srcUrl)) {
        return { url: info.srcUrl, kind: { video: "video", audio: "audio" }[info.mediaType] || "direct" };
      }
      // A blob: source only exists inside the page; yt-dlp reads the page.
      return info.mediaType === "image" ? { url: "" } : { url: info.frameUrl || info.pageUrl, kind: "video", page: true };
    case "mdm_download_selection":
      return { url: urlFromText(info.selectionText) };
    default:
      return { url: info.pageUrl, kind: "video", page: true };
  }
}

chrome.contextMenus.onClicked.addListener(async (info, tab) => {
  await settingsReady;
  const { url, kind, page } = contextMenuTarget(info);
  if (!isDownloadUrl(url)) {
    showNotification("Nothing to download", "mDm found no link that can be downloaded here.");
    return;
  }
  const res = await startDownload({
    url,
    kind,
    // The title of this page says nothing about where a link leads.
    title: page ? tab?.title || "" : "",
    referrer: tab?.url || "",
    windowId: tab?.windowId,
    tabId: tab?.id,
  });
  if (!res.ok) showNotification("The download was not added", res.error);
  else if (!res.shown) showNotification("Downloading with mDm", res.job?.title || nameFromUrl(url) || url);
});

// --- Stream Sniffer (Web Requests) -----------------------------------------

// Media seen per tab: tabId -> Map(url -> item). Kept in session storage too,
// because the browser stops this worker after some seconds without events.
const tabMedia = new Map();
const MAX_MEDIA_PER_TAB = 100;

// Tabs that were left before the saved list was read.
const left = new Set();

const mediaReady = chrome.storage.session
  .get("tabMedia")
  .then(({ tabMedia: saved }) => {
    for (const [tabId, items] of saved || []) {
      if (left.has(tabId)) continue;
      const seen = tabMedia.get(tabId) || new Map();
      for (const item of items) if (!seen.has(item.url)) seen.set(item.url, item);
      tabMedia.set(tabId, seen);
    }
  })
  .catch(() => {});

let saveTimer = 0;
function saveTabMedia() {
  clearTimeout(saveTimer);
  saveTimer = setTimeout(async () => {
    await mediaReady;
    const data = [...tabMedia].map(([tabId, items]) => [tabId, [...items.values()]]);
    chrome.storage.session.set({ tabMedia: data }).catch(() => {});
  }, 300);
}

/// "HLS", "MP4", … for something worth listing, else "". Pieces of a stream are
/// not: they only play together, and their playlist is listed anyway.
function mediaLabel(url, contentType) {
  const type = contentType.split(";")[0].trim().toLowerCase();
  let name = "";
  try {
    const { pathname, hostname } = new URL(url);
    if (Mdm.onSite(hostname, ["googlevideo.com"])) return "";
    name = pathname;
  } catch {
    return "";
  }
  const ext = extensionOf(name);
  if (["ts", "m4s", "vtt", "key", "init"].includes(ext) || type === "video/mp2t" || type === "video/iso.segment") return "";
  if (ext === "m3u8" || type.includes("mpegurl")) return "HLS";
  if (ext === "mpd" || type.includes("dash+xml")) return "DASH";
  const group = groupOf(name);
  if (type.startsWith("video/") || type.startsWith("audio/")) {
    return (group === "video" || group === "audio" ? ext : type.split("/")[1].replace(/^x-/, "")).toUpperCase().slice(0, 5);
  }
  // A page about a file has its ending too.
  return (group === "video" || group === "audio") && !type.startsWith("text/") ? ext.toUpperCase() : "";
}

chrome.webRequest.onHeadersReceived.addListener(
  (details) => {
    if (details.tabId < 0 || details.method !== "GET" || details.statusCode >= 300) return;
    const headers = new Map((details.responseHeaders || []).map((h) => [h.name.toLowerCase(), h.value || ""]));
    const contentType = headers.get("content-type") || "";
    const label = mediaLabel(details.url, contentType);
    if (!label) return;
    // A player asks for parts of a file; the total stands behind the slash.
    const range = /\/(\d+)$/.exec(headers.get("content-range") || "");
    const size = Number(range ? range[1] : headers.get("content-length")) || 0;
    const stream = label === "HLS" || label === "DASH";
    if (!stream && size > 0 && size < 32768) return; // click sounds and the like

    let items = tabMedia.get(details.tabId);
    if (!items) tabMedia.set(details.tabId, (items = new Map()));
    if (items.has(details.url) || items.size >= MAX_MEDIA_PER_TAB) return;
    items.set(details.url, {
      url: details.url,
      kind: groupOf(nameFromUrl(details.url)) === "audio" || contentType.startsWith("audio/") ? "audio" : "video",
      label,
      size: stream ? 0 : size,
    });
    updateBadge(details.tabId, items.size);
    saveTabMedia();
  },
  { urls: ["<all_urls>"] },
  ["responseHeaders"],
);

function updateBadge(tabId, count) {
  if (count > 0) {
    chrome.action.setBadgeText({ tabId, text: String(count) }).catch(() => {}); // tab may be gone
    accentReady.then(() => chrome.action.setBadgeBackgroundColor({ tabId, color: accent })).catch(() => {});
  } else {
    chrome.action.setBadgeText({ tabId, text: "" }).catch(() => {});
  }
}

/// At once, not after the saved list is read: the next page may already load.
function forgetTabMedia(tabId, except) {
  left.add(tabId);
  const kept = tabMedia.get(tabId)?.get(except);
  if (kept) tabMedia.set(tabId, new Map([[except, kept]]));
  else tabMedia.delete(tabId);
  saveTabMedia();
  return kept ? 1 : 0;
}

chrome.tabs.onUpdated.addListener((tabId, change, tab) => {
  // A tab that shows nothing but a video has it as its own address.
  if (change.status === "loading") updateBadge(tabId, forgetTabMedia(tabId, change.url || tab?.url));
});

chrome.tabs.onRemoved.addListener((tabId) => void forgetTabMedia(tabId));

// --- API Helpers -----------------------------------------------------------

async function checkMdmHealth() {
  try {
    const res = await fetch(`${await mdmBase()}/api/health`, { signal: AbortSignal.timeout(2000) });
    const data = res.ok ? await res.json() : {};
    if (data.app !== "mdm") return { connected: false };
    return { connected: true, version: data.version, queued: data.queued, running: data.running };
  } catch (_) {
    return { connected: false };
  }
}

/// The cookies the browser itself would send to `url`, and no others.
async function getNetscapeCookiesForUrl(url) {
  if (!isHttpUrl(url)) return "";
  try {
    const cookies = await chrome.cookies.getAll({ url });
    const lines = cookies
      .map((c) => [
        c.domain,
        c.hostOnly ? "FALSE" : "TRUE",
        c.path || "/",
        c.secure ? "TRUE" : "FALSE",
        c.expirationDate ? Math.round(c.expirationDate) : 0,
        c.name,
        c.value,
      ])
      .filter((fields) => !fields.some((f) => /[\t\r\n]/.test(String(f))))
      .map((fields) => fields.join("\t"));
    return lines.length ? ["# Netscape HTTP Cookie File", ...lines].join("\n") : "";
  } catch (e) {
    console.warn("[mDm] Cookie extraction failed:", e);
    return "";
  }
}

async function sendDownloadToMdm({ url, kind, format, title, named, output_dir, downloadLater, check }) {
  url = String(url || "").trim();
  if (!isDownloadUrl(url)) return { ok: false, error: "This link cannot be downloaded." };
  if (!(await checkMdmHealth()).connected) return { ok: false, error: OFFLINE_ERROR };
  kind = kind || (await detectKind(url));
  // The title becomes the name of a file: "get" or a page title would be
  // worse than the name the server gives.
  if (kind === "direct" && !named && !extensionOf(title)) title = "";
  try {
    const res = await mdmFetch("/api/jobs", {
      method: "POST",
      body: {
        url,
        kind: kind || undefined,
        format: format || undefined,
        title: title || undefined,
        // Only yt-dlp jobs can use them.
        cookies: (kind !== "direct" && (await getNetscapeCookiesForUrl(url))) || undefined,
        output_dir: output_dir || undefined,
        paused: !!downloadLater,
        check_duplicate: !!check,
      },
    });
    if (res.status === 409) {
      const { id, state } = (await res.json()).duplicate;
      const finished = state === "done";
      return { ok: false, duplicate: { id, finished }, error: finished ? "You already have this file." : "This is already in your downloads." };
    }
    if (res.ok) return { ok: true, job: await res.json() };
    return { ok: false, error: (await res.text()) || `HTTP ${res.status}` };
  } catch (err) {
    return { ok: false, error: apiError(err) };
  }
}

/// Bring the app window to the front, or open the web UI of a headless mDm.
async function openApp() {
  try {
    const res = await mdmFetch("/api/window/show", { method: "POST" });
    if (!res.ok) await chrome.tabs.create({ url: `${await mdmBase()}/` });
    return { ok: true };
  } catch (err) {
    return { ok: false, error: apiError(err) };
  }
}

// --- Media page size probing ------------------------------------------------
// Direct files expose Content-Length. Streaming pages (YouTube etc.) do not,
// so we read the page's player data or ask yt-dlp for format sizes.

const mediaSizeCache = new Map();
function cacheMediaSize(key, value) {
  if (mediaSizeCache.size >= 100) mediaSizeCache.delete(mediaSizeCache.keys().next().value);
  mediaSizeCache.set(key, { at: Date.now(), value });
}
const MEDIA_SIZE_TTL = 5 * 60 * 1000;

function findJsonObjectAfter(text, marker) {
  const markerAt = text.indexOf(marker);
  if (markerAt < 0) return null;
  const start = text.indexOf("{", markerAt + marker.length);
  if (start < 0) return null;
  let depth = 0;
  let inString = false;
  let escaped = false;
  for (let i = start; i < text.length; i += 1) {
    const ch = text[i];
    if (inString) {
      if (escaped) escaped = false;
      else if (ch === "\\") escaped = true;
      else if (ch === '"') inString = false;
    } else if (ch === '"') {
      inString = true;
    } else if (ch === "{") {
      depth += 1;
    } else if (ch === "}") {
      depth -= 1;
      if (depth === 0) return text.slice(start, i + 1);
    }
  }
  return null;
}

function bytesOfFormat(f) {
  const n = Number(f && f.contentLength);
  return Number.isFinite(n) && n > 0 ? n : 0;
}

function heightOfFormat(f) {
  const n = Number(f && f.height);
  return Number.isFinite(n) && n > 0 ? n : 0;
}

function videoCodecRank(value) {
  const s = String(value || "").toLowerCase();
  if (s.includes("av01") || s.includes("av1")) return 4;
  if (s.includes("vp9") || s.includes("vp09")) return 3;
  if (s.includes("avc1") || s.includes("h264")) return 2;
  return 1;
}

function youtubeFormatSize(player, kind, format) {
  const sd = player && player.streamingData;
  if (!sd) return null;
  const adaptive = Array.isArray(sd.adaptiveFormats) ? sd.adaptiveFormats : [];
  const progressive = Array.isArray(sd.formats) ? sd.formats : [];
  const isAudio = (f) => /^audio\//i.test((f && f.mimeType) || "");
  const isVideo = (f) => /^video\//i.test((f && f.mimeType) || "");

  const audio = adaptive
    .filter((f) => isAudio(f) && bytesOfFormat(f) > 0)
    .sort((a, b) => (Number(b.bitrate) || 0) - (Number(a.bitrate) || 0) || bytesOfFormat(b) - bytesOfFormat(a));
  const audioBytes = audio.length ? bytesOfFormat(audio[0]) : 0;

  if (kind === "audio") {
    return audioBytes > 0 ? { size: audioBytes, approx: true } : null;
  }

  let cap = 0;
  const capMatch = /height\s*<=\s*(\d+)/i.exec(format || "");
  if (capMatch) cap = parseInt(capMatch[1], 10);

  let videos = adaptive.filter((f) => isVideo(f) && heightOfFormat(f) > 0 && bytesOfFormat(f) > 0);
  if (cap > 0) videos = videos.filter((f) => heightOfFormat(f) <= cap);
  videos.sort((a, b) =>
    heightOfFormat(b) - heightOfFormat(a) ||
    (Number(b.fps) || 0) - (Number(a.fps) || 0) ||
    videoCodecRank(b.mimeType) - videoCodecRank(a.mimeType) ||
    (Number(b.bitrate) || 0) - (Number(a.bitrate) || 0)
  );

  let muxed = false;
  let best = videos[0];
  if (!best) {
    let prog = progressive.filter((f) => bytesOfFormat(f) > 0 && (cap > 0 ? heightOfFormat(f) <= cap : true));
    prog.sort((a, b) =>
      heightOfFormat(b) - heightOfFormat(a) ||
      (Number(b.fps) || 0) - (Number(a.fps) || 0) ||
      videoCodecRank(b.mimeType) - videoCodecRank(a.mimeType) ||
      (Number(b.bitrate) || 0) - (Number(a.bitrate) || 0)
    );
    best = prog[0];
    muxed = true;
  }
  if (!best) return null;
  const total = bytesOfFormat(best) + (muxed ? 0 : audioBytes);
  return total > 0 ? { size: total, approx: true } : null;
}

async function fetchYoutubePlayer(url) {
  const controller = new AbortController();
  const timer = setTimeout(() => controller.abort(), 8000);
  try {
    const res = await fetch(url, {
      credentials: "include",
      redirect: "follow",
      cache: "no-store",
      signal: controller.signal,
    });
    if (!res.ok) return null;
    const html = await res.text();
    const json = findJsonObjectAfter(html, "ytInitialPlayerResponse");
    if (!json) return null;
    try {
      return JSON.parse(json);
    } catch (_) {
      return null;
    }
  } catch (_) {
    return null;
  } finally {
    clearTimeout(timer);
  }
}

function sizeFromMediaInfo(data, kind, format) {
  const formats = data && Array.isArray(data.formats) ? data.formats : [];
  if (!formats.length) return null;
  const duration = Number(data.duration) || 0;
  const isAudioOnly = (f) => {
    const v = String(f.vcodec || "").toLowerCase();
    const a = String(f.acodec || "").toLowerCase();
    return v === "none" && a && a !== "none";
  };
  const isVideo = (f) => {
    const v = String(f.vcodec || "").toLowerCase();
    return v && v !== "none";
  };
  const sizeOf = (f) => {
    const approx = Number(f.filesize_approx);
    if (Number.isFinite(approx) && approx > 0) return approx;
    const rate = Number(f.tbr || f.abr || 0);
    return rate > 0 && duration > 0 ? Math.round((rate * 1000 / 8) * duration) : 0;
  };
  const heightOf = (f) => Number(f.height) || parseInt(String(f.resolution || ""), 10) || 0;
  const bestBy = (arr, value) => arr.reduce((best, f) => (value(f) > value(best) ? f : best), arr[0]);

  if (kind === "audio") {
    const audios = formats.filter((f) => isAudioOnly(f) && sizeOf(f) > 0);
    if (!audios.length) return null;
    const best = bestBy(audios, (f) => Number(f.abr || f.tbr || 0) * 1e6 + sizeOf(f));
    return { size: sizeOf(best), approx: true };
  }

  let cap = 0;
  const capMatch = /height\s*<=\s*(\d+)/i.exec(format || "");
  if (capMatch) cap = parseInt(capMatch[1], 10);

  let videos = formats.filter((f) => isVideo(f) && heightOf(f) > 0 && sizeOf(f) > 0);
  if (cap > 0) videos = videos.filter((f) => heightOf(f) <= cap);
  if (!videos.length) return null;

  const videoOnly = videos.filter((f) => {
    const a = String(f.acodec || "").toLowerCase();
    return a === "none" || a === "";
  });
  const pool = videoOnly.length ? videoOnly : videos;
  const video = bestBy(
    pool,
    (f) =>
      heightOf(f) * 1e15 +
      (Number(f.fps) || 0) * 1e12 +
      videoCodecRank(f.vcodec) * 1e9 +
      Number(f.tbr || 0) * 1e6 +
      sizeOf(f)
  );
  const muxed = String(video.acodec || "").toLowerCase() !== "none" && !!video.acodec;
  let total = sizeOf(video);
  if (!muxed) {
    const audios = formats.filter((f) => isAudioOnly(f) && sizeOf(f) > 0);
    if (audios.length) {
      const audio = bestBy(audios, (f) => Number(f.abr || f.tbr || 0) * 1e6 + sizeOf(f));
      total += sizeOf(audio);
    }
  }
  return total > 0 ? { size: total, approx: true } : null;
}

async function getMediaInfoCached(url) {
  const hit = mediaSizeCache.get("info:" + url);
  if (hit && Date.now() - hit.at < MEDIA_SIZE_TTL) return hit.value;
  const info = await fetchMediaInfo(url);
  if (info.ok && info.data) {
    cacheMediaSize("info:" + url, info);
  }
  return info;
}

async function probeMediaSize(url, kind, format) {
  if (!isHttpUrl(url)) return { ok: true, size: 0, approx: false };

  const isYoutube = /^https?:\/\/([^/]+\.)?(youtube\.com|youtu\.be)\//i.test(url);
  if (isYoutube) {
    const cached = mediaSizeCache.get("size:" + url + ":" + (kind || "") + ":" + (format || ""));
    if (cached && Date.now() - cached.at < MEDIA_SIZE_TTL) return cached.value;
    try {
      const player = await fetchYoutubePlayer(url);
      const picked = player ? youtubeFormatSize(player, kind, format) : null;
      if (picked) {
        const result = { ok: true, kind: "video", ...picked };
        cacheMediaSize("size:" + url + ":" + (kind || "") + ":" + (format || ""), result);
        return result;
      }
    } catch (_) {}
  }

  // A file says how large it is.
  const info = await inspect(url);
  const found = { ok: true, kind: kindOf(url, info), filename: info.filename || "", size: 0, approx: false };
  const playlist = /mpegurl|dash\+xml/.test(info.type || "");
  if (info.ok && !info.html && !playlist) return { ...found, size: info.size };
  if (kind === "direct") return found;

  // Page/stream fallback: reuse the app's yt-dlp format list.
  const media = await getMediaInfoCached(url);
  const picked = media.ok && media.data ? sizeFromMediaInfo(media.data, kind, format) : null;
  return { ...found, ...picked, title: media.data?.title || "" };
}

async function fetchMediaInfo(url) {
  try {
    const res = await mdmFetch("/api/media-info", { method: "POST", body: { url }, timeout: 45000 });
    return res.ok ? { ok: true, data: await res.json() } : { ok: false, error: await res.text() };
  } catch (err) {
    return { ok: false, error: apiError(err) };
  }
}

function showNotification(title, message) {
  chrome.notifications.create(`mdm-${Date.now()}`, {
    type: "basic",
    iconUrl: "icons/icon128.png",
    title,
    message: String(message || ""),
  });
}

// --- Message Dispatcher ----------------------------------------------------

// What scripts inside web pages may ask for.
const PAGE_ACTIONS = {
  PROBE_MEDIA_SIZE: (req) => probeMediaSize(req.url, req.kind, req.format),
  DOWNLOAD: (req, sender) =>
    startDownload({
      ...req.payload,
      referrer: sender.tab?.url || "",
      windowId: sender.tab?.windowId,
      tabId: sender.tab?.id,
    }),
  INTERCEPT_LINK_CLICK: (req, sender) => downloadLink(req.payload || {}, sender.tab),
  SEND_TO_MDM: (req) => sendDownloadToMdm(req.payload || {}),
  // Only for a file that the answer to SEND_TO_MDM has named.
  SHOW_FILE: async (req) => {
    if (!/^[\w-]+$/.test(req.id)) return { ok: false };
    const res = await mdmFetch(`/api/jobs/${req.id}/open-folder`, { method: "POST" });
    return { ok: res.ok, error: res.ok ? undefined : "The file was not found." };
  },
  CHECK_STATUS: () => checkMdmHealth(),
  GET_CONFIG: async () => {
    const config = await getConfig();
    // The rest of the configuration is no business of a web page.
    return config ? { ok: true, config: { output_dir: config.output_dir } } : { ok: false };
  },
  GET_STYLE: (req) => getStyle(req.file),
};

// Only for the extension's own popup and dialog.
const EXTENSION_ACTIONS = {
  OPEN_APP: () => openApp(),
  GET_ACCENT: async () => ({ ok: true, accent: await currentAccent() }),
  GET_TAB_MEDIA: async (req) => {
    await mediaReady;
    return { ok: true, items: [...(tabMedia.get(req.tabId)?.values() || [])] };
  },
  GET_ACTIVE_JOBS: async () => {
    const res = await mdmFetch("/api/jobs?state=running");
    return res.ok ? { ok: true, jobs: await res.json() } : { ok: false, error: await res.text() };
  },
  GET_SETTINGS: async () => {
    const saved = await chrome.storage.sync.get(Mdm.DEFAULTS);
    return { ok: true, settings: saved, address: await mdmBase() };
  },
  SAVE_SETTINGS: async (req) => {
    if (req.settings) await chrome.storage.sync.set(req.settings);
    if (req.address !== undefined) {
      const base = parseBase(req.address);
      if (base === null) return { ok: false, error: "This is not an address such as 127.0.0.1:5757." };
      const { apiBase = "" } = await chrome.storage.local.get("apiBase");
      // The key of one mDm is not shown to another program.
      if (base !== apiBase) await chrome.storage.local.set({ apiBase: base, apiToken: "" });
    }
    if (req.apiToken) await chrome.storage.local.set({ apiToken: req.apiToken });
    return { ok: true };
  },
};

chrome.runtime.onMessage.addListener((req, sender, sendResponse) => {
  if (sender.id !== chrome.runtime.id) return false;
  const own = (sender.url || "").startsWith(chrome.runtime.getURL(""));
  const table = own ? { ...PAGE_ACTIONS, ...EXTENSION_ACTIONS } : PAGE_ACTIONS;
  if (!Object.hasOwn(table, req?.action)) return false;
  Promise.resolve(table[req.action](req, sender))
    .catch((err) => ({ ok: false, error: apiError(err) }))
    .then(sendResponse);
  return true; // async reply
});
