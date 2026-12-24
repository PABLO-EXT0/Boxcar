import qrcode from "qrcode-generator";

/** A QR code as inline SVG, black on white so that it reads in any theme. */
export function qrSvg(text: string): string {
  const qr = qrcode(0, "M");
  qr.addData(text);
  qr.make();
  return qr.createSvgTag({ cellSize: 4, margin: 16, scalable: true });
}
