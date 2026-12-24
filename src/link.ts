/**
 * The host's network name and password as a QR code, and as one short key to
 * type: `abcd-efgh-jkmn`, the four characters ending the name then the password.
 * The alphabet and shape match `crates/hotspot` and `crates/screen/src/key.rs`.
 * Nothing here logs or stores a password.
 */
export interface Network {
  name: string;
  password: string;
}

/** No look-alikes: no 0, 1, l or o. */
const A = "[a-km-np-z2-9]";
// a phone's tag starts with a digit, a computer's with a letter
const nameFor = (tag: string) => (/^[2-9]/.test(tag) ? "DIRECT-bx-" : "Boxcar-") + tag;
const NAME = new RegExp(`^(?:Boxcar-|DIRECT-bx-)(${A}{4})$`);
const PASSWORD = new RegExp(`^${A}{8}$`);

/** The key for a network, or `null` if it is not one the key can say. */
export function formatKey({ name, password }: Network): string | null {
  const tag = NAME.exec(name)?.[1];
  if (!tag || nameFor(tag) !== name || !PASSWORD.test(password)) return null;
  return `${tag}-${password.slice(0, 4)}-${password.slice(4)}`;
}

/** What was typed, however it was spaced or capitalised. */
export function parseKey(text: string): Network | null {
  const key = text.replace(/[\s-]/g, "").toLowerCase();
  if (!new RegExp(`^${A}{12}$`).test(key)) return null;
  return { name: nameFor(key.slice(0, 4)), password: key.slice(4) };
}

export const qrText = ({ name, password }: Network, code: string) => `boxcar:1?n=${name}&p=${password}&c=${code}`;

/** A scanned code. Anything not exactly a Boxcar network is refused. */
export function parseQr(text: string): (Network & { code: string }) | null {
  if (text.length > 100) return null;
  const m = /^boxcar:1\?n=([^&]+)&p=([^&]+)&c=(\d{6})?$/.exec(text);
  if (!m) return null;
  const [, name, password, code = ""] = m;
  return formatKey({ name, password }) ? { name, password, code } : null;
}
