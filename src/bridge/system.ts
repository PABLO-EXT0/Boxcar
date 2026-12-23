/**
 * The app itself rather than the transfer: what it needs on this device, and
 * updates. Each part is left off the screen if the app does not have it.
 */
import type { Invoke } from "./index";

export interface Setup {
  missing: string[];
  canInstall: boolean;
  /** Lines indented by four spaces are commands. */
  manual: string;
}

export interface Done {
  ok: boolean;
  message: string;
}

export interface Update {
  available: boolean;
  version: string;
  notes: string;
}

export function createSystem(invoke: Invoke, version: () => Promise<string>) {
  const orNull = <T>(p: Promise<T>) => p.catch(() => null);
  return {
    version: () => orNull(version()),
    setupCheck: () => orNull(invoke<Setup>("setup_check")),
    setupRun: () => invoke<Done>("setup_run"),
    /** Null where this build cannot update itself. */
    updateSettings: () => orNull(invoke<{ autoCheck: boolean }>("update_settings_get")),
    setAutoCheck: (autoCheck: boolean) => invoke("update_settings_set", { autoCheck }),
    updateCheck: () => invoke<Update>("update_check"),
    updateInstall: () => invoke<Done>("update_install"),
  };
}
export type System = ReturnType<typeof createSystem>;
