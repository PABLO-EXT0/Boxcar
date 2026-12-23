import { noBackend } from "./none";
import type { Backend } from "./types";

/**
 * Picks what drives the screen. The demo, with its made-up files, is only reachable in a build
 * or dev server started with VITE_DEMO=1; otherwise it is left out of the bundle entirely.
 * The real engine replaces `noBackend()` here.
 */
export async function createBackend(): Promise<Backend> {
  if (import.meta.env.VITE_DEMO === "1") {
    const { demoBackend } = await import("../demo/demo");
    return demoBackend();
  }
  return noBackend();
}
