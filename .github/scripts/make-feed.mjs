// Writes the updater feed (latest.json) for the signed packages in a folder.
// Reads RELEASE_VERSION, REPO and NOTES from the environment.
// Usage: node .github/scripts/make-feed.mjs <package folder> <output file>
import fs from "node:fs";
import path from "node:path";

const [dir, out] = process.argv.slice(2);
const env = (name) => {
  const value = process.env[name];
  if (!value?.trim()) throw new Error(`${name} is empty`);
  return value;
};
const version = env("RELEASE_VERSION");
const base = `https://github.com/${env("REPO")}/releases/download/boxcar-v${version}`;

const read = (name) => {
  const text = fs.readFileSync(path.join(dir, name), "utf8").trim();
  if (!text) throw new Error(`${name} is empty`);
  return text;
};
const entry = (name) => {
  if (!fs.statSync(path.join(dir, name)).size) throw new Error(`${name} is empty`);
  return { url: `${base}/${name}`, signature: read(`${name}.sig`) };
};
const apk = `Boxcar-${version}-android-arm64.apk`;

const feed = {
  version,
  notes: process.env.NOTES ?? "",
  pub_date: new Date().toISOString().replace(/\.\d+Z$/, "Z"),
  platforms: {
    "linux-x86_64": entry(`Boxcar_${version}_amd64.AppImage`),
    "windows-x86_64": entry(`Boxcar_${version}_x64-setup.exe`),
    "android-aarch64": { ...entry(apk), sha256: read(`${apk}.sha256`).split(/\s+/)[0] },
  },
};
fs.writeFileSync(out, JSON.stringify(feed, null, 2) + "\n");
