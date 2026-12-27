// mDm — the window behind the toolbar button
"use strict";

const $ = (id) => document.getElementById(id);
const h = Mdm.maker(document);
const { icon, fmtBytes, nameFromUrl } = Mdm;

const ask = (action, extra) => chrome.runtime.sendMessage({ action, ...extra }).catch(() => null);

let tab = null;

/// Replace the content only when something changed: focus and hover stay.
const drawn = new WeakMap();
function render(el, data, build) {
  const key = JSON.stringify(data);
  if (drawn.get(el) === key) return;
  drawn.set(el, key);
  el.replaceChildren(...build());
}

function say(el, text, bad) {
  el.textContent = text;
  el.classList.toggle("bad", !!bad);
}

// --- Connection and running downloads --------------------------------------------

async function refreshStatus() {
  const res = await ask("CHECK_STATUS");
  const online = !!res?.connected;
  $("status").className = `status ${online ? "good" : "bad"}`;
  $("status-text").textContent = online ? "Connected" : "Not running";
  $("status").title = online ? `mDm ${res.version}` : "";
  $("offline").classList.toggle("open", !online);
  $("add").disabled = $("open-app").disabled = !online;

  const answer = online ? await ask("GET_ACTIVE_JOBS") : null;
  if (online && !answer?.ok) say($("message"), answer?.error || "mDm did not answer.", true);
  const jobs = answer?.ok ? answer.jobs : [];
  $("activity").classList.toggle("open", jobs.length > 0);
  if (!jobs.length) return; // the last list stays while it folds in
  const speed = jobs.reduce((sum, job) => sum + (job.speed_bps || 0), 0);
  const more = jobs.length > 3 ? ` · ${jobs.length - 3} more` : "";
  $("speed").textContent = `${speed ? `${fmtBytes(speed)}/s` : "Starting…"}${more}`;
  drawJobs(jobs.slice(0, 3));
}

function drawJobs(jobs) {
  const list = $("jobs");
  render(list, jobs.map((j) => [j.id, j.title]), () =>
    jobs.map((job) => {
      const name = job.title || nameFromUrl(job.url) || job.url;
      return h(
        "div",
        { class: "job" },
        h("span", { class: "name", title: name }, name),
        h("span", { class: "percent" }),
        h("div", { class: "track" }, h("div", { class: "done" })),
      );
    }),
  );
  jobs.forEach((job, i) => {
    const percent = Math.min(100, Math.max(0, job.progress || 0));
    list.children[i].querySelector(".percent").textContent = `${Math.floor(percent)}%`;
    list.children[i].querySelector(".done").style.transform = `scaleX(${percent / 100})`;
  });
}

// --- Media on this page -------------------------------------------------------------

async function refreshMedia() {
  if (!tab) return;
  const res = await ask("GET_TAB_MEDIA", { tabId: tab.id });
  // Playlists are the whole video in every quality; then the largest file.
  const stream = (item) => item.label === "HLS" || item.label === "DASH";
  const items = (res?.items || []).sort((a, b) => stream(b) - stream(a) || b.size - a.size);
  $("media-count").textContent = items.length || "";
  render($("media"), items, () => {
    if (!items.length) return [h("p", { class: "empty" }, "Nothing found yet. Media shows up here once it plays.")];
    return items.map((item) => {
      const name = nameFromUrl(item.url) || new URL(item.url).hostname;
      const button = h("button", { type: "button", class: "icon-button", title: "Download", "aria-label": `Download ${name}` }, icon(document, "download"));
      button.addEventListener("click", async () => {
        button.disabled = true;
        const title = tab.title || name;
        if (await add({ url: item.url, kind: item.kind, title }, false)) button.replaceChildren(icon(document, "check"));
        else button.disabled = false;
      });
      return h(
        "div",
        { class: "media" },
        icon(document, item.kind),
        h("div", {}, h("span", { class: "name", title: item.url }, name), h("small", {}, [item.label, fmtBytes(item.size)].filter(Boolean).join(" · "))),
        button,
      );
    });
  });
}

// --- Adding a download ----------------------------------------------------------------

let known = ""; // what mDm has already; asking for it again means it

async function add(payload, clear) {
  const same = JSON.stringify(payload);
  say($("message"), "Adding…");
  $("add").classList.add("busy");
  const res = await ask("SEND_TO_MDM", { payload: { ...payload, check: same !== known } });
  known = res?.duplicate?.finished ? same : "";
  $("add").classList.remove("busy");
  say($("message"), res?.ok ? "Added to mDm." : known ? "You already have this file. Do it again for a second copy." : res?.error || "mDm did not answer.", !res?.ok);
  if (res?.ok && clear) $("quick-url").value = "";
  refreshStatus();
  return !!res?.ok;
}

$("quick-quality").append(...Mdm.QUALITIES.map((q) => h("option", { value: q.id }, q.label)));

$("quick-form").addEventListener("submit", (e) => {
  e.preventDefault();
  const url = $("quick-url").value.trim();
  if (!url) {
    say($("message"), "Enter a link first.", true);
    $("quick-url").focus();
    return;
  }
  const quality = Mdm.QUALITIES.find((q) => q.id === $("quick-quality").value);
  // With "best", mDm finds out itself whether this is a video or a file.
  const kind = quality.id === "best" ? undefined : quality.kind;
  const title = url === tab?.url ? tab.title : undefined;
  add({ url: /^[a-z]+:/i.test(url) ? url : `https://${url}`, kind, format: quality.format, title }, true);
});

$("paste").addEventListener("click", async () => {
  try {
    const text = (await navigator.clipboard.readText()).trim();
    if (text) $("quick-url").value = text;
    else say($("message"), "The clipboard is empty.", true);
  } catch {
    say($("message"), "The browser does not allow this. Press Ctrl+V in the field.", true);
  }
  $("quick-url").focus();
});

$("open-app").addEventListener("click", async () => {
  const res = await ask("OPEN_APP");
  if (res?.ok) window.close();
  else say($("message"), res?.error || "mDm did not answer.", true);
});

// --- Settings ------------------------------------------------------------------------------

let saved = { ...Mdm.DEFAULTS };
let address = "";

/// The window is as high as the page that is shown, not as the higher one.
function fitHeight() {
  $("views").style.height = `${$($("main").inert ? "settings" : "main").offsetHeight}px`;
}
const heights = new ResizeObserver(fitHeight);
heights.observe($("main"));
heights.observe($("settings"));

function show(settingsOpen) {
  $("views").classList.toggle("shifted", settingsOpen);
  $("main").inert = settingsOpen;
  $("settings").inert = !settingsOpen;
  fitHeight();
  scrollTo(0, 0);
  $(settingsOpen ? "close-settings" : "open-settings").focus({ preventScroll: true });
}

$("open-settings").addEventListener("click", () => show(true));
$("close-settings").addEventListener("click", () => show(false));

const siteOf = () => (/^https?:/.test(tab?.url || "") ? new URL(tab.url).hostname : "");

function drawSettings() {
  for (const input of document.querySelectorAll("[data-setting]")) input.checked = saved[input.dataset.setting] !== false;
  const site = siteOf();
  $("site-row").hidden = !site;
  $("site").textContent = site;
  $("site-on").checked = !saved.hiddenSites.includes(site);
  $("site-on").disabled = !saved.videoButton;
}

async function loadSettings() {
  const res = await ask("GET_SETTINGS");
  if (!res?.ok) return;
  saved = { ...Mdm.DEFAULTS, ...res.settings };
  address = res.address.replace(/^http:\/\//, "");
  $("extensions").value = saved.captureExtensions || Mdm.DEFAULT_EXTENSIONS;
  $("address").value = address;
  drawSettings();
  drawSave();
}

/// Switches work at once; only text waits for the button.
async function change(values) {
  saved = { ...saved, ...values };
  drawSettings();
  const res = await ask("SAVE_SETTINGS", { settings: values });
  if (!res?.ok) {
    say($("settings-message"), "This was not saved.", true);
    loadSettings();
  }
}

for (const input of document.querySelectorAll("[data-setting]")) {
  input.addEventListener("change", () => change({ [input.dataset.setting]: input.checked }));
}

$("site-on").addEventListener("change", () => {
  const others = saved.hiddenSites.filter((s) => s !== siteOf());
  change({ hiddenSites: $("site-on").checked ? others : [...others, siteOf()] });
});

const extensionList = () => [...Mdm.parseExtensions($("extensions").value)].join(" ").toUpperCase();

function drawSave() {
  $("save").disabled =
    extensionList() === (saved.captureExtensions || Mdm.DEFAULT_EXTENSIONS).toUpperCase() &&
    $("address").value.trim() === address &&
    !$("token").value.trim();
}

$("settings-form").addEventListener("input", () => {
  say($("settings-message"), "");
  drawSave();
});

$("reset").addEventListener("click", () => {
  $("extensions").value = Mdm.DEFAULT_EXTENSIONS;
  drawSave();
});

$("settings-form").addEventListener("submit", async (e) => {
  e.preventDefault();
  const res = await ask("SAVE_SETTINGS", {
    settings: { captureExtensions: extensionList() },
    address: $("address").value,
    apiToken: $("token").value.trim(),
  });
  say($("settings-message"), res?.ok ? "Saved." : res?.error || "This was not saved.", !res?.ok);
  if (!res?.ok) return;
  $("token").value = "";
  await loadSettings();
  refreshStatus();
});

// --- Start -----------------------------------------------------------------------------------

async function start() {
  Mdm.useAccent(document);
  $("mascot").append(Mdm.mascot(document));
  const manifest = chrome.runtime.getManifest();
  $("version").textContent = `v${manifest.version_name || manifest.version}`;
  [tab] = await chrome.tabs.query({ active: true, currentWindow: true });
  if (tab?.url && Mdm.isMediaSite(tab.url)) $("quick-url").value = tab.url;
  refreshStatus();
  refreshMedia();
  loadSettings();
  setInterval(refreshStatus, 1500);
  setInterval(refreshMedia, 1500);
}
start();
