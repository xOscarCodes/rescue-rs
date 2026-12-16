import { invoke } from "@tauri-apps/api/core";
import { action, button, dialog, display, error, get, input, partition, range, size, state, text } from "./common";
import { copyFiles } from "./tree";

type Boot = { offset: string; length: string; sector: number };
let backup: Boot | null = null;

type Entry = {
  id: string; path: string; size: string;
  directory: boolean; deleted: boolean; recoverable: boolean;
};
type Page = { filesystem: string | null; base: string; rows: Entry[]; total: number; has_more: boolean };
type Saved = { destination: string; sha256: string };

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

function extract(id: string) {
  return work("Saving file…", async () => {
    const saved = await invoke<Saved | null>("extract", { id });
    if (!saved) return;
    text("#savedPath", saved.destination);
    text("#digest", saved.sha256);
    dialog("saved").showModal();
  });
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
  row.insertCell().append(badge);
  const save = row.insertCell();
  if (entry.recoverable || entry.directory) {
    const link = document.createElement("button");
    link.className = "link lock";
    link.textContent = entry.directory ? "Copy folder…" : "Save as…";
    link.setAttribute("aria-label", (entry.directory ? "Copy folder ID " : "Save file ID ") + entry.id);
    link.onclick = () => entry.directory ? copyFiles({ row: index, id: entry.id, path: entry.path }) : extract(entry.id);
    save.append(link);
  } else {
    const status = document.createElement("small");
    status.textContent = "Unavailable";
    save.append(status);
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
