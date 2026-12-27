// mDm — the dialog in a window of its own, for pages that allow no scripts
"use strict";

Mdm.useAccent(document);
const params = Object.fromEntries(new URLSearchParams(location.search));
const dialog = MdmDialog.create({ params, onClose: () => window.close() });
document.body.append(dialog.panel);
dialog.panel.focus();

window.addEventListener("keydown", (e) => {
  if (dialog.onKey(e, document.activeElement)) e.preventDefault();
});
