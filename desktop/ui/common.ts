const get = <T extends Element = HTMLElement>(selector: string) => document.querySelector<T>(selector)!;
const text = (selector: string, value: string) => { get(selector).textContent = value; };
const input = (id: string) => get<HTMLInputElement>("#" + id);
const button = (id: string) => get<HTMLButtonElement>("#" + id);
const dialog = (id: string) => get<HTMLDialogElement>("#" + id);
const range = get<HTMLSelectElement>("#range");
function size(n: number): string {
  const units = ["B", "KiB", "MiB", "GiB", "TiB", "PiB", "EiB"];
  let i = 0;
  while (n >= 1024 && i < units.length - 1) { n /= 1024; i++; }
  return Number(n.toFixed(i && n < 100 ? 1 : 0)) + " " + units[i];
}
const start = button("start");
const state = { image: "", destination: "", model: "", busy: false, hasReport: false };
const partition = () => range.value === "" ? null : Number(range.value);
function lock(busy: boolean) {
  state.busy = busy;
  document.querySelectorAll<HTMLButtonElement | HTMLInputElement | HTMLSelectElement>(".lock").forEach(el => { el.disabled = busy; });
  button("batch").disabled = busy || !state.image;
  button("inspect").disabled = busy || !state.image;
  button("browse").disabled = busy || !state.image;
  button("journal").disabled = busy || !state.image;
  button("tools").disabled = busy || !state.image;
  start.disabled = busy || !state.destination || !state.image;
  if (!state.hasReport) {
    text("#state", !state.image ? "Waiting for source" : !state.destination ? "Choose a destination" : "Ready to recover");
    text("#scanned", state.image ? "Scan has not started" : "No image selected");
  }
}
function error(reason: unknown) {
  const modals = document.querySelectorAll<HTMLDialogElement>("dialog[open]");
  const notice = modals[modals.length - 1]?.querySelector<HTMLElement>(".notice") ?? get<HTMLElement>("#error");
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

// Isolate display labels from control characters embedded in image metadata.
function display(value: string): string {
  return value.replace(/[\u0000-\u001f\u007f-\u009f\u061c\u200e\u200f\u2028-\u202e\u2066-\u2069]/g, "�");
}

export { get, text, input, button, dialog, range, partition, size, state, start, error, action, display };
