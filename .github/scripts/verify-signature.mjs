// Checks that each <file>.sig verifies against the updater public key in
// src-tauri/tauri.conf.json, so a wrong signing secret never reaches the feed.
// Usage: RELEASE_VERSION=1.2.3 node .github/scripts/verify-signature.mjs <tauri.conf.json> <file>...
import crypto from "node:crypto";
import fs from "node:fs";

const [config, ...files] = process.argv.slice(2);
if (!config || files.length === 0) throw new Error("Usage: verify-signature.mjs <config> <file>...");

// Both the key and the signature are a base64-wrapped minisign text file.
const lines = (wrapped) => Buffer.from(wrapped.trim(), "base64").toString("utf8").split("\n");

const pub = Buffer.from(lines(JSON.parse(fs.readFileSync(config, "utf8")).plugins.updater.pubkey)[1], "base64");
if (pub.length !== 42) throw new Error("The updater public key is not a minisign key");
const keyId = pub.subarray(2, 10);
const key = crypto.createPublicKey({
  key: { kty: "OKP", crv: "Ed25519", x: pub.subarray(10).toString("base64url") },
  format: "jwk",
});

for (const file of files) {
  const [, signatureLine, commentLine, globalLine] = lines(fs.readFileSync(`${file}.sig`, "utf8"));
  const signature = Buffer.from(signatureLine, "base64");
  if (signature.subarray(0, 2).toString() !== "ED") throw new Error(`${file}: unknown signature type`);
  if (!signature.subarray(2, 10).equals(keyId)) {
    throw new Error(`${file}: signed with a different key than the one in ${config}`);
  }
  const digest = crypto.createHash("blake2b512").update(fs.readFileSync(file)).digest();
  const bytes = signature.subarray(10);
  const comment = Buffer.from(commentLine.replace(/^trusted comment: /, ""), "utf8");
  if (
    !crypto.verify(null, digest, key, bytes) ||
    !crypto.verify(null, Buffer.concat([bytes, comment]), key, Buffer.from(globalLine, "base64"))
  ) {
    throw new Error(`${file}: signature does not verify`);
  }
  // The app refuses a signature that does not name the version in the feed.
  if (!commentLine.split("\t").includes(`version:${process.env.RELEASE_VERSION}`)) {
    throw new Error(`${file}: not signed for version ${process.env.RELEASE_VERSION}`);
  }
  console.log(`OK ${file}`);
}
