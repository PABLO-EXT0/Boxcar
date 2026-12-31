/** The words around the train: top bar, wagon strip, lever and sheets. Shared by the 3D and plain views. */
import type { Backend, Details, Drive, Kind, Partner, Settings, ShelfRow, Snapshot } from "../backend/types";
import { formatKey, parseKey, qrText } from "../link";
import type { Setup, System, Update } from "../bridge/system";
import { PARTNER, takers, busy, count, ago, here, kindOf, lotBytes, lotFiles, noun, other, peerWords, pieces, progress, shortBy, size, timeLeft, totals } from "../model";
import { qrSvg } from "./qr";
import { type Car, type Wagons, KIND_COLOR } from "../wagons";

const P = { swap: "M7 4 3 8l4 4M3 8h14M17 12l4 4-4 4M21 16H7", plus: "M12 5v14M5 12h14", list: "M4 6h16M4 12h16M4 18h10", tray: "M12 3v11M7.5 9.5 12 14l4.5-4.5M4 15v4h16v-4", gear: "M4 7h9M19 7h1M4 17h1M11 17h9M16 4.5v5M8 14.5v5", x: "M6 6l12 12M18 6 6 18", check: "m5 12.5 4.5 4.5L19 7.5", wifi: "M3 9.5a13 13 0 0 1 18 0M6.5 13.2a8 8 0 0 1 11 0M10 16.8a3 3 0 0 1 4 0", off: "M3 9.5a13 13 0 0 1 5-3M14 6.300a13 13 0 0 1 7 3.200M6.500 13.200a8 8 0 0 1 4-2M10 16.800a3 3 0 0 1 4 0M4 4l16 16", photo: "M4 5h16v14H4zM4 16l5-5 4 4 3-3 4 4", video: "M4 5h16v14H4zM10 9v6l5-3z", song: "M9 18V6l10-2v12M9 18a2.500 2.500 0 1 1-5 0 2.500 2.500 0 0 1 5 0M19 16a2.500 2.500 0 1 1-5 0 2.500 2.500 0 0 1 5 0", doc: "M6 3h8l4 4v14H6zM9 12h6M9 16h6", zip: "M4 8l8-4 8 4v8l-8 4-8-4zM4 8l8 4 8-4M12 12v8", folder: "M3 6h6l2 2h10v11H3z", drive: "M4 6h16v12H4zM4 13h16M8 15.500h.01", first: "M12 20V8M6.500 13 12 7.500 17.500 13M5 4h14" };
export const icon = (n: keyof typeof P, z = 22) =>
  `<svg viewBox="0 0 24 24" width="${z}" height="${z}" fill="none" stroke="currentColor" stroke-width="2.200" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="${P[n]}"/></svg>`;
const esc = (s: unknown) => String(s).replace(/[&<>"']/g, (c) => `&#${c.charCodeAt(0)};`);
const clamp = (x: number, a: number, b: number) => Math.min(b, Math.max(a, x));

type Sheet = "add" | "list" | "shelf" | "link" | "set" | "room" | "setup";

export function createUI(backend: Backend, wagons: Wagons, system?: System) {
  const $ = <E extends HTMLElement = HTMLElement>(q: string) => document.querySelector<E>(q)!;
  const S = () => backend.snapshot();
  const me = (s: Snapshot) => s.me ?? "pc";
  // only the device that is sending may change what is on the train
  const mine = (s: Snapshot) => s.canSwap !== false || s.from === me(s);
  const box = document.body.appendChild(Object.assign(document.createElement("dialog"), { id: "sheet" }));
  const toast = document.body.appendChild(Object.assign(document.createElement("div"), { id: "toast" }));
  toast.setAttribute("role", "status");
  let toastTimer = 0;
  const say = (t: string) => {
    toast.textContent = t;
    toast.classList.add("on");
    clearTimeout(toastTimer);
    toastTimer = window.setTimeout(() => toast.classList.remove("on"), Math.max(2600, t.length * 60));
  };
  const run = async (p: Promise<void>, done?: string) => {
    try {
      await p;
      if (done) say(done);
    } catch (e) {
      say(e instanceof Error ? e.message : String(e));
    }
  };

  /* ---------- what the screen itself remembers ---------- */
  // kept in memory only, never stored
  const form = { key: "", name: "", password: "", code: "" };
  let connecting: "" | "host" | "join" = "",
    joining = false,
    older = false;
  let setup: Setup | null = null,
    setupSaid = "",
    installing = false;
  let version: string | null = null,
    autoCheck: boolean | null = null,
    update: Update | null = null,
    updateSaid = "",
    updating = false;

  async function connect(role: "host" | "join", details?: Details) {
    if (connecting) return;
    connecting = role;
    again();
    let failed = false;
    try {
      await (role === "host" ? backend.host() : backend.connect(details));
    } catch (e) {
      failed = true;
      say(e instanceof Error ? e.message : String(e));
    }
    connecting = "";
    if (!failed) joining = false;
    // the host stays on the sheet, which now shows what the other device needs
    if (!failed && S().link === "on") shut();
    again();
    // a failure may be something that can be set up
    if (failed) await checkSetup();
  }
  function join() {
    if (older && (form.name || form.password)) return void connect("join", { name: form.name, password: form.password, code: form.code });
    if (!form.key.trim()) {
      // nothing typed: the network joined last
      if (!form.code.trim()) return void connect("join");
      return say("Type the key shown on the other device.");
    }
    const network = parseKey(form.key);
    if (!network) return say("The key is 12 letters and numbers, like abcd-efgh-jkmn.");
    void connect("join", { ...network, code: form.code });
  }
  async function scanCode() {
    let found;
    try {
      found = await (await import("./scan")).scan();
    } catch {
      return say("The camera could not be used. Type the key instead.");
    }
    if (!found) return;
    form.key = formatKey(found) ?? "";
    form.code = found.code;
    older = false;
    again();
    await connect("join", found);
  }
  const commands = (manual: string) =>
    manual
      .split("\n")
      .filter((line) => line.startsWith("    "))
      .map((line) => line.trim())
      .join("\n");
  async function checkSetup() {
    if (!system) return;
    setup = await system.setupCheck();
    again();
    if (setup?.missing.length && !box.open) show("setup");
  }
  async function install() {
    if (!system || installing) return;
    installing = true;
    setupSaid = kindOf(S(), me(S())) === "phone" ? "" : "Installing. This can take a few minutes.";
    again();
    try {
      setupSaid = (await system.setupRun()).message;
    } catch (e) {
      setupSaid = String(e);
    }
    installing = false;
    await checkSetup();
    again();
  }
  async function checkUpdate(quiet: boolean) {
    if (!system || updating) return;
    updating = true;
    updateSaid = "Checking…";
    again();
    try {
      update = await system.updateCheck();
      updateSaid = update.available ? "" : "This is the newest version.";
      if (quiet && update.available) say(`Version ${update.version} is ready. See Settings.`);
    } catch (e) {
      updateSaid = quiet ? "" : `Could not check: ${e instanceof Error ? e.message : String(e)}`;
    }
    updating = false;
    again();
  }
  async function installUpdate() {
    if (!system || updating) return;
    updating = true;
    updateSaid = "Downloading and installing…";
    again();
    try {
      updateSaid = (await system.updateInstall()).message;
    } catch (e) {
      updateSaid = String(e);
    }
    updating = false;
    again();
  }
  async function meet() {
    if (!system) return;
    await checkSetup();
    version = await system.version();
    const settings = await system.updateSettings();
    autoCheck = settings?.autoCheck ?? null;
    if (autoCheck) await checkUpdate(true);
    again();
  }

  /* ---------- the shelf ---------- */
  let rows: ShelfRow[] | null = null,
    filter: "all" | "in" | "sent" = "all",
    seen = "";
  // received entries picked to hand to another app, and what to say about it
  const picked = new Set<number>();
  let notice = "",
    missing: Partner | null = null,
    handing = false;
  const myKind = () => kindOf(S(), me(S()));
  async function handTo(app: Partner) {
    if (handing) return;
    handing = true;
    notice = "";
    missing = null;
    again();
    const ids = (rows ?? []).filter((r) => picked.has(r.id) && takers(r, myKind()).includes(app)).map((r) => r.id);
    try {
      const done = await backend.handTo(ids, app);
      if (done.missing) {
        missing = app;
        notice = `${PARTNER[app]} is not on this ${noun(S(), me(S()))}, or has not been opened since its last update.`;
      } else {
        // what this app does not take stays picked, for another one
        for (const id of ids) picked.delete(id);
        notice = `${count(done.sent)} sent to ${PARTNER[app]}.${done.left_out ? ` ${done.left_out.toLocaleString("en")} left out.` : ""}`;
      }
    } catch (e) {
      notice = e instanceof Error ? e.message : String(e);
    }
    handing = false;
    again();
  }
  // other apps can hand files to Boxcar at any time
  let held = 0,
    looking = false;
  async function takeShared() {
    if (looking || !backend.takeShared || document.hidden) return;
    looking = true;
    try {
      const got = await backend.takeShared();
      if (got.added) {
        shut();
        say(`${count(got.added)} on the train, ready to send.${got.skipped ? ` ${got.skipped} could not be read.` : ""}`);
      } else if (got.waiting && got.waiting !== held) say(`${count(got.waiting)} will be loaded when this trip ends.`);
      else if (got.skipped && !got.waiting) say(`${got.skipped} could not be read.`);
      held = got.waiting;
    } catch (e) {
      say(e instanceof Error ? e.message : String(e));
    }
    looking = false;
  }
  setInterval(() => void takeShared(), 1000);
  async function loadShelf() {
    try {
      rows = await backend.shelf();
      // what has gone since cannot stay picked
      for (const id of picked) if (!rows.some((r) => r.id === id && takers(r, myKind()).length)) picked.delete(id);
    } catch (e) {
      rows ??= [];
      say(e instanceof Error ? e.message : String(e));
    }
    again();
  }
  // files may have been moved or deleted while the app was away
  addEventListener("focus", () => {
    if (box.open && open === "shelf") void loadShelf();
  });

  /* ---------- drives ---------- */
  let drives: Drive[] = [];
  async function loadDrives() {
    try {
      drives = (await backend.drives?.()) ?? [];
    } catch (e) {
      console.warn(e);
      drives = [];
    }
    again();
  }
  // a drive may have been plugged in while the app was away
  addEventListener("focus", () => {
    if (box.open && open === "add") void loadDrives();
  });

  /* ---------- sheets ---------- */
  let open: Sheet | "" = "",
    painted = "";
  const head = (t: string, s = "") =>
    `<header><div><h2>${t}</h2>${s && `<p>${s}</p>`}</div><button type="button" class="ib" data-u="close" aria-label="Close">${icon("x")}</button></header>`;
  const row = (l: { kind: Kind; name: string }, files: number, bytes: number, right: string) =>
    `<li><span class="k">${icon(l.kind)}</span><div><b>${esc(l.name)}</b><small>${count(files, l.kind)}, ${size(bytes)}</small></div>${right}</li>`;
  const seg = <K extends "same" | "speed">(s: Snapshot, k: K, o: Record<NonNullable<Settings[K]>, string>) =>
    `<span class="seg" role="group">${Object.entries(o).map(([v, t]) => `<button type="button" data-u="seg" data-k="${k}" data-v="${v}" aria-pressed="${s.settings[k] === v}">${t}</button>`).join("")}</span>`;
  const noInternet = (s: Snapshot) => s.internetBytes === 0;

  const V: Record<Sheet, (s: Snapshot) => string> = {
    add: (s) => {
      const offered = (s.suggestions ?? []).map((f) => {
        const inn = s.lots.some((l) => l.name === f.name);
        return `<li><span class="k">${icon(f.kind)}</span><div><b>${esc(f.name)}</b><small>${count(f.files, f.kind)}</small></div><button type="button" class="btn" data-u="put" data-v="${esc(f.id)}" ${inn ? "disabled" : ""}>${inn ? "Added" : "Add"}</button></li>`;
      });
      const pick = s.suggestions && backend.drop
        ? `<label class="own" for="own">${icon("folder")}<span><b>Use your own files</b><small>Pick some, or drop them on the window. They stay on this page and are not sent.</small></span><input type="file" id="own" multiple></label>`
        : `<button type="button" class="btn main wide" data-u="pick" data-v="files">${icon("plus")}Pick files</button><button type="button" class="btn wide" data-u="pick" data-v="folder">${icon("folder")}Pick a whole folder</button>`;
      const from = (d: Drive, kind: "files" | "folder", label: string) =>
        `<button type="button" class="btn" data-u="pick" data-v="${kind}" data-k="${esc(d.path)}" aria-label="Pick ${kind === "files" ? "files" : "a folder"} from ${esc(d.name)}">${label}</button>`;
      const places = drives.length
        ? `<h3>Drives</h3><ul class="drives">${drives.map((d) => `<li><span class="k">${icon("drive")}</span><div><b>${esc(d.name)}</b><small>${esc(d.path)}</small></div><p class="acts">${from(d, "files", "Files")}${from(d, "folder", "Folder")}</p></li>`).join("")}</ul>`
        : "";
      return head(`Add from ${esc(s.names[s.from])}`, "Whole folders are fine. Add as many as you like.") + `<ul>${offered.join("")}</ul>` + pick + places;
    },
    list: (s) => {
      const t = totals(s);
      const rows = s.lots.map((l, i) => {
        const g = l.pieces.filter(here).reduce((a, p) => a + p.files, 0),
          n = lotFiles(l),
          wait = l.pieces.some((p) => p.state === "wait");
        const right = g === n
          ? `<em>${icon("check", 18)}There</em>`
          : `${g ? `<em>${g} of ${n}</em>` : ""}${mine(s) ? `${i && wait ? `<button type="button" class="ib" data-u="first" data-v="${esc(l.id)}" aria-label="Send ${esc(l.name)} first" title="Send first">${icon("first")}</button>` : ""}${wait ? `<button type="button" class="ib" data-u="cut" data-v="${esc(l.id)}" aria-label="Take out ${esc(l.name)}" title="Take out">${icon("x")}</button>` : ""}` : ""}`;
        return row(l, n, lotBytes(l), right);
      });
      return head(t.n ? `${count(t.n)}, ${size(t.all)}` : "Nothing picked yet", `From ${esc(s.names[s.from])} to ${esc(s.names[other(s.from)])}`) + `<ul>${rows.join("")}</ul>` + (busy(s) ? `<button type="button" class="btn wide" data-u="stop">Stop the trip</button>` : `<button type="button" class="btn wide" data-u="add">${icon("plus")}Add more</button>`);
    },
    shelf: (s) => {
      const tab = (v: typeof filter, t: string) => `<button type="button" data-u="filter" data-v="${v}" aria-pressed="${filter === v}">${t}</button>`;
      const shown = (rows ?? []).filter((r) => filter === "all" || r.sent === (filter === "sent"));
      const items = shown.map((r) => {
        const phone = r.with === "phone",
          who = `${phone === (kindOf(s, me(s)) === "phone") ? "the other" : "the"} ${phone ? "phone" : "laptop"}`;
        const b = (u: string, label: string, cls = "btn") => `<button type="button" class="${cls}" data-u="${u}" data-v="${r.id}">${label}</button>`;
        const pick = takers(r, kindOf(s, me(s))).length
          ? `<button type="button" class="pickbox" role="checkbox" aria-checked="${picked.has(r.id)}" aria-label="Pick ${esc(r.name)}" data-u="choose" data-v="${r.id}">${icon("check", 18)}</button>`
          : "";
        return `<li class="${r.there || !r.note ? "" : "off"}"><span class="k">${icon(r.folder ? "folder" : r.kind)}</span><div><b>${esc(r.name)}</b><small>${r.folder ? `Folder, ${count(r.files)}, ` : ""}${size(r.bytes)}</small><small>${r.sent ? "Sent to" : "Received from"} ${who}, ${ago(r.time, Date.now())}</small>${r.note ? `<small class="why">${esc(r.note)}</small>` : ""}<p class="acts">${r.open ? b("sopen", "Open", "btn main") : ""}${r.show ? b("sshow", "Show in folder") : ""}${b("sdrop", "Remove from list", "more")}</p></div>${pick}</li>`;
      });
      const choosable = shown.filter((r) => takers(r, kindOf(s, me(s))).length);
      const apps = (["vidsize", "sleeve"] as Partner[]).filter((a) => (rows ?? []).some((r) => picked.has(r.id) && takers(r, kindOf(s, me(s))).includes(a)));
      const all = choosable.length > 1 && choosable.some((r) => !picked.has(r.id)) ? `<button type="button" class="more" data-u="chooseall">Pick all ${choosable.length}</button>` : "";
      const send =
        picked.size || notice
          ? `<div class="hand">${notice ? `<p role="status">${esc(notice)}</p>` : ""}${missing ? `<button type="button" class="btn main wide" data-u="getapp">Get ${PARTNER[missing]}</button>` : ""}${apps.map((a) => `<button type="button" class="btn main wide" data-u="hand" data-v="${a}" ${handing ? "disabled" : ""}>Send ${(rows ?? []).filter((r) => picked.has(r.id) && takers(r, kindOf(s, me(s))).includes(a)).length.toLocaleString("en")} to ${PARTNER[a]}</button>`).join("")}${picked.size ? `<button type="button" class="more" data-u="unchoose">Clear picks</button>` : ""}</div>`
          : "";
      const none = { all: "Nothing yet. What you send and receive will be listed here.", in: "Nothing received yet.", sent: "Nothing sent yet." }[filter];
      return (
        head("Shelf", "What this device sent and received, newest first. Tick received files to hand them to another app. Removing from the list keeps the file.") +
        `<span class="seg" role="group" aria-label="Show">${tab("all", "All")}${tab("in", "Received")}${tab("sent", "Sent")}</span>` +
        (rows === null ? `<p class="none">Looking…</p>` : items.length ? `${all}<ul class="shelf">${items.join("")}</ul>` : `<p class="none">${none}</p>`) +
        send
      );
    },
    link: (s) => {
      const phone = kindOf(s, me(s)) === "phone",
        peer = peerWords(s);
      const notes = [
        s.problem ? `<p class="none" role="alert">${esc(s.problem)}</p>` : "",
        s.lastDrop ? `<p class="none">Last drop: ${esc(s.lastDrop)}.</p>` : "",
        s.network?.radio ? `<p class="none">Wi-Fi network: ${esc(s.network.radio)}.</p>` : "",
        s.network?.warning ? `<p class="warn" role="alert">${esc(s.network.warning)}</p>` : "",
      ].join("");
      const btn = (u: string, label: string, main = false, ic = "", off = false) =>
        `<button type="button" class="btn${main ? " main" : ""} wide" data-u="${u}" ${off ? "disabled" : ""}>${ic}${label}</button>`;
      const leave = btn("off", s.network ? "Stop the Wi-Fi network" : "Leave the network");
      if (s.link === "on") {
        const stats = [
          s.internetBytes === null ? "" : `<div><b>${size(s.internetBytes)}</b><small>of internet used</small></div>`,
          s.band && !s.network ? `<div><b>${esc(s.band)}</b><small>direct Wi-Fi</small></div>` : "",
        ].join("");
        return head(`Connected to ${esc(peer)}`, `One device makes its own Wi-Fi and the other joins it.${noInternet(s) ? " Your router is not involved, so none of your internet quota is used." : ""}`) + (stats && `<div class="stat">${stats}</div>`) + notes + leave;
      }
      const lost = s.link === "lost" ? "What already arrived is safe. It carries on from the same place once the two connect again." : "";
      const field = (k: keyof typeof form, label: string, extra = "") =>
        `<label class="field">${label}<input id="f-${k}" data-f="${k}" value="${esc(form[k])}" autocapitalize="off" autocorrect="off" autocomplete="off" spellcheck="false" ${extra}></label>`;
      const toggle = btn("older", "Older version?").replace('class="btn wide"', `class="more" aria-expanded="${older}"`);
      if (s.network) {
        const key = formatKey(s.network);
        const full = `<dl class="join"><dt>Network name</dt><dd>${esc(s.network.name)}</dd><dt>Password</dt><dd>${esc(s.network.password.replace(/(.{4})(?=.)/g, "$1 "))}</dd></dl>`;
        const code = `<dl class="join"><dt>Code</dt><dd>${s.pairing ? esc(s.pairing.code) : "none showing (only needed the first time)"}</dd></dl>`;
        return (
          head(s.link === "lost" ? "The link dropped" : "Waiting for the other device", lost || "On the other device, open Boxcar and press Join another device.") +
          (key
            ? `<div class="qr" role="img" aria-label="Code to scan">${qrSvg(qrText(s.network, s.pairing?.code ?? ""))}</div><dl class="join"><dt>Key</dt><dd>${esc(key)}</dd></dl>`
            : full) +
          code +
          notes +
          (key ? toggle + (older ? full : "") : "") +
          (backend.newCode ? btn("code", "New code") : "") +
          leave
        );
      }
      const busyWith = connecting === "join" ? (phone ? "Joining. Tap Connect if Android asks." : "Joining. This can take half a minute.") : connecting === "host" ? (phone ? "Starting. Allow what Android asks." : "Starting. Your computer may ask for its password.") : "";
      if (joining || s.joined || s.reconnecting || s.link === "lost") {
        return (
          head(s.reconnecting ? "Reconnecting by itself…" : "Join another device", lost || "Press Start on the other device first. The code is only needed the first time.") +
          notes +
          (phone ? btn("scan", "Scan the code", true, icon("photo"), !!connecting) : `<p class="warn">This computer's normal Wi-Fi drops while joined. A network cable stays.</p>`) +
          field("key", "Key", 'placeholder="abcd-efgh-jkmn"') +
          field("code", "6-digit code (leave empty when connecting again)", 'inputmode="numeric"') +
          toggle +
          (older ? field("name", "Network name") + field("password", "Password") : "") +
          btn("join", busyWith || "Join", !phone, icon("wifi"), !!connecting) +
          (s.joined ? leave : s.link === "lost" ? "" : btn("back", "Back"))
        );
      }
      const start = btn("on", connecting === "host" ? busyWith : "Start the Wi-Fi network", !phone, icon("wifi"), !!connecting),
        join = btn("joining", "Join another device", phone, "", !!connecting);
      return (
        head("Connect two devices", "One starts a Wi-Fi network and the other joins it. No internet is used for your files.") +
        notes +
        (phone ? join + start : start + join)
      );
    },
    set: (s) => {
      const toggle = (label: string, on: boolean, u: string) =>
        `<button type="button" role="switch" class="sw" aria-label="${label}" aria-checked="${on}" data-u="${u}"></button>`;
      const where = kindOf(s, me(s)) === "phone" ? "Download/Boxcar" : "Downloads, in a folder called Boxcar";
      const rows = [
        `<li><div><b>Received files are saved in</b><small>${where}. Nothing is overwritten.</small></div></li>`,
        s.settings.same === undefined ? "" : `<li><div><b>If a file is already there</b></div>${seg(s, "same", { both: "Keep both", skip: "Skip it" })}</li>`,
        `<li><div><b>Ask before receiving</b><small>Say yes on this device each time</small></div>${toggle("Ask before receiving", s.settings.ask, "ask")}</li>`,
        s.settings.speed === undefined ? "" : `<li><div><b>Speed</b><small>Gentle leaves the laptop free for other work</small></div>${seg(s, "speed", { full: "Full", easy: "Gentle" })}</li>`,
        setup?.missing.length ? `<li><div><b>Needs setup</b><small>Something is missing</small></div><button type="button" class="btn" data-u="setup">Show</button></li>` : "",
      ];
      const updates =
        autoCheck === null
          ? version
            ? `<p class="none">Boxcar ${esc(version)}</p>`
            : ""
          : `<h3>Updates<span>${version ? `Boxcar ${esc(version)}` : ""}</span></h3><ul class="sets"><li><div><b>Check by itself</b><small>The only thing Boxcar uses the internet for</small></div>${toggle("Check for updates by itself", autoCheck, "auto")}</li></ul>` +
            (update?.available ? `<p class="none"><b>Version ${esc(update.version)} is ready.</b></p>${update.notes ? `<p class="none notes">${esc(update.notes)}</p>` : ""}<button type="button" class="btn main wide" data-u="update" ${updating ? "disabled" : ""}>Install it</button>` : "") +
            (updateSaid ? `<p class="none" role="status">${esc(updateSaid)}</p>` : "") +
            `<button type="button" class="btn wide" data-u="check" ${updating ? "disabled" : ""}>Check for updates</button>`;
      return head("Settings") + `<ul class="sets">${rows.join("")}</ul>` + updates;
    },
    setup: (s) => {
      if (!setup?.missing.length) return head("All set", esc(setupSaid));
      return (
        head("Needs setup", "Boxcar needs a few things first.") +
        `<ul class="needs">${setup.missing.map((m) => `<li>${esc(m)}</li>`).join("")}</ul>` +
        (setup.manual ? `<pre class="steps">${esc(setup.manual)}</pre>` : "") +
        (setupSaid ? `<p class="none" role="status">${esc(setupSaid)}</p>` : "") +
        (setup.canInstall ? `<button type="button" class="btn main wide" data-u="install" ${installing ? "disabled" : ""}>${kindOf(s, me(s)) === "phone" ? "Allow" : "Install"}</button>` : "") +
        (commands(setup.manual) ? `<button type="button" class="btn wide" data-u="copy">Copy the command</button>` : "") +
        `<button type="button" class="btn wide" data-u="recheck">Check again</button>`
      );
    },
    room: (s) =>
      head("That will not fit", `${esc(s.names[other(s.from)])} is short by ${size(shortBy(s))}. Take something out and try again.`) +
      `<button type="button" class="btn main wide" data-u="list">Choose what to take out</button>`,
  };
  function show(k: Sheet) {
    open = k;
    if (k === "shelf") {
      notice = "";
      missing = null;
      void loadShelf();
    }
    if (k === "add") void loadDrives();
    painted = V[k](S());
    box.innerHTML = `<div class="in">${painted}</div>`;
    if (!box.open) box.showModal();
  }
  // redraw the open sheet, keeping scroll and focus
  function again() {
    if (!box.open || !open) return;
    const html = V[open](S());
    if (html === painted) return;
    const top = box.querySelector(".in")?.scrollTop ?? 0,
      a = document.activeElement as HTMLElement | null,
      { u, v, k } = a?.dataset ?? {},
      id = a?.id,
      caret = a instanceof HTMLInputElement && a.type !== "file" ? a.selectionStart : null;
    painted = html;
    box.innerHTML = `<div class="in">${html}</div>`;
    box.querySelector(".in")!.scrollTop = top;
    (id ? box.querySelector<HTMLElement>("#" + CSS.escape(id)) : u ? box.querySelector<HTMLElement>(`[data-u="${u}"]${v ? `[data-v="${CSS.escape(v)}"]` : ""}${k ? `[data-k="${CSS.escape(k)}"]` : ""}`) : null)?.focus();
    if (caret !== null) (document.activeElement as HTMLInputElement).setSelectionRange?.(caret, caret);
  }
  const shut = () => box.open && box.close();

  /* ---------- commands ---------- */
  function go() {
    const s = S();
    if (s.run === "go") return void run(backend.pause());
    // a paused trip may be carried on, or changed, while the link is away
    if (s.run === "pause") return void run(backend.start());
    if (s.link !== "on") return show("link");
    if (s.run === "done" || !pieces(s).length) return show("add");
    if (shortBy(s) > 0) return show("room");
    void run(backend.start());
  }
  const lot = (id: string) => S().lots.find((l) => l.id === id);
  document.addEventListener("click", (e) => {
    if (e.target === box) return void shut();
    const b = (e.target as Element).closest<HTMLElement>("[data-u]");
    if (!b) return;
    const u = b.dataset.u!,
      v = b.dataset.v ?? "",
      k = b.dataset.k;
    if (u === "close") shut();
    else if (u === "put") void run(backend.add({ suggestion: v }), `${S().suggestions?.find((f) => f.id === v)?.name ?? "Folder"} added`);
    else if (u === "pick") {
      const before = S().lots.length;
      void run(
        backend.add({ pick: v === "folder" ? "folder" : "files", drive: k }).then(() => {
          if (S().lots.length > before && open === "add") shut();
        }),
      );
    }
    else if (u === "cut") {
      const l = lot(v);
      if (l) void run(backend.remove(l.pieces.map((p) => p.id)));
    } else if (u === "first") {
      const l = lot(v);
      if (l) void run(backend.first(v), `${l.name} goes first`);
    } else if (u === "filter") {
      filter = v as typeof filter;
      again();
    } else if (u === "choose") {
      if (!picked.delete(+v)) picked.add(+v);
      notice = "";
      missing = null;
      again();
    } else if (u === "chooseall") {
      for (const r of rows ?? []) if ((filter === "all" || r.sent === (filter === "sent")) && takers(r, myKind()).length) picked.add(r.id);
      again();
    } else if (u === "unchoose") {
      picked.clear();
      notice = "";
      missing = null;
      again();
    } else if (u === "hand") void handTo(v as Partner);
    else if (u === "getapp") void backend.getApp(missing!).catch((e) => {
      notice = e instanceof Error ? e.message : String(e);
      again();
    });
    else if (u === "sopen") void run(backend.shelfOpen(+v)).then(loadShelf);
    else if (u === "sshow") void run(backend.shelfShow(+v)).then(loadShelf);
    else if (u === "sdrop") void run(backend.shelfRemove(+v)).then(loadShelf);
    else if (u === "on") void connect("host");
    else if (u === "join") join();
    else if (u === "scan") void scanCode();
    else if (u === "joining" || u === "back") {
      joining = u === "joining";
      again();
    } else if (u === "older") {
      older = !older;
      again();
    }
    else if (u === "code") void run(backend.newCode!());
    else if (u === "yes" || u === "no") void run(backend.answer!(u === "yes"));
    else if (u === "install") void install();
    else if (u === "recheck") void checkSetup();
    else if (u === "copy")
      void navigator.clipboard.writeText(commands(setup?.manual ?? "")).then(
        () => say("Copied"),
        () => say("Could not copy: select the command and copy it."),
      );
    else if (u === "check") void checkUpdate(false);
    else if (u === "update") void installUpdate();
    else if (u === "auto")
      void run(
        system!.setAutoCheck(!autoCheck).then(() => {
          autoCheck = !autoCheck;
          again();
        }),
      );
    else if (u === "hide") {
      hidden = $("#note").textContent ?? "";
      $("#note").hidden = true;
    }
    else if (u === "off") void run(backend.disconnect());
    else if (u === "seg") void run(k === "same" ? backend.setSetting("same", v as Settings["same"]) : backend.setSetting("speed", v as Settings["speed"]));
    else if (u === "ask") void run(backend.setSetting("ask", !S().settings.ask));
    else if (u === "swap") void run(backend.swap());
    else if (u === "stop") void run(backend.stop());
    else if (u === "fresh") void run(backend.clear().then(() => show("add")));
    else if (u in V) show(u as Sheet);
  });
  const take = (files: FileList) => {
    if (!backend.drop || !files.length) return;
    const n = Math.min(files.length, 400);
    shut();
    void run(backend.drop([...files]), `${count(n)} added`);
  };
  document.addEventListener("input", (e) => {
    const i = e.target as HTMLInputElement;
    const f = i.dataset?.f as keyof typeof form | undefined;
    if (f) form[f] = i.value;
  });
  document.addEventListener("change", (e) => {
    const i = e.target as HTMLInputElement;
    if (i.id === "own" && i.files) take(i.files);
  });
  for (const type of ["dragover", "drop"] as const)
    addEventListener(type, (e) => {
      e.preventDefault();
      if (!backend.drop) return;
      document.body.classList.toggle("over", type === "dragover");
      if (type === "drop" && e.dataTransfer) take(e.dataTransfer.files);
    });
  addEventListener("dragleave", () => document.body.classList.remove("over"));

  /* ---------- bar, words and the wagon strip ---------- */
  const cache = new WeakMap<Element, string>();
  const paint = (el: Element, html: string) => {
    if (cache.get(el) === html) return false;
    cache.set(el, html);
    el.innerHTML = html;
    return true;
  };
  const note = document.body.appendChild(Object.assign(document.createElement("div"), { id: "note", hidden: true }));
  note.setAttribute("role", "status");
  let hidden = "",
    shownNews = "",
    newsTimer = 0,
    offered = false;
  function words(s: Snapshot) {
    // a trip that has just ended, or dropped, may have put something on the shelf
    const moved = `${s.run} ${s.link} ${s.outcome?.title ?? ""}`;
    if (moved !== seen && box.open && open === "shelf") {
      void loadShelf();
      // where a sent item is gets noted a moment after it arrives
      setTimeout(() => void loadShelf(), 1500);
    }
    seen = moved;
    const chip =
      s.link === "on"
        ? noInternet(s)
          ? "Direct Wi-Fi, no internet used"
          : "Direct Wi-Fi"
        : s.reconnecting
          ? "Reconnecting"
          : s.link === "lost"
            ? "Link lost"
            : s.network
              ? "Waiting to be joined"
              : s.joined
                ? "Not connected"
                : "Connect devices";
    const way =
      s.canSwap === false
        ? `<span class="to">to</span>`
        : `<button type="button" class="ib" data-u="swap" aria-label="Swap direction" title="Swap direction">${icon("swap")}</button>`;
    paint($("#bar"), `<div class="way" role="group" aria-label="Direction"><b>${esc(s.names[s.from])}</b>${way}<b>${esc(s.names[other(s.from)])}</b></div><button type="button" class="chip ${s.link}" data-u="link">${icon(s.link === "on" ? "wifi" : "off", 20)}<span>${chip}</span></button><span class="sp"></span><button type="button" class="ib" data-u="list" aria-label="See the list" title="See the list">${icon("list")}</button><button type="button" class="ib" data-u="shelf" aria-label="Shelf: sent and received" title="Shelf">${icon("tray")}</button><button type="button" class="ib" data-u="set" aria-label="Settings" title="Settings">${icon("gear")}</button>`);

    // one line of news above the train: a problem, or how the last trip went
    const news = s.problem ?? s.network?.warning ?? (s.run === "done" ? (s.outcome?.detail ?? "") : "");
    if (news !== hidden) hidden = "";
    // good news makes way for the train by itself; a problem stays until closed
    if (news !== shownNews) {
      shownNews = news;
      clearTimeout(newsTimer);
      if (news && !s.problem && !s.network?.warning)
        newsTimer = window.setTimeout(() => {
          hidden = news;
          note.hidden = true;
        }, 12000);
    }
    note.hidden = !news || news === hidden;
    note.className = s.problem || s.network?.warning ? "bad" : "";
    paint(note, `<span>${esc(news)}</span><button type="button" class="ib" data-u="hide" aria-label="Hide this">${icon("x", 18)}</button>`);

    const t = totals(s),
      net = s.internetBytes === null ? "" : `, ${size(s.internetBytes)} of internet`,
      stop = `<button type="button" class="btn" data-u="stop">Stop here</button>`;
    let h: string;
    if (s.offer) h = `<h1 class="word">Receive ${count(s.offer.files)}?</h1><h2>${size(s.offer.bytes)} from ${esc(s.names[other(me(s))])}</h2><div class="acts"><button type="button" class="btn main" data-u="yes">Yes</button><button type="button" class="btn" data-u="no">No</button></div>`;
    else if (s.link === "lost" && busy(s)) h = `<h1 class="word">Bridge is up</h1><h2>${count(t.gotN)} already arrived</h2><div class="acts"><button type="button" class="btn main" data-u="link">Connection</button>${stop}</div>`;
    else if (s.run === "done") h = `<h1 class="word">${s.outcome ? esc(s.outcome.title) : `All ${t.n.toLocaleString("en")} arrived`}</h1><h2>${size(t.all)}${net}</h2><div class="acts"><button type="button" class="btn main" data-u="shelf">See the shelf</button><button type="button" class="btn" data-u="fresh">Send more</button></div>`;
    else if (busy(s)) h = `<h1 id="num"></h1><h2>${s.run === "pause" ? "files waiting" : "files still to go"}</h2><p id="eta"></p>${s.run === "pause" ? `<div class="acts">${stop}</div>` : ""}`;
    else if (!t.n) h = `<h1 class="word">Load the train</h1><h2>Any files, as many as you like</h2><div class="acts"><button type="button" class="btn main" data-u="add">${icon("plus")}Add files</button></div>`;
    else {
      const time = timeLeft(t.all, s.speed);
      h = `<h1>${t.n.toLocaleString("en")}</h1><h2>${t.n === 1 ? "file" : "files"}, ${size(t.all)}</h2><p>${time ? `${time} to` : "to"} ${esc(s.names[other(s.from)].replace(/^Other /, "the other "))}</p>`;
    }
    paint($("#say"), h);
    const eta = document.querySelector("#eta");
    if (eta) {
      const time = timeLeft(t.left, s.speed),
        rate = s.speed ? `, ${(s.speed / 1e6).toFixed(1)} MB/s` : "";
      eta.textContent = `${size(t.left)}${rate}${time ? `, ${time}` : ""}`;
      $("#num").textContent = t.leftN.toLocaleString("en");
    }
    $("#word").textContent = s.run === "done" ? "Arrived" : s.link === "lost" && s.run === "go" ? (noun(s, "pc") === noun(s, "phone") ? "Waiting for link" : `Waiting for ${noun(s, other(me(s)))}`) : s.run === "go" && s.link === "on" ? "Pull back to stop" : s.run === "pause" ? "Pull to carry on" : "Pull to go";
    $("#stick").setAttribute("aria-valuenow", String(+(s.run === "go" && s.link === "on")));
  }
  let shown = -1;
  function strip(s: Snapshot) {
    const u = $("#cars"),
      x = u.scrollLeft;
    const changed = paint(u, wagons.cars.map((c, i) => `<li class="${c.pieces.every(here) ? "in" : ""}" style="--c:${KIND_COLOR[c.kind]}"><button type="button" data-car="${i}"><u></u>${c.pieces.every(here) ? icon("check") : icon(c.kind)}<b>${esc(c.lot.name)}</b><small>${count(carFiles(c), c.kind)}<br>${size(carBytes(c))}</small></button></li>`).join("") + (busy(s) || s.run === "done" || s.offer ? "" : `<li class="plus"><button type="button" data-u="add">${icon("plus")}Add</button></li>`));
    if (changed) u.scrollLeft = x;
    const i = wagons.current();
    if (i !== shown) {
      shown = i;
      const li = u.children[Math.max(0, i)] as HTMLElement | undefined;
      if (li && busy(s)) u.scrollTo({ left: li.offsetLeft - 20, behavior: "smooth" });
    }
    if (i >= 0) {
      const bar = u.children[i]?.querySelector("u");
      if (bar) bar.style.width = (progress(wagons.cars[i].pieces) * 100).toFixed(1) + "%";
    }
  }
  const carFiles = (c: Car) => c.pieces.reduce((a, p) => a + p.files, 0);
  const carBytes = (c: Car) => c.pieces.reduce((a, p) => a + p.bytes, 0);

  /* ---------- one wagon's card ---------- */
  const tag = $("#tag");
  let tagKey = "";
  function card(c: Car, x: number, y: number) {
    const wait = c.pieces.every((p) => p.state === "wait"),
      first = wagons.cars.find((k) => k.pieces.every((p) => p.state === "wait"));
    const edit = wait && mine(S());
    tag.innerHTML = `<div><b>${esc(c.lot.name)}${c.parts > 1 ? `, wagon ${c.part + 1} of ${c.parts}` : ""}</b><small>${count(carFiles(c), c.kind)}, ${size(carBytes(c))}</small></div>${edit ? `${first?.lot.id !== c.lot.id ? `<button type="button" class="ib" id="fst" aria-label="Send this folder first" title="Send first" style="background:var(--wash)">${icon("first")}</button>` : ""}<button type="button" class="btn" id="out">Take off</button>` : c.pieces.every(here) ? icon("check") : ""}`;
    tag.hidden = false;
    tagKey = c.key;
    const w = tag.offsetWidth,
      h = tag.offsetHeight;
    tag.style.transform = `translate(${clamp(x - w / 2, 12, innerWidth - w - 12)}px,${clamp(y - h, 72, innerHeight - h - 12)}px)`;
    tag.querySelector("#out")?.addEventListener("click", () => {
      tag.hidden = true;
      void run(backend.remove(c.pieces.map((p) => p.id)));
    });
    tag.querySelector("#fst")?.addEventListener("click", () => {
      tag.hidden = true;
      void run(backend.first(c.lot.id), `${c.lot.name} goes first`);
    });
  }
  $("#cars").addEventListener("click", (e) => {
    const b = (e.target as Element).closest<HTMLElement>("[data-car]");
    if (!b) return;
    const r = b.getBoundingClientRect();
    card(wagons.cars[+b.dataset.car!], r.left + r.width / 2, r.top - 4);
  });
  document.addEventListener("pointerdown", (e) => {
    if (!(e.target as Element).closest("#tag,#stage,#cars")) tag.hidden = true;
  });

  /* ---------- the lever ---------- */
  const stick = $("#stick");
  let lever: number | null = null,
    pos = 0,
    grab: { x: number; v: number; far: number } | null = null;
  stick.addEventListener("pointerdown", (e) => {
    stick.setPointerCapture(e.pointerId);
    grab = { x: e.clientX, v: pos, far: 0 };
    lever = pos;
  });
  stick.addEventListener("pointermove", (e) => {
    if (!grab) return;
    const d = (e.clientX - grab.x) / 90;
    grab.far = Math.max(grab.far, Math.abs(d));
    lever = clamp(grab.v + d, 0, 1);
  });
  const letGo = () => {
    if (!grab) return;
    const running = S().run === "go",
      on = grab.far < 0.06 ? !running : lever! > 0.5;
    grab = null;
    lever = null;
    if (on !== running) go();
  };
  stick.addEventListener("pointerup", letGo);
  stick.addEventListener("pointercancel", letGo);
  stick.addEventListener("keydown", (e) => {
    const running = S().run === "go";
    if (["Enter", " "].includes(e.key)) {
      e.preventDefault();
      go();
    }
    if (["ArrowRight", "ArrowUp"].includes(e.key)) {
      e.preventDefault();
      if (!running) go();
    }
    if (["ArrowLeft", "ArrowDown"].includes(e.key)) {
      e.preventDefault();
      if (running) go();
    }
  });

  void meet();

  return {
    say,
    card,
    hideCard: () => (tag.hidden = true),
    /** After the snapshot changed. */
    update() {
      const s = S();
      words(s);
      strip(s);
      // a new offer is answered on the main screen, so nothing may cover it
      if (s.offer && !offered) shut();
      offered = !!s.offer;
      if (!tag.hidden && !wagons.cars.some((c) => c.key === tagKey)) tag.hidden = true;
      again();
    },
    frame(dt: number) {
      const target = lever ?? (S().run === "go" ? 1 : 0);
      pos += (target - pos) * (1 - Math.exp(-(grab ? 30 : 12) * dt));
      stick.style.transform = `rotate(${(-42 + pos * 84).toFixed(1)}deg)`;
    },
  };
}
export type UI = ReturnType<typeof createUI>;
