/** Reads the other device's QR code with the camera. All on this device. */
import jsQR from "jsqr";
import { parseQr } from "../link";

export type Scanned = NonNullable<ReturnType<typeof parseQr>>;

/** `null` if closed; throws if there is no camera to use. The camera is off again either way. */
export async function scan(): Promise<Scanned | null> {
  if (!navigator.mediaDevices?.getUserMedia) throw new Error("no camera");
  const box = document.body.appendChild(Object.assign(document.createElement("dialog"), { id: "scan" }));
  box.innerHTML = `<video playsinline muted></video><p role="status">Point the camera at the code on the other device.</p><button type="button" class="btn wide">Cancel</button>`;
  const video = box.querySelector("video")!,
    said = box.querySelector("p")!,
    canvas = document.createElement("canvas");
  let stream: MediaStream | undefined, timer: number | undefined, over = false;
  const hide = () => document.hidden && box.close();
  try {
    return await new Promise<Scanned | null>((done, fail) => {
      let found: Scanned | null = null;
      box.addEventListener("close", () => done(found));
      box.querySelector("button")!.addEventListener("click", () => box.close());
      document.addEventListener("visibilitychange", hide);
      box.showModal();
      const look = () => {
        const w = video.videoWidth,
          h = video.videoHeight;
        if (w && h) {
          const k = Math.min(1, 720 / Math.max(w, h));
          canvas.width = Math.round(w * k);
          canvas.height = Math.round(h * k);
          const g = canvas.getContext("2d", { willReadFrequently: true })!;
          g.drawImage(video, 0, 0, canvas.width, canvas.height);
          const image = g.getImageData(0, 0, canvas.width, canvas.height);
          const text = jsQR(image.data, image.width, image.height, { inversionAttempts: "dontInvert" })?.data;
          if (text) {
            found = parseQr(text);
            if (found) return box.close();
            said.textContent = "That is not a Boxcar code.";
          }
        }
        timer = window.setTimeout(look, 150);
      };
      navigator.mediaDevices
        .getUserMedia({ video: { facingMode: "environment" }, audio: false })
        .then(async (s) => {
          // closed while Android was still asking
          if (over) return s.getTracks().forEach((t) => t.stop());
          stream = s;
          video.srcObject = s;
          await video.play();
          look();
        })
        .catch(fail);
    });
  } finally {
    over = true;
    clearTimeout(timer);
    stream?.getTracks().forEach((t) => t.stop());
    document.removeEventListener("visibilitychange", hide);
    box.remove();
  }
}
