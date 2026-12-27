// mDm — used by the service worker, the page script, the dialog and the popup
"use strict";

(function (scope) {
  const DEFAULT_EXTENSIONS =
    "EXE ZIP RAR 7Z ISO TAR GZ BZ2 XZ MP4 MKV AVI MOV WEBM FLV TS MP3 FLAC WAV M4A AAC OGG OPUS PDF DOC DOCX XLS XLSX PPT PPTX APK DEB RPM DMG MSI APPIMAGE TORRENT";

  /// All settings that are the same on every computer of the user.
  const DEFAULTS = {
    interceptDownloads: true,
    showDownloadDialog: true,
    videoButton: true,
    hiddenSites: [],
    captureExtensions: DEFAULT_EXTENSIONS,
  };

  const GROUPS = {
    video: "mp4 mkv webm avi mov flv ts m4v wmv mpg mpeg 3gp ogv m3u8 mpd",
    audio: "mp3 flac wav m4a aac ogg opus wma aiff",
    archive: "zip rar 7z tar gz bz2 xz zst tgz iso img dmg exe msi apk deb rpm appimage pkg bin jar cab",
    document: "pdf doc docx xls xlsx csv ppt pptx odt ods odp rtf txt epub mobi",
    magnet: "torrent",
  };
  const GROUP_OF = new Map(
    Object.entries(GROUPS).flatMap(([group, list]) => list.split(" ").map((ext) => [ext, group])),
  );

  /// `format` is a yt-dlp selector; the app chooses when there is none.
  const QUALITIES = [
    { id: "best", label: "Best quality", kind: "video" },
    ...[2160, 1080, 720, 480].map((h) => ({
      id: String(h),
      label: h === 2160 ? "4K (2160p)" : `${h}p`,
      kind: "video",
      format: `bv*[height<=${h}]+ba/b[height<=${h}]/b`,
    })),
    { id: "audio", label: "Audio only", kind: "audio" },
  ];

  // Pages whose links are videos and never files.
  const MEDIA_SITES = [
    "youtube.com", "youtu.be", "twitter.com", "x.com", "reddit.com", "tiktok.com", "vimeo.com",
    "twitch.tv", "instagram.com", "facebook.com", "dailymotion.com", "soundcloud.com", "bilibili.com",
  ];

  function onSite(host, sites) {
    const name = String(host || "").toLowerCase();
    return sites.some((site) => name === site || name.endsWith("." + site));
  }

  function isMediaSite(url) {
    try {
      return onSite(new URL(url).hostname, MEDIA_SITES);
    } catch {
      return false;
    }
  }

  function parseExtensions(text) {
    const list = String(text || DEFAULT_EXTENSIONS).toLowerCase().split(/[\s.,;]+/).filter(Boolean);
    return new Set(list.length ? list : DEFAULT_EXTENSIONS.toLowerCase().split(" "));
  }

  function safeDecode(text) {
    try {
      return decodeURIComponent(text);
    } catch {
      return text;
    }
  }

  /// The last part of the address, readable; "" when there is none.
  function nameFromUrl(url) {
    try {
      return safeDecode(new URL(url).pathname.split("/").pop() || "");
    } catch {
      return "";
    }
  }

  /// "zip" for "a.zip"; "" without one.
  function extensionOf(name) {
    const m = /\.([a-z0-9]{1,8})$/i.exec(String(name || "").trim());
    return m ? m[1].toLowerCase() : "";
  }

  /// Only endings that are known: "Mr. Robot" is not a file of type "Robot".
  function groupOf(name) {
    return GROUP_OF.get(extensionOf(name)) || "";
  }

  function fmtBytes(n) {
    let v = Number(n);
    if (!(v > 0)) return "";
    const units = ["B", "KB", "MB", "GB", "TB"];
    let u = 0;
    while (v >= 1024 && u < units.length - 1) {
      v /= 1024;
      u += 1;
    }
    return `${v.toFixed(v >= 100 || u === 0 ? 0 : 1)} ${units[u]}`;
  }

  // --- pictures -------------------------------------------------------------
  // The same line icons as in the app. Built as nodes, because pages with
  // Trusted Types refuse HTML text.

  const ICONS = {
    download: "M12 4v10m-4.5-4 4.5 4.5L16.5 10M5 19.5h14",
    video: "M6.5 5h11a3 3 0 0 1 3 3v8a3 3 0 0 1-3 3h-11a3 3 0 0 1-3-3V8a3 3 0 0 1 3-3zM10.5 9.2 14.8 12l-4.3 2.8z",
    audio: "M4.5 14a7.5 7.5 0 0 1 15 0M5.7 13.5a2.2 2.2 0 0 1 2.2 2.2v2.1a2.2 2.2 0 0 1-4.4 0v-2.1a2.2 2.2 0 0 1 2.2-2.2zM18.3 13.5a2.2 2.2 0 0 1 2.2 2.2v2.1a2.2 2.2 0 0 1-4.4 0v-2.1a2.2 2.2 0 0 1 2.2-2.2z",
    archive: "M5 4h14a1.5 1.5 0 0 1 1.5 1.5v2A1.5 1.5 0 0 1 19 9H5a1.5 1.5 0 0 1-1.5-1.5v-2A1.5 1.5 0 0 1 5 4zM5 9v9.5A1.5 1.5 0 0 0 6.5 20h11a1.5 1.5 0 0 0 1.5-1.5V9M10 13h4",
    document: "M6 3.5h7.5L19 9v11.5H6zM13.5 3.7V9H19M9 13h6M9 16.5h4",
    file: "M6 3.5h7.5L19 9v11.5H6zM13.5 3.7V9H19",
    magnet: "M4.5 4v8a7.5 7.5 0 0 0 15 0V4h-5v8a2.5 2.5 0 0 1-5 0V4zM4.5 8.5h5M14.5 8.5h5",
    close: "M6 6l12 12M18 6 6 18",
    check: "M20 6.5 9.5 17 4 11.5",
    alert: "M12 3a9 9 0 1 1 0 18 9 9 0 0 1 0-18zM12 7.5V13M12 16.3v.01",
    copy: "M11 8.5h7a2.5 2.5 0 0 1 2.5 2.5v7a2.5 2.5 0 0 1-2.5 2.5h-7A2.5 2.5 0 0 1 8.5 18v-7A2.5 2.5 0 0 1 11 8.5zM15.5 8.5V6A2.5 2.5 0 0 0 13 3.5H6A2.5 2.5 0 0 0 3.5 6v7A2.5 2.5 0 0 0 6 15.5h2.5",
    chevron: "M6 9.5l6 6 6-6",
  };

  function icon(doc, name) {
    const ns = "http://www.w3.org/2000/svg";
    const svg = doc.createElementNS(ns, "svg");
    svg.setAttribute("viewBox", "0 0 24 24");
    svg.setAttribute("class", `mdm-icon mdm-icon-${name}`);
    svg.setAttribute("aria-hidden", "true");
    const path = doc.createElementNS(ns, "path");
    path.setAttribute("d", ICONS[name] || ICONS.file);
    svg.appendChild(path);
    return svg;
  }

  function mascot(doc) {
    const ns = "http://www.w3.org/2000/svg";
    const node = (tag, attrs) => {
      const el = doc.createElementNS(ns, tag);
      for (const [key, value] of Object.entries(attrs)) el.setAttribute(key, value);
      return el;
    };
    const svg = node("svg", { viewBox: "16 18 88 88", class: "mdm-mascot", "aria-hidden": "true" });
    svg.append(
      node("circle", { cx: 60, cy: 62, r: 44, fill: "#e8934a" }),
      node("circle", { cx: 46, cy: 44, r: 6.5, fill: "#141820" }),
      node("circle", { cx: 74, cy: 44, r: 6.5, fill: "#141820" }),
      node("circle", { cx: 48, cy: 42, r: 2, fill: "#fff" }),
      node("circle", { cx: 76, cy: 42, r: 2, fill: "#fff" }),
      node("path", { d: "M47 57q13 9 26 0", stroke: "#141820", "stroke-width": 4.5, "stroke-linecap": "round", fill: "none" }),
      node("path", { d: "M54.5 75.5a5.5 5.5 0 0 1 11 0V80H78L60 97 42 80h12.5z", fill: "#141820" }),
    );
    return svg;
  }

  // --- the accent colour of the app --------------------------------------------
  // The same rules as in the app: fills are exactly the chosen colour, text in
  // it moves towards black or white until it can be read.

  const parseHex = (text) => {
    const hex = /^#([0-9a-f]{6})$/i.exec(String(text || "").replace(/^#(.)(.)(.)$/, "#$1$1$2$2$3$3"))?.[1];
    return hex ? [0, 2, 4].map((i) => parseInt(hex.slice(i, i + 2), 16)) : null;
  };
  const toHex = (rgb) => "#" + rgb.map((v) => v.toString(16).padStart(2, "0")).join("");

  function luminance(rgb) {
    const [r, g, b] = rgb.map((v) => (v / 255 <= 0.04045 ? v / 255 / 12.92 : ((v / 255 + 0.055) / 1.055) ** 2.4));
    return 0.2126 * r + 0.7152 * g + 0.0722 * b;
  }

  function contrast(a, b) {
    const [low, high] = [luminance(a), luminance(b)].sort((x, y) => x - y);
    return (high + 0.05) / (low + 0.05);
  }

  function readable(rgb, background) {
    const end = luminance(background) > 0.4 ? 0 : 255;
    for (let i = 0; i < 20; i += 1) {
      const mixed = rgb.map((v) => Math.round(v + ((end - v) * i) / 20));
      if (contrast(mixed, background) >= 4.5) return mixed;
    }
    return [end, end, end];
  }

  /// To stand behind dialog.css, popup.css or content.css; "" if it is no colour.
  function accentCss(color) {
    const accent = parseHex(color);
    if (!accent) return "";
    const ink = [0x14, 0x18, 0x20];
    const white = [255, 255, 255];
    // The backgrounds with the least contrast that text is put on.
    const onDark = toHex(readable(accent, [0x24, 0x2b, 0x37]));
    const onLight = toHex(readable(accent, [0xe8, 0xed, 0xf3]));
    const onAccent = toHex(contrast(ink, accent) >= contrast(white, accent) ? ink : white);
    return `
:host, :root { --accent: ${toHex(accent)}; --accent-text: ${onDark}; --accent-on-dark: ${onDark}; --on-accent: ${onAccent}; }
@media (prefers-color-scheme: light) { :host, :root { --accent-text: ${onLight}; } }
`;
  }

  /// For the extension's own windows: the last known colour at once, then the app's.
  async function useAccent(doc) {
    const style = doc.head.appendChild(doc.createElement("style"));
    const { accent } = await chrome.storage.local.get("accent");
    style.textContent = accentCss(accent);
    const res = await chrome.runtime.sendMessage({ action: "GET_ACCENT" }).catch(() => null);
    if (res?.accent) style.textContent = accentCss(res.accent);
  }

  /// el("button", { class: "x", onclick: fn }, "text", child)
  function maker(doc) {
    return (tag, attrs, ...children) => {
      const el = doc.createElement(tag);
      for (const [key, value] of Object.entries(attrs || {})) {
        if (value === false || value == null) continue;
        if (key.startsWith("on")) el.addEventListener(key.slice(2), value);
        else el.setAttribute(key, value === true ? "" : String(value));
      }
      el.append(...children.flat().filter((c) => c != null));
      return el;
    };
  }

  scope.Mdm = {
    DEFAULTS, DEFAULT_EXTENSIONS, QUALITIES, onSite, isMediaSite, parseExtensions, safeDecode,
    nameFromUrl, extensionOf, groupOf, fmtBytes, icon, mascot, maker, accentCss, useAccent,
  };
})(globalThis);
