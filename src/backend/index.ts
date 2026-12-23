import { getVersion } from "@tauri-apps/api/app";
import { invoke, isTauri } from "@tauri-apps/api/core";
import { bridgeBackend } from "../bridge";
import { createSystem, type System } from "../bridge/system";
import { noBackend } from "./none";
import type { Backend } from "./types";

/**
 * Picks what drives the screen: the app, or in a plain browser an empty train.
 * The demo, with its made-up files, is only reachable in a build or dev server
 * started with VITE_DEMO=1; otherwise it is left out of the bundle entirely.
 */
export async function createBackend(): Promise<{ backend: Backend; system?: System }> {
  if (import.meta.env.VITE_DEMO === "1") {
    const { demoBackend } = await import("../demo/demo");
    return { backend: demoBackend() };
  }
  if (!isTauri()) return { backend: noBackend() };
  return { backend: await bridgeBackend(invoke), system: createSystem(invoke, getVersion) };
}
