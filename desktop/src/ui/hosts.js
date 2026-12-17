"use strict";

// Host data is only ever set as textContent.
const api = window.xkodr;
const $ = (id) => document.getElementById(id);
const pairingOnly = api.platform === "darwin" && new URLSearchParams(location.search).has("pairing");
let defaultSSHAgentSocket = "";
if (pairingOnly) document.body.classList.add("pairing-only");
if (api.platform === "darwin") $("local-section").firstElementChild.textContent = "THIS MAC";
api.invoke("sshAgentSocket").then((value) => {
  if (typeof value !== "string") return;
  defaultSSHAgentSocket = value;
  if (pairingOnly && !$("ssh-agent-socket").value) {
    $("ssh-agent-socket").value = value;
    if (value) $("ssh-identities-only").checked = false;
  }
});
const icons = {
  scanning: null,
  empty: '<svg viewBox="0 0 24 24" aria-hidden="true"><path d="M8.5 8.5a5 5 0 0 0 0 7M15.5 8.5a5 5 0 0 1 0 7M5.6 5.6a9 9 0 0 0 0 12.8M18.4 5.6a9 9 0 0 1 0 12.8"/><circle cx="12" cy="12" r="1"/></svg>',
  done: '<svg viewBox="0 0 24 24" aria-hidden="true"><circle cx="12" cy="12" r="9"/><path d="m8 12 3 3 5-6"/></svg>',
};
let localHost = null;
let discovery = { hosts: [], scanning: true, status: "Checking paired hosts…" };

function hostRow(host) {
  const row = $("host-row").content.firstElementChild.cloneNode(true);
  row.querySelector(".name").textContent = displayHostName(host.hostname);
  row.querySelector(".url").textContent = host === localHost ? "No setup required" : host.url;
  row.querySelector(".route").textContent = host.route === "bridge" ? "Bridge" : "Direct";
  row.addEventListener("click", () => api.invoke("select", host.url));
  return row;
}

function statusRow() {
  const row = $("status-row").content.firstElementChild.cloneNode(true);
  const icon = row.querySelector(".icon");
  if (discovery.scanning) {
    const spinner = document.createElement("span");
    spinner.className = "spinner";
    icon.append(spinner);
  } else {
    icon.innerHTML = discovery.hosts.length ? icons.done : icons.empty;
  }
  row.querySelector(".title").textContent = discovery.scanning ? "Checking paired hosts"
    : discovery.hosts.length ? "Hosts checked" : "No paired hosts available";
  row.querySelector(".detail").textContent = discovery.status;
  return row;
}

function render() {
  const local = $("local-section");
  local.hidden = !localHost;
  local.replaceChildren(local.firstElementChild, ...(localHost ? [hostRow(localHost)] : []));
  const available = $("available");
  available.replaceChildren(available.firstElementChild, ...discovery.hosts.map(hostRow), statusRow());
}

api.on("discovery", (snapshot) => {
  discovery = snapshot;
  render();
});

$("refresh").addEventListener("click", async () => {
  localHost = await api.invoke("refresh");
  render();
});

let unpairing = false;
let selectedPairing = null;

async function renderPairings() {
  const result = await api.invoke("pairings");
  const list = $("saved-pairings");
  list.replaceChildren();
  if (result.error || !result.hosts.length) {
    list.textContent = result.error ?? "No saved pairings.";
    return;
  }
  for (const host of result.hosts) {
    const row = document.createElement("div");
    row.className = "saved-pairing";
    const label = document.createElement("div");
    label.className = "grow";
    const name = document.createElement("h2");
    name.textContent = displayHostName(host.hostname);
    const routes = document.createElement("p");
    routes.className = "secondary caption";
    routes.textContent = host.origins.join("\n");
    const access = document.createElement("label");
    const accessControl = document.createElement("input");
    accessControl.type = "checkbox";
    accessControl.checked = host.reverseAgentAccess === true;
    accessControl.disabled = unpairing;
    accessControl.addEventListener("change", async () => {
      const enabled = accessControl.checked;
      accessControl.disabled = true;
      $("unpair-status").textContent = "Updating agent access…";
      $("unpair-status").hidden = false;
      try {
        const result = await api.invoke("setReverseAgentAccess", host.origin, enabled);
        if (result.error) {
          accessControl.checked = !enabled;
          accessControl.disabled = false;
          $("unpair-status").textContent = result.error;
        } else {
          $("unpair-status").textContent = result.warning
            ?? (result.enabled ? "Reciprocal agent access enabled." : "Reciprocal agent access disabled.");
          await renderPairings();
        }
      } catch (error) {
        accessControl.checked = !enabled;
        accessControl.disabled = false;
        $("unpair-status").textContent = error.message;
      }
    });
    access.append(accessControl, document.createTextNode(" Allow incoming agent sessions"));
    label.append(name, routes);
    if (!host.bridgeOnly) label.append(access);
    const button = document.createElement("button");
    button.type = "button";
    button.className = "destructive";
    button.textContent = "Unpair…";
    button.addEventListener("click", () => {
      selectedPairing = host;
      $("saved-pairings").hidden = true;
      $("unpair-title").textContent = `Unpair ${displayHostName(host.hostname)}?`;
      $("unpair-confirmation").hidden = false;
      $("unpair-status").hidden = true;
      $("unpair-cancel").focus();
    });
    row.append(label, button);
    list.append(row);
  }
}

$("manage-hosts").addEventListener("click", async () => {
  $("saved-pairings").hidden = false;
  $("unpair-confirmation").hidden = true;
  $("unpair-status").hidden = true;
  await renderPairings();
  $("manage-pairings").showModal();
});
$("manage-close").addEventListener("click", () => $("manage-pairings").close());
$("manage-pairings").addEventListener("cancel", (event) => {
  if (unpairing) event.preventDefault();
});
$("unpair-cancel").addEventListener("click", () => {
  selectedPairing = null;
  $("unpair-confirmation").hidden = true;
  $("saved-pairings").hidden = false;
});
$("unpair-confirm").addEventListener("click", async () => {
  if (!selectedPairing || unpairing) return;
  unpairing = true;
  for (const id of ["unpair-confirm", "unpair-cancel", "manage-close"]) $(id).disabled = true;
  $("unpair-status").textContent = "Unpairing…";
  $("unpair-status").hidden = false;
  const result = await api.invoke("unpair", selectedPairing.origin);
  unpairing = false;
  for (const id of ["unpair-confirm", "unpair-cancel", "manage-close"]) $(id).disabled = false;
  $("unpair-status").textContent = result.error ?? result.warning ?? "Host unpaired.";
  if (!result.error) {
    selectedPairing = null;
    $("unpair-confirmation").hidden = true;
    $("saved-pairings").hidden = false;
    await renderPairings();
  }
});

$("address").addEventListener("input", () => {
  $("connect-button").disabled = !$("address").value.trim();
  $("invalid-address").hidden = true;
});

$("connect").addEventListener("submit", async (event) => {
  event.preventDefault();
  if (!$("address").value.trim()) return;
  $("invalid-address").hidden = await api.invoke("connect", $("address").value);
});

// Pair a host: 0 instructions, 1 paste, 2 compare, 3 paired.
const wizard = { step: 0, preview: null, url: null, working: false, failure: null };

function renderWizard() {
  const { step } = wizard;
  for (const panel of document.querySelectorAll("[data-step]")) panel.hidden = Number(panel.dataset.step) !== step;
  $("pairing-step").textContent = step === 3 ? "Pairing complete" : `Step ${step + 1} of 3`;
  $("invalid-invitation").hidden = step !== 1 || !$("invitation").value || Boolean(wizard.preview);
  $("preview-origin").textContent = wizard.preview?.origin ?? "";
  $("preview-fingerprint").textContent = wizard.preview?.fingerprint ?? "";
  $("ssh-client-settings").hidden = wizard.step !== 2 || wizard.preview?.route !== "ssh";
  for (const id of ["reverse-agent-access-row", "reverse-agent-access-note"]) {
    $(id).hidden = wizard.preview?.route === "bridge";
  }
  $("ssh-preview-target").textContent = wizard.preview?.ssh?.destination ?? "";
  $("paired-origin").textContent = wizard.url ? new URL(wizard.url).origin : "";
  if (wizard.step === 3) $("ssh-password").value = "";
  $("pairing-failure").hidden = !wizard.failure;
  $("pairing-failure").firstElementChild.textContent = wizard.failure ?? "";
  $("pairing-failure-help").textContent = wizard.preview?.route === "ssh"
    ? "Check that the SSH server is reachable, the destination and port are correct, the SSH key or agent can authenticate, and the server key is trusted in known_hosts. If the invitation expired or was already used, create another on the trusted computer and paste it here."
    : "For a direct connection, check that both devices are on the same network and LAN HTTPS is enabled. For a bridge connection, check the host’s bridge connector. If the invitation expired or was already used, create another on the trusted computer and paste it here.";
  $("pairing-cancel").hidden = step === 3;
  $("pairing-back").hidden = step === 0 || step === 3;
  $("pairing-cancel").disabled = wizard.working;
  $("pairing-back").disabled = wizard.working;
  $("pairing-working").hidden = !wizard.working;
  const next = $("pairing-next");
  next.textContent = ["I have an invitation", "Verify host", "Pair this device", "Connect to host"][step];
  next.disabled = (step === 1 && !wizard.preview) || (step === 2 && (!$("verified").checked || wizard.working));
}

$("pair-host").addEventListener("click", () => {
  if (api.platform === "darwin") {
    api.invoke("openPairing");
    return;
  }
  Object.assign(wizard, { step: 0, preview: null, url: null, working: false, failure: null });
  $("invitation").value = "";
  $("ssh-password").value = "";
  $("ssh-identity-file").value = "";
  $("ssh-known-hosts").value = "";
  $("ssh-agent-socket").value = defaultSSHAgentSocket;
  $("ssh-identities-only").checked = !defaultSSHAgentSocket;
  $("verified").checked = false;
  $("reverse-agent-access").checked = false;
  renderWizard();
  $("pairing").showModal();
});

$("pairing").addEventListener("cancel", (event) => {
  if (wizard.working || wizard.step === 3) event.preventDefault();
});

$("pairing").addEventListener("close", () => {
  $("invitation").value = "";
  wizard.preview = null;
  api.invoke("pairingClosed");
});

$("pairing-cancel").addEventListener("click", () => $("pairing").close());

$("pairing-back").addEventListener("click", () => {
  wizard.step -= 1;
  wizard.failure = null;
  $("verified").checked = false;
  renderWizard();
});

$("invitation").addEventListener("input", async () => {
  const text = $("invitation").value;
  wizard.failure = null;
  $("verified").checked = false;
  const preview = text ? await api.invoke("previewInvitation", text) : null;
  if ($("invitation").value !== text) return;
  wizard.preview = preview && !preview.error ? preview : null;
  renderWizard();
});

$("verified").addEventListener("change", renderWizard);
$("ssh-agent-socket").addEventListener("input", () => {
  if ($("ssh-agent-socket").value.trim()) $("ssh-identities-only").checked = false;
});

$("pairing-next").addEventListener("click", async () => {
  if (wizard.step < 2) {
    wizard.step += 1;
  } else if (wizard.step === 2) {
    wizard.working = true;
    wizard.failure = null;
    renderWizard();
    const result = await api.invoke("pair", $("invitation").value, {
      password: $("ssh-password").value,
      identityFile: $("ssh-identity-file").value,
      knownHostsFile: $("ssh-known-hosts").value,
      agentPath: $("ssh-agent-socket").value,
      identitiesOnly: $("ssh-identities-only").checked,
    }, wizard.preview?.route !== "bridge" && $("reverse-agent-access").checked);
    wizard.working = false;
    if (result.error) {
      wizard.failure = result.error;
    } else {
      wizard.url = result.url;
      wizard.step = 3;
      $("invitation").value = "";
    }
  } else {
    const url = wizard.url;
    if (!pairingOnly) $("pairing").close();
    api.invoke("select", url);
    return;
  }
  renderWizard();
});

if (pairingOnly) {
  document.title = "Pair a host";
  renderWizard();
  $("pairing").showModal();
} else {
  api.invoke("state").then((value) => {
    localHost = value.localHost;
    discovery = value.discovery;
    render();
  });
  api.invoke("refresh").then((value) => {
    localHost = value;
    render();
  });
}
let localHostPolls = 0;
const localHostPoll = setInterval(async () => {
  if (localHost || ++localHostPolls > 30) {
    clearInterval(localHostPoll);
    return;
  }
  localHost = await api.invoke("localHost");
  if (localHost) render();
}, 1000);
