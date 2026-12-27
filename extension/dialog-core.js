// mDm — the download dialog, used inside pages and in its own small window
"use strict";

(function () {
  const { QUALITIES, icon, mascot, maker, groupOf, extensionOf, nameFromUrl, safeDecode, fmtBytes } = Mdm;

  const TYPES = [
    { kind: "video", label: "Video", icon: "video" },
    { kind: "audio", label: "Audio", icon: "audio" },
    { kind: "direct", label: "File", icon: "file" },
  ];

  const send = (message) => {
    try {
      return Promise.resolve(chrome.runtime.sendMessage(message)).catch(() => null);
    } catch {
      return Promise.resolve(null); // the extension was updated meanwhile
    }
  };

  function hostOf(url) {
    try {
      return new URL(url).hostname.replace(/^www\./, "") || "Magnet link";
    } catch {
      return url;
    }
  }

  function createDialog({ doc = document, params = {}, onClose = () => {} }) {
    const h = maker(doc);
    const url = String(params.url || "");
    const torrent = /^magnet:/i.test(url) || groupOf(params.filename || nameFromUrl(url)) === "magnet";
    let kind = torrent ? "" : params.kind || "";
    // What the user has chosen is not changed by what turns up later.
    let kindChosen = false;
    let nameEdited = false;
    let destroyed = false;
    let sending = false;
    let ready = false;
    let defaultDir = "";
    let had = null; // the download that is there already
    let title = params.title || "";
    let name = params.filename || (torrent ? safeDecode(/[?&]dn=([^&]*)/.exec(url)?.[1] || "").replace(/\+/g, " ") : "") || nameFromUrl(url);
    let size = Number(params.size) || 0;
    let known = QUALITIES.find((q) => q.format && q.format === params.format);

    // --- parts ----------------------------------------------------------------

    const fileIcon = h("div", { class: "file-icon" });
    const fileTitle = h("div", { class: "file-title", id: "file-title" });
    const nameInput = h("input", { id: "name", class: "field name", type: "text", spellcheck: "false", autocomplete: "off", "aria-label": "File name" });
    const sizeText = h("span", { class: "size", role: "status" });
    const copyLabel = h("span", { class: "link-text", title: url }, `${hostOf(url)}`);
    const copy = h("button", { type: "button", class: "icon-button", title: "Copy the link", "aria-label": "Copy the link" }, icon(doc, "copy"));

    const typeInputs = TYPES.map((t) => h("input", { type: "radio", name: "mdm-type", value: t.kind }));
    const types = h(
      "div",
      { class: "segments", role: "radiogroup", "aria-label": "Download as" },
      h("span", { class: "segment-mark" }),
      TYPES.map((t, i) => h("label", { class: "segment" }, typeInputs[i], icon(doc, t.icon), h("span", {}, t.label))),
    );
    const quality = h(
      "select",
      { id: "quality", class: "field", "aria-label": "Quality" },
      QUALITIES.filter((q) => q.kind === "video").map((q) => h("option", { value: q.id }, q.label)),
    );
    const typeRow = h("div", { class: "row" }, h("span", { class: "label" }, "Download as"), types);
    const qualityRow = h("div", { class: "fold" }, h("div", { class: "fold-inner" }, h("div", { class: "row" }, h("label", { class: "label", for: "quality" }, "Quality"), quality)));
    const folder = h("input", { id: "folder", class: "field", type: "text", spellcheck: "false", placeholder: "Folder from the app's settings" });
    const ask = h("input", { id: "ask", type: "checkbox", role: "switch", checked: true });
    const status = h("div", { class: "status", role: "status" }, h("span", { class: "dot" }), h("span", { class: "status-text" }, "Connecting…"));
    const show = h("button", { type: "button", class: "button", hidden: true }, "Show in folder");
    const cancel = h("button", { type: "button", class: "button ghost" }, "Cancel");
    const later = h("button", { type: "button", class: "button", title: "Add it without starting" }, "Later");
    const startText = h("span", {}, "Download");
    const start = h("button", { type: "button", class: "button primary" }, icon(doc, "download"), startText);
    const close = h("button", { type: "button", class: "icon-button", title: "Close", "aria-label": "Close" }, icon(doc, "close"));

    const panel = h(
      "div",
      { class: "dialog", role: "dialog", "aria-modal": "true", "aria-label": "Download with mDm", tabindex: "-1" },
      h("header", {}, mascot(doc), h("h1", {}, "Download with mDm"), close),
      h(
        "main",
        {},
        h("div", { class: "file" }, fileIcon, h("div", { class: "file-text" }, fileTitle, nameInput, h("div", { class: "link" }, copyLabel, sizeText)), copy),
        typeRow,
        qualityRow,
        h("div", { class: "row" }, h("label", { class: "label", for: "folder" }, "Save to"), folder),
        h("label", { class: "row switch-row", for: "ask" }, h("span", {}, "Ask before every download"), h("span", { class: "switch" }, ask, h("span", { class: "knob" }))),
      ),
      h("footer", {}, status, cancel, show, later, start),
    );

    // --- state to screen --------------------------------------------------------

    const isFile = () => kind === "direct";

    function draw() {
      const at = TYPES.findIndex((t) => t.kind === kind);
      typeInputs.forEach((input, i) => (input.checked = i === at));
      types.style.setProperty("--at", Math.max(at, 0));
      types.classList.toggle("undecided", at < 0);
      typeRow.hidden = torrent;
      qualityRow.classList.toggle("open", kind === "video");
      quality.disabled = kind !== "video";
      nameInput.hidden = !isFile();
      fileTitle.hidden = isFile();
      // For media, the page's title; the app names the file after the video.
      fileTitle.textContent = title || name || hostOf(url);
      if (!nameEdited) nameInput.value = extensionOf(name) || !title ? name : "";
      nameInput.placeholder = "Name from the server";
      const group = torrent ? "magnet" : isFile() ? groupOf(nameInput.value) || "file" : kind || groupOf(name) || "download";
      fileIcon.replaceChildren(icon(doc, group));
    }

    function drawSize(text) {
      sizeText.textContent = text;
      sizeText.classList.toggle("waiting", text === "Checking size…");
    }

    function say(state, text) {
      status.className = `status ${state}`;
      status.lastChild.textContent = text;
      status.title = text;
    }

    /// Without a download: back to normal, since something else was chosen.
    function drawKnown(known, text) {
      if (!known && !had) return;
      had = known;
      later.hidden = !!known;
      show.hidden = !known?.finished;
      start.hidden = !!known && !known.finished;
      cancel.textContent = known ? "Close" : "Cancel";
      startText.textContent = known ? "Download again" : "Download";
      if (known) say("", text);
      else say(ready ? "good" : "bad", ready ? "Ready" : "mDm is not running. Please start it.");
    }

    const chosen = () => (kind === "video" ? QUALITIES.find((q) => q.id === quality.value) : null);

    let probe = 0;
    async function probeSize() {
      if (torrent) return drawSize("Torrent");
      if (size && isFile()) return drawSize(fmtBytes(size));
      const mine = ++probe;
      drawSize("Checking size…");
      const res = await send({ action: "PROBE_MEDIA_SIZE", url, kind, format: chosen()?.format || "" });
      if (destroyed || mine !== probe) return;
      if (res?.title && !title) title = res.title;
      if (res?.filename && !nameEdited && !extensionOf(name)) name = res.filename;
      if (!kind && !kindChosen) kind = res?.kind || "video";
      if (res?.size && isFile()) size = res.size;
      drawSize(res?.size ? `${res.approx ? "about " : ""}${fmtBytes(res.size)}` : "Size unknown");
      draw();
    }

    // The app may be started while the dialog waits.
    let timer = 0;
    async function checkStatus() {
      const res = await send({ action: "CHECK_STATUS" });
      if (destroyed) return;
      const was = ready;
      ready = !!res?.connected;
      if (ready !== was || !ready) say(ready ? "good" : "bad", ready ? "Ready" : "mDm is not running. Please start it.");
      start.disabled = later.disabled = !ready || sending;
      if (ready && !was) {
        const cfg = await send({ action: "GET_CONFIG" });
        if (destroyed) return;
        defaultDir = cfg?.config?.output_dir || "";
        if (!folder.value) folder.value = defaultDir;
      }
      timer = setTimeout(checkStatus, ready ? 10000 : 1500);
    }

    async function submit(paused) {
      if (destroyed || sending || !ready || (had && !had.finished)) return;
      sending = true;
      start.disabled = later.disabled = true;
      startText.textContent = paused ? "Download" : "Adding…";
      let title = nameInput.value.trim();
      const ending = extensionOf(name);
      // Typing a new name should not cost the file its type.
      if (isFile() && nameEdited && title && ending && !extensionOf(title)) title += `.${ending}`;
      const dir = folder.value.trim();
      const res = await send({
        action: "SEND_TO_MDM",
        payload: {
          url,
          kind: kind || undefined,
          format: chosen()?.format || undefined,
          title: (isFile() ? title : fileTitle.textContent) || undefined,
          named: isFile() && nameEdited,
          output_dir: dir && dir !== defaultDir ? dir : undefined,
          downloadLater: paused,
          check: !had,
        },
      });
      sending = false;
      if (destroyed) return;
      if (res?.ok) return onClose((isFile() && title) || fileTitle.textContent);
      startText.textContent = had ? "Download again" : "Download";
      start.disabled = later.disabled = !ready;
      if (res?.duplicate) return drawKnown(res.duplicate, res.error);
      say("bad", res?.error || "The extension was updated. Please reload this page.");
    }

    async function copyLink() {
      let ok = true;
      try {
        await navigator.clipboard.writeText(url);
      } catch {
        // Not allowed in this page: the old way.
        const area = h("textarea", { readonly: true, style: "position:fixed;opacity:0" });
        area.value = url;
        panel.appendChild(area);
        area.select();
        ok = doc.execCommand("copy");
        area.remove();
        copy.focus();
      }
      if (destroyed || !ok) return;
      copy.replaceChildren(icon(doc, "check"));
      setTimeout(() => copy.replaceChildren(icon(doc, "copy")), 1400);
    }

    /// Returns true when the key was for the dialog itself.
    function onKey(e, active) {
      if (e.key === "Escape") {
        onClose();
        return true;
      }
      if (e.key === "Tab") {
        const items = [...panel.querySelectorAll("input, select, button")].filter(
          (el) => !el.disabled && el.getClientRects().length && (el.type !== "radio" || el.checked),
        );
        const at = items.indexOf(active);
        if (e.shiftKey ? at <= 0 : at === items.length - 1) {
          items.at(e.shiftKey ? -1 : 0)?.focus();
          return true;
        }
        return false;
      }
      if (e.key === "Enter" && !e.isComposing && active?.tagName !== "BUTTON") {
        submit(false);
        return true;
      }
      return false;
    }

    typeInputs.forEach((input) =>
      input.addEventListener("change", () => {
        kind = input.value;
        kindChosen = true;
        drawKnown(null);
        draw();
        probeSize();
      }),
    );
    quality.addEventListener("change", () => {
      drawKnown(null);
      probeSize();
    });
    nameInput.addEventListener("input", () => {
      nameEdited = true;
      fileIcon.replaceChildren(icon(doc, groupOf(nameInput.value) || "file"));
    });
    ask.addEventListener("change", () => {
      chrome.storage.sync.set({ showDownloadDialog: ask.checked }).catch(() => {});
    });
    copy.addEventListener("click", copyLink);
    start.addEventListener("click", () => submit(false));
    later.addEventListener("click", () => submit(true));
    show.addEventListener("click", async () => {
      const res = await send({ action: "SHOW_FILE", id: had.id });
      if (destroyed) return;
      if (res?.ok) onClose();
      else say("bad", res?.error || "mDm did not answer.");
    });
    cancel.addEventListener("click", () => onClose());
    close.addEventListener("click", () => onClose());

    if (known) quality.value = known.id;
    start.disabled = later.disabled = true;
    draw();
    probeSize();
    checkStatus();

    return {
      panel,
      onKey,
      destroy() {
        destroyed = true;
        clearTimeout(timer);
      },
    };
  }

  globalThis.MdmDialog = { create: createDialog };
})();
