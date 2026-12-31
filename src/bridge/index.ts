/**
 * Joins the screen to the app: `Snapshot` comes from the Rust side as it is
 * (src-tauri/src/bridge.rs), polled, and every command is one `invoke`.
 */
import type { Arrived, Backend, Drive, Handed, ShelfRow, Snapshot } from "../backend/types";

export type Invoke = <T>(command: string, args?: Record<string, unknown>) => Promise<T>;

const POLL_MS = 200;

export async function bridgeBackend(invoke: Invoke): Promise<Backend> {
  const read = async () => {
    const view = await invoke<Snapshot>("bridge_view");
    // the app says who sends; there is nothing to swap
    view.canSwap = false;
    return view;
  };
  let state = await read();
  let seen = JSON.stringify(state);
  const listeners = new Set<() => void>();
  let asking: Promise<void> | null = null;
  const refresh = () =>
    (asking ??= read()
      .then((view) => {
        const text = JSON.stringify(view);
        if (text === seen) return;
        seen = text;
        state = view;
        listeners.forEach((f) => f());
      })
      .finally(() => (asking = null)));
  const poll = async () => {
    await refresh().catch((e) => console.warn(e));
    setTimeout(poll, POLL_MS);
  };
  setTimeout(poll, POLL_MS);

  async function send<T = void>(command: string, args?: Record<string, unknown>): Promise<T> {
    try {
      return await invoke<T>(command, args);
    } catch (e) {
      throw e instanceof Error ? e : new Error(String(e));
    } finally {
      // an answer already on its way may be from before the command
      await asking?.catch(() => {});
      await refresh().catch(() => {});
    }
  }

  return {
    snapshot: () => state,
    subscribe(listener) {
      listeners.add(listener);
      return () => listeners.delete(listener);
    },
    async add(what) {
      const skipped = await send<number>("bridge_add", {
        folders: "pick" in what && what.pick === "folder",
        drive: ("drive" in what && what.drive) || null,
      });
      if (skipped > 0) throw new Error(`${skipped} could not be read and ${skipped === 1 ? "is" : "are"} not included.`);
    },
    drives: () => invoke<Drive[]>("bridge_drives"),
    start: () => send("bridge_start"),
    pause: () => send("bridge_pause"),
    stop: () => send("bridge_stop"),
    remove: (pieces) => send("bridge_remove", { pieces }),
    first: (lot) => send("bridge_first", { lot }),
    swap: () => Promise.reject(new Error("Add files on the device that should send them.")),
    clear: () => send("bridge_clear"),
    host: () => send("bridge_host"),
    connect: (details) => send("bridge_connect", { details: details ?? null }),
    disconnect: () => send("bridge_disconnect"),
    newCode: () => send("bridge_new_code"),
    answer: (yes) => send("bridge_answer", { yes }),
    shelf: () => invoke<ShelfRow[]>("bridge_shelf"),
    shelfOpen: (id) => send("bridge_shelf_open", { id }),
    shelfShow: (id) => send("bridge_shelf_show", { id }),
    shelfRemove: (id) => send("bridge_shelf_remove", { id }),
    takeShared: () => send<Arrived>("bridge_take_shared"),
    handTo: (ids, app) => invoke<Handed>("bridge_hand_to", { ids, app }),
    getApp: (app) => invoke("bridge_get_app", { app }),
    async setSetting(key, value) {
      if (key === "ask") await send("bridge_ask", { ask: value });
    },
  };
}
