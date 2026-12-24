import jsQR from "jsqr";
import qrcode from "qrcode-generator";
import { describe, expect, it } from "vitest";
import { formatKey, parseKey, parseQr, qrText } from "./link";

const computer = { name: "Boxcar-abcd", password: "efgh2345" };
const phone = { name: "DIRECT-bx-7bcd", password: "efgh2345" };

describe("key", () => {
  it("goes there and back for both kinds of host", () => {
    expect(formatKey(computer)).toBe("abcd-efgh-2345");
    expect(formatKey(phone)).toBe("7bcd-efgh-2345");
    expect(parseKey("abcd-efgh-2345")).toEqual(computer);
    expect(parseKey(" 7BCD efgh2345 ")).toEqual(phone);
  });
  it("refuses what is not a key", () => {
    for (const bad of ["", "abcd-efgh-234", "abcd-efgh-23456", "abcd-efgh-234l", "abcd-efgh-234;"]) expect(parseKey(bad)).toBeNull();
  });
  it("has none for an older host's long password or another network", () => {
    expect(formatKey({ name: "Boxcar-abcd", password: "efgh2345efgh2345" })).toBeNull();
    expect(formatKey({ name: "Home", password: "efgh2345" })).toBeNull();
    expect(formatKey({ name: "DIRECT-bx-abcd", password: "efgh2345" })).toBeNull();
  });
});

describe("QR code", () => {
  it("carries the name, password and code, the code optional", () => {
    expect(parseQr(qrText(computer, "012345"))).toEqual({ ...computer, code: "012345" });
    expect(parseQr(qrText(phone, ""))).toEqual({ ...phone, code: "" });
  });
  it("accepts nothing but a Boxcar network", () => {
    for (const bad of [
      "https://example.com",
      "WIFI:S:Home;T:WPA;P:secret123;;",
      qrText({ name: "Home", password: "efgh2345" }, ""),
      qrText({ name: "Boxcar-abcd", password: "short" }, ""),
      qrText(computer, "12345"),
      qrText(computer, "1234567"),
      qrText(computer, "") + "&x=1",
      "boxcar:2?n=Boxcar-abcd&p=efgh2345&c=",
      qrText(computer, "") + " ".repeat(100),
    ])
      expect(parseQr(bad)).toBeNull();
  });
});

it("the scanner reads the code the host draws", () => {
  const qr = qrcode(0, "M");
  qr.addData(qrText(phone, "482913"));
  qr.make();
  const scale = 4,
    quiet = 4,
    side = (qr.getModuleCount() + 2 * quiet) * scale;
  const pixels = new Uint8ClampedArray(side * side * 4).fill(255);
  for (let y = 0; y < side; y++)
    for (let x = 0; x < side; x++) {
      const row = Math.floor(y / scale) - quiet,
        col = Math.floor(x / scale) - quiet;
      if (row >= 0 && col >= 0 && row < qr.getModuleCount() && col < qr.getModuleCount() && qr.isDark(row, col)) pixels.fill(0, (y * side + x) * 4, (y * side + x) * 4 + 3);
    }
  expect(parseQr(jsQR(pixels, side, side)!.data)).toEqual({ ...phone, code: "482913" });
});
