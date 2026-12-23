/** The words around the train: top bar, wagon strip, lever and sheets. Shared by the 3D and plain views. */
import type { Backend, Kind, Settings, Snapshot } from "../backend/types";
import { busy, count, here, lotBytes, lotFiles, other, pieces, progress, shortBy, size, timeLeft, totals } from "../model";
import { type Car, type Wagons, KIND_COLOR } from "../wagons";

const P = { swap: "M7 4 3 8l4 4M3 8h14M17 12l4 4-4 4M21 16H7", plus: "M12 5v14M5 12h14", list: "M4 6h16M4 12h16M4 18h10", tray: "M12 3v11M7.5 9.5 12 14l4.5-4.5M4 15v4h16v-4", gear: "M4 7h9M19 7h1M4 17h1M11 17h9M16 4.5v5M8 14.5v5", x: "M6 6l12 12M18 6 6 18", check: "m5 12.5 4.5 4.5L19 7.5", wifi: "M3 9.5a13 13 0 0 1 18 0M6.5 13.2a8 8 0 0 1 11 0M10 16.8a3 3 0 0 1 4 0", off: "M3 9.5a13 13 0 0 1 5-3M14 6.300a13 13 0 0 1 7 3.200M6.500 13.200a8 8 0 0 1 4-2M10 16.800a3 3 0 0 1 4 0M4 4l16 16", photo: "M4 5h16v14H4zM4 16l5-5 4 4 3-3 4 4", video: "M4 5h16v14H4zM10 9v6l5-3z", song: "M9 18V6l10-2v12M9 18a2.500 2.500 0 1 1-5 0 2.500 2.500 0 0 1 5 0M19 16a2.500 2.500 0 1 1-5 0 2.500 2.500 0 0 1 5 0", doc: "M6 3h8l4 4v14H6zM9 12h6M9 16h6", zip: "M4 8l8-4 8 4v8l-8 4-8-4zM4 8l8 4 8-4M12 12v8", folder: "M3 6h6l2 2h10v11H3z", first: "M12 20V8M6.500 13 12 7.500 17.500 13M5 4h14" };
export const icon = (n: keyof typeof P, z = 22) =>
  `<svg viewBox="0 0 24 24" width="${z}" height="${z}" fill="none" stroke="currentColor" stroke-width="2.200" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="${P[n]}"/></svg>`;
const esc = (s: unknown) => String(s).replace(/[&<>"']/g, (c) => `&#${c.charCodeAt(0)};`);
const clamp = (x: number, a: number, b: number) => Math.min(b, Math.max(a, x));

type Sheet = "add" | "list" | "arrived" | "link" | "set" | "room";

export function createUI(backend: Backend, wagons: Wagons) {
  const $ = <E extends HTMLElement = HTMLElement>(q: string) => document.querySelector<E>(q)!;
  const S = () => backend.snapshot();
  const box = document.body.appendChild(Object.assign(document.createElement("dialog"), { id: "sheet" }));
  const toast = document.body.appendChild(Object.assign(document.createElement("div"), { id: "toast" }));
  toast.setAttribute("role", "status");
  let toastTimer = 0;
  const say = (t: string) => {
    toast.textContent = t;
    toast.classList.add("on");
    clearTimeout(toastTimer);
    toastTimer = window.setTimeout(() => toast.classList.remove("on"), 2600);
  };
  const run = async (p: Promise<void>, done?: string) => {
    try {
      await p;
      if (done) say(done);
    } catch (e) {
      say(e instanceof Error ? e.message : String(e));
    }
  };

  /* ---------- sheets ---------- */
  let open: Sheet | "" = "",
    painted = "";
  const head = (t: string, s = "") =>
    `<header><div><h2>${t}</h2>${s && `<p>${s}</p>`}</div><button type="button" class="ib" data-u="close" aria-label="Close">${icon("x")}</button></header>`;
  const row = (l: { kind: Kind; name: string }, files: number, bytes: number, right: string) =>
    `<li><span class="k">${icon(l.kind)}</span><div><b>${esc(l.name)}</b><small>${count(files, l.kind)}, ${size(bytes)}</small></div>${right}</li>`;
  const seg = <K extends "same" | "speed">(s: Snapshot, k: K, o: Record<Settings[K], string>) =>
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
      return head(`Add from ${esc(s.names[s.from])}`, "Whole folders are fine. Add as many as you like.") + `<ul>${offered.join("")}</ul>` + pick;
    },
    list: (s) => {
      const t = totals(s);
      const rows = s.lots.map((l, i) => {
        const g = l.pieces.filter(here).reduce((a, p) => a + p.files, 0),
          n = lotFiles(l),
          wait = l.pieces.some((p) => p.state === "wait");
        const right = g === n
          ? `<em>${icon("check", 18)}There</em>`
          : `${g ? `<em>${g} of ${n}</em>` : ""}${i && wait ? `<button type="button" class="ib" data-u="first" data-v="${esc(l.id)}" aria-label="Send ${esc(l.name)} first" title="Send first">${icon("first")}</button>` : ""}<button type="button" class="ib" data-u="cut" data-v="${esc(l.id)}" aria-label="Take out ${esc(l.name)}" title="Take out">${icon("x")}</button>`;
        return row(l, n, lotBytes(l), right);
      });
      return head(t.n ? `${count(t.n)}, ${size(t.all)}` : "Nothing picked yet", `From ${esc(s.names[s.from])} to ${esc(s.names[other(s.from)])}`) + `<ul>${rows.join("")}</ul><button type="button" class="btn wide" data-u="add">${icon("plus")}Add more</button>`;
    },
    arrived: (s) =>
      head("Arrived", "Everything that got through, newest first") +
      (s.arrived.length
        ? s.arrived
            .map((a) => `<section><h3>${esc(s.names[a.from])} to ${esc(s.names[other(a.from)])}<span>${count(a.lots.reduce((n, l) => n + l.files, 0))}, ${size(a.lots.reduce((n, l) => n + l.bytes, 0))}</span></h3><ul>${a.lots.map((l) => row(l, l.files, l.bytes, `<button type="button" class="btn" data-u="show" data-v="${esc(l.id)}">Open</button>`)).join("")}</ul></section>`)
            .join("")
        : `<p class="none">Nothing yet. Send something and it will be listed here.</p>`),
    link: (s) => {
      if (s.link === "on") {
        const stats = [
          s.internetBytes === null ? "" : `<div><b>${size(s.internetBytes)}</b><small>of internet used</small></div>`,
          s.band ? `<div><b>${esc(s.band)}</b><small>direct Wi-Fi</small></div>` : "",
        ].join("");
        return head(`Connected to ${esc(s.names.phone)}`, `The laptop makes its own Wi-Fi and the phone joins it.${noInternet(s) ? " Your router is not involved, so none of your internet quota is used." : ""}`) + (stats && `<div class="stat">${stats}</div>`) + `<button type="button" class="btn wide" data-u="off">Disconnect</button>`;
      }
      const why = s.problem ? `<p class="none">${esc(s.problem)}</p>` : "";
      if (s.link === "lost")
        return head(`${esc(s.names.phone)} went out of range`, "What already arrived is safe. Sending carries on from the same file when the phone is back.") + why + `<button type="button" class="btn main wide" data-u="on">${icon("wifi")}Phone is back</button>`;
      const code = s.pairing
        ? `${s.pairing.qr ? `<div class="qr"><img src="${esc(s.pairing.qr)}" alt="Pairing code"></div>` : ""}<p class="code">${esc(s.pairing.code)}</p>`
        : "";
      return head("Connect your phone", "Open the app on the phone and enter the code on the laptop's screen. You only do this once.") + code + why + `<button type="button" class="btn main wide" data-u="on">${icon("wifi")}Connect</button><p class="none">The laptop turns on its own Wi-Fi, and the phone joins.</p>`;
    },
    set: (s) =>
      head("Settings") +
      `<ul class="sets"><li><div><b>Save on the phone in</b><small>Photos go to the gallery, the rest to Downloads</small></div></li><li><div><b>If a file is already there</b></div>${seg(s, "same", { both: "Keep both", skip: "Skip it" })}</li><li><div><b>Ask before receiving</b><small>Say yes on the other device each time</small></div><button type="button" role="switch" class="sw" aria-label="Ask before receiving" aria-checked="${s.settings.ask}" data-u="ask"></button></li><li><div><b>Speed</b><small>Gentle leaves the laptop free for other work</small></div>${seg(s, "speed", { full: "Full", easy: "Gentle" })}</li></ul>`,
    room: (s) =>
      head("That will not fit", `${esc(s.names[other(s.from)])} is short by ${size(shortBy(s))}. Take something out and try again.`) +
      `<button type="button" class="btn main wide" data-u="list">Choose what to take out</button>`,
  };
  function show(k: Sheet) {
    open = k;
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
      { u, v } = a?.dataset ?? {},
      id = a?.id;
    painted = html;
    box.innerHTML = `<div class="in">${html}</div>`;
    box.querySelector(".in")!.scrollTop = top;
    (id ? box.querySelector<HTMLElement>("#" + CSS.escape(id)) : u ? box.querySelector<HTMLElement>(`[data-u="${u}"]${v ? `[data-v="${CSS.escape(v)}"]` : ""}`) : null)?.focus();
  }
  const shut = () => box.open && box.close();

  /* ---------- commands ---------- */
  function go() {
    const s = S();
    if (s.run === "go") return void run(backend.pause());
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
    else if (u === "pick") void run(backend.add({ pick: v === "folder" ? "folder" : "files" }));
    else if (u === "cut") {
      const l = lot(v);
      if (l) void run(backend.remove(l.pieces.map((p) => p.id)));
    } else if (u === "first") {
      const l = lot(v);
      if (l) void run(backend.first(v), `${l.name} goes first`);
    } else if (u === "show") void run(backend.open(v));
    else if (u === "on") void run(backend.connect().then(() => void shut()));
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
  function words(s: Snapshot) {
    const chip = s.link === "on" ? (noInternet(s) ? "Direct Wi-Fi, no internet used" : "Direct Wi-Fi") : s.link === "lost" ? "Out of range" : "Connect a phone";
    paint($("#bar"), `<div class="way" role="group" aria-label="Direction"><b>${esc(s.names[s.from])}</b><button type="button" class="ib" data-u="swap" aria-label="Swap direction" title="Swap direction">${icon("swap")}</button><b>${esc(s.names[other(s.from)])}</b></div><button type="button" class="chip ${s.link}" data-u="link">${icon(s.link === "on" ? "wifi" : "off", 20)}<span>${chip}</span></button><span class="sp"></span><button type="button" class="ib" data-u="list" aria-label="See the list" title="See the list">${icon("list")}</button><button type="button" class="ib" data-u="arrived" aria-label="Arrived" title="Arrived">${icon("tray")}</button><button type="button" class="ib" data-u="set" aria-label="Settings" title="Settings">${icon("gear")}</button>`);
    const t = totals(s),
      net = s.internetBytes === null ? "" : `, ${size(s.internetBytes)} of internet`;
    let h: string;
    if (s.link === "lost" && busy(s)) h = `<h1 class="word">Bridge is up</h1><h2>${count(t.gotN)} already arrived</h2><div class="acts"><button type="button" class="btn main" data-u="on">Phone is back</button></div>`;
    else if (s.run === "done") h = `<h1 class="word">All ${t.n.toLocaleString("en")} arrived</h1><h2>${size(t.all)}${net}</h2><div class="acts"><button type="button" class="btn main" data-u="arrived">Open</button><button type="button" class="btn" data-u="fresh">Send more</button></div>`;
    else if (busy(s)) h = `<h1 id="num"></h1><h2>${s.run === "pause" ? "files waiting" : "files still to go"}</h2><p id="eta"></p>${s.run === "pause" ? '<div class="acts"><button type="button" class="btn" data-u="stop">Stop here</button></div>' : ""}`;
    else if (!t.n) h = `<h1 class="word">Load the train</h1><h2>Any files, as many as you like</h2><div class="acts"><button type="button" class="btn main" data-u="add">${icon("plus")}Add files</button></div>`;
    else {
      const time = timeLeft(t.all, s.speed);
      h = `<h1>${t.n.toLocaleString("en")}</h1><h2>files, ${size(t.all)}</h2><p>${time ? `${time} to` : "to"} ${esc(s.names[other(s.from)])}</p>`;
    }
    paint($("#say"), h);
    const eta = document.querySelector("#eta");
    if (eta) {
      const time = timeLeft(t.left, s.speed);
      eta.textContent = `${size(t.left)}${time ? `, ${time}` : ""}`;
      $("#num").textContent = t.leftN.toLocaleString("en");
    }
    $("#word").textContent = s.run === "done" ? "Arrived" : s.link === "lost" && s.run === "go" ? "Waiting for phone" : s.run === "go" && s.link === "on" ? "Pull back to stop" : s.run === "pause" ? "Pull to carry on" : "Pull to go";
    $("#stick").setAttribute("aria-valuenow", String(+(s.run === "go" && s.link === "on")));
  }
  let shown = -1;
  function strip(s: Snapshot) {
    const u = $("#cars"),
      x = u.scrollLeft;
    const changed = paint(u, wagons.cars.map((c, i) => `<li class="${c.pieces.every(here) ? "in" : ""}" style="--c:${KIND_COLOR[c.kind]}"><button type="button" data-car="${i}"><u></u>${c.pieces.every(here) ? icon("check") : icon(c.kind)}<b>${esc(c.lot.name)}</b><small>${count(carFiles(c), c.kind)}<br>${size(carBytes(c))}</small></button></li>`).join("") + (busy(s) || s.run === "done" ? "" : `<li class="plus"><button type="button" data-u="add">${icon("plus")}Add</button></li>`));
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
    tag.innerHTML = `<div><b>${esc(c.lot.name)}${c.parts > 1 ? `, wagon ${c.part + 1} of ${c.parts}` : ""}</b><small>${count(carFiles(c), c.kind)}, ${size(carBytes(c))}</small></div>${wait ? `${first?.lot.id !== c.lot.id ? `<button type="button" class="ib" id="fst" aria-label="Send this folder first" title="Send first" style="background:var(--wash)">${icon("first")}</button>` : ""}<button type="button" class="btn" id="out">Take off</button>` : c.pieces.every(here) ? icon("check") : ""}`;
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

  return {
    say,
    card,
    hideCard: () => (tag.hidden = true),
    /** After the snapshot changed. */
    update() {
      const s = S();
      words(s);
      strip(s);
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
