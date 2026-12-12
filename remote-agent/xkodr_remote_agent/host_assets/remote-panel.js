"use strict";

// Viewer for a website panel that a desktop app renders on behalf of a session.
// Frames are streamed through the host as screenshots; input goes back through
// the same host endpoint. It is always labeled as a remote panel.
window.XkodrRemotePanel = class {
  constructor(panel, send) {
    this.panelId = panel.panelId;
    this.send = (command, args = {}) => send(command, { panelId: this.panelId, ...args });
    this.size = { width: 1, height: 1 };
    this.busy = false;
    this.stopped = false;
    this.element = document.createElement("div");
    this.element.className = "plugin-panel-frame website-panel remote-panel";

    const banner = document.createElement("div");
    banner.className = "remote-panel-banner";
    banner.setAttribute("role", "status");
    banner.textContent = "Remote panel · rendered on another device and streamed here";

    const toolbar = document.createElement("form");
    toolbar.className = "website-toolbar";
    const button = (label, text, action) => {
      const control = document.createElement("button");
      control.type = "button";
      control.title = label;
      control.setAttribute("aria-label", label);
      control.textContent = text;
      control.addEventListener("click", () => this.act(action));
      toolbar.append(control);
      return control;
    };
    this.back = button("Back", "←", () => this.send("back"));
    this.forward = button("Forward", "→", () => this.send("forward"));
    button("Reload remote page", "↻", () => this.send("reload"));
    this.address = document.createElement("input");
    this.address.type = "text";
    this.address.setAttribute("aria-label", "Remote website address");
    this.address.autocomplete = "off";
    toolbar.append(this.address);
    toolbar.addEventListener("submit", (event) => {
      event.preventDefault();
      this.act(() => this.send("navigate", { url: this.address.value }));
    });

    this.error = document.createElement("div");
    this.error.className = "website-error";
    this.error.hidden = true;

    this.screen = document.createElement("img");
    this.screen.className = "remote-panel-screen";
    this.screen.alt = "Remote page";
    this.screen.tabIndex = 0;
    this.screen.draggable = false;
    this.bindScreen();

    const keys = document.createElement("form");
    keys.className = "remote-panel-keys";
    this.text = document.createElement("input");
    this.text.type = "text";
    this.text.placeholder = "Type into the remote page";
    this.text.setAttribute("aria-label", "Text to type into the remote page");
    this.text.autocomplete = "off";
    this.text.autocapitalize = "off";
    keys.append(this.text);
    const key = (label, name) => {
      const control = document.createElement("button");
      control.type = "button";
      control.textContent = label;
      control.title = `Send ${name}`;
      control.addEventListener("click", () => this.act(() => this.send("key", { key: name })));
      keys.append(control);
    };
    key("⏎", "Enter");
    key("⇥", "Tab");
    key("⌫", "Backspace");
    key("⎋", "Escape");
    keys.addEventListener("submit", (event) => {
      event.preventDefault();
      const value = this.text.value;
      if (!value) return;
      this.text.value = "";
      this.act(() => this.send("type", { text: value }));
    });

    const stage = document.createElement("div");
    stage.className = "remote-panel-stage";
    stage.append(this.screen);
    this.element.append(banner, toolbar, this.error, stage, keys);
  }

  update(panel) {
    this.title = panel.title;
    if (document.activeElement !== this.address) this.address.value = panel.url || "";
    this.error.textContent = panel.error || "";
    this.error.hidden = !panel.error;
  }

  point(event) {
    const bounds = this.screen.getBoundingClientRect();
    if (!bounds.width || !bounds.height) return null;
    return {
      x: Math.round(Math.max(0, event.clientX - bounds.left) / bounds.width * this.size.width),
      y: Math.round(Math.max(0, event.clientY - bounds.top) / bounds.height * this.size.height),
    };
  }

  bindScreen() {
    let drag = null;
    this.screen.addEventListener("pointerdown", (event) => {
      if (event.button !== 0) return;
      event.preventDefault();
      this.screen.focus();
      this.screen.setPointerCapture(event.pointerId);
      drag = { x: event.clientX, y: event.clientY, moved: false };
    });
    this.screen.addEventListener("pointermove", (event) => {
      if (!drag) return;
      const dx = drag.x - event.clientX;
      const dy = drag.y - event.clientY;
      if (!drag.moved && Math.hypot(dx, dy) < 8) return;
      drag.moved = true;
      drag.x = event.clientX;
      drag.y = event.clientY;
      const scale = this.size.width / (this.screen.getBoundingClientRect().width || 1);
      this.act(() => this.send("scroll", { x: Math.round(dx * scale), y: Math.round(dy * scale) }));
    });
    this.screen.addEventListener("pointerup", (event) => {
      const tap = drag && !drag.moved;
      drag = null;
      const point = this.point(event);
      if (tap && point) this.act(() => this.send("pointer", { event: "click", ...point }));
    });
    this.screen.addEventListener("pointercancel", () => { drag = null; });
    this.screen.addEventListener("wheel", (event) => {
      event.preventDefault();
      this.act(() => this.send("scroll", { x: Math.round(event.deltaX), y: Math.round(event.deltaY) }));
    }, { passive: false });
    const named = new Set([
      "Enter", "Tab", "Escape", "Backspace", "Delete", "ArrowUp", "ArrowDown",
      "ArrowLeft", "ArrowRight", "Home", "End", "PageUp", "PageDown",
    ]);
    this.screen.addEventListener("keydown", (event) => {
      if (event.ctrlKey || event.metaKey || event.altKey) return;
      if (named.has(event.key)) {
        event.preventDefault();
        this.act(() => this.send("key", { key: event.key }));
      } else if (event.key.length === 1 && event.key.charCodeAt(0) >= 32 && event.key.charCodeAt(0) <= 126) {
        event.preventDefault();
        this.act(() => this.send("type", { text: event.key }));
      }
    });
  }

  async act(action) {
    try {
      if (this.sizeKnown === false) throw new Error("Update the desktop app rendering this panel to use remote input.");
      await action();
      this.error.hidden = true;
    } catch (cause) {
      this.error.textContent = cause?.message || "Remote panel request failed.";
      this.error.hidden = false;
    }
    void this.frame();
  }

  async frame() {
    if (this.busy || this.stopped || !this.element.isConnected || this.element.hidden) return;
    this.busy = true;
    try {
      const shot = await this.send("screenshot", { format: "jpeg" });
      if (shot?.base64 && ["image/jpeg", "image/png"].includes(shot.mimeType)) {
        // Desktops older than this viewer omit the page size, so input cannot be mapped.
        this.sizeKnown = shot.width > 0 && shot.height > 0;
        if (this.sizeKnown) this.size = { width: shot.width, height: shot.height };
        this.screen.src = `data:${shot.mimeType};base64,${shot.base64}`;
        this.error.hidden = true;
      }
    } catch (cause) {
      this.error.textContent = cause?.message || "Remote panel frame failed.";
      this.error.hidden = false;
    } finally {
      this.busy = false;
    }
  }

  stop() {
    this.stopped = true;
  }
};
