// mDm — page script: the button on videos, link clicks and the dialog
"use strict";

const { onSite: hostIsOn, icon, mascot, maker, QUALITIES } = Mdm;
const h = maker(document);

const onSite = (...sites) => hostIsOn(location.hostname, sites);

/// Ask the background script. After an update of the extension, this script
/// is cut off from it until the page is loaded again.
async function ask(message) {
  try {
    return await chrome.runtime.sendMessage(message);
  } catch {
    return undefined;
  }
}

const RELOAD = "The extension was updated. Please reload this page.";

// --- Settings ----------------------------------------------------------------

let settings = { ...Mdm.DEFAULTS, interceptDownloads: false, videoButton: false }; // until they are read
let captureExtensions = Mdm.parseExtensions("");

/// The site in the address bar, also for a player embedded from elsewhere.
function siteOfTab() {
  const top = location.ancestorOrigins?.length ? location.ancestorOrigins[location.ancestorOrigins.length - 1] : location.origin;
  try {
    return new URL(top).hostname;
  } catch {
    return location.hostname;
  }
}

function useSettings(values) {
  settings = { ...settings, ...values };
  captureExtensions = Mdm.parseExtensions(settings.captureExtensions);
  scanVideos();
}

chrome.storage.sync.get(Mdm.DEFAULTS).then(useSettings, () => {});
chrome.storage.onChanged.addListener((changes, area) => {
  if (area !== "sync") return;
  const values = {};
  for (const [key, { newValue }] of Object.entries(changes)) values[key] = newValue ?? Mdm.DEFAULTS[key];
  useSettings(values);
});

const barWanted = () => settings.videoButton && !settings.hiddenSites.includes(siteOfTab());

// --- Our own layer over the page ---------------------------------------------
// In a shadow root, so that the page's styles do not reach it.

let layer = null;
let layerReady = null;

function openLayer() {
  if (layer && !layer.host.isConnected) document.documentElement.append(layer.host);
  layerReady ??= (async () => {
    const res = await ask({ action: "GET_STYLE", file: "content.css" });
    if (!res?.ok) return null;
    const host = document.createElement("mdm-layer");
    host.style.cssText = "all:initial!important;position:fixed!important;top:0!important;left:0!important;width:0!important;height:0!important;z-index:2147483646!important";
    layer = host.attachShadow({ mode: "open" });
    adoptCss(layer, res.css);
    document.documentElement.append(host);
    return layer;
  })();
  return layerReady;
}

function adoptCss(root, css) {
  try {
    const sheet = new CSSStyleSheet();
    sheet.replaceSync(css);
    root.adoptedStyleSheets = [sheet];
  } catch {
    root.append(h("style", {}, css));
  }
}

// --- Button on videos ----------------------------------------------------------

/// video -> its bar
const bars = new Map();
/// Videos whose bar the user has closed.
const dismissed = new WeakSet();
let menu = null;

function getVisualVideoFrame(video) {
  if (onSite("youtube.com")) {
    return video.closest("#movie_player") ||
           video.closest(".html5-video-player") ||
           video.closest("ytd-player") ||
           video.closest("ytd-shorts") ||
           video;
  }
  if (onSite("twitter.com", "x.com")) {
    return video.closest('[data-testid="videoPlayer"]') ||
           video.closest('[data-testid="videoComponent"]') ||
           video;
  }
  if (onSite("reddit.com")) {
    return video.getRootNode().host || video.closest("shreddit-player") || video;
  }
  if (onSite("tiktok.com")) {
    return video.closest('[data-e2e="browse-video"]') || video.closest(".video-player") || video;
  }
  if (onSite("vimeo.com")) {
    return video.closest(".vp-video-wrapper") || video.closest(".player") || video;
  }
  if (onSite("twitch.tv")) {
    return video.closest(".video-player__container") || video;
  }
  if (onSite("instagram.com")) {
    const roleButton = video.closest('div[role="button"]') || video.closest('div[tabindex="0"]');
    if (roleButton && roleButton.parentElement) {
      return roleButton.parentElement;
    }
    return video;
  }

  // The box of the player, unless it is just some part of the page.
  const box = video.parentElement?.getBoundingClientRect();
  const own = video.getBoundingClientRect();
  return box && box.width * box.height <= 1.25 * own.width * own.height ? video.parentElement : video;
}

// Small ones are previews and advertisements.
const MIN_WIDTH = 200;
const MIN_HEIGHT = 110;

function placeBar(bar, video) {
  const r = getVisualVideoFrame(video).getBoundingClientRect();
  const hidden =
    r.width < MIN_WIDTH || r.height < MIN_HEIGHT || r.bottom <= 0 || r.top >= innerHeight || r.right <= 0 || r.left >= innerWidth ||
    !!document.fullscreenElement;
  bar.classList.toggle("away", hidden);
  if (hidden) {
    if (menu?.bar === bar) closeMenu();
    return;
  }
  const { offsetWidth: width, offsetHeight: height } = bar;
  let left = r.right - width;
  let top = r.top - height - 6;
  if (bar.moved) {
    left = r.left + bar.moved.x;
    top = r.top + bar.moved.y;
  } else if (top < 4) {
    // No room above: below the video, or inside when it fills the window.
    top = r.bottom + 6 + height <= innerHeight ? r.bottom + 6 : Math.max(r.top, 0) + 10;
    if (top < r.bottom) left -= 10;
  }
  left = Math.min(Math.max(left, 6), innerWidth - width - 6);
  top = Math.min(Math.max(top, 4), innerHeight - height - 4);
  bar.style.transform = `translate(${Math.round(left)}px, ${Math.round(top)}px)`;
}

let placing = 0;
function placeBars() {
  if (placing || !bars.size) return;
  placing = requestAnimationFrame(() => {
    placing = 0;
    for (const [video, bar] of bars) {
      if (video.isConnected) placeBar(bar, video);
      else removeBar(video);
    }
  });
}

function removeBar(video) {
  const bar = bars.get(video);
  bars.delete(video);
  if (!bar) return;
  if (menu?.bar === bar) closeMenu();
  bar.classList.add("away");
  setTimeout(() => bar.remove(), 200);
}

/// Pages must not be able to start downloads by faking clicks.
const real = (fn) => (e) => {
  if (e.isTrusted) fn(e);
};

function addBar(video) {
  const button = (cls, label, onclick, ...children) =>
    h("button", { type: "button", class: cls, title: label, "aria-label": label, onclick: real(onclick) }, ...children);
  const bar = h(
    "div",
    { class: "bar mdm-idm-widget away", role: "group", "aria-label": "mDm" },
    button("main mdm-widget-main", "Download this video with mDm", () => download(video), mascot(document), h("span", {}, "Download")),
    button("more mdm-widget-arrow-btn", "Choose the quality", () => toggleMenu(bar, video), icon(document, "chevron")),
    button("hide", "Hide this button", () => {
      dismissed.add(video);
      removeBar(video);
    }, icon(document, "close")),
  );
  bars.set(video, bar);
  makeMovable(bar, video);
  layer.append(bar);
  placeBar(bar, video);
}

function makeMovable(bar, video) {
  let from = null;
  bar.addEventListener("pointerdown", (e) => {
    if (e.button === 0 && !e.target.closest(".menu")) from = { x: e.clientX, y: e.clientY, box: bar.getBoundingClientRect(), id: e.pointerId };
  });
  bar.addEventListener("pointermove", (e) => {
    if (!from) return;
    const dx = e.clientX - from.x;
    const dy = e.clientY - from.y;
    if (!bar.classList.contains("dragging")) {
      if (Math.hypot(dx, dy) < 5) return;
      bar.classList.add("dragging");
      bar.setPointerCapture(from.id);
      closeMenu();
    }
    const r = getVisualVideoFrame(video).getBoundingClientRect();
    bar.moved = { x: from.box.left + dx - r.left, y: from.box.top + dy - r.top };
    placeBar(bar, video);
  });
  const end = () => {
    from = null;
    // The click that belongs to this movement comes right after.
    setTimeout(() => bar.classList.remove("dragging"));
  };
  bar.addEventListener("pointerup", end);
  bar.addEventListener("pointercancel", end);
  bar.addEventListener("click", (e) => {
    if (bar.classList.contains("dragging")) e.stopPropagation();
  }, true);
  // The player under it does not pause or go full screen.
  for (const type of ["pointerdown", "pointerup", "mousedown", "mouseup", "click", "dblclick", "touchstart", "touchend"]) {
    bar.addEventListener(type, (e) => e.stopPropagation(), { passive: true });
  }
  bar.addEventListener("keydown", (e) => {
    e.stopPropagation(); // no shortcuts of the player either
    if (e.key === "Escape" && menu) {
      closeMenu();
      bar.querySelector(".more").focus();
    } else if ((e.key === "ArrowDown" || e.key === "ArrowUp") && menu) {
      e.preventDefault();
      const items = [...menu.el.querySelectorAll("button")];
      const at = items.indexOf(layer.activeElement) + (e.key === "ArrowDown" ? 1 : -1);
      items.at(at % items.length).focus();
    }
  });
}

// --- Quality menu ---------------------------------------------------------------

function toggleMenu(bar, video) {
  const wasOpen = menu?.bar === bar;
  closeMenu();
  if (wasOpen) return;
  const box = bar.getBoundingClientRect();
  const item = (name, label, onclick) =>
    h("button", { type: "button", class: "item", onclick: real(onclick) }, icon(document, name), h("span", {}, label));
  const el = h(
    "div",
    { class: `menu ${innerHeight - box.bottom < 300 && box.top > innerHeight - box.bottom ? "up" : ""} ${box.right < 210 ? "right" : ""}` },
    QUALITIES.map((q) => item(q.kind, q.label, () => download(video, q))),
    h("hr"),
    item("close", `Never on ${siteOfTab()}`, () => {
      closeMenu();
      const hiddenSites = [...new Set([...settings.hiddenSites, siteOfTab()])];
      chrome.storage.sync.set({ hiddenSites });
      toast("info", "Hidden on this site", "You can switch it on again in the mDm popup.");
    }),
  );
  bar.append(el);
  bar.classList.add("open");
  menu = { bar, el };
  el.querySelector("button").focus({ preventScroll: true });
}

function closeMenu() {
  if (!menu) return;
  const { bar, el } = menu;
  menu = null;
  bar.classList.remove("open");
  el.classList.add("leaving");
  setTimeout(() => el.remove(), 140);
}

document.addEventListener("pointerdown", (e) => {
  if (e.target !== layer?.host) closeMenu();
}, true);

// --- Address and download --------------------------------------------------------

function getVideoUrl(videoEl) {
  // Instagram permalink resolution
  if (onSite("instagram.com")) {
    if (location.pathname.startsWith("/p/") || location.pathname.startsWith("/reel/") || location.pathname.startsWith("/reels/")) {
      return location.href;
    }
    // Traverse upwards from videoEl looking for any anchor matching /p/, /reel/, /reels/
    let curr = videoEl;
    while (curr && curr !== document.body) {
      const link = curr.querySelector('a[href*="/p/"], a[href*="/reel/"], a[href*="/reels/"]');
      if (link && link.href) {
        return link.href;
      }
      curr = curr.parentElement;
    }
    if (location.href.includes("/p/") || location.href.includes("/reel/")) {
      return location.href;
    }
    if (videoEl.currentSrc && !videoEl.currentSrc.startsWith("blob:")) {
      return videoEl.currentSrc;
    }
    return location.href;
  }

  // Twitter / X permalink resolution (timeline, search, profile -> exact tweet URL)
  if (onSite("twitter.com", "x.com")) {
    if (location.pathname.includes("/status/")) {
      return location.href;
    }
    const tweet = videoEl.closest('article[data-testid="tweet"]') || videoEl.closest('article');
    if (tweet) {
      const link = tweet.querySelector('a[href*="/status/"]');
      if (link && link.href) {
        return link.href;
      }
    }
    let curr = videoEl;
    while (curr && curr !== document.body) {
      const link = curr.querySelector('a[href*="/status/"]');
      if (link && link.href) {
        return link.href;
      }
      curr = curr.parentElement;
    }
    return location.href;
  }

  // Reddit permalink resolution
  if (onSite("reddit.com")) {
    if (location.pathname.includes("/comments/")) {
      return location.href;
    }
    const inPage = videoEl.getRootNode().host || videoEl;
    const post = inPage.closest('shreddit-post') || inPage.closest('[data-test-id="post-content"]');
    if (post) {
      const permalink = post.getAttribute("permalink");
      if (permalink) {
        return "https://www.reddit.com" + permalink;
      }
      const link = post.querySelector('a[href*="/comments/"]');
      if (link && link.href) {
        return link.href;
      }
    }
    return location.href;
  }

  // TikTok video permalink resolution
  if (onSite("tiktok.com")) {
    if (location.pathname.includes("/video/")) {
      return location.href;
    }
    let curr = videoEl;
    while (curr && curr !== document.body) {
      const link = curr.querySelector('a[href*="/video/"]');
      if (link && link.href) {
        return link.href;
      }
      curr = curr.parentElement;
    }
    return location.href;
  }

  // A preview in a list plays on the page of the list, not on its own.
  if (onSite("youtube.com") && !/^\/(watch|shorts\/|embed\/|live\/)/.test(location.pathname)) {
    const around = videoEl.closest("ytd-video-preview, ytd-rich-item-renderer, ytd-video-renderer, ytd-compact-video-renderer, ytd-reel-item-renderer");
    const link = around?.querySelector('a[href*="/watch?v="], a[href*="/shorts/"]');
    if (link) return link.href;
  }

  // On platforms like YouTube, Vimeo, Twitch, the page URL is the true yt-dlp source
  if (onSite("youtube.com", "youtu.be", "vimeo.com", "twitch.tv", "facebook.com")) {
    return location.href;
  }

  // Generic HTML5 video: inspect video src or child <source>
  if (videoEl.currentSrc && !videoEl.currentSrc.startsWith("blob:")) {
    return videoEl.currentSrc;
  }
  if (videoEl.src && !videoEl.src.startsWith("blob:")) {
    return videoEl.src;
  }
  const source = videoEl.querySelector("source[src]");
  if (source && source.src) {
    return source.src;
  }

  // Fallback to page URL for yt-dlp to inspect
  return location.href;
}

async function download(video, quality) {
  closeMenu();
  const title = document.title || "Video";
  const payload = { url: getVideoUrl(video), kind: quality?.kind || "video", format: quality?.format, title };
  const res = await ask({ action: "DOWNLOAD", payload });
  if (!res?.ok) toast("bad", "The download was not added", res?.error || RELOAD);
  else if (!res.shown) toast("good", "Added to mDm", title);
}

// --- Messages --------------------------------------------------------------------

let toastTimer = 0;
async function toast(state, title, text) {
  if (!(await openLayer())) return;
  layer.querySelector(".toast")?.remove();
  clearTimeout(toastTimer);
  const el = h(
    "div",
    { class: `toast ${state}`, role: state === "bad" ? "alert" : "status" },
    icon(document, { good: "check", bad: "alert" }[state] || "download"),
    h("div", {}, h("b", {}, title), h("span", {}, text)),
  );
  layer.append(el);
  toastTimer = setTimeout(() => {
    el.classList.add("leaving");
    setTimeout(() => el.remove(), 220);
  }, state === "bad" ? 6000 : 3500);
}

// --- Finding videos ----------------------------------------------------------------

function findVideos() {
  const found = [...document.querySelectorAll("video")];
  // Players that keep their video in a shadow root.
  for (const player of document.querySelectorAll("shreddit-player, shreddit-player-2")) {
    const video = player.shadowRoot?.querySelector("video");
    if (video) found.push(video);
  }
  return found;
}

async function scanVideos() {
  if (!barWanted()) {
    for (const video of [...bars.keys()]) removeBar(video);
    return;
  }
  const videos = findVideos().filter((v) => !dismissed.has(v) && !bars.has(v));
  if (videos.length) {
    if (!(await openLayer()) || !barWanted()) return;
    for (const video of videos) if (!bars.has(video) && video.isConnected) addBar(video);
  }
  if (layer && !layer.host.isConnected) document.documentElement.append(layer.host);
  placeBars();
}

// At most every 400 ms, and also on pages that never stop changing.
let scanTimer = 0;
new MutationObserver(() => {
  scanTimer ||= setTimeout(() => {
    scanTimer = 0;
    scanVideos();
  }, 400);
}).observe(document.documentElement, { childList: true, subtree: true });

addEventListener("scroll", placeBars, { passive: true, capture: true });
addEventListener("resize", placeBars, { passive: true });
document.addEventListener("fullscreenchange", placeBars);
document.addEventListener("play", () => scanVideos(), true);
// Layouts also change without any event, such as when a side panel slides in.
setInterval(() => {
  if (!document.hidden) placeBars();
}, 500);

// --- Clicks on links to files ---------------------------------------------------------

document.addEventListener(
  "click",
  async (e) => {
    // Scripted clicks are left alone; a download they start is still caught by
    // the browser-level interception. With Alt the browser downloads.
    if (!settings.interceptDownloads || !e.isTrusted || e.altKey || !chrome.runtime?.id) return;
    const a = e.composedPath().find((el) => el instanceof HTMLAnchorElement && el.href);
    // blob: and data: links exist only inside this page.
    if (!a || !/^https?:/i.test(a.href) || a.href.startsWith(location.href.split("#")[0] + "#")) return;
    const { href, download: name } = a;
    const ext = Mdm.extensionOf(name) || Mdm.extensionOf(Mdm.nameFromUrl(href));
    if (!captureExtensions.has(ext)) return;

    e.preventDefault();
    e.stopPropagation();
    const newTab = e.ctrlKey || e.metaKey || e.shiftKey || (a.target && !["_self", "_top", "_parent"].includes(a.target));
    const res = await ask({
      action: "INTERCEPT_LINK_CLICK",
      payload: { url: href, filename: name, download: a.hasAttribute("download") },
    });
    if (!res || res.open) {
      if (newTab) window.open(href, "_blank", "noopener");
      else if (a.target === "_top" || a.target === "_parent") window.open(href, a.target);
      else location.assign(href);
    } else if (res.name) {
      toast("good", "Added to mDm", res.name);
    }
  },
  true,
);

// --- The dialog ------------------------------------------------------------------------
// Inside the page, in a closed shadow root. Pages that allow no scripts, such as
// chrome://, get a small window instead.

let dialog = null;

function closeDialog() {
  if (!dialog) return;
  const { host, overlay, ui, before, overflow } = dialog;
  dialog = null;
  ui.destroy();
  overlay.classList.add("leaving");
  document.documentElement.style.overflow = overflow;
  setTimeout(() => host.remove(), 160);
  if (before?.isConnected) before.focus?.({ preventScroll: true });
}

async function showDialog(params) {
  const style = await ask({ action: "GET_STYLE", file: "dialog.css" });
  if (!style?.ok) return { ok: false };
  closeDialog();
  const host = h("div", { id: "mdm-download-dialog-host" });
  host.style.cssText = "all:initial!important;position:fixed!important;inset:0!important;z-index:2147483647!important;display:block!important";
  const root = host.attachShadow({ mode: "closed" });
  adoptCss(root, style.css);
  const ui = MdmDialog.create({
    params,
    onClose: (added) => {
      closeDialog();
      if (added) toast("good", "Added to mDm", added);
    },
  });
  const overlay = h("div", { class: "overlay" }, ui.panel);
  root.append(overlay);
  dialog = { host, root, overlay, ui, before: document.activeElement, overflow: document.documentElement.style.overflow };
  document.documentElement.style.overflow = "hidden";
  document.documentElement.append(host);
  ui.panel.focus({ preventScroll: true });
  return { ok: true };
}

// The page only sees that keys go to an unknown element, and would take them
// for its shortcuts. So they are handled first, and end here.
for (const type of ["keydown", "keyup", "keypress"]) {
  window.addEventListener(type, (e) => {
    if (!dialog) return;
    const inside = e.target === dialog.host;
    if (!inside && e.key !== "Escape") return;
    e.stopImmediatePropagation();
    if (type === "keydown" && e.isTrusted && dialog.ui.onKey(e, dialog.root.activeElement)) e.preventDefault();
  }, true);
}

if (window.top === window) {
  chrome.runtime.onMessage.addListener((req, _sender, reply) => {
    if (req?.action !== "SHOW_DOWNLOAD_DIALOG") return false;
    showDialog(req.payload || {}).then(reply, () => {
      closeDialog();
      reply({ ok: false });
    });
    return true;
  });
}
