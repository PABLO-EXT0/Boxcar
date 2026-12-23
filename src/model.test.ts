import { describe, expect, it } from "vitest";
import { noBackend } from "./backend/none";
import { demoBackend } from "./demo/demo";
import { shortBy, size, timeLeft, totals } from "./model";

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
