import type { Backend, Snapshot } from "./types";

/** What ships until the engine is joined on: an empty train that claims nothing. */
export function noBackend(): Backend {
  const state: Snapshot = {
    from: "pc",
    run: "idle",
    link: "off",
    names: { pc: "Laptop", phone: "Phone" },
    lots: [],
    speed: null,
    internetBytes: null,
    free: { pc: null, phone: null },
    arrived: [],
    settings: { same: "both", ask: false, speed: "full" },
    band: null,
    problem: null,
    pairing: null,
  };
  const listeners = new Set<() => void>();
  const notYet = () => Promise.reject(new Error("This version cannot send files yet."));
  return {
    snapshot: () => state,
    subscribe(listener) {
      listeners.add(listener);
      return () => listeners.delete(listener);
    },
    add: notYet,
    start: notYet,
    pause: notYet,
    stop: notYet,
    remove: notYet,
    first: notYet,
    async swap() {
      state.from = state.from === "pc" ? "phone" : "pc";
      listeners.forEach((f) => f());
    },
    clear: notYet,
    host: notYet,
    connect: notYet,
    disconnect: notYet,
    shelf: async () => [],
    shelfOpen: notYet,
    shelfShow: notYet,
    shelfRemove: notYet,
    handTo: notYet,
    getApp: notYet,
    setSetting: notYet,
  };
}
