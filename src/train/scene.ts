/** The island, the two devices, the drawbridges and the train. Ported from the mockup's train.js. */
import * as T from "three";
import type { Backend, DeviceKind, Piece, Side, Snapshot } from "../backend/types";
import { here, hash, kindOf, other, progress, totals } from "../model";
import type { UI } from "../ui/ui";
import { type Car, type Wagons, KIND_COLOR } from "../wagons";
import { GEO, dropSkins, frame, skins, slab } from "./art";

const clamp = (x: number, a: number, b: number) => Math.min(b, Math.max(a, x)),
  ease = (a: number, b: number, k: number, dt: number) => a + (b - a) * (1 - Math.exp(-k * dt));

type XZ = [number, number];
type End = { g: T.Group; c: HTMLCanvasElement; tx: T.CanvasTexture; dir: T.Vector3; n?: number; bounce: number };
type Wagon = { g: T.Group; car: Car; n: number; v: number };
type Layout = { W: number; H: number; phone: boolean; a: number; b: number; br: number[]; cam: T.Vector3; q: T.Quaternion };

export function createScene(host: HTMLElement, backend: Backend, wagons: Wagons, ui: UI) {
  // throws where there is no usable graphics card; the caller then shows the plain view
  const R = new T.WebGLRenderer({ antialias: true, powerPreference: "high-performance" });
  R.setPixelRatio(Math.min(devicePixelRatio, 1.75));
  R.shadowMap.enabled = true;
  R.shadowMap.type = T.PCFSoftShadowMap;
  R.localClippingEnabled = true;
  host.append(R.domElement);
  const S = (): Snapshot => backend.snapshot();

  const sc = new T.Scene(), cam = new T.PerspectiveCamera(20, 1, 1, 300);
  sc.background = new T.Color("#35b8d4");
  sc.add(new T.HemisphereLight("#ffffff", "#ffe9bd", 1.9));
  const sun = new T.DirectionalLight("#fff1d8", 2.7);
  sun.position.set(-11, 20, 9);
  sun.castShadow = true;
  sun.shadow.mapSize.set(2048, 2048);
  Object.assign(sun.shadow.camera, { left: -17, right: 17, top: 17, bottom: -17, near: 1, far: 60 });
  sun.shadow.bias = -0.0006;
  sun.shadow.normalBias = 0.04;
  sc.add(sun);
  const mat = (c: string, o?: T.MeshStandardMaterialParameters) => new T.MeshStandardMaterial({ color: c, roughness: 0.55, ...o });
  const mesh = <M extends T.Material | T.Material[]>(g: T.BufferGeometry, m: M, par: T.Object3D, x = 0, y = 0, z = 0) => {
    const k = new T.Mesh(g, m);
    k.position.set(x, y, z);
    k.castShadow = k.receiveShadow = true;
    par.add(k);
    return k;
  };
  const cyl = (a: number, b: number, h: number, n = 24) => new T.CylinderGeometry(a, b, h, n),
    bx = (x: number, y: number, z: number, r = 0.05) => slab(x, y, z, r, Math.min(0.03, x / 4, y / 4));
  const M = { grass: mat("#86c94f", { roughness: 1 }), sand: mat("#f6dda0", { roughness: 1 }), foam: new T.MeshBasicMaterial({ color: "#8fdcea" }), wood: mat("#d59a5b", { roughness: 0.8 }), wood2: mat("#b97a3f", { roughness: 0.8 }), rail: mat("#5b4a43", { roughness: 0.4 }), leaf: mat("#3f9d4b", { roughness: 0.9 }), leaf2: mat("#59b14a", { roughness: 0.9 }), white: mat("#fffaf0", { roughness: 0.35 }), coral: mat("#ff6b4a", { roughness: 0.35 }), dark: mat("#17303a", { roughness: 0.7 }), glow: new T.MeshBasicMaterial({ color: "#0d2028" }) };
  let land = new T.Group(), curve: T.CatmullRomCurve3, len = 1;
  const ends = {} as Record<Side, End>;
  let L: Layout | undefined;
  sc.add(land);
  const shared = new Set<T.BufferGeometry>(Object.values(GEO));
  const free3d = (o: T.Object3D) =>
    o.traverse((k) => {
      const g = (k as T.Mesh).geometry;
      if (g && !shared.has(g)) g.dispose();
      if (k instanceof T.InstancedMesh) k.dispose();
    });

  // closed blobs of land from a ring of points
  function blob(pts: XZ[], grow: number, h: number, m: T.Material, y: number) {
    const c = new T.CatmullRomCurve3(pts.map(([x, z]) => new T.Vector3(x, 0, z)), true), v = c.getPoints(90), s = new T.Shape();
    const q = v.map((p, i) => {
      const a = v[(i + 1) % 90], b = v[(i + 89) % 90], dx = a.x - b.x, dz = a.z - b.z, l = Math.hypot(dx, dz) || 1;
      return new T.Vector2(p.x + (dz / l) * grow, -(p.z - (dx / l) * grow));
    });
    s.setFromPoints(q.slice(0, 90));
    const g = new T.ExtrudeGeometry(s, { depth: h, bevelEnabled: h > 0.1, bevelSize: 0.1, bevelThickness: 0.08, bevelSegments: 2 });
    g.rotateX(-Math.PI / 2);
    const k = mesh(g, m, land, 0, y, 0);
    k.castShadow = h > 0.3;
    return k;
  }
  const ring = (x: number, z: number, r: number, sq = 1): XZ[] =>
    Array.from({ length: 10 }, (_, i) => {
      const a = (-i / 10) * Math.PI * 2, k = r * (1 + 0.07 * Math.sin(i * 2.7));
      return [x + Math.cos(a) * k * sq, z + Math.sin(a) * k];
    });
  function isle(p: XZ[]) {
    blob(p, 0.75, 0.02, M.foam, -0.62).receiveShadow = false;
    blob(p, 0.3, 0.35, M.sand, -0.55);
    blob(p, -0.12, 0.22, M.grass, -0.3);
  }
  const sea = mesh(new T.PlaneGeometry(400, 400), mat("#35b8d4", { roughness: 0.9 }), sc, 0, -0.66, 0);
  sea.rotation.x = -Math.PI / 2;
  sea.castShadow = false;

  // a laptop and a phone have the same shape whichever role they are in
  const GATE = 1.95, wide = { computer: 4.6, phone: 2.7 }, tall = { computer: 3.1, phone: 4.7 };
  const kind = (k: Side): DeviceKind => kindOf(S(), k);
  let built = ""; // the pair the island was made for
  const pair = () => `${kind("pc")} ${kind("phone")}`;
  // stands behind the track end, with a tunnel in its screen. dir points out of the screen
  function device(k: Side, x: number, z: number, dir: T.Vector3) {
    const laptop = kind(k) === "computer";
    const g = new T.Group(), w = wide[kind(k)], h = tall[kind(k)], m = laptop ? M.white : M.coral, d = 0.5;
    land.add(g);
    g.position.set(x, 0, z);
    g.rotation.y = Math.atan2(dir.x, dir.z);
    const o = GATE / 2, top = 1.9;
    const hole = (W: number, H: number, lift: number, r: number) => {
      const s = new T.Shape(), a = W / 2;
      s.moveTo(-o, lift); s.lineTo(-a + r, lift); s.absarc(-a + r, lift + r, r, -Math.PI / 2, -Math.PI, true); s.lineTo(-a, H - r); s.absarc(-a + r, H - r, r, Math.PI, Math.PI / 2, true); s.lineTo(a - r, H); s.absarc(a - r, H - r, r, Math.PI / 2, 0, true); s.lineTo(a, lift + r); s.absarc(a - r, lift + r, r, 0, -Math.PI / 2, true); s.lineTo(o, lift); s.lineTo(o, top - o); s.absarc(0, top - o, o, 0, Math.PI, false); s.lineTo(-o, lift);
      return s;
    };
    mesh(new T.ExtrudeGeometry(hole(w, h, 0, laptop ? 0.24 : 0.42), { depth: d, bevelEnabled: true, bevelSize: 0.05, bevelThickness: 0.05, bevelSegments: 3, curveSegments: 14 }), m, g, 0, 0, -d);
    const c = document.createElement("canvas");
    c.width = 512;
    c.height = Math.round((512 * (h - 0.36)) / (w - 0.36));
    const tx = new T.CanvasTexture(c);
    tx.colorSpace = T.SRGBColorSpace;
    tx.anisotropy = 4;
    const sg = new T.ShapeGeometry(hole(w - 0.36, h - 0.18, 0.01, laptop ? 0.12 : 0.28), 14), p = sg.attributes.position, u = sg.attributes.uv;
    for (let i = 0; i < p.count; i++) u.setXY(i, p.getX(i) / (w - 0.36) + 0.5, p.getY(i) / (h - 0.18));
    mesh(sg, new T.MeshBasicMaterial({ map: tx }), g, 0, 0, 0.062).castShadow = false;
    mesh(new T.PlaneGeometry(w - 0.6, h - 0.6), M.glow, g, 0, h / 2, -d - 0.06).castShadow = false;
    mesh(new T.TorusGeometry(o + 0.02, 0.07, 10, 40, Math.PI), m, g, 0, top - o, 0.07);
    for (const s of [-1, 1]) mesh(cyl(0.07, 0.07, top - o, 12), m, g, s * (o + 0.02), (top - o) / 2, 0.07);
    if (laptop) {
      const deckL = mesh(bx(w + 0.1, 0.16, 1.0, 0.08), m, g, 0, 0.02, 0.55);
      deckL.scale.x = (w / 2 - o - 0.12) / (w + 0.1);
      deckL.position.x = -(w / 2 + o + 0.02) / 2;
      const deckR = deckL.clone();
      deckR.position.x *= -1;
      g.add(deckR);
      for (const s of [-1, 1]) for (let a = 0; a < 3; a++) for (let b = 0; b < 3; b++) mesh(bx(0.26, 0.06, 0.2, 0.03), M.dark, g, s * (1.27 + a * 0.36), 0.12, 0.32 + b * 0.27);
    } else mesh(bx(0.5, 0.1, 0.06, 0.05), M.dark, g, 0, h - 0.3, 0.07);
    ends[k] = { g, c, tx, dir, bounce: 0 };
    paint(k);
  }
  function paint(k: Side) {
    const e = ends[k];
    if (!e) return;
    const s = S(), g = e.c.getContext("2d")!, t = totals(s), W = e.c.width, H = e.c.height;
    const laptop = kind(k) === "computer";
    g.fillStyle = laptop ? "#1f5f78" : "#24506b"; g.fillRect(0, 0, W, H);
    g.fillStyle = laptop ? "#2b7690" : "#30647f"; g.beginPath(); g.arc(W * 0.8, H * 0.2, W * 0.34, 0, 7); g.fill();
    const src = k === s.from, n = src ? t.leftN : t.gotN;
    g.fillStyle = "#fff8e8"; g.textAlign = "center";
    const big = laptop ? 84 : 138, y = laptop ? 64 : 220; // the laptop's label must clear the tunnel
    g.font = `400 ${big}px Paytone`; g.fillText(n.toLocaleString("en"), W / 2, y);
    g.font = `700 ${big * 0.44}px Figtree`; g.fillText(src ? "to go" : s.link === "on" ? "arrived" : s.link === "lost" ? "link lost" : "not connected", W / 2, y + big * 0.54);
    e.tx.needsUpdate = true;
    e.n = n;
  }

  // a wooden drawbridge at each device
  const bridges = {} as Record<Side, { f: T.Group; a: number }>;
  function bridge(k: Side, e: End, near: number, long: number) {
    const g = new T.Group();
    land.add(g);
    g.position.set(e.g.position.x + e.dir.x * near, -0.02, e.g.position.z + e.dir.z * near);
    g.rotation.y = Math.atan2(e.dir.x, e.dir.z);
    const f = new T.Group();
    g.add(f);
    const n = Math.round(long / 0.27);
    for (let i = 0; i < n; i++) mesh(bx(1.7, 0.1, 0.22, 0.03), i % 2 ? M.wood : M.wood2, f, 0, -0.02, ((i + 0.5) * long) / n);
    for (const s of [-1, 1]) {
      mesh(bx(0.07, 0.09, long, 0.02), M.rail, f, s * 0.3, 0.09, long / 2);
      mesh(bx(0.1, 0.2, long, 0.02), M.wood2, f, s * 0.87, 0.06, long / 2);
    }
    bridges[k] = { f, a: 0 };
  }

  const planes = [new T.Plane(), new T.Plane()];
  function terrain(l: Layout) {
    built = pair();
    for (const e of Object.values(ends)) e.tx.dispose();
    free3d(land);
    sc.remove(land);
    land = new T.Group();
    sc.add(land);
    const ph = l.phone, V = (x: number, z: number) => new T.Vector3(x, 0, z), near = 0.75, long = 2.0;
    const pc = ph ? V(-2.75, -5.6) : V(-9.4, -2.6), fo = ph ? V(3.0, -5.6) : V(9.6, -2.6), dp = (ph ? V(0, 1) : V(0.42, 1)).normalize(), df = (ph ? V(0, 1) : V(-0.42, 1)).normalize();
    const al = (o: T.Vector3, d: T.Vector3, k: number) => V(o.x + d.x * k, o.z + d.z * k),
      mid = ph ? [V(-2.7, 1.2), V(-2.2, 3.2), V(0.2, 4.5), V(2.7, 3.4), V(3.0, 1.2)] : [V(-6.2, 3.0), V(-3.4, 3.7), V(-1.2, 1.0), V(1.5, 0.7), V(3.4, 3.4), V(6.3, 3.0)];
    const pts = [al(pc, dp, -9), al(pc, dp, -4), al(pc, dp, 0), al(pc, dp, 1.5), al(pc, dp, near + long + 0.3), ...mid, al(fo, df, near + long + 0.3), al(fo, df, 1.5), al(fo, df, 0), al(fo, df, -4), al(fo, df, -9)];
    curve = new T.CatmullRomCurve3(pts, false, "centripetal");
    curve.arcLengthDivisions = 1200;
    len = curve.getLength();
    const find = (p: T.Vector3) => {
      let b = 0, d = 1e9;
      for (let i = 0; i <= 1200; i++) {
        const e = curve.getPointAt(i / 1200).distanceTo(p);
        if (e < d) { d = e; b = i / 1200; }
      }
      return b * len;
    };
    l.a = find(pc);
    l.b = find(fo);
    // each island fits what stands on it
    for (const [k, at] of [["pc", pc], ["phone", fo]] as const) {
      const laptop = kind(k) === "computer";
      isle(ring(at.x, at.z - 0.35, laptop ? (ph ? 1.75 : 2.1) : ph ? 1.5 : 1.8, laptop ? (ph ? 1.35 : 1.45) : 1.05));
    }
    const z0 = pc.z + dp.z * (near + long);
    isle(ph ? [[-4.6, z0 + 0.3], [-4.4, 3.4], [-2.6, 5.7], [0.4, 6.2], [3.3, 5.5], [4.7, 3], [4.7, z0 + 0.3], [3, z0 + 0.02], [0.3, z0 + 0.7], [-2.7, z0 + 0.02]] : [[-9.2, z0 + 0.9], [-8.9, 3.4], [-6.2, 5.2], [-2.5, 5.5], [1, 4.9], [4, 5.4], [7.5, 5], [9.3, 3], [9.2, z0 + 0.6], [7.6, z0 + 0.05], [4.6, -0.9], [1.2, -2.6], [-2.4, -2.4], [-5, -0.8], [-7.2, z0 + 0.05]]);
    device("pc", pc.x, pc.z, dp);
    device("phone", fo.x, fo.z, df);
    bridge("pc", ends.pc, near, long);
    bridge("phone", ends.phone, near, long);
    // track, left out where the drawbridges are
    const N = Math.floor((l.b - l.a) / 0.42), sl = new T.InstancedMesh(bx(1.15, 0.09, 0.2, 0.02), M.wood2, N), o = new T.Object3D();
    let n = 0;
    l.br = [l.a + near, l.a + near + long, l.b - near - long, l.b - near];
    for (let i = 0; i < N; i++) {
      const s = l.a + (i + 0.5) * 0.42;
      if ((s > l.br[0] && s < l.br[1]) || (s > l.br[2] && s < l.br[3])) continue;
      const p = curve.getPointAt(s / len), t = curve.getTangentAt(s / len);
      o.position.set(p.x, -0.01, p.z);
      o.rotation.y = Math.atan2(t.x, t.z);
      o.updateMatrix();
      sl.setMatrixAt(n++, o.matrix);
    }
    sl.count = n;
    sl.castShadow = sl.receiveShadow = true;
    land.add(sl);
    for (const [a, b] of [[l.a - 1, l.br[0]], [l.br[1], l.br[2]], [l.br[3], l.b + 1]])
      for (const s of [-1, 1]) {
        const v: T.Vector3[] = [], c = Math.max(4, Math.ceil((b - a) * 5));
        for (let i = 0; i <= c; i++) {
          const u = (a + ((b - a) * i) / c) / len, p = curve.getPointAt(u), t = curve.getTangentAt(u);
          v.push(new T.Vector3(p.x + t.z * 0.3 * s, 0.09, p.z - t.x * 0.3 * s));
        }
        mesh(new T.TubeGeometry(new T.CatmullRomCurve3(v), c * 2, 0.05, 6), M.rail, land);
      }
    // trees, hills, a little house
    const free = (x: number, z: number, r: number) => {
      for (let i = 0; i <= 120; i++) {
        const p = curve.getPointAt(i / 120);
        if (Math.hypot(p.x - x, p.z - z) < r) return false;
      }
      return true;
    };
    const tree = (x: number, z: number, s: number, k: number) => {
      if (!free(x, z, 1.0 + s * 0.25)) return;
      const g = new T.Group();
      g.position.set(x, 0, z);
      g.scale.setScalar(s);
      land.add(g);
      mesh(cyl(0.09, 0.12, 0.5, 10), M.wood2, g, 0, 0.2, 0);
      if (k) {
        mesh(new T.ConeGeometry(0.62, 1.1, 20), M.leaf, g, 0, 0.9, 0);
        mesh(new T.ConeGeometry(0.46, 0.9, 20), M.leaf, g, 0, 1.45, 0);
      } else mesh(new T.SphereGeometry(0.62, 22, 16), M.leaf2, g, 0, 1.0, 0);
    };
    const spots: [number, number, number, number][] = ph ? [[-0.6, -1.6, 1, 1], [0.5, -1.2, 0.8, 0], [-0.3, 0.5, 1.1, 0], [0.8, 0.9, 0.9, 1], [0.1, 2.2, 0.8, 1], [-4.1, 2.6, 0.8, 1], [4.2, 1, 0.75, 0], [-3.9, 0.1, 0.7, 0], [4.1, 3.4, 0.9, 1], [-1.8, 5.1, 0.7, 1]] : [[-3.4, 0.6, 1.1, 1], [-4.4, 1.5, 0.8, 0], [-2.5, -1.2, 1, 0], [-1.6, -1.5, 1.3, 1], [0.2, 2.7, 1.1, 0], [1.1, 3.3, 0.8, 1], [-0.6, 3.8, 0.9, 1], [4.4, 0.7, 1.2, 1], [5.4, 1.2, 0.8, 0], [3.4, -0.1, 0.8, 0], [-8.3, 2.7, 0.9, 1], [8.7, 2.8, 0.8, 0], [8.0, 4.1, 1, 1], [-7.4, 4.3, 0.7, 0], [2.2, 4.4, 0.7, 0], [0.8, -1.7, 0.9, 1], [-4.9, 4.7, 0.6, 1]];
    spots.forEach((a) => tree(...a));
    if (!ph) {
      const hs = new T.Group();
      hs.position.set(2.0, 0, -1.15);
      hs.rotation.y = 0.4;
      land.add(hs);
      mesh(bx(1.1, 0.8, 0.9, 0.04), M.white, hs, 0, 0.38, 0);
      mesh(cyl(0.001, 0.92, 0.62, 4), M.coral, hs, 0, 1.08, 0).rotation.y = Math.PI / 4;
      mesh(bx(0.26, 0.46, 0.05, 0.03), M.dark, hs, 0, 0.22, 0.47);
    }
    planes[0].setFromNormalAndCoplanarPoint(new T.Vector3(dp.x, 0, dp.z), V(pc.x - dp.x * 0.45, pc.z - dp.z * 0.45));
    planes[1].setFromNormalAndCoplanarPoint(new T.Vector3(df.x, 0, df.z), V(fo.x - df.x * 0.45, fo.z - df.z * 0.45));
  }

  /* ---------- the train ---------- */
  const clip = <M extends T.Material>(m: M) => {
    if (!m.clippingPlanes) {
      m.clippingPlanes = planes;
      m.clipIntersection = false;
      m.clipShadows = true;
    }
    return m;
  };
  const red = clip(mat("#e2362f", { roughness: 0.3 })), blk = clip(mat("#1d2b31", { roughness: 0.5 })), brass = clip(mat("#f7c548", { roughness: 0.25, metalness: 0.35 })), cream = clip(mat("#fff3d6", { roughness: 0.5 })), pine = clip(mat("#e0ab6c", { roughness: 0.8 }));
  const paints = Object.fromEntries(Object.entries(KIND_COLOR).map(([k, c]) => [k, clip(mat(c, { roughness: 0.45 }))]));
  const wheel = cyl(0.2, 0.2, 0.1, 22).rotateX(Math.PI / 2), hub = cyl(0.08, 0.08, 0.12, 12).rotateX(Math.PI / 2);
  shared.add(wheel).add(hub);
  const wheels = (g: T.Object3D, xs: number[], r = 1) =>
    xs.map((x) => [-1, 1].map((s) => {
      const w = mesh(wheel, blk, g, x, 0.2 * r + 0.1, s * 0.42);
      w.scale.set(r, r, 1);
      mesh(hub, brass, w);
      return w;
    })).flat();
  const CARL = 1.5, GAP = 0.22, PITCH = CARL + GAP, LOCO = 2.0;
  const loco = new T.Group();
  sc.add(loco);
  {
    const g = loco, along = (a: number, b: number, h: number, n = 28) => cyl(a, b, h, n).rotateZ(Math.PI / 2);
    mesh(bx(1.95, 0.18, 0.8, 0.06), blk, g, 0, 0.42, 0);
    mesh(along(0.36, 0.36, 1.15), red, g, 0.3, 0.85, 0);
    mesh(along(0.385, 0.385, 0.1), brass, g, 0.55, 0.85, 0);
    mesh(along(0.3, 0.3, 0.12), blk, g, 0.9, 0.85, 0);
    mesh(cyl(0.17, 0.11, 0.42, 18), blk, g, 0.62, 1.36, 0);
    mesh(cyl(0.2, 0.2, 0.08, 18), brass, g, 0.62, 1.56, 0);
    mesh(new T.SphereGeometry(0.17, 18, 12), brass, g, 0.12, 1.2, 0);
    for (const s of [-1, 1]) for (const x of [-0.86, -0.4]) mesh(bx(0.08, 0.62, 0.08, 0.02), red, g, x, 1.18, s * 0.33);
    mesh(bx(0.6, 0.5, 0.76, 0.05), red, g, -0.63, 0.74, 0);
    mesh(bx(0.78, 0.1, 0.96, 0.05), cream, g, -0.63, 1.53, 0);
    mesh(along(0.09, 0.09, 0.08, 14), cream, g, 0.98, 0.98, 0);
    mesh(new T.ConeGeometry(0.42, 0.4, 4).rotateY(Math.PI / 4).rotateZ(-Math.PI / 2), brass, g, 1.06, 0.3, 0).scale.set(0.8, 0.5, 0.9);
    g.userData.w = [...wheels(g, [0.62, 0.12], 0.95), ...wheels(g, [-0.55], 1.25)];
  }
  const skinClip = (p: Piece) => {
    const s = skins(p);
    s.forEach(clip);
    return s;
  };
  function makeCar(c: Car) {
    const g = new T.Group(), m = paints[c.kind];
    sc.add(g);
    g.userData.key = c.key;
    mesh(bx(CARL, 0.14, 0.82, 0.05), blk, g, 0, 0.4, 0);
    g.userData.w = wheels(g, [-0.45, 0.45], 0.9);
    mesh(bx(0.3, 0.06, 0.1, 0.02), blk, g, CARL / 2 + 0.1, 0.38, 0);
    if (c.kind === "video" || c.kind === "zip") mesh(bx(CARL, 0.12, 0.9, 0.04), m, g, 0, 0.52, 0);
    else {
      for (const s of [-1, 1]) {
        mesh(bx(CARL, 0.42, 0.07, 0.04), m, g, 0, 0.66, s * 0.42);
        mesh(bx(0.07, 0.42, 0.84, 0.03), m, g, s * (CARL / 2 - 0.035), 0.66, 0);
      }
      mesh(bx(CARL - 0.1, 0.08, 0.8, 0.02), pine, g, 0, 0.5, 0);
    }
    const put = (p: Piece, x: number, y: number, z: number, h: number, rx = 0, ry = 0, rz = 0, d = 1) => {
      const k = mesh(GEO[p.kind], skinClip(p), g, x, y, z);
      k.scale.set(h, h, h * d);
      k.rotation.set(rx, ry, rz);
    };
    const P = c.pieces, n = P.length, id = hash(c.lot.id), j = (i: number) => Math.sin(i * 12.9 + id) * 0.5;
    if (c.kind === "photo") for (let i = 0; i < Math.min(n, 11); i++) put(P[i], -0.52 + (i % 6) * 0.21 + (i > 5 ? 0.1 : 0), 0.88 + (i > 5 ? 0.3 : 0) + j(i) * 0.1, (i > 5 ? -0.16 : 0.12) + j(i + 3) * 0.12, 0.5, -0.12, j(i) * 0.5, j(i + 1) * 0.5, 0.35);
    if (c.kind === "video") {
      const k = Math.min(n, 3);
      if (k === 1) put(P[0], 0, 1.02, 0, 0.84, 0, 0, 0, 1.1);
      else for (let i = 0; i < k; i++) put(P[i], i === 2 ? 0 : i ? 0.38 : -0.38, i === 2 ? 1.18 : 0.8, 0, i === 2 ? 0.54 : 0.43, 0, 0, i === 2 ? 0.04 : 0, 1.4);
    }
    if (c.kind === "song") for (let i = 0; i < Math.min(n, 9); i++) put(P[i], -0.5 + i * 0.125, 0.94 + j(i) * 0.05, j(i + 2) * 0.1, 0.62, 0, 0.85, 0, 0.22);
    if (c.kind === "doc") for (let i = 0; i < Math.min(n, 8); i++) put(P[i], -0.5 + (i % 4) * 0.33, 0.86 + (i > 3 ? 0.16 : 0), i > 3 ? -0.18 : 0.15, 0.56, -0.15, j(i) * 0.3, j(i + 5) * 0.2, 0.3);
    if (c.kind === "zip") put(P[0], 0, 0.98, 0, 0.8, 0, 0, 0, 1);
    return g;
  }
  const trucks = new Map<string, Wagon>(), flung: Wagon[] = [];
  const bin = (w: Wagon) => {
    sc.remove(w.g);
    free3d(w.g);
  };
  function couple() {
    const keep = new Set(wagons.cars.map((c) => c.key));
    for (const [key, w] of trucks)
      if (!keep.has(key)) {
        trucks.delete(key);
        w.v = 6;
        flung.push(w);
      }
    for (const car of wagons.cars) {
      let w = trucks.get(car.key);
      if (w && w.n !== car.pieces.length) {
        bin(w);
        w = undefined;
      }
      if (!w) trucks.set(car.key, (w = { g: makeCar(car), car, n: car.pieces.length, v: 0 }));
      w.car = car;
    }
  }
  function uncouple() {
    for (const w of [...trucks.values(), ...flung]) bin(w);
    trucks.clear();
    flung.length = 0;
    dropSkins();
  }

  const steam: { k: T.Mesh; t: number; r: number; dx: number }[] = [];
  {
    const g = new T.SphereGeometry(0.2, 14, 10), m = clip(new T.MeshStandardMaterial({ color: "#fff", roughness: 1 }));
    for (let i = 0; i < 16; i++) {
      const k = mesh(g, m, sc);
      k.visible = false;
      k.receiveShadow = false;
      steam.push({ k, t: 9, r: 1, dx: 1 });
    }
  }
  let head = 0, vel = 0, puff = 0, toot = 0;
  const way = (s: number) => (S().from === "pc" ? s : L!.a + L!.b - s); // both directions run on the same rails
  function sit(g: T.Group, s: number, dt: number) {
    const u = clamp(way(s) / len, 0, 1), p = curve.getPointAt(u), t = curve.getTangentAt(u), k = S().from === "pc" ? 1 : -1;
    g.position.set(p.x, 0.02, p.z);
    g.rotation.y = Math.atan2(-t.z * k, t.x * k);
    g.visible = way(s) > L!.a - 2.2 && way(s) < L!.b + 2.2;
    (g.userData.w as T.Object3D[]).forEach((w) => (w.rotation.z -= (vel * dt) / 0.19));
  }
  // where the front of the train should be: each wagon is inside the other device exactly when its files are
  const tailOf = (i: number) => LOCO / 2 + GAP + CARL * 0.5 + i * PITCH; // distance from loco middle to wagon middle
  function goal() {
    const s = S(), l = L!, n = wagons.cars.length, i = wagons.current(), rest = Math.min(l.br[2] - 1.7, l.a + LOCO / 2 + n * PITCH + 1.9);
    if (!n) return l.a - 1.6;
    if (s.run === "idle") return rest;
    if (s.run === "done" || i < 0) return l.b + tailOf(n - 1) + 1.6;
    const at = (k: number) => (k < 0 ? rest : l.b + tailOf(k) + 0.9), f = progress(wagons.cars[i].pieces);
    let g = at(i - 1) + (at(i) - at(i - 1)) * (i ? f : Math.min(1, f));
    if (s.link !== "on") g = Math.min(g, l.br[2] - 0.25 + (i ? tailOf(i) - CARL / 2 - 0.15 : -LOCO / 2));
    return g;
  }

  /* ---------- what changed since last time ---------- */
  let seen: { from: Side; run: string; got: number } | undefined;
  function update() {
    const s = S(), got = totals(s).gotN;
    // the other device turned out to be a different kind
    if (L && built !== pair()) {
      terrain(L);
      aim(yaw);
    }
    if (seen && seen.from !== s.from) {
      uncouple();
      if (L) head = L.a - 1.5;
      document.querySelector("#cars")!.scrollLeft = 0;
    } else if (seen?.run === "done" && s.run !== "done") {
      uncouple();
      if (L) head = L.a - 1.5;
    }
    couple();
    for (const k of ["pc", "phone"] as const) paint(k);
    const end = ends[other(s.from)];
    if (end && seen && seen.from === s.from) {
      if (s.run === "done" && seen.run !== "done") end.bounce = 1;
      else if (got > seen.got) end.bounce = Math.max(end.bounce, 0.25);
    }
    seen = { from: s.from, run: s.run, got };
  }

  /* ---------- touching the train, turning the island ---------- */
  const ray = new T.Raycaster(), v2 = new T.Vector2();
  let dn: { x: number; y: number; yaw: number; far: number; h: ReturnType<typeof hit> } | null = null, yaw = 0, yawT = 0;
  const hit = (e: PointerEvent): "loco" | Car | undefined => {
    const r = host.getBoundingClientRect();
    v2.set(((e.clientX - r.left) / r.width) * 2 - 1, 1 - ((e.clientY - r.top) / r.height) * 2);
    ray.setFromCamera(v2, cam);
    const h = ray.intersectObjects([loco, ...[...trucks.values()].filter((w) => w.g.visible).map((w) => w.g)], true)[0];
    for (let o: T.Object3D | null | undefined = h?.object; o; o = o.parent) {
      if (o === loco) return "loco";
      if (o.userData.key) return trucks.get(o.userData.key)?.car;
    }
  };
  host.addEventListener("pointerdown", (e) => {
    ui.hideCard();
    dn = { x: e.clientX, y: e.clientY, yaw: yawT, far: 0, h: hit(e) };
    host.setPointerCapture(e.pointerId);
  });
  host.addEventListener("pointermove", (e) => {
    if (dn) {
      dn.far = Math.max(dn.far, Math.hypot(e.clientX - dn.x, e.clientY - dn.y));
      if (dn.far > 8) yawT = clamp(dn.yaw - ((e.clientX - dn.x) / L!.W) * 1.6, -0.5, 0.5);
    } else if (e.pointerType === "mouse") host.style.cursor = hit(e) ? "pointer" : "grab";
  });
  host.addEventListener("pointerup", (e) => {
    if (dn && dn.far <= 8) {
      if (dn.h === "loco") toot = 1;
      else if (dn.h) ui.card(dn.h, e.clientX, e.clientY - 20);
    }
    dn = null;
  });
  host.addEventListener("pointercancel", () => (dn = null));

  /* ---------- every frame ---------- */
  const CV = new T.Vector3(), UP = new T.Vector3(0, 1, 0);
  function layout() {
    const W = host.clientWidth, H = host.clientHeight;
    if (!W || !H) return;
    // the upright island, except where the stage is a low strip: a phone on its side
    const ph = W <= 700 && !(W >= 480 && W > H * 1.8), was = L?.phone;
    L = { a: 0, b: 0, br: [], cam: new T.Vector3(), q: new T.Quaternion(), ...L, W, H, phone: ph };
    R.setSize(W, H, false);
    if (was !== ph) {
      terrain(L);
      head = Math.max(L.a - 1.5, Math.min(head, L.b));
      if (was !== undefined) head = goal();
    }
    aim(yaw);
  }
  // Where the camera stands before it is turned. A phone has no spare room beside the island, so there it
  // also backs off and re-centres for the turn: both devices and the whole track stay on screen.
  let aimed = 0;
  function aim(turn: number) {
    const { W, H, phone: ph } = L!;
    // the top corner of each device, and as far out as the wider ones reach
    const h = (k: Side) => tall[kind(k)] + 0.2,
      out = (k: Side) => Math.max(0, wide[kind(k)] - wide[k === "pc" ? "computer" : "phone"]) / 2,
      l = out("pc"),
      r = out("phone");
    const V = (x: number, y: number, z: number) => new T.Vector3(x, y, z),
      pts = ph ? [V(-5.2 - l, 0, -5.6), V(4.9 + r, 0, -5.6), V(3 + r, h("phone"), -5.6), V(-2.7 - l, h("pc") - 0.3, -5.6), V(-4.8, 0, 4.4), V(4.9, 0, 4.4), V(0.4, 0, 6.6)] : [V(-12.6, 0, -2.6), V(12 + r, 0, -2.6), V(9.6 + r, h("phone"), -2.6), V(-9.4, h("pc"), -2.8), V(-6.4, 0, 5.8), V(6.6, 0, 5.8)];
    if (ph) {
      // the outer corners only matter once turned; they grow out of the middle, so the view at rest is unchanged
      const t = Math.min(1, Math.abs(turn) / 0.12),
        corners = [V(-5.4, -0.3, -6), V(-5.1, 3.2, -5.6), V(4.4, 4.8, -5.6), V(5, -0.3, -6), V(-4.9, 0, -2.6), V(5, 0, -2.6), V(5, 0, 3), V(-4.8, 0, 3.4), V(3.5, 0, 5.8), V(-2.8, 0, 6)];
      for (const p of corners) pts.push(p.multiplyScalar(t));
      for (const p of pts) p.applyAxisAngle(UP, -turn);
    }
    cam.position.set(0, ph ? 40 : 31, ph ? 40 : 45);
    cam.lookAt(0, 0, 0);
    frame(cam, pts, W, H, ph ? { x: 6, y: 110, w: W - 12, h: H - 110 - 34 } : { x: 30, y: 74, w: W - 60, h: H - 74 - 44 });
    L!.cam.copy(cam.position);
    L!.q.copy(cam.quaternion);
    aimed = turn;
  }
  let time = 0;
  function step(dt: number) {
    if (!L) return;
    const s = S();
    time += dt;
    const g0 = head, tgt = goal(), far = tgt - head, cap = s.run === "done" ? 9 : 7, wantV = clamp(far * 2.4, -5, cap);
    vel += clamp(wantV - vel, -14 * dt, 9 * dt * (s.run === "go" ? 1.2 : 1));
    if (Math.abs(far) < 0.01 && Math.abs(vel) < 0.05) { head = tgt; vel = 0; } else head += vel * dt;
    if (vel > 0 && head > tgt) { head = tgt; vel = 0; }
    if (s.run === "go" && Math.abs(head - g0) < 1e-5) vel = 0;
    const cu = wagons.current(), cut = s.link !== "on" && cu > 0; // what has arrived stays inside when the rest backs away
    sit(loco, cut ? Math.max(head, L.b + tailOf(0) + 0.9) : head, dt);
    wagons.cars.forEach((c, i) => {
      const w = trucks.get(c.key);
      if (!w) return;
      sit(w.g, cut && i < cu ? Math.max(head - tailOf(i), L!.b + 0.9) : head - tailOf(i), dt);
      w.g.position.y += Math.sin(time * 19 + i * 2) * Math.min(1, Math.abs(vel) / 3) * 0.018;
    });
    loco.position.y += Math.sin(time * 23) * Math.min(1, Math.abs(vel) / 3) * 0.02;
    loco.scale.y = 1 + Math.sin(toot * Math.PI) * 0.12;
    toot = Math.max(0, toot - dt * 2.4);
    for (let i = flung.length - 1; i >= 0; i--) {
      const w = flung[i];
      w.v -= 20 * dt;
      w.g.position.y += w.v * dt;
      w.g.position.z += 4.5 * dt;
      w.g.rotation.x += 3 * dt;
      w.g.visible = true;
      if (w.g.position.y < -3) { bin(w); flung.splice(i, 1); }
    }
    puff -= dt * (Math.abs(vel) > 0.15 ? 1 + Math.abs(vel) * 0.35 : 0.12) + (toot > 0.6 ? dt * 9 : 0);
    if (puff < 0 && loco.visible) {
      puff = 0.22;
      const p = steam.reduce((a, b) => (b.t > a.t ? b : a));
      p.t = 0;
      CV.set(0.62, 1.75, 0).applyMatrix4(loco.matrixWorld);
      p.k.position.copy(CV);
      p.r = 0.6 + Math.random() * 0.6;
      p.dx = 0.5 + Math.random() * 0.6;
    }
    for (const p of steam) {
      p.t += dt * 0.85;
      p.k.visible = p.t < 1;
      if (p.k.visible) {
        p.k.position.y += dt * 1.5;
        p.k.position.x -= dt * p.dx;
        p.k.position.z -= dt * 0.3;
        p.k.scale.setScalar(p.r * Math.sin(Math.min(1, p.t * 1.05) * Math.PI) * 1.5 + 0.01);
      }
    }
    const to = other(s.from);
    for (const k of ["pc", "phone"] as const) {
      const b = bridges[k], front = head - (cu > 0 ? tailOf(cu) - CARL / 2 - 0.15 : -LOCO / 2);
      const up = k === to && s.link !== "on" && front < L.br[2] + 0.05;
      b.a = ease(b.a, up ? 1 : 0, 5, dt);
      b.f.rotation.x = -b.a * 1.05;
      const e = ends[k];
      e.bounce = Math.max(0, e.bounce - dt * 1.4);
      const squash = Math.sin(e.bounce * Math.PI * 3) * e.bounce;
      e.g.scale.set(1 - squash * 0.04, 1 + squash * 0.07, 1);
    }
    yaw = ease(yaw, yawT, 7, dt);
    if (L.phone && Math.abs(yaw - aimed) > 1e-4) aim(yaw);
    cam.position.copy(L.cam);
    cam.quaternion.copy(L.q);
    if (Math.abs(yaw) > 1e-4) {
      cam.position.applyAxisAngle(UP, yaw);
      cam.rotateOnWorldAxis(UP, yaw);
    }
  }

  layout();
  couple();
  if (L) head = goal() - (wagons.cars.some((c) => !c.pieces.every(here)) ? 7 : 0);
  const sizes = new ResizeObserver(layout);
  sizes.observe(host);
  void document.fonts.load("40px Paytone").then(() => {
    for (const k of ["pc", "phone"] as const) paint(k);
  });

  return {
    update,
    step,
    draw: () => L && R.render(sc, cam),
    dispose() {
      sizes.disconnect();
      uncouple();
      R.dispose();
      R.domElement.remove();
    },
    canvas: R.domElement,
  };
}
