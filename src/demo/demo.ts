/** A pretend transfer with made-up folders, ported from the mockup. Dev flag only; nothing is sent. */
import type { Backend, DeviceKind, Kind, Lot, Piece, ShelfRow, Side, Snapshot } from "../backend/types";
import { busy, here, other, pieces, totals } from "../model";

const MB = 1e6,
  GB = 1e9;
const art = Object.entries(
  import.meta.glob<string>("./art/*.webp", { eager: true, query: "?url", import: "default" }),
)
  .sort(([a], [b]) => a.localeCompare(b))
  .map(([, url]) => url);

type Spec = [name: string, kind: Kind, n: number, lo: number, hi: number, stem: string, ext: string];
const FOLDERS: Record<Side, Spec[]> = {
  pc: [["Trip photos", "photo", 84, 4, 9, "IMG_20", ".jpg"], ["Lectures", "video", 9, 980, 1620, "Lecture ", ".mp4"], ["Road mix", "song", 32, 7, 12, "Track ", ".mp3"], ["Course notes", "doc", 14, 2, 18, "Notes week ", ".pdf"], ["Harbour film", "video", 1, 4200, 4200, "Harbour film", ".mkv"], ["Game save backup", "zip", 1, 2800, 2800, "Game save backup", ".zip"]],
  phone: [["Camera", "photo", 64, 3, 8, "PXL_12", ".jpg"], ["Clips", "video", 7, 180, 910, "Clip ", ".mp4"], ["Screenshots", "photo", 23, 1, 3, "Screenshot ", ".png"], ["Voice notes", "song", 11, 2, 14, "Voice note ", ".m4a"]],
};
const MORE: Record<Side, Spec[]> = {
  pc: [["Old photo archive", "photo", 1240, 3, 7, "DSC_0", ".jpg"], ["Podcasts", "song", 12, 38, 90, "Episode ", ".mp3"], ["Wallpapers", "photo", 24, 3, 11, "Wallpaper ", ".png"], ["Season one", "video", 8, 640, 1100, "Episode ", ".mkv"]],
  phone: [["Whole camera roll", "photo", 980, 2, 8, "PXL_11", ".jpg"], ["Recordings", "song", 9, 12, 60, "Recording ", ".m4a"], ["Scans", "doc", 18, 1, 6, "Scan ", ".pdf"], ["Screen videos", "video", 5, 120, 480, "Screen video ", ".mp4"]],
};

/**
 * Which devices the demo pretends to be, from the address:
 * `?device=phone&peer=phone&role=join&link=off`. By default a laptop hosting a
 * phone, connected.
 */
function pretend() {
  const q = new URLSearchParams(globalThis.location?.search ?? "");
  const kind = (v: string | null, or: DeviceKind): DeviceKind => (v === "phone" || v === "computer" ? v : or);
  const mine = kind(q.get("device"), "computer"),
    theirs = kind(q.get("peer"), mine === "computer" ? "phone" : "computer"),
    me: Side = q.get("role") === "join" ? "phone" : "pc";
  const devices: Record<Side, DeviceKind> = me === "pc" ? { pc: mine, phone: theirs } : { pc: theirs, phone: mine };
  const name = (side: Side) => {
    const word = devices[side] === "phone" ? "phone" : "laptop";
    if (devices.pc !== devices.phone) return word[0].toUpperCase() + word.slice(1);
    return `${side === me ? "This" : "Other"} ${word}`;
  };
  return { me, devices, names: { pc: name("pc"), phone: name("phone") }, link: q.get("link") === "off" ? ("off" as const) : ("on" as const) };
}

export function demoBackend(): Backend {
  const as = pretend();
  let seed = 7,
    uid = 0;
  const rnd = () => (seed = (seed * 16807) % 2147483647) / 2147483647;
  const listeners = new Set<() => void>();
  const emit = () => listeners.forEach((f) => f());

  function build([name, kind, n, lo, hi, stem, ext]: Spec, at: number): Lot {
    const lot: Lot = { id: String(++uid), name, kind, pieces: [] };
    const per = n > 90 ? Math.ceil(n / 46) : 1;
    for (let i = 0; i < n; i += per) {
      const k = Math.min(per, n - i);
      let b = 0;
      for (let j = 0; j < k; j++) b += (lo + rnd() * (hi - lo)) * MB;
      lot.pieces.push({
        id: String(++uid), kind, files: k, bytes: b, sent: 0, state: "wait",
        thumb: kind === "photo" || kind === "video" ? art[(at * 3 + (i / per) * 5 + ((i / per / 14) | 0)) % 14 | 0] : undefined,
        hue: (at + i / per) % 6,
        name: k > 1 ? `${stem}${i + 1} to ${i + k}` : n === 1 ? stem + ext : stem + String(i + 1).padStart(2, "0") + ext,
      });
    }
    return lot;
  }

  const out: Record<Side, Lot[]> = { pc: [], phone: [] };
  for (const side of ["pc", "phone"] as const) FOLDERS[side].forEach((f, i) => out[side].push(build(f, i)));

  const s: Snapshot = {
    from: as.me,
    me: as.me,
    devices: as.devices,
    run: "idle",
    link: as.link,
    names: as.names,
    lots: out[as.me],
    speed: 68 * MB,
    internetBytes: 0,
    free: { pc: 212 * GB, phone: 61 * GB },
    arrived: [],
    settings: { same: "both", ask: false, speed: "full" },
    band: "5 GHz",
    problem: null,
    pairing: null,
  };
  const past = Math.floor(Date.now() / 1000);
  const theirs = as.devices[other(as.me)];
  let rowId = 0;
  const row = (name: string, kind: Kind, files: number, bytes: number, ago: number, more: Partial<ShelfRow> = {}): ShelfRow => ({
    id: ++rowId, name, kind, folder: files > 1, files, bytes, time: past - ago, sent: false, with: theirs,
    there: true, open: true, show: true, note: null, ...more,
  });
  let shelf = [
    row("Trip photos", "photo", 84, 540 * MB, 600),
    row("boarding pass.pdf", "doc", 1, 0.4 * MB, 3600, { sent: true }),
    row("Harbour film.mkv", "video", 1, 4200 * MB, 90000, { there: false, open: false, show: false, note: "No longer there: moved, renamed or deleted." }),
    row("setup.exe", "zip", 1, 64 * MB, 95000, { open: false, note: "Not opened from here, to be safe." }),
    row("A very long name that somebody gave a recording of the whole meeting.m4a", "song", 1, 58 * MB, 400000, { sent: true, show: false }),
  ];
  const suggest = () => (s.suggestions = MORE[s.from].map(([name, kind, files]) => ({ id: name, name, kind, files })));
  suggest();
  const setLots = (l: Lot[]) => (s.lots = out[s.from] = l);
  let cur: Piece | null = null,
    got = 0;

  function fresh() {
    if (s.run !== "done") return;
    setLots([]);
    s.run = "idle";
    cur = null;
  }
  function finish() {
    cur = null;
    const t = totals(s);
    if (!t.n) {
      s.run = "idle";
      return;
    }
    const to = other(s.from);
    s.free[to] = (s.free[to] ?? 0) - t.all;
    s.arrived.unshift({
      from: s.from,
      lots: s.lots.map((l) => ({
        id: l.id, name: l.name, kind: l.kind,
        files: l.pieces.reduce((a, p) => a + p.files, 0),
        bytes: l.pieces.reduce((a, p) => a + p.bytes, 0),
      })),
    });
    shelf = [
      ...s.lots.map((l) =>
        row(l.name, l.kind, l.pieces.reduce((a, p) => a + p.files, 0), l.pieces.reduce((a, p) => a + p.bytes, 0), 0, { time: Math.floor(Date.now() / 1000), sent: s.from === s.me }),
      ),
      ...shelf,
    ];
    s.run = "done";
  }
  function add(lot: Lot) {
    if (busy(s)) throw new Error("Wait until this trip is over, or stop it first.");
    fresh();
    setLots([...s.lots, lot]);
    emit();
  }

  const weigh = (p: Piece) => 0.1 + 0.95 * Math.sqrt(p.bytes / GB);
  function tick(dt: number) {
    if (s.run !== "go" || s.link !== "on") return;
    let t = dt * (s.settings.speed === "full" ? 1.15 : 0.55), // demo time: big files take seconds instead of minutes
      guard = 0;
    while (t > 0 && guard++ < 12) {
      if (!cur) {
        cur = pieces(s).find((p) => !here(p)) ?? null;
        got = 0;
        if (!cur) return finish();
        cur.state = "move";
      }
      const w = weigh(cur), need = (1 - got) * w;
      if (t < need) {
        got += t / w;
        cur.sent = got * cur.bytes;
        t = 0;
      } else {
        t -= need;
        cur.sent = cur.bytes;
        cur.state = "here";
        cur = null;
      }
    }
  }
  let last = performance.now();
  setInterval(() => {
    const now = performance.now(), dt = Math.min(0.5, (now - last) / 1000);
    last = now;
    if (s.run !== "go" || s.link !== "on" || document.hidden) return;
    tick(dt);
    emit();
  }, 50);

  const api: Backend = {
    snapshot: () => s,
    subscribe(f) {
      listeners.add(f);
      return () => listeners.delete(f);
    },
    async add(what) {
      if (!("suggestion" in what)) return;
      const spec = MORE[s.from].find((f) => f[0] === what.suggestion);
      if (spec) add(build(spec, uid % 9));
    },
    async drop(files) {
      // only names, sizes and small previews are read, inside this page
      const groups: Partial<Record<Kind, File[]>> = {};
      for (const f of files.slice(0, 400)) {
        const e = f.name.split(".").pop()!.toLowerCase();
        const k: Kind = /^image\//.test(f.type) ? "photo" : /^video\//.test(f.type) ? "video" : /^audio\//.test(f.type) ? "song" : /^(pdf|docx?|txt|md|xlsx?|pptx?|csv|odt)$/.test(e) ? "doc" : "zip";
        (groups[k] ||= []).push(f);
      }
      const title = { photo: "Your photos", video: "Your videos", song: "Your music", doc: "Your documents", zip: "Your files" };
      for (const [k, list] of Object.entries(groups) as [Kind, File[]][])
        add({
          id: String(++uid), name: title[k], kind: k,
          pieces: list.map((f, i) => ({
            id: String(++uid), kind: k, files: 1, bytes: Math.max(1, f.size), sent: 0, state: "wait", hue: i % 6, name: f.name,
            thumb: k === "photo" && i < 60 ? URL.createObjectURL(f) : k === "photo" || k === "video" ? art[i % 14] : undefined,
          })),
        });
    },
    async start() {
      if (s.link !== "on" || s.run === "done" || !pieces(s).length) return;
      s.run = "go";
      emit();
    },
    async pause() {
      if (s.run !== "go") return;
      s.run = "pause";
      emit();
    },
    async stop() {
      cur = null;
      for (const p of pieces(s)) if (!here(p)) Object.assign(p, { state: "wait", sent: 0 });
      if (pieces(s).some(here)) {
        setLots(s.lots.map((l) => ({ ...l, pieces: l.pieces.filter(here) })).filter((l) => l.pieces.length));
        finish();
      } else s.run = "idle";
      emit();
    },
    async remove(ids) {
      const set = new Set(ids);
      if (cur && set.has(cur.id)) cur = null;
      setLots(s.lots.map((l) => ({ ...l, pieces: l.pieces.filter((p) => here(p) || !set.has(p.id)) })).filter((l) => l.pieces.length));
      if (busy(s) && !pieces(s).some((p) => !here(p))) finish();
      emit();
    },
    async first(id) {
      const a = [...s.lots], i = a.findIndex((l) => l.id === id);
      if (i <= 0) return;
      const [lot] = a.splice(i, 1);
      a.splice(Math.max(0, a.findIndex((l) => l.pieces.some((p) => p.state === "wait"))), 0, lot);
      setLots(a);
      emit();
    },
    async swap() {
      if (busy(s)) throw new Error("Wait until this trip is over, or stop it first.");
      if (s.run === "done")
        for (const side of ["pc", "phone"] as const) out[side] = out[side].filter((l) => !l.pieces.every(here));
      s.from = other(s.from);
      s.lots = out[s.from];
      s.run = "idle";
      cur = null;
      suggest();
      emit();
    },
    async clear() {
      fresh();
      emit();
    },
    async host() {
      const phone = s.devices![s.me!] === "phone";
      s.network = { name: phone ? "DIRECT-bx-4kqw" : "Boxcar-kqw4", password: "h7mn2xpd", radio: null, warning: null };
      s.pairing = { code: "482913" };
      emit();
    },
    async connect() {
      s.link = "on";
      emit();
    },
    async disconnect() {
      s.link = "off";
      s.network = null;
      s.pairing = null;
      emit();
    },
    shelf: async () => shelf,
    async shelfOpen(id) {
      throw new Error(`The app would open "${shelf.find((r) => r.id === id)?.name}"`);
    },
    async shelfShow(id) {
      throw new Error(`The app would show "${shelf.find((r) => r.id === id)?.name}" in its folder`);
    },
    async shelfRemove(id) {
      shelf = shelf.filter((r) => r.id !== id);
    },
    async handTo(ids) {
      return { sent: ids.length, left_out: 0, missing: false };
    },
    async getApp(app) {
      throw new Error(`The app would help you get ${app}`);
    },
    async setSetting(key, value) {
      s.settings = { ...s.settings, [key]: value };
      emit();
    },
  };
  // for trying out a dropped link by hand or from a screenshot script
  Object.assign(window, {
    boxcarDemo: {
      lose() {
        s.link = s.link === "on" ? "lost" : "on";
        emit();
      },
    },
  });
  return api;
}
