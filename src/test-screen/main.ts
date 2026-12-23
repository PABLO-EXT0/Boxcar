/**
 * The plain test screen (task 1d). Everything it shows comes from the app; it
 * claims nothing it has not been told, and says nothing about internet use.
 * Task 3a brings the train back by pointing index.html at /src/main.ts again.
 */
import { invoke } from "@tauri-apps/api/core";
import "./test.css";

interface View {
  link: "off" | "waiting" | "connected" | "reconnecting" | "lost";
  network: { name: string; password: string; radio: string | null; warning: string | null } | null;
  code: string | null;
  peer: string | null;
  problem: string | null;
  lastDrop: string | null;
  transfer: {
    sending: boolean;
    name: string;
    state: "moving" | "done" | "stopped" | "failed";
    done: number;
    total: number;
    speed: number;
    average: number | null;
    seconds: number | null;
    checked: number;
    files: number;
    message: string | null;
  } | null;
}

const size = (bytes: number) => (bytes >= 1e9 ? `${(bytes / 1e9).toFixed(2)} GB` : `${(bytes / 1e6).toFixed(1)} MB`);
const rate = (bytes: number) => `${(bytes / 1e6).toFixed(1)} MB/s`;

async function start() {
  const phone = await invoke<boolean>("test_is_phone");
  document.body.innerHTML = `
    <main>
      <h1>Boxcar test</h1>
      <p id="status" role="status"></p>
      <p id="problem" role="alert" hidden></p>
      <p id="drop" hidden></p>
      <p id="radio" hidden></p>
      <p id="slow" role="alert" hidden></p>
      <section id="setup" hidden>
        <h2>Boxcar needs a few things first</h2>
        <ul id="needs"></ul>
        <pre id="steps"></pre>
        <button id="install">${phone ? "Allow" : "Install"}</button>
        <button id="copy" class="quiet">Copy the command</button>
        <button id="recheck" class="quiet">Check again</button>
      </section>
      <p id="setupresult" role="status"></p>
      <section id="join">
        ${
          phone
            ? `<label>Network name<input id="name" value="Boxcar-" autocapitalize="off" autocorrect="off" autocomplete="off" spellcheck="false"></label>
               <label>Password<input id="password" autocapitalize="off" autocorrect="off" autocomplete="off" spellcheck="false"></label>
               <label>6-digit code (leave empty when connecting again)<input id="code" inputmode="numeric" autocomplete="off"></label>
               <button id="connect">Connect to the computer</button>`
            : `<button id="connect">Start the Wi-Fi network</button>`
        }
      </section>
      <section id="details" hidden>
        <p>On the phone, type these into Boxcar:</p>
        <dl><dt>Network name</dt><dd id="ssid"></dd><dt>Password</dt><dd id="pass"></dd><dt>Code</dt><dd id="pin"></dd></dl>
        <button id="newcode" class="quiet">New code</button>
      </section>
      <button id="send" hidden>Pick a file and send it</button>
      <section id="transfer" hidden>
        <h2 id="what"></h2>
        <progress id="bar" max="1" value="0"></progress>
        <p id="amount"></p>
        <p id="speed"></p>
        <p id="result"></p>
        <button id="stop" class="quiet">Stop</button>
      </section>
      <button id="leave" class="quiet" hidden>${phone ? "Leave the network" : "Stop the Wi-Fi network"}</button>
    </main>`;

  const el = <T extends HTMLElement = HTMLElement>(id: string) => document.getElementById(id) as T;
  const input = (id: string) => el<HTMLInputElement>(id).value;
  let busy = "";
  let failed: string | null = null;

  async function run(label: string, command: string, args?: Record<string, unknown>) {
    busy = label;
    failed = null;
    draw();
    try {
      await invoke(command, args);
    } catch (e) {
      failed = String(e);
    }
    busy = "";
    await refresh();
    // A failure may be something that can be set up.
    if (failed) await check().catch(() => {});
  }

  let commands = "";
  async function check() {
    const found = await invoke<{ missing: string[]; canInstall: boolean; manual: string }>("setup_check");
    el("setup").hidden = found.missing.length === 0;
    el("needs").replaceChildren(
      ...found.missing.map((what) => Object.assign(document.createElement("li"), { textContent: what })),
    );
    el("steps").textContent = found.manual;
    el("install").hidden = !found.canInstall;
    commands = found.manual
      .split("\n")
      .filter((line) => line.startsWith("    "))
      .map((line) => line.trim())
      .join("\n");
    el("copy").hidden = !commands;
  }

  let view: View = { link: "off", network: null, code: null, peer: null, problem: null, lastDrop: null, transfer: null };

  function draw() {
    const connected = view.link === "connected";
    const started = view.link !== "off" || view.network !== null;
    el("status").textContent =
      busy ||
      (connected
        ? `Connected to the ${view.peer === "Phone" ? "phone" : "computer"}.`
        : view.link === "waiting"
          ? "Waiting for the phone."
          : view.link === "reconnecting"
            ? "The link dropped. Reconnecting by itself…"
            : view.link === "lost"
            ? "Not connected: the link dropped."
            : "Not connected.");
    const problem = failed ?? view.problem;
    el("problem").hidden = !problem;
    el("problem").textContent = problem;
    el("drop").hidden = !view.lastDrop;
    el("drop").textContent = `Last drop: ${view.lastDrop}.`;
    el("radio").hidden = !view.network?.radio;
    el("radio").textContent = `Wi-Fi network: ${view.network?.radio}.`;
    el("slow").hidden = !view.network?.warning;
    el("slow").textContent = view.network?.warning ?? "";
    el("join").hidden = phone ? connected || view.link === "reconnecting" : started;
    el<HTMLButtonElement>("connect").disabled = busy !== "";
    el("details").hidden = phone || !view.network || connected;
    el("ssid").textContent = view.network?.name ?? "";
    el("pass").textContent = view.network?.password.replace(/(.{4})(?=.)/g, "$1 ") ?? "";
    el("pin").textContent = view.code ?? "none showing (only needed the first time)";
    const t = view.transfer;
    el("send").hidden = !connected || t?.state === "moving";
    el<HTMLButtonElement>("send").disabled = busy !== "";
    el("leave").hidden = !started;
    el("transfer").hidden = !t;
    if (!t) return;
    el("what").textContent = `${t.sending ? "Sending" : "Receiving"} ${t.name}`;
    el<HTMLProgressElement>("bar").value = t.total ? t.done / t.total : 0;
    el("amount").textContent = `${size(t.done)} of ${size(t.total)}`;
    el("speed").textContent =
      t.state === "moving"
        ? `Speed now: ${rate(t.speed)}`
        : t.average !== null && t.seconds !== null
          ? `Took ${t.seconds.toFixed(1)} seconds, ${rate(t.average)} overall (including checking and saving).`
          : "";
    const checked =
      t.state === "done"
        ? `Check passed: the ${t.files > 1 ? `${t.files} files that arrived are` : "file that arrived is"} identical to the original.`
        : t.state === "stopped"
          ? "Stopped."
          : t.state === "failed"
            ? "Not finished."
            : "";
    el("result").textContent = [checked, t.message].filter(Boolean).join(" ");
    el("result").className = t.state;
    el("stop").hidden = t.state !== "moving";
  }

  async function refresh() {
    view = await invoke<View>("test_view");
    draw();
  }

  el("connect").onclick = () =>
    phone
      ? run("Joining the computer's network. Tap Connect if Android asks.", "test_connect", {
          name: input("name"),
          password: input("password"),
          code: input("code"),
        })
      : run("Starting the Wi-Fi network. Your computer may ask for its password.", "test_connect");
  el("newcode").onclick = () => run("", "test_new_code");
  // The picker stays open for as long as the person likes, so nothing else is blocked meanwhile.
  el("send").onclick = () => run("Choosing a file…", "test_send");
  el("stop").onclick = () => invoke("test_stop_transfer").then(refresh);
  el("leave").onclick = () => run("Stopping…", "test_disconnect");

  el("install").onclick = async () => {
    const button = el<HTMLButtonElement>("install");
    button.disabled = true;
    el("setupresult").textContent = phone ? "" : "Installing. This can take a few minutes.";
    try {
      const done = await invoke<{ ok: boolean; message: string }>("setup_run");
      el("setupresult").textContent = done.message;
      if (done.ok) failed = null;
    } catch (e) {
      el("setupresult").textContent = String(e);
    }
    button.disabled = false;
    await check();
  };
  el("copy").onclick = () =>
    navigator.clipboard.writeText(commands).then(
      () => (el("setupresult").textContent = "Copied."),
      () => (el("setupresult").textContent = "Could not copy: select the command and copy it."),
    );
  el("recheck").onclick = () => check();
  void check().catch(() => {});

  const poll = async () => {
    await refresh().catch(() => {});
    setTimeout(poll, 300);
  };
  await poll();
}

void start();
