import { invoke } from "@tauri-apps/api/core";
import { action, button, dialog, display, error, get, input, partition, range, size, state, text } from "./common";
import { copyFiles } from "./tree";

type Boot = { offset: string; length: string; sector: number };
let backup: Boot | null = null;

type Estimate = { percent: number; lost_bytes: string };
type Entry = {
  id: string; path: string; size: string;
  directory: boolean; deleted: boolean;
  mode: "strict" | "partial_ntfs" | null;
  estimate: Estimate | null;
};
type Page = { filesystem: string | null; base: string; rows: Entry[]; total: number; has_more: boolean };
type Saved = {
  destination: string; sha256: string;
  partial: (Estimate & { id: string; size: string }) | null;
};

const entries = get<HTMLTableSectionElement>("#entries");
const search = input("search");
const previous = button("prev");
const next = button("nextPage");
const cancel = button("cancelBrowse");
const filters = () => ({
  backup, partition: partition(), search: search.value,
  deleted: input("deleted").checked, recoverable: input("recoverable").checked
});
let query = filters();
let current = 0;
let hasMore = false;
let matches = "";

function work(message: string, operation: () => Promise<void>) {
  return action(async () => {
    text("#matches", message);
    previous.hidden = next.hidden = true;
    cancel.hidden = false;
    cancel.disabled = false;
    try { await operation(); }
    finally {
      text("#matches", matches);
      cancel.hidden = true;
      previous.hidden = next.hidden = false;
      previous.disabled = !current || search.value !== query.search;
      next.disabled = !hasMore || search.value !== query.search;
    }
  });
}

function extract(id: string, mode: "strict" | "partial_ntfs") {
  return work("Saving file…", async () => {
    const saved = await invoke<Saved | null>("extract", { id, mode });
    if (!saved) return;
    const p = saved.partial;
    text("#saved-title", p ? "Partial file saved" : "File saved");
    text("#savedPath", display(saved.destination));
    get("#savedLoss").hidden = !p;
    if (p) text("#savedLoss", [
      "NTFS stream " + p.id + " · " + p.percent + "% estimated cluster availability",
      p.lost_bytes + " of " + p.size + " bytes replaced with zeros."
    ].join("\n"));
    text("#digest", saved.sha256);
    dialog("saved").showModal();
  });
}

function reviewPartial(entry: Entry) {
  const estimate = entry.estimate;
  if (!estimate || entry.mode !== "partial_ntfs") return;
  const modal = dialog("partialFile");
  text("#partialPath", display(entry.path));
  text("#partialInfo", "NTFS stream " + entry.id + " · " + estimate.percent + "% estimated cluster availability");
  text("#partialLoss", "Rescue will replace " + estimate.lost_bytes + " of " + entry.size +
    " bytes with zeros. The saved file will keep its original size and may be unusable.");
  button("savePartial").onclick = () => {
    modal.close();
    void extract(entry.id, "partial_ntfs");
  };
  modal.showModal();
}

function add(entry: Entry, index: number) {
  const row = entries.insertRow();
  const file = row.insertCell();
  const label = document.createElement("bdi");
  label.textContent = display(entry.path);
  const detail = document.createElement("small");
  detail.textContent = (entry.directory ? "Folder · " : "") + "ID " + entry.id;
  file.append(label, detail);
  const bytes = row.insertCell();
  bytes.textContent = entry.directory ? "—" : size(Number(entry.size));
  if (!entry.directory) bytes.title = entry.size + " bytes";
  const badge = document.createElement("span");
  badge.textContent = entry.deleted ? "Deleted" : "Live";
  if (entry.deleted) badge.className = "estimated";
  const status = row.insertCell();
  status.append(badge);
  if (entry.estimate) {
    const estimate = document.createElement("small");
    estimate.textContent = entry.estimate.percent + "% available";
    estimate.title = "Estimated share of mapped clusters including sparse holes. " +
      entry.estimate.lost_bytes + " bytes in reused clusters.";
    status.append(estimate);
  }
  const save = row.insertCell();
  if (entry.mode || entry.directory) {
    const link = document.createElement("button");
    link.className = "link lock";
    if (entry.directory) {
      link.textContent = "Copy folder…";
      link.onclick = () => copyFiles({ row: index, id: entry.id, path: entry.path });
    } else if (entry.mode === "partial_ntfs") {
      link.textContent = "Save partial…";
      link.classList.add("partialLink");
      link.setAttribute("aria-haspopup", "dialog");
      link.onclick = () => reviewPartial(entry);
    } else {
      link.textContent = "Save as…";
      link.onclick = () => extract(entry.id, "strict");
    }
    link.setAttribute("aria-label", link.textContent + " ID " + entry.id);
    save.append(link);
  } else {
    const unavailable = document.createElement("small");
    unavailable.textContent = "Unavailable";
    save.append(unavailable);
  }
}

function list(page = 0) {
  if (state.busy) return;
  if (page === 0) query = filters();
  return work("Reading file records…", async () => {
    current = 0;
    matches = "";
    hasMore = false;
    entries.replaceChildren();
    text("#volume", backup ? "Boot backup" : "");
    button("copyVolume").hidden = true;
    button("primaryBoot").hidden = !backup;
    text("#backupBoot", backup ? "Edit boot backup…" : "Use boot backup…");
    get("#listEmpty").hidden = true;
    const data = await invoke<Page>("browse", { query: { ...query, page } });
    current = page;
    hasMore = data.has_more;
    matches = data.total.toLocaleString() + (data.total === 1 ? " entry" : " entries");
    if (current || hasMore) matches += " · Page " + (current + 1);
    const kind = data.filesystem === "reiserfs" ? "ReiserFS" : data.filesystem?.toUpperCase();
    text("#volume", [kind, "Byte offset " + data.base,
      backup && "Boot backup · " + backup.length + " B · " + backup.sector + " B sectors"
    ].filter(Boolean).join(" · "));
    button("copyVolume").hidden = false;
    data.rows.forEach(add);
    get("#fileList").scrollTop = 0;
    get("#listEmpty").hidden = !!data.rows.length;
    text("#listEmpty", "No matching records. Try a different search or filter.");
  });
}

button("copyVolume").onclick = () => copyFiles();
button("primaryBoot").onclick = () => { backup = null; void list(); };
button("backupBoot").onclick = () => work("Reading volume bounds…", async () => {
  const bounds = await invoke<Boot>("volume_bounds", { partition: partition() });
  const sector = get<HTMLSelectElement>("#bootSector");
  function fill(b: Boot) {
    input("bootOffset").value = b.offset;
    input("bootLength").value = b.length;
    sector.value = String(b.sector);
  }
  fill(backup ?? bounds);
  button("resetBoot").onclick = () => fill(bounds);
  dialog("bootSettings").showModal();
});
get("#backupForm").onsubmit = e => {
  e.preventDefault();
  backup = {
    offset: input("bootOffset").value, length: input("bootLength").value,
    sector: Number(get<HTMLSelectElement>("#bootSector").value)
  };
  dialog("bootSettings").close();
  void list();
};
button("browse").onclick = () => {
  backup = null;
  get<HTMLFormElement>("#searchForm").reset();
  text("#browserSource", [display(state.image), range.selectedOptions[0]?.text || "Whole image"].join(" · "));
  dialog("browser").showModal();
  void list();
};
get("#searchForm").onsubmit = e => { e.preventDefault(); void list(); };
input("deleted").onchange = input("recoverable").onchange = () => list();
search.oninput = () => {
  previous.disabled = !current || search.value !== query.search;
  next.disabled = !hasMore || search.value !== query.search;
};
previous.onclick = () => list(current - 1);
next.onclick = () => list(current + 1);
cancel.onclick = () => {
  cancel.disabled = true;
  text("#matches", "Cancelling…");
  invoke("cancel").catch(error);
};
