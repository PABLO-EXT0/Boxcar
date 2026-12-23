/** A folder fills one or more wagons. */
import type { Kind, Lot, Piece, Snapshot } from "./backend/types";
import { here } from "./model";

const CAP: Record<Kind, number> = { photo: 28, video: 3, song: 16, doc: 14, zip: 1 };
export const KIND_COLOR: Record<Kind, string> = { photo: "#f5b52e", video: "#7c5ad6", song: "#ec6a9c", doc: "#2f9ed8", zip: "#e98a3a" };

export interface Car {
  key: string;
  lot: Lot;
  kind: Kind;
  pieces: Piece[];
  part: number;
  parts: number;
}

export function createWagons() {
  return {
    cars: [] as Car[],
    couple(s: Snapshot) {
      const next: Car[] = [];
      for (const lot of s.lots) {
        const cap = CAP[lot.kind],
          each = lot.pieces.length <= cap * 1.35 ? lot.pieces.length : cap;
        for (let i = 0, part = 0; i < lot.pieces.length; i += each, part++)
          next.push({ key: `${lot.id}.${part}`, lot, kind: lot.kind, pieces: lot.pieces.slice(i, i + each), part, parts: Math.ceil(lot.pieces.length / each) });
      }
      this.cars = next;
    },
    /** The first wagon that has not arrived, or -1. */
    current() {
      return this.cars.findIndex((c) => !c.pieces.every(here));
    },
  };
}
export type Wagons = ReturnType<typeof createWagons>;
