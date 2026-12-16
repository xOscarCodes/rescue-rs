import { invoke } from "@tauri-apps/api/core";
import { action, button, dialog, display, error, get, input, partition, size, state, text } from "./common";

type Bounds = { offset: string; length: string; sector: number; disk_size: string; filesystem: string | null };
type Block = [group: string, block: string, offset: string];
type Findings = { summary: string; can_save: boolean; destination: string | null; superblocks: Block[] };

const tools = {
  mft: {
    help: "Compare the start of the master file table with its mirror. Repair requires one usable copy and clear damage to the other.",
    check: "Check MFT", sector: false
  },
  ntfs: {
    help: "Use matching MFT records to reconstruct two lost headers. Include the final backup sector. A preview scans the entire volume.",
    check: "Preview rebuild", sector: true
  },
  fat: {
    help: "Check both allocation tables against the live directory tree. A repair is available only when one table can restore the other.",
    check: "Compare tables", sector: true
  },
  ext: {
    help: "Locate primary and backup superblocks. A missing primary can require a full scan. The search leaves all copies unchanged.",
    check: "Find superblocks", sector: false
  },
  boot: {
    help: "Restore a damaged primary or backup boot record from the surviving copy. For NTFS, include the final backup sector.",
    check: "", sector: true
  },
  fat_boot: {
    help: "Reconstruct a lost boot sector from matching allocation tables and live directories. If a FAT32 backup survives, use Restore a boot record.",
    check: "", sector: true
  },
  hfs: {
    help: "Restore the damaged header from the surviving primary or alternate. Use the volume itself, excluding any HFS wrapper. Both values must be multiples of 512.",
    check: "", sector: false
  }
};

const modal = dialog("volumeTools");
const operation = get<HTMLSelectElement>("#tool");
const offset = input("toolOffset");
const length = input("toolLength");
const sector = get<HTMLSelectElement>("#toolSector");
const options = get("#toolOptions");
const results = get("#toolResults");
const review = get("#toolReview");
const close = button("toolClose");
const save = button("toolSave");
const check = button("toolCheck");
const cancel = button("toolCancel");
const progress = get("#toolProgress");
const hint = get("#copyHint");
const rows = get<HTMLTableSectionElement>("#blockRows");
const prev = button("blockPrev");
const next = button("blockNext");
let bounds: Bounds;
let blocks: Block[] = [];

function showBlocks(start: number) {
  const page = 100;
  rows.replaceChildren();
  const end = Math.min(start + page, blocks.length);
  for (const [group, block, address] of blocks.slice(start, end)) {
    const row = rows.insertRow();
    for (const value of [group === "0" ? "Primary" : "Backup", group, block, address]) {
      row.insertCell().textContent = value;
    }
  }
  text("#blockCount", (start + 1) + "–" + end + " of " + blocks.length.toLocaleString());
  get("#blockPager").hidden = blocks.length <= page;
  prev.disabled = start === 0;
  next.disabled = end === blocks.length;
  prev.onclick = () => showBlocks(start - page);
  next.onclick = () => showBlocks(end);
  get("#blockScroll").scrollTop = 0;
}

function clearResults() {
  error("");
  blocks = [];
  rows.replaceChildren();
  review.hidden = results.hidden = true;
  options.hidden = false;
  close.classList.replace("primary", "outline");
  text("#toolStatus", "");
  const tool = tools[operation.value as keyof typeof tools];
  text("#toolHelp", tool.help);
  get("#toolSectorLabel").hidden = !tool.sector;
  check.textContent = tool.check;
  check.hidden = !tool.check;
  save.hidden = hint.hidden = !!tool.check;
}

function resetBounds() {
  offset.value = bounds.offset;
  length.value = bounds.length;
  sector.value = String(bounds.sector);
  clearResults();
}

function initialTool(fs: string | null) {
  if (fs?.startsWith("FAT")) return "fat";
  if (fs?.startsWith("HFS")) return "hfs";
  if (fs?.startsWith("ext")) return "ext";
  return fs === "exFAT" ? "boot" : "mft";
}

function showFindings(report: Findings) {
  const { summary, destination, can_save, superblocks } = report;
  options.hidden = true;
  review.hidden = results.hidden = false;
  text("#reviewOperation", operation.selectedOptions[0].text);
  text("#reviewBounds", [
    "Offset " + offset.value + " B", "Length " + length.value + " B",
    get("#toolSectorLabel").hidden ? "" : sector.value + " B sectors"
  ].filter(Boolean).join(" · "));
  let heading = "Check complete";
  if (destination) heading = "Repaired copy saved";
  else if (operation.value === "ntfs") heading = "Rebuild preview";
  else if (superblocks.length) heading = superblocks.length === 1 ? "1 superblock found" : superblocks.length.toLocaleString() + " superblocks found";
  text("#toolHeading", heading);
  text("#toolSummary", summary.split("\n").map(display).join("\n"));
  text("#toolSaved", destination ? "Copy · " + display(destination) +
    "\nThe original is still selected. Open the copy to inspect it. Do not boot from it." : "");
  get("#superblocks").hidden = !superblocks.length;
  blocks = superblocks;
  if (blocks.length) showBlocks(0);
  save.hidden = hint.hidden = !can_save;
  check.hidden = true;
  if (!can_save) close.classList.replace("outline", "primary");
  get("#toolHeading").focus();
}

async function working<T>(message: string, task: () => Promise<T>): Promise<T> {
  text("#toolStatus", message);
  progress.hidden = cancel.hidden = cancel.disabled = false;
  cancel.focus();
  try {
    return await task();
  } finally {
    text("#toolStatus", "");
    progress.hidden = cancel.hidden = true;
  }
}

function run(saveCopy: boolean) {
  if (state.busy) return;
  const request = {
    partition: partition(), tool: operation.value, save: saveCopy, sector: Number(sector.value),
    offset: offset.value, length: length.value
  };
  return action(async () => {
    if (!saveCopy) clearResults();
    const message = saveCopy ? "Preparing a full raw copy and validating the repair…" : "Checking the selected volume…";
    const report = await working(message, () => invoke<Findings | null>("volume_tool", { request }));
    if (report) showFindings(report);
  }).then(() => {
    if (document.activeElement !== get("#toolHeading")) (save.hidden ? check : save).focus();
  });
}

button("tools").onclick = () => {
  const index = partition();
  const selection = index === null ? "Whole image" : "Partition " + (index + 1);
  text("#toolSource", selection + " · " + display(state.image));
  check.hidden = save.hidden = hint.hidden = options.hidden = review.hidden = results.hidden = true;
  close.classList.replace("primary", "outline");
  modal.showModal();
  void action(async () => {
    bounds = await working("Reading volume bounds…", () =>
      invoke<Bounds>("volume_bounds", { partition: index }));
    const fs = bounds.filesystem ? " · " + display(bounds.filesystem) : "";
    text("#toolSource", selection + fs + " · " + display(state.image));
    text("#copyHint", "Allow " + size(Number(bounds.disk_size)) + " (" + bounds.disk_size +
      " bytes) for the entire raw disk. Choose a new filename on a separate drive. Never boot from the copy.");
    operation.value = initialTool(bounds.filesystem);
    resetBounds();
  }).then(() => (options.hidden ? close : operation).focus());
};
modal.addEventListener("close", () => {
  blocks = [];
  rows.replaceChildren();
});
operation.onchange = sector.onchange = offset.oninput = length.oninput = clearResults;
button("toolEdit").onclick = () => {
  clearResults();
  operation.focus();
};
button("toolReset").onclick = resetBounds;
check.onclick = () => run(false);
save.onclick = () => run(true);
cancel.onclick = () => {
  cancel.disabled = true;
  text("#toolStatus", "Cancelling…");
  invoke("cancel").catch(error);
};
