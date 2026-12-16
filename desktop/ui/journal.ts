import { invoke } from "@tauri-apps/api/core";
import { action, button, dialog, display, error, get, partition, range, state, text } from "./common";

type JournalReport = { transactions: number; blocks: number } & (
  { filesystem: "ext"; incomplete_tail: boolean } |
  { filesystem: "hfs"; unchecked_blocks: number }
);
type CopyReport = { destination: string; report: JournalReport };

const count = (n: number, noun: string) => n.toLocaleString() + " " + noun + (n === 1 ? "" : "s");

const save = button("saveCopy");
const stop = button("stopReplay");
const help = get("#replayHelp");
const warning = get("#replayWarning");
const progress = get("#replayProgress");

button("journal").onclick = () => {
  const volume = range.selectedOptions[0]?.text || "Whole image";
  text("#replaySource", "Source · " + display(state.image) + "\n" + volume);
  text("#replay-title", "Replay journal on a copy");
  text("#replayStatus", "");
  save.hidden = help.hidden = false;
  warning.hidden = true;
  dialog("replay").showModal();
  error("");
};

save.onclick = () => action(async () => {
  save.hidden = true;
  progress.hidden = stop.hidden = stop.disabled = false;
  text("#replayStatus", "Creating the full raw copy and replaying the journal…");
  try {
    const saved = await invoke<CopyReport | null>("replay_journal", { partition: partition() });
    if (!saved) return;
    const { destination, report } = saved;
    const ext = report.filesystem === "ext";
    const fs = ext ? "ext" : "HFS+ / HFSX";
    const note = ext
      ? report.incomplete_tail ? "An incomplete final transaction was skipped." : ""
      : report.unchecked_blocks ? count(report.unchecked_blocks, "applied block") + " had no payload checksum." : "";
    help.hidden = true;
    text("#replay-title", "Raw copy saved");
    text("#replayStatus", [
      "Copy · " + display(destination), "",
      [fs, count(report.transactions, "transaction"), count(report.blocks, "block") + " written"].join(" · "),
      "The original is still selected. Choose the new image to browse the copy."
    ].join("\n"));
    text("#replayWarning", note);
    warning.hidden = !note;
  } finally {
    progress.hidden = stop.hidden = true;
    if (!help.hidden) {
      text("#replayStatus", "");
      save.hidden = false;
    }
  }
});

stop.onclick = () => {
  stop.disabled = true;
  text("#replayStatus", "Cancelling…");
  invoke("cancel").catch(error);
};
