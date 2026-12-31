/** Reads the other device's QR code with the phone's camera. All on this device. */
import { invoke } from "@tauri-apps/api/core";
import { parseQr } from "../link";

export type Scanned = NonNullable<ReturnType<typeof parseQr>>;

let busy = false;

/** `null` if closed or if it did not work; what went wrong has been said by then. */
export async function scan(): Promise<Scanned | null> {
  if (busy) return null;
  busy = true;
  try {
    // the native scanner of crates/tauri-plugin-link; no text means the person went back
    const { text } = await invoke<{ text?: string }>("plugin:link|scan");
    if (text === undefined) return null;
    const found = parseQr(text);
    if (!found) tell("That is not a Boxcar code.");
    return found;
  } catch (e) {
    const { code, message } = (e ?? {}) as { code?: string; message?: string };
    tell((code === "permission_denied" && message) || "The camera could not be used. Type the key instead.");
    return null;
  } finally {
    busy = false;
  }
}

/** A dialog of its own: a toast would be hidden behind the open sheet. */
function tell(message: string) {
  const box = document.body.appendChild(Object.assign(document.createElement("dialog"), { id: "scan" }));
  box.innerHTML = `<p role="alert"></p><button type="button" class="btn wide">OK</button>`;
  box.querySelector("p")!.textContent = message;
  box.querySelector("button")!.addEventListener("click", () => box.close());
  box.addEventListener("close", () => box.remove());
  box.showModal();
}
