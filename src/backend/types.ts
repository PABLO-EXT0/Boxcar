/**
 * The only thing the screen knows about the transfer. The real engine (src/bridge) and the
 * demo (src/demo) both implement `Backend`; the screen never invents state of its own.
 *
 * Rules for an implementation:
 * - Call every listener after any change. The screen redraws only what differs, so calling often is fine.
 * - `snapshot()` may return the same mutated object; the screen keeps no references between calls.
 * - Unknown values are `null`. Never fill in a guess: the screen says nothing about a null.
 * - Commands reject with an `Error` whose message is shown to the user as written.
 */

export type Side = "pc" | "phone";
/** What a device is. `Side` is the role it has: "pc" hosts, "phone" joins. */
export type DeviceKind = "computer" | "phone";
export type Kind = "photo" | "video" | "song" | "doc" | "zip";
export type Run = "idle" | "go" | "pause" | "done";
export type Link = "on" | "lost" | "off";

/** One thing you can see on a wagon: a file, or a bundle of files when a folder is huge. */
export interface Piece {
  /** Stable for as long as the piece is listed. */
  id: string;
  kind: Kind;
  name: string;
  /** Number of files in this piece (1 unless bundled). Folders over 90 files should be bundled. */
  files: number;
  bytes: number;
  /** Bytes that have arrived. */
  sent: number;
  /** "here" only once every file in it is on the other device and checked. */
  state: "wait" | "move" | "here";
  /** Preview picture for photos and videos (URL the page may load: self, data: or blob:). */
  thumb?: string;
  /** 0 to 5, picks the toy colour of tracks and documents. Derived from the id when absent. */
  hue?: number;
}

/** A folder somebody added. */
export interface Lot {
  id: string;
  name: string;
  kind: Kind;
  pieces: Piece[];
}

/** One finished trip. */
export interface Arrival {
  from: Side;
  lots: { id: string; name: string; kind: Kind; files: number; bytes: number }[];
}

/** One line of the shelf: something this device sent or received. */
export interface ShelfRow {
  id: number;
  name: string;
  kind: Kind;
  /** A whole folder, listed once. */
  folder: boolean;
  files: number;
  bytes: number;
  /** Seconds since 1970. */
  time: number;
  /** Sent from this device; otherwise received on it. */
  sent: boolean;
  /** What the other device was. */
  with: DeviceKind;
  /** Still where it was. */
  there: boolean;
  open: boolean;
  /** "Show in folder" does something. */
  show: boolean;
  /** Why it cannot be opened. */
  note: string | null;
}

export interface Settings {
  ask: boolean;
  /** Left out where the app cannot do it; the screen then does not offer it. */
  same?: "both" | "skip";
  speed?: "full" | "easy";
}

/** An app received files can be handed to. */
export type Partner = "vidsize" | "sleeve";

/** How a hand-over went. With `missing`, the app is not here and nothing was done. */
export interface Handed {
  sent: number;
  left_out: number;
  missing: boolean;
}

/** Files other apps gave to Boxcar since the last look. */
export interface Arrived {
  added: number;
  /** Held until the trip under way ends. */
  waiting: number;
  skipped: number;
}

/** What a joining device needs to reach the host. `code` is empty when connecting again. */
export interface Details {
  name: string;
  password: string;
  code: string;
}

export interface Snapshot {
  /** Which device is sending. */
  from: Side;
  run: Run;
  link: Link;
  names: Record<Side, string>;
  /** In sending order. Lots that have fully arrived stay listed until `clear` or `swap`. */
  lots: Lot[];
  /** Measured bytes per second, or null when nothing has been measured. */
  speed: number | null;
  /** Measured bytes of internet used by the transfer link. The screen says "0 MB" only for a real 0. */
  internetBytes: number | null;
  /** Free space per device in bytes, or null when unknown. */
  free: Record<Side, number | null>;
  /** Newest first. */
  arrived: Arrival[];
  settings: Settings;
  /** Radio band in use, such as "5 GHz". */
  band: string | null;
  /** Why direct Wi-Fi failed, in plain words. */
  problem: string | null;
  /** The code to type on the joining device. Host only. */
  pairing: { code: string } | null;
  /** The role of the device this screen is on. Left out means "pc". */
  me?: Side;
  /** What the device in each role is. Left out means a computer and a phone. */
  devices?: Record<Side, DeviceKind>;
  /** On the other device's Wi-Fi network, connected or not. */
  joined?: boolean;
  /** The Wi-Fi network this device has started. Host only. */
  network?: { name: string; password: string; radio: string | null; warning: string | null } | null;
  /** Why the link last dropped. Stays after it is back. */
  lastDrop?: string | null;
  /** The joiner is getting the link back by itself. */
  reconnecting?: boolean;
  /** Something the other device wants to send, waiting for a yes or no. */
  offer?: { files: number; bytes: number } | null;
  /** How the finished trip ended, in words. */
  outcome?: { title: string; detail: string } | null;
  /** False where the direction is simply whoever adds files. */
  canSwap?: boolean;
  /** Ready-made folders offered in the add sheet (the demo's sample folders). */
  suggestions?: { id: string; name: string; kind: Kind; files: number }[];
}

/** A mounted drive the picker can be opened in. */
export interface Drive {
  name: string;
  path: string;
}

/** `drive` is the `path` of one of `drives()`. */
export type AddChoice = { pick: "files" | "folder"; drive?: string } | { suggestion: string };

export interface Backend {
  snapshot(): Snapshot;
  /** Returns the function that unsubscribes. */
  subscribe(listener: () => void): () => void;
  add(what: AddChoice): Promise<void>;
  /** Mounted drives to pick from. Empty, or left out, where there are none to offer. */
  drives?(): Promise<Drive[]>;
  /** Files dropped on the window or chosen in a file input. Leave out if the platform cannot take them. */
  drop?(files: File[]): Promise<void>;
  /** Start, or carry on after a pause. */
  start(): Promise<void>;
  pause(): Promise<void>;
  /** End the trip: what arrived stays, the rest is let go. */
  stop(): Promise<void>;
  /** Take waiting pieces off the train. Pieces already there are left alone. */
  remove(pieceIds: string[]): Promise<void>;
  /** Send this lot next. */
  first(lotId: string): Promise<void>;
  /** Swap which device sends. Rejects while a trip is under way. */
  swap(): Promise<void>;
  /** Empty the finished trip so that more can be added (run goes from "done" to "idle"). */
  clear(): Promise<void>;
  /** Start a Wi-Fi network and wait on it for the other device. */
  host(): Promise<void>;
  /** Join the other device's network, with `details` or as before. */
  connect(details?: Details): Promise<void>;
  /** Show a new pairing code. Host only. */
  newCode?(): Promise<void>;
  /** Say yes or no to `offer`. */
  answer?(yes: boolean): Promise<void>;
  disconnect(): Promise<void>;
  /** What this device has sent and received, newest first. */
  shelf(): Promise<ShelfRow[]>;
  shelfOpen(id: number): Promise<void>;
  /** Show where it is. */
  shelfShow(id: number): Promise<void>;
  /** Take it off the list. The file is left alone. */
  shelfRemove(id: number): Promise<void>;
  /** Puts what other apps shared with Boxcar on the train. */
  takeShared?(): Promise<Arrived>;
  /** Hands received shelf entries to another app. */
  handTo(ids: number[], app: Partner): Promise<Handed>;
  getApp(app: Partner): Promise<void>;
  setSetting<K extends keyof Settings>(key: K, value: Settings[K]): Promise<void>;
}
