"use strict";

const api = window.xkodr;
const $ = (id) => document.getElementById(id);
let devices = [];
let selected = null;
let working = false;

async function request(path, body = null) {
  const response = await api.invoke("request", path, body);
  if (response.error) throw new Error(response.error);
  return response.result;
}

function render() {
  const list = $("devices");
  list.replaceChildren();
  list.hidden = selected !== null;
  $("confirmation").hidden = selected === null;
  $("close").disabled = working;
  $("cancel").disabled = working;
  $("revoke").disabled = working;
  if (selected) {
    $("confirm-title").textContent = `Unpair ${selected.name}?`;
    $("confirm-fingerprint").textContent = selected.fingerprint;
    return;
  }
  if (!devices.length) list.textContent = "No paired devices.";
  for (const device of devices) {
    const row = document.createElement("div");
    row.className = "row";
    const details = document.createElement("div");
    details.className = "grow";
    const name = document.createElement("h2");
    name.textContent = device.name;
    const fingerprint = document.createElement("p");
    fingerprint.className = "mono caption selectable";
    fingerprint.textContent = device.fingerprint;
    const access = document.createElement("label");
    const checkbox = document.createElement("input");
    checkbox.type = "checkbox";
    checkbox.checked = device.agentAccess === true;
    checkbox.disabled = working;
    checkbox.addEventListener("change", () => update("device/agent-access", { fingerprint: device.fingerprint, agentAccess: checkbox.checked }));
    access.append(checkbox, document.createTextNode(" Allow incoming agent sessions"));
    details.append(name, fingerprint, access);
    const button = document.createElement("button");
    button.textContent = "Unpair…";
    button.disabled = working;
    button.addEventListener("click", () => {
      selected = device;
      $("status").hidden = true;
      render();
      $("cancel").focus();
    });
    row.append(details, button);
    list.append(row);
  }
}

async function update(path, body) {
  working = true;
  render();
  try {
    const result = await request(path, body);
    devices = result.devices;
    selected = null;
    $("status").textContent = path === "device/revoke" ? "Device unpaired." : "Agent access updated.";
  } catch (error) {
    $("status").textContent = error.message;
  }
  $("status").hidden = false;
  working = false;
  render();
}

$("cancel").addEventListener("click", () => { selected = null; render(); });
$("revoke").addEventListener("click", () => update("device/revoke", { fingerprint: selected.fingerprint }));
$("close").addEventListener("click", () => api.invoke("close"));
(async () => {
  try {
    const result = await request("device/pairing");
    if (!result.agentAccessSupported) throw new Error("Manage devices from this host’s local connection.");
    devices = result.devices;
  } catch (error) {
    $("status").textContent = error.message;
    $("status").hidden = false;
  }
  render();
})();
