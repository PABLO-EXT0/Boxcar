/** Pictures printed on the toy files, drawn once each and shared. */
import * as THREE from "three";
import type { Kind, Piece } from "../backend/types";
import { hash } from "../model";

const HUES = ["#ff5a3c", "#ffc62b", "#22a7f0", "#ff7fb0", "#18b58a", "#8b5cf6"];
const EDGE: Record<Kind, string> = { photo: "#ffffff", video: "#57488a", song: "#2a2436", doc: "#f1edf8", zip: "#c98842" };
const RATIO: Record<Kind, [number, number]> = { photo: [1, 1], video: [1.7, 1], song: [1, 1], doc: [0.76, 1], zip: [1, 1] };

function cover(g: CanvasRenderingContext2D, im: HTMLImageElement, x: number, y: number, w: number, h: number) {
  const k = Math.max(w / im.width, h / im.height), a = w / k, b = h / k;
  g.drawImage(im, (im.width - a) / 2, (im.height - b) / 2, a, b, x, y, w, h);
}

function face(p: Piece, hue: number) {
  const W = p.kind === "video" ? 340 : p.kind === "doc" ? 150 : 200, H = 200;
  const c = Object.assign(document.createElement("canvas"), { width: W, height: H });
  const g = c.getContext("2d")!, t = new THREE.CanvasTexture(c);
  t.colorSpace = THREE.SRGBColorSpace;
  t.anisotropy = 4;
  const col = HUES[hue];
  const play = () => {
    g.fillStyle = "#fffd"; g.beginPath(); g.arc(W / 2, H / 2, 34, 0, 7); g.fill();
    g.fillStyle = "#17131f"; g.beginPath(); g.moveTo(W / 2 - 10, H / 2 - 17); g.lineTo(W / 2 + 20, H / 2); g.lineTo(W / 2 - 10, H / 2 + 17); g.fill();
  };
  if (p.kind === "photo") { g.fillStyle = "#fff"; g.fillRect(0, 0, W, H); g.fillStyle = "#d9d4e4"; g.fillRect(14, 14, W - 28, H - 46); }
  if (p.kind === "video") { g.fillStyle = "#17131f"; g.fillRect(0, 0, W, H); g.fillStyle = "#fff"; for (let x = 12; x < W; x += 32) { g.fillRect(x, 8, 16, 12); g.fillRect(x, H - 20, 16, 12); } }
  if (p.kind === "song") { g.fillStyle = "#1b1724"; g.fillRect(0, 0, W, H); g.strokeStyle = "#3b3548"; g.lineWidth = 2; for (let r = 58; r < 98; r += 9) { g.beginPath(); g.arc(100, 100, r, 0, 7); g.stroke(); } g.fillStyle = col; g.beginPath(); g.arc(100, 100, 48, 0, 7); g.fill(); g.fillStyle = "#fff"; g.beginPath(); g.arc(100, 100, 10, 0, 7); g.fill(); }
  if (p.kind === "doc") { g.fillStyle = "#fff"; g.fillRect(0, 0, W, H); g.fillStyle = col; g.fillRect(16, 18, W - 32, 40); g.fillStyle = "#b8b2c6"; for (let y = 76; y < 180; y += 19) g.fillRect(16, y, y > 160 ? 60 : W - 32, 8); }
  if (p.kind === "zip") { g.fillStyle = "#e0a45c"; g.fillRect(0, 0, W, H); g.fillStyle = "#c98842"; g.fillRect(84, 0, 32, H); g.fillStyle = "#5d3510"; for (let y = 6; y < 120; y += 16) g.fillRect(y % 32 < 16 ? 90 : 101, y, 10, 9); g.fillRect(88, 122, 24, 34); }
  if (p.kind === "photo" || p.kind === "video") {
    // without a preview the print is a plain colour
    if (!p.thumb) {
      g.fillStyle = col;
      if (p.kind === "photo") g.fillRect(14, 14, W - 28, H - 46);
      else { g.fillRect(0, 28, W, H - 56); play(); }
    } else {
      const im = new Image();
      im.onload = () => {
        if (p.kind === "photo") cover(g, im, 14, 14, W - 28, H - 46);
        else { cover(g, im, 0, 28, W, H - 56); play(); }
        t.needsUpdate = true;
      };
      im.src = p.thumb;
    }
  }
  return t;
}

const mats = new Map<string, THREE.MeshStandardMaterial[]>();
export function skins(p: Piece) {
  const hue = p.hue ?? hash(p.id) % 6;
  const key = p.thumb ? p.kind + p.thumb : p.kind + hue;
  let m = mats.get(key);
  if (!m) mats.set(key, (m = [new THREE.MeshStandardMaterial({ map: face(p, hue), roughness: 0.5 }), new THREE.MeshStandardMaterial({ color: EDGE[p.kind], roughness: 0.6 })]));
  return m;
}
/** Let go of every picture, when the whole train is replaced. */
export function dropSkins() {
  for (const [face, edge] of mats.values()) {
    face.map?.dispose();
    face.dispose();
    edge.dispose();
  }
  mats.clear();
}

// a rounded slab, 1 high, picture on the front and back
export function slab(w: number, h: number, d: number, r: number, bevel = 0.04) {
  const s = new THREE.Shape(), x = w / 2 - bevel, y = h / 2 - bevel;
  r = Math.max(0.001, r - bevel);
  s.moveTo(-x + r, -y); s.lineTo(x - r, -y); s.absarc(x - r, -y + r, r, -Math.PI / 2, 0); s.lineTo(x, y - r); s.absarc(x - r, y - r, r, 0, Math.PI / 2); s.lineTo(-x + r, y); s.absarc(-x + r, y - r, r, Math.PI / 2, Math.PI); s.lineTo(-x, -y + r); s.absarc(-x + r, -y + r, r, Math.PI, Math.PI * 1.5);
  const g = new THREE.ExtrudeGeometry(s, { depth: d - bevel * 2, bevelEnabled: bevel > 0, bevelSize: bevel, bevelThickness: bevel, bevelSegments: 2, curveSegments: r * 2 > h * 0.9 ? 14 : 5 });
  g.translate(0, 0, -d / 2 + bevel);
  const p = g.attributes.position, u = g.attributes.uv;
  for (let i = 0; i < p.count; i++) u.setXY(i, p.getX(i) / w + 0.5, p.getY(i) / h + 0.5);
  return g;
}
export const GEO = Object.fromEntries(
  Object.entries(RATIO).map(([k, [w, h]]) => [k, slab(w, h, k === "zip" ? 0.9 : k === "video" ? 0.5 : 0.34, k === "song" ? 0.5 : k === "doc" ? 0.05 : 0.09)]),
) as Record<Kind, THREE.ExtrudeGeometry>;

/** Move a camera along its own view line until all points sit inside a rectangle of the screen (pixels). */
export function frame(cam: THREE.PerspectiveCamera, pts: THREE.Vector3[], W: number, H: number, r: { x: number; y: number; w: number; h: number }) {
  const v = new THREE.Vector3(), right = new THREE.Vector3(), up = new THREE.Vector3(), back = new THREE.Vector3();
  cam.aspect = W / H;
  cam.updateProjectionMatrix();
  for (let n = 0; n < 14; n++) {
    cam.updateMatrixWorld();
    let x0 = 9e9, x1 = -9e9, y0 = 9e9, y1 = -9e9;
    for (const p of pts) {
      v.copy(p).project(cam);
      const x = ((v.x + 1) / 2) * W, y = ((1 - v.y) / 2) * H;
      x0 = Math.min(x0, x); x1 = Math.max(x1, x); y0 = Math.min(y0, y); y1 = Math.max(y1, y);
    }
    cam.matrixWorld.extractBasis(right, up, back);
    v.set(0, 0, 0);
    for (const p of pts) v.add(p);
    v.divideScalar(pts.length);
    const d = Math.abs(v.sub(cam.position).dot(back)), px = (2 * d * Math.tan((cam.fov * Math.PI) / 360)) / H;
    const k = Math.max((x1 - x0) / r.w, (y1 - y0) / r.h);
    cam.position.addScaledVector(right, ((x0 + x1) / 2 - r.x - r.w / 2) * px).addScaledVector(up, -((y0 + y1) / 2 - r.y - r.h / 2) * px).addScaledVector(back, d * (k - 1));
  }
}
