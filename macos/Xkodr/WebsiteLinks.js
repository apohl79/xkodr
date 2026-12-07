(() => {
  document.addEventListener("click", (event) => {
    if (!event.isTrusted || event.button !== 0) return;
    const anchor = event.composedPath().find((node) => node instanceof HTMLAnchorElement);
    if (!anchor || anchor.hasAttribute("download")) return;
    let target;
    try { target = new URL(anchor.href); } catch { return; }
    if (!["http:", "https:"].includes(target.protocol)
        || target.origin === new URL(location.href).origin) return;
    event.preventDefault();
    event.stopImmediatePropagation();
    window.webkit.messageHandlers.xkodrWebsite.postMessage({
      url: target.href, external: event.metaKey || anchor.classList.contains("plugin-panel-open"),
    });
  }, true);
  document.addEventListener("contextmenu", (event) => {
    if (!event.isTrusted) return;
    const anchor = event.composedPath().find((node) => node instanceof HTMLAnchorElement);
    window.webkit.messageHandlers.xkodrWebsite.postMessage({
      kind: "contextLink", url: anchor?.href || null,
    });
  }, true);
})();
