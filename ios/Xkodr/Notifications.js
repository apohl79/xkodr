(() => {
  const send = (body) => window.webkit.messageHandlers.xkodrNotifications.postMessage(body);
  let hostReady = false;
  const ready = () => {
    const host = document.getElementById("host-view");
    send({
      kind: "pushReady",
      ready: Boolean(hostReady && host && !host.hidden && document.visibilityState === "visible"),
    });
  };
  const host = document.getElementById("host-view");
  if (host) new MutationObserver(ready).observe(host, { attributes: true, attributeFilter: ["hidden"] });
  document.addEventListener("visibilitychange", ready);
  window.addEventListener("xkodr-host-ready", () => {
    hostReady = true;
    ready();
  });
  const access = document.getElementById("access-view") || document.getElementById("login-view");
  if (access) {
    const hosts = document.createElement("button");
    hosts.type = "button";
    hosts.textContent = "Hosts";
    hosts.setAttribute("aria-label", "Choose another Xkodr host");
    hosts.style.cssText = "position:fixed;top:max(12px,env(safe-area-inset-top));right:12px;z-index:20;padding:8px 12px";
    hosts.addEventListener("click", () => send({ kind: "disconnect" }));
    access.append(hosts);
  }
  document.addEventListener("click", (event) => {
    if (!event.target.closest("#host-name-button, a.host-candidate")) return;
    event.preventDefault();
    event.stopImmediatePropagation();
    send({ kind: "disconnect" });
  }, true);
  window.addEventListener("xkodr-activity-notification", (event) => {
    send(event.detail);
  });
  ready();
})();
