import { invoke } from "@tauri-apps/api/core";
import { action, button, dialog, display, error, text } from "./common";

type Verification = {
  checked: number; failed: number; extra: number; completed: boolean; examples: string[];
};

export function verify(target: "copy" | "scan" | "folder") {
  return action(async () => {
    const modal = dialog("verification");
    const stop = button("stopVerify");
    const close = button("closeVerify");
    stop.hidden = stop.disabled = false;
    close.hidden = true;
    text("#verified-title", "Verifying files…");
    text("#verified", "Checking file sizes and SHA-256 digests against the manifest.");
    modal.showModal();
    error("");
    stop.onclick = () => {
      stop.disabled = true;
      text("#verified", "Cancelling…");
      invoke("cancel").catch(error);
    };
    try {
      const response = await invoke<[string, Verification] | null>("verify", { target });
      if (!response) { modal.close(); return; }
      const [path, result] = response;
      const ok = result.completed && !result.failed && !result.extra;
      text("#verified-title", ok ? "SHA-256 verification passed" : "Verification needs attention");
      text("#verified", [
        display(path), "", result.checked + " checked · " + result.failed + " failed · " + result.extra + " extra",
        result.completed ? "Recovery completed." : "The recovery was incomplete.",
        ...result.examples.map(display)
      ].join("\n"));
    } catch (err) {
      text("#verified-title", "Verification stopped");
      text("#verified", "");
      throw err;
    } finally {
      stop.hidden = true;
      close.hidden = false;
      if (modal.open) close.focus();
    }
  });
}
