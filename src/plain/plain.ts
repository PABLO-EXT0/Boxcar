/** The same screen without 3D, for computers with no graphics card. */
import type { Backend, Side } from "../backend/types";
import { kindOf, other, totals } from "../model";

export function createPlain(host: HTMLElement, backend: Backend) {
  const el = document.createElement("div");
  el.id = "plain";
  const dev = (k: Side) => `<div class="dev" data-d="${k}"><b></b><small></small><span></span></div>`;
  el.innerHTML = `${dev("pc")}<div class="rail"><i></i></div>${dev("phone")}`;
  host.append(el);
  function update() {
    const s = backend.snapshot(), t = totals(s);
    el.classList.toggle("lost", s.link === "lost");
    for (const k of ["pc", "phone"] as const) {
      const d = el.querySelector(`[data-d="${k}"]`)!, src = k === s.from;
      d.classList.toggle("phone", kindOf(s, k) === "phone");
      d.querySelector("b")!.textContent = (src ? t.leftN : t.gotN).toLocaleString("en");
      d.querySelector("small")!.textContent = src ? "to go" : s.link === "on" ? "arrived" : s.link === "lost" ? "link lost" : "not connected";
      d.querySelector("span")!.textContent = s.names[k];
    }
    // the bar always fills from the sender towards the receiver
    const fill = el.querySelector<HTMLElement>(".rail i")!;
    fill.style.width = `${t.all ? (t.got / t.all) * 100 : 0}%`;
    fill.style.marginLeft = other(s.from) === "pc" ? "auto" : "0";
  }
  return { update, step() {}, draw() {}, dispose: () => el.remove() };
}
