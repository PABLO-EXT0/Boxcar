/** Pure sums and words over a snapshot. */
import type { DeviceKind, Kind, Lot, Partner, Piece, ShelfRow, Side, Snapshot } from "./backend/types";

export const PARTNER: Record<Partner, string> = { vidsize: "VidSize", sleeve: "Sleeve" };

/** Which apps could use a shelf entry on this device. A folder may hold anything. */
export function takers(r: ShelfRow, me: DeviceKind): Partner[] {
  if (r.sent || !r.there) return [];
  const video = r.folder || r.kind === "video",
    picture = video || r.kind === "photo";
  const out: Partner[] = [];
  if (video) out.push("vidsize");
  // the gallery is only on phones
  if (picture && me === "phone") out.push("sleeve");
  return out;
}

const MB = 1e6,
  GB = 1e9;
const WORD: Record<Kind, [string, string]> = {
  photo: ["photo", "photos"],
  video: ["video", "videos"],
  song: ["track", "tracks"],
  doc: ["document", "documents"],
  zip: ["file", "files"],
};

export const size = (b: number) =>
  b >= GB
    ? (b / GB).toFixed(b < 10 * GB ? 1 : 0) + " GB"
    : b >= MB
      ? Math.round(b / MB) + " MB"
      : b <= 0
        ? "0 MB"
        : Math.max(1, Math.round(b / 1000)) + " KB";

export const count = (n: number, k?: Kind) =>
  `${n.toLocaleString("en")} ${k ? WORD[k][n === 1 ? 0 : 1] : n === 1 ? "file" : "files"}`;

/** Time left at a measured speed, or "" when there is none. */
export function timeLeft(bytes: number, speed: number | null): string {
  if (!speed || speed <= 0) return "";
  const s = bytes / speed;
  return s < 55 ? "less than a minute" : `about ${Math.round(s / 60) || 1} min`;
}

export const other = (side: Side): Side => (side === "pc" ? "phone" : "pc");
export const kindOf = (s: Snapshot, side: Side): DeviceKind => s.devices?.[side] ?? (side === "pc" ? "computer" : "phone");
const NOUN: Record<DeviceKind, string> = { computer: "laptop", phone: "phone" };
export const noun = (s: Snapshot, side: Side) => NOUN[kindOf(s, side)];
/** The device in the other role, as this one would say it: "the phone", "the other laptop". */
export function peerWords(s: Snapshot): string {
  const me = s.me ?? "pc",
    theirs = noun(s, other(me));
  return `the ${theirs === noun(s, me) ? "other " : ""}${theirs}`;
}
export const here = (p: Piece) => p.state === "here";
export const pieces = (s: Snapshot) => s.lots.flatMap((l) => l.pieces);
export const lotFiles = (l: Lot) => l.pieces.reduce((a, p) => a + p.files, 0);
export const lotBytes = (l: Lot) => l.pieces.reduce((a, p) => a + p.bytes, 0);
export const busy = (s: Snapshot) => s.run === "go" || s.run === "pause";

export function totals(s: Snapshot) {
  let n = 0,
    all = 0,
    gotN = 0,
    got = 0;
  for (const p of pieces(s)) {
    n += p.files;
    all += p.bytes;
    if (here(p)) {
      gotN += p.files;
      got += p.bytes;
    } else got += Math.min(p.sent, p.bytes);
  }
  return { n, all, gotN, got, leftN: n - gotN, left: all - got };
}

/** How far a wagon is, 0 to 1. Small files count for a little more than their size. */
export function progress(list: Piece[]): number {
  let got = 0,
    all = 0;
  for (const p of list) {
    const w = 0.1 + 0.95 * Math.sqrt(p.bytes / GB);
    all += w;
    got += here(p) ? w : p.bytes ? w * Math.min(1, p.sent / p.bytes) : 0;
  }
  return all ? got / all : 0;
}

/** Bytes the receiving device is short of, or 0 when it fits or free space is unknown. */
export function shortBy(s: Snapshot): number {
  const free = s.free[other(s.from)];
  return free === null ? 0 : Math.max(0, totals(s).left - free);
}

export const hash = (id: string) => {
  const n = Number(id);
  if (Number.isFinite(n)) return n;
  let h = 0;
  for (const c of id) h = (h * 31 + c.charCodeAt(0)) % 9973;
  return h;
};

/** When something happened, in words: "today 14:32", "yesterday 09:05", "3 Dec 18:00". */
export function ago(seconds: number, now: number): string {
  const then = new Date(seconds * 1000),
    today = new Date(now);
  const day = (d: Date) => new Date(d.getFullYear(), d.getMonth(), d.getDate()).getTime();
  const days = Math.round((day(today) - day(then)) / 86_400_000);
  const clock = `${String(then.getHours()).padStart(2, "0")}:${String(then.getMinutes()).padStart(2, "0")}`;
  if (days === 0) return `today ${clock}`;
  if (days === 1) return `yesterday ${clock}`;
  const month = "Jan Feb Mar Apr May Jun Jul Aug Sep Oct Nov Dec".split(" ")[then.getMonth()];
  return `${then.getDate()} ${month}${then.getFullYear() === today.getFullYear() ? "" : ` ${then.getFullYear()}`} ${clock}`;
}
