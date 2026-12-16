import { invoke } from "@tauri-apps/api/core";
import { action, button, dialog, display, error, get, input, partition, range, state, text } from "./common";

type JournalReport = { transactions: number; blocks: number } & (
  { filesystem: "ext"; incomplete_tail: boolean; external_journal?: boolean } |
  { filesystem: "hfs"; unchecked_blocks: number }
);
type CopyReport = { destination: string; journal: string | null; report: JournalReport };

const count = (n: number, noun: string) => n.toLocaleString() + " " + noun + (n === 1 ? "" : "s");
const precaution = "Inspect the copy read-only. Do not mount it, reattach the journal or replay the same log on the copy.";

const save = button("saveCopy");
const stop = button("stopReplay");
const external = input("externalJournal");
const help = get("#replayHelp");
const warning = get("#replayWarning");
const progress = get("#replayProgress");

function journalMode() {
  error("");
  save.textContent = external.checked ? "Choose journal…" : "Save as…";
  get("#journalHelp").classList.toggle("loss", external.checked);
  text("#journalHelp", external.checked
    ? "Choose the complete raw journal image for this volume, then the output file. Use a single-user journal from the same snapshot. An older log can have the same UUID. " + precaution
    : "Use the internal journal on the selected ext3, ext4, HFS+ or HFSX volume.");
}
external.onchange = journalMode;

button("journal").onclick = () => {
  const volume = range.selectedOptions[0]?.text || "Whole image";
  text("#replaySource", "Source · " + display(state.image) + "\n" + volume);
  text("#replay-title", "Replay journal on a copy");
  text("#replayStatus", "");
  text("#replayWarning", "");
  save.hidden = help.hidden = external.checked = false;
  warning.hidden = true;
  dialog("replay").showModal();
  journalMode();
};

async function replay() {
  save.hidden = true;
  progress.hidden = stop.hidden = stop.disabled = false;
  stop.focus();
  text("#replayStatus", "Preparing the raw disk copy and replaying the journal…");
  try {
    const saved = await invoke<CopyReport | null>("replay_journal", {
      partition: partition(), external: external.checked
    });
    if (!saved) return;
    const { destination, journal, report } = saved;
    const ext = report.filesystem === "ext";
    const separate = ext && report.external_journal;
    const fs = separate ? "ext · external journal" : ext ? "ext" : "HFS+ / HFSX";
    const note = ext
      ? report.incomplete_tail ? "An incomplete final transaction was skipped." : ""
      : report.unchecked_blocks ? count(report.unchecked_blocks, "applied block") + " had no payload checksum." : "";
    help.hidden = true;
    text("#replay-title", "Raw copy saved");
    text("#replayStatus", [
      ...(journal ? ["Journal · " + display(journal)] : []),
      "Copy · " + display(destination), "",
      [fs, count(report.transactions, "transaction"), count(report.blocks, "block") + " written"].join(" · "),
      "The original is still selected. Choose the new image to browse the copy."
    ].join("\n"));
    const notes = [note, separate && "The copy still references the unchanged external log. " + precaution].filter(Boolean);
    warning.hidden = !notes.length;
    text("#replayWarning", notes.join("\n"));
  } finally {
    progress.hidden = stop.hidden = true;
    if (!help.hidden) {
      text("#replayStatus", "");
      save.hidden = false;
    }
  }
}

save.onclick = async () => {
  if (save.hidden) return;
  await action(replay);
  (save.hidden ? get("#replay-title") : save).focus();
};

stop.onclick = () => {
  stop.disabled = true;
  text("#replayStatus", "Cancelling…");
  invoke("cancel").catch(error);
};
