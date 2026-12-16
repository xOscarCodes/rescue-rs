import { Channel, invoke } from "@tauri-apps/api/core";
import { action, button, dialog, display, error, get, input, partition, range, size, state, text } from "./common";
import { Batch, Coverage, conflict, coverage, scopeNote, selection } from "./batchPlan";

type Preview = Coverage & { files: number; bytes: number; cancelled: boolean };
const modal = dialog("batchDialog");
const form = get<HTMLFormElement>("#batchForm");
const method = get<HTMLSelectElement>("#batchMethod");
const sector = get<HTMLSelectElement>("#batchSector");
const script = get<HTMLTextAreaElement>("#script");
const stop = button("stopPreview");
const save = button("saveBatch");
const preview = button("preview");
const bar = get<HTMLProgressElement>("#batchProgress");
let session = "";

// Changing images also invalidates the native session picker selection.
export function resetBatch() {
  session = button("session").title = "";
  text("#session span", "Choose photorec.ses…");
  form.reset();
}

function settings(): Batch {
  return {
    selection: selection(method.value, script.value, input("batchCompat").checked, input("requireMap").checked),
    partition: partition(), sector: Number(sector.value),
    limit_mib: input("batchLimit").valueAsNumber, max_files: input("batchFiles").valueAsNumber,
    total_mib: input("batchTotal").value ? input("batchTotal").valueAsNumber : null
  };
}

let revision = 0;
let checked = false;
let timer: number | undefined;
function reviewScript(plan: Batch) {
  const current = ++revision;
  clearTimeout(timer);
  checked = false;
  if (plan.selection.method !== "script") {
    save.disabled = preview.disabled = state.busy;
    return;
  }
  save.disabled = preview.disabled = true;
  const { command, compat } = plan.selection;
  const review = get("#scriptSummary");
  review.className = "";
  const problem = conflict(plan, false);
  if (!command || problem) {
    review.textContent = command ? problem :
      "Paste the comma-separated command after the image name. Omit paths, spaces and /cmd. Use partition_none for the entire disk.";
    return;
  }
  review.textContent = "Checking script…";
  timer = window.setTimeout(async () => {
    try {
      const summary = await invoke<string>("script_summary", { command, compat });
      if (current !== revision) return;
      review.textContent = summary;
      review.className = "valid";
      checked = true;
      save.disabled = preview.disabled = state.busy;
    } catch (err) {
      if (current !== revision) return;
      review.textContent = String(err);
      review.className = "invalid";
    }
  }, 180);
}

function refresh() {
  const plan = settings();
  reviewScript(plan);
  const fat = method.value === "fat";
  get("#batchSession").hidden = method.value !== "session";
  get("#batchScript").hidden = method.value !== "script";
  get("#batchFat").hidden = !fat;
  get("#compatLabel").hidden = fat;
  text("#batchScope", [
    "Source · " + display(state.image),
    fat ? range.selectedOptions[0]?.text || "Whole image" : "Partition from " + method.value,
    state.destination ? "New folder in · " + display(state.destination) : "Preview only · Choose a destination before saving."
  ].join("\n"));
  text("#batchHelp", scopeNote(plan.selection));
  text("#batchStatus", "");
  error(plan.partition !== null && !fat ? conflict(plan, !!session) : "");
}

button("session").onclick = () => action(async () => {
  const picked = await invoke<string | null>("choose", { target: "session" });
  if (!picked) return;
  session = button("session").title = display(picked);
  text("#session span", session);
  refresh();
});

button("batch").onclick = () => {
  if (partition() !== null) method.value = "fat";
  modal.scrollTop = 0;
  save.hidden = !state.destination;
  modal.showModal();
  refresh();
  method.focus();
};
form.oninput = refresh;

async function dryScan(request: Batch) {
  const progress = new Channel<Preview>();
  let done = false;
  progress.onmessage = s => {
    if (done || stop.disabled) return;
    bar.value = s.total ? 100 * s.scanned / s.total : 0;
    text("#batchStatus", Math.floor(bar.value) + "% covered · " + s.files.toLocaleString() + " found · " + size(s.bytes));
  };
  save.hidden = preview.hidden = true;
  stop.hidden = stop.disabled = bar.hidden = false;
  bar.removeAttribute("value");
  text("#batchStatus", "Scanning without saving files…");
  stop.focus();
  try {
    const s = await invoke<Preview>("preview_batch", { request, progress });
    text("#batchStatus", s.cancelled ? "Preview cancelled. No files saved." : [
      s.files.toLocaleString() + " found · " + size(s.bytes) + " · No files saved",
      size(coverage(s).searched) + " scanned · " + size(s.skipped_unselected) + " outside selection · " +
        size(s.skipped_allocated) + " allocated or reserved"
    ].join("\n"));
  } catch (err) {
    text("#batchStatus", "");
    throw err;
  } finally {
    done = true;
    stop.hidden = bar.hidden = true;
    preview.hidden = false;
    save.hidden = !state.destination;
  }
}

stop.onclick = () => {
  stop.disabled = true;
  text("#batchStatus", "Cancelling…");
  invoke("cancel").catch(error);
};

export function setupBatch(run: (request: Batch) => Promise<void>) {
  function submit(write: boolean) {
    if (state.busy || !form.reportValidity()) return;
    const request = settings();
    const problem = conflict(request, !!session);
    if (problem) return error(problem);
    if (request.selection.method === "script" && !checked) return script.focus();
    if (!write) return action(() => dryScan(request));
    modal.close();
    return action(() => run(request));
  }
  form.onsubmit = e => { e.preventDefault(); void submit(false); };
  save.onclick = () => submit(true);
}
