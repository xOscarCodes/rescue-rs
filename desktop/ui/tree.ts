import { Channel, invoke } from "@tauri-apps/api/core";
import { action, button, dialog, display, error, get, input, size, text } from "./common";
import { verify } from "./verify";

type Folder = { row: number; id: string; path: string };
type Copied = { files: number; bytes: number };
type CopyResult = { destination: string; summary: Copied & { skipped: number; limited: boolean } };
const copied = (c: Copied) => c.files.toLocaleString() + (c.files === 1 ? " file" : " files") + " · " + size(c.bytes);
const form = get<HTMLFormElement>("#treeForm");
const start = button("treeStart");
const stop = button("treeStop");
const check = button("verifyCopy");

export function copyFiles(folder?: Folder) {
  const scope = folder ? { directory: { row: folder.row, id: folder.id } } : "volume";
  form.reset();
  form.hidden = start.hidden = false;
  check.hidden = true;
  input("treeDeleted").checked = input("deleted").checked;
  text("#tree-title", folder ? "Copy folder" : "Copy volume files");
  text("#treeScope", [get("#volume").textContent, folder ? display(folder.path) : "Entire volume"].join("\n"));
  text("#treeStatus", "");
  dialog("tree").showModal();
  error("");
  form.onsubmit = e => {
    e.preventDefault();
    void action(async () => {
      const request = {
        scope, deleted_only: input("treeDeleted").checked,
        max_files: input("treeFiles").valueAsNumber,
        max_mib: input("treeMib").value ? input("treeMib").valueAsNumber : null
      };
      const progress = new Channel<Copied>();
      let finished = false;
      progress.onmessage = count => {
        if (!finished && !stop.disabled) text("#treeStatus", "Saved " + copied(count));
      };
      form.hidden = start.hidden = true;
      stop.hidden = stop.disabled = get("#treeProgress").hidden = false;
      text("#treeStatus", "Waiting for a folder or preparing files…");
      try {
        const result = await invoke<CopyResult | null>("copy_tree", { request, progress });
        if (!result) return;
        const s = result.summary;
        text("#tree-title", s.limited ? "Copy limit reached" : "Copy complete");
        text("#treeStatus", [
          "Saved " + copied(s) + " · " + s.skipped.toLocaleString() + " skipped",
          s.limited ? "Some recoverable files exceeded the copy limits." : "",
          display(result.destination)
        ].filter(Boolean).join("\n"));
        check.hidden = false;
      } finally {
        finished = true;
        stop.hidden = get("#treeProgress").hidden = true;
        if (check.hidden) {
          form.hidden = start.hidden = false;
          text("#treeStatus", "");
        }
      }
    });
  };
}
stop.onclick = () => {
  stop.disabled = true;
  text("#treeStatus", "Cancelling…");
  invoke("cancel").catch(error);
};
check.onclick = () => verify("copy");
