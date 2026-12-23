"use strict";
// Access to the mDm API. The server puts the token into this page when only
// this computer can load it; otherwise the user is asked for it once.

const apiToken = (() => {
  const own = document.querySelector('meta[name="mdm-token"]')?.content;
  if (own) return own;
  let token = localStorage.getItem("mdm-token");
  if (!token) {
    token = (window.prompt("mDm access token (file api.token in the mDm data folder):") || "").trim();
    if (token) localStorage.setItem("mdm-token", token);
  }
  return token || "";
})();

/** fetch() for /api/… */
async function api(path, options = {}) {
  const headers = { ...options.headers, authorization: `Bearer ${apiToken}` };
  const res = await fetch(path, { ...options, headers });
  // A mistyped token must not stick.
  if (res.status === 401) localStorage.removeItem("mdm-token");
  return res;
}

/** Event stream; the token travels as a WebSocket subprotocol. */
function apiEvents() {
  const scheme = location.protocol === "https:" ? "wss" : "ws";
  return new WebSocket(`${scheme}://${location.host}/api/events`, ["mdm", apiToken || "none"]);
}
