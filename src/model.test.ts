import { describe, expect, it } from "vitest";
import { noBackend } from "./backend/none";
import { demoBackend } from "./demo/demo";
import { ago, shortBy, size, takers, timeLeft, totals } from "./model";

describe("words", () => {
  it("says nothing about time without a measured speed", () => expect(timeLeft(1e9, null)).toBe(""));
  it("formats sizes", () => expect([size(0), size(5e8), size(2.5e9)]).toEqual(["0 MB", "500 MB", "2.5 GB"]));
});

describe("the shipped backend", () => {
  it("claims nothing", async () => {
    const b = noBackend(), s = b.snapshot();
    expect(s).toMatchObject({ link: "off", lots: [], arrived: [], speed: null, internetBytes: null, band: null, pairing: null });
    expect(shortBy(s)).toBe(0);
    await expect(b.start()).rejects.toThrow(/cannot send/);
  });
});

describe("the demo backend", () => {
  it("removes, reorders and swaps", async () => {
    Object.assign(globalThis, { window: {}, document: { hidden: true } });
    const b = demoBackend(), s = () => b.snapshot();
    const all = totals(s()).n;
    await b.remove(s().lots[0].pieces.map((p) => p.id));
    expect(totals(s()).n).toBe(all - 84);
    const last = s().lots.at(-1)!.id;
    await b.first(last);
    expect(s().lots[0].id).toBe(last);
    await b.swap();
    expect(s().from).toBe("phone");
    await b.start();
    await expect(b.swap()).rejects.toThrow(/Wait/);
  });
});

it("says when in plain words", () => {
  const at = (y: number, m: number, d: number, h: number) => new Date(y, m, d, h, 5).getTime();
  const now = at(2026, 11, 24, 12);
  expect(ago(at(2026, 11, 24, 9) / 1000, now)).toBe("today 09:05");
  expect(ago(at(2026, 11, 23, 23) / 1000, now)).toBe("yesterday 23:05");
  expect(ago(at(2026, 11, 3, 18) / 1000, now)).toBe("3 Dec 18:05");
  expect(ago(at(2025, 0, 1, 0) / 1000, now)).toBe("1 Jan 2025 00:05");
});

describe("who can take a received entry", () => {
  const row = (kind: "photo" | "video" | "doc", more = {}) => ({ id: 1, name: "a", kind, folder: false, files: 1, bytes: 1, time: 0, sent: false, with: "phone" as const, there: true, open: true, show: true, note: null, ...more });
  it("offers only apps that can use it", () => {
    expect(takers(row("video"), "phone")).toEqual(["vidsize", "sleeve"]);
    expect(takers(row("photo"), "phone")).toEqual(["sleeve"]);
    expect(takers(row("photo"), "computer")).toEqual([]);
    expect(takers(row("doc"), "phone")).toEqual([]);
    expect(takers(row("doc", { folder: true }), "computer")).toEqual(["vidsize"]);
  });
  it("leaves out what was sent or is gone", () => {
    expect(takers(row("video", { sent: true }), "phone")).toEqual([]);
    expect(takers(row("video", { there: false }), "phone")).toEqual([]);
  });
});
