"use strict";

async function waitForBackgroundFrame(view) {
  if (view.getBounds().x >= 0) return;
  const contents = view.webContents;
  contents.backgroundThrottling = false;
  let timeout;
  try {
    await Promise.race([
      contents.executeJavaScript("new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(() => resolve(null))))"),
      new Promise((_, reject) => { timeout = setTimeout(() => reject(new Error("The background page did not render in time.")), 3_000); }),
    ]);
  } finally {
    clearTimeout(timeout);
  }
}

async function focusedEditableBounds(contents) {
  const bounds = await contents.executeJavaScript(`(() => {
    let node = document.activeElement;
    let x = 0, y = 0;
    while (node?.shadowRoot?.activeElement || node?.tagName === "IFRAME") {
      if (node.shadowRoot?.activeElement) {
        node = node.shadowRoot.activeElement;
      } else {
        const doc = node.contentDocument;
        if (!doc) return null;
        const frame = node.getBoundingClientRect();
        x += frame.left + node.clientLeft;
        y += frame.top + node.clientTop;
        node = doc.activeElement;
      }
    }
    if (!node || !(node.isContentEditable || node.tagName === "TEXTAREA"
      || node.tagName === "INPUT" && !["hidden", "button", "submit", "reset",
        "checkbox", "radio", "file", "image"].includes(node.type))) return null;
    const rect = node.getBoundingClientRect();
    return { x: x + rect.left, y: y + rect.top, width: rect.width, height: rect.height };
  })()`);
  if (!bounds || !Object.values(bounds).every(Number.isFinite)) return null;
  const zoom = contents.getZoomFactor();
  return Object.fromEntries(Object.entries(bounds).map(([key, value]) => [key, value * zoom]));
}

module.exports = { focusedEditableBounds, waitForBackgroundFrame };
