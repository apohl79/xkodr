"use strict";

const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");

function xedocHome() {
  const override = process.env.XKODR_HOME || process.env.XEDOC_HOME;
  if (override) return override;

  const legacyHome = path.join(os.homedir(), ".xedoc");
  const xkodrHome = path.join(os.homedir(), ".xkodr");
  let legacyIsDirectory = false;
  try {
    legacyIsDirectory = fs.statSync(legacyHome).isDirectory();
  } catch (error) {
    if (error.code !== "ENOENT") throw error;
  }
  if (!legacyIsDirectory) return xkodrHome;

  try {
    fs.lstatSync(xkodrHome);
    throw new Error(
      `Both ${legacyHome} and ${xkodrHome} exist; move or merge their contents before launching Xkodr`,
    );
  } catch (error) {
    if (error.code !== "ENOENT") throw error;
  }

  const marker = path.join(legacyHome, ".xkodr-home-migration-pending");
  try {
    fs.writeFileSync(marker, "", { flag: "wx" });
  } catch (error) {
    if (error.code !== "EEXIST" || !fs.statSync(marker).isFile()) throw error;
  }
  fs.renameSync(legacyHome, xkodrHome);
  return xkodrHome;
}

module.exports = { xedocHome };
