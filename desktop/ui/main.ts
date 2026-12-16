import { invoke } from "@tauri-apps/api/core";
import "./main.css";

type Finding = {
  offset: number; size: number; filename: string; sha256: string;
  integrity: "partial" | "estimated" | "checksum" | "structural";
  prediction: { label: string } | null;
};
type Snapshot = {
  stats: {
    total: number; scanned: number; elapsed_ms: number; files: number;
    bytes: number; in_flight_bytes: number; cancelled: boolean; candidates: number; rejected: number;
  };
  output: string | null; error: string | null; recent: Finding[];
};
type Layout = {
  scheme: string; size: number; warnings: string[];
  partitions: { size: number; offset: number; filesystem: string | null; name: string; kind: string }[];
};
type Verification = {
  checked: number; failed: number; extra: number; completed: boolean; examples: string[];
};

const get = <T extends Element = HTMLElement>(selector: string) => document.querySelector<T>(selector)!;
const text = (selector: string, value: string) => { get(selector).textContent = value; };
const input = (id: string) => get<HTMLInputElement>("#" + id);
const button = (id: string) => get<HTMLButtonElement>("#" + id);
const dialog = (id: string) => get<HTMLDialogElement>("#" + id);
const range = get<HTMLSelectElement>("#range");
const start = button("start");
const state = { image: "", destination: "", model: "", busy: false, hasReport: false };
const settings = () => ({
  threads: input("threads").valueAsNumber,
  limit_mib: input("limit").valueAsNumber,
  partial: input("partial").checked,
  embedded: input("embedded").checked,
  extended: input("extended").checked,
  partition: range.value === "" ? null : Number(range.value)
});

function size(n: number): string {
  const units = ["B", "KiB", "MiB", "GiB", "TiB", "PiB", "EiB"];
  let i = 0;
  while (n >= 1024 && i < units.length - 1) { n /= 1024; i++; }
  return Number(n.toFixed(i && n < 100 ? 1 : 0)) + " " + units[i];
}
function time(ms: number) {
  const s = Math.floor(ms / 1000);
  const parts = [Math.floor(s / 60) % 60, s % 60];
  if (s >= 3600) parts.unshift(Math.floor(s / 3600));
  return parts.map(x => String(x).padStart(2, "0")).join(":");
}

function summary() {
  const s = settings();
  text("#summary", [
    s.threads + (s.threads === 1 ? " thread" : " threads"),
    size(s.limit_mib * 1048576) + " per file",
    s.extended ? "Extended signatures" : "Standard signatures",
    s.partial && "Partial files", s.embedded && "Embedded files", state.model && "AI labels"
  ].filter(Boolean).join(" · "));
}
function lock(busy: boolean) {
  state.busy = busy;
  document.querySelectorAll<HTMLButtonElement>(".lock").forEach(el => { el.disabled = busy; });
  button("inspect").disabled = busy || !state.image;
  start.disabled = busy || !state.destination || !state.image;
  if (!state.hasReport) {
    text("#state", !state.image ? "Waiting for source" : !state.destination ? "Choose a destination" : "Ready to recover");
    text("#scanned", state.image ? "Scan has not started" : "No image selected");
  }
}
function error(reason: unknown) {
  const notice = document.querySelector<HTMLElement>("dialog[open] .notice") ?? get<HTMLElement>("#error");
  notice.hidden = !reason;
  notice.textContent = reason ? String(reason) : "";
}
async function action(work: () => Promise<void>) {
  if (state.busy) return;
  error("");
  lock(true);
  try { await work(); }
  catch (err) { error(err); }
  finally { lock(false); }
}
function clearRange() {
  range.replaceChildren();
  range.hidden = true;
  text("#layout", "");
}
function clearReport() {
  state.hasReport = false;
  results([], null);
  get<HTMLProgressElement>("progress").value = 0;
  text("#percent", "0%");
  text("#files", "0");
  text("#bytes", "0 B");
  text("#speed", "—");
  text("#elapsed", "00:00");
  text("#emptyTitle", "No files yet");
  text("#emptyText", "Recovered files will appear here when you start the scan.");
}
for (const id of ["image", "destination", "model"] as const) {
  button(id).onclick = () => action(async () => {
    const path = await invoke<string | null>("choose", { target: id });
    if (!path) return;
    state[id] = path;
    text("#" + id + " span", path.split(/[\\/]/).pop() || path);
    button(id).title = path;
    if (id === "image") {
      clearRange();
      clearReport();
    }
    if (id === "model") button("clearModel").hidden = false;
  });
}
button("clearModel").onclick = () => action(async () => {
  await invoke("clear_model");
  state.model = button("model").title = "";
  text("#model span", "Choose local AI model…");
  button("clearModel").hidden = true;
});
button("options").onclick = () => dialog("settings").showModal();
get("#settingsForm").onsubmit = e => { e.preventDefault(); dialog("settings").close(); };
dialog("settings").onclose = summary;
document.querySelectorAll(".dismiss").forEach(el => {
  el.addEventListener("click", () => el.closest("dialog")!.close());
});
document.querySelectorAll("dialog").forEach(el => {
  el.oncancel = e => {
    if (state.busy || (el.id === "settings" && !get<HTMLFormElement>("#settingsForm").reportValidity())) {
      e.preventDefault();
    }
  };
});

const sector = get<HTMLSelectElement>("#sector");
function inspect() {
  return action(async () => {
    clearRange();
    text("#layout", "Reading the partition table…");
    const layout = await invoke<Layout>("inspect", { sector: Number(sector.value) })
      .finally(() => text("#layout", ""));
    const list = layout.partitions;
    range.replaceChildren(new Option("Whole image · " + size(layout.size), ""));
    list.forEach((p, i) => {
      const description = [i + 1, size(p.size), p.filesystem || p.kind, p.name, "Offset " + p.offset].filter(Boolean).join(" · ");
      range.add(new Option(description, String(i)));
    });
    range.hidden = false;
    text("#layout", [
      size(layout.size) + " · " + layout.scheme + " · " + list.length + " partition(s)",
      list.length ? "Select a scan range below the source image." : "You can still scan the whole image.",
      ...layout.warnings
    ].join("\n"));
  });
}
button("inspect").onclick = () => { dialog("partitions").showModal(); void inspect(); };
sector.onchange = inspect;

let latest = "";
function results(recent: Finding[], output: string | null) {
  get("#output").hidden = !output;
  get("#output span").title = output || "";
  text("#output span", output || "");
  text("#count", recent.length ? "Latest " + recent.length : "");
  get("#empty").hidden = !!recent.length;
  if (recent.length && latest === recent[0].filename) return;
  latest = recent[0]?.filename ?? "";
  const body = get<HTMLTableSectionElement>("tbody");
  body.replaceChildren();
  for (const f of recent) {
    const row = body.insertRow();
    const name = row.insertCell();
    name.textContent = f.filename;
    name.title = "SHA-256: " + f.sha256;
    if (f.prediction) {
      const label = document.createElement("small");
      label.textContent = "AI · " + f.prediction.label;
      name.append(label);
    }
    row.insertCell().textContent = size(f.size);
    const badge = document.createElement("span");
    badge.className = f.integrity;
    badge.textContent = f.integrity[0].toUpperCase() + f.integrity.slice(1);
    row.insertCell().append(badge);
  }
}
function render(report: Snapshot, done: boolean) {
  const s = report.stats;
  const pct = s.total ? (s.scanned / s.total) * 100 : 0;
  get<HTMLProgressElement>("progress").value = pct;
  text("#percent", Math.floor(pct) + "%");
  text("#scanned", size(s.scanned) + " of " + size(s.total) + " scanned" +
    (!done && s.in_flight_bytes ? " · Copying " + size(s.in_flight_bytes) : ""));
  text("#files", s.files.toLocaleString());
  text("#bytes", size(s.bytes));
  text("#speed", s.elapsed_ms ? size(s.scanned * 1000 / s.elapsed_ms) + "/s" : "—");
  text("#elapsed", time(s.elapsed_ms));
  results(report.recent, report.output);
  if (!done) return;
  text("#state", report.error ? "Recovery failed" : s.cancelled ? "Recovery cancelled" : "Recovery complete");
  text("#emptyTitle", "No files saved");
  text("#emptyText", report.error || s.cancelled ? "The scan ended before any files were saved." : "No matching files were found in this range.");
  if (report.error) error(report.error);
}

let recovering = false;
async function run() {
  state.hasReport = recovering = true;
  get(".status").classList.add("active");
  text("#state", "Recovering files");
  text("#emptyTitle", "Scanning the image");
  text("#emptyText", "Files appear here as they are saved.");
  text("#start span", "Cancel recovery");
  get("#start use").setAttribute("href", "#stop");
  start.classList.add("stop");
  start.disabled = false;
  results([], null);
  // One outstanding poll, scoped to this run. A late response must never
  // overwrite the final snapshot or a subsequent run.
  let finished = false;
  async function poll() {
    if (finished) return;
    try {
      const data = await invoke<Snapshot>("progress");
      if (!finished) render(data, false);
    } catch (err) {
      if (!finished) error(err);
    }
    if (!finished) setTimeout(poll, 250);
  }
  try {
    const response = invoke<Snapshot>("recover", { settings: settings() });
    setTimeout(poll, 250);
    render(await response, true);
  } catch (err) {
    text("#state", "Recovery failed");
    text("#emptyTitle", "No files saved");
    text("#emptyText", "Check the settings and try again.");
    throw err;
  } finally {
    finished = true;
    recovering = false;
    get(".status").classList.remove("active");
    start.classList.remove("stop");
    text("#start span", "Start recovery");
    get("#start use").setAttribute("href", "#scan");
  }
}
start.onclick = () => {
  if (!recovering) return action(run);
  start.disabled = true;
  text("#start span", "Cancelling…");
  invoke("cancel").catch(error);
};

function verify(last: boolean) {
  return action(async () => {
    text("#verify span", "Verifying…");
    try {
      const response = await invoke<[string, Verification] | null>("verify", { last });
      if (!response) return;
      const [path, result] = response;
      const ok = result.completed && !result.failed && !result.extra;
      text("#verified-title", ok ? "SHA-256 verification passed" : "Verification needs attention");
      text("#verified", [
        path, "", result.checked + " checked · " + result.failed + " failed · " + result.extra + " extra",
        result.completed ? "Recovery completed." : "The recovery was incomplete.",
        ...result.examples
      ].join("\n"));
      dialog("verification").showModal();
    } finally { text("#verify span", "Verify folder…"); }
  });
}
button("verify").onclick = () => verify(false);
button("verifyLast").onclick = () => verify(true);
void action(async () => {
  input("threads").value = String(await invoke<number>("default_threads"));
  summary();
});
