// A batch is separate from the ordinary scan settings. Serialize exactly one
// method and only its controls. Session paths stay in the native workspace.
export type Selection =
  | { method: "session"; compat: boolean }
  | { method: "script"; command: string; compat: boolean }
  | { method: "fat"; require_map: boolean };

export type Batch = {
  selection: Selection; partition: number | null; sector: number;
  limit_mib: number; max_files: number; total_mib: number | null;
};

export function selection(method: string, script: string, compat: boolean, requireMap: boolean): Selection {
  switch (method) {
    case "session": return { method, compat };
    case "script": return { method, command: script, compat };
    case "fat": return { method, require_map: requireMap };
    default: throw new Error("Choose a recovery method.");
  }
}

export function conflict(plan: Batch, hasSession: boolean) {
  const s = plan.selection;
  if (s.method !== "fat" && plan.partition !== null) {
    return "Close this dialog and select Whole image first. PhotoRec resolves its own partition.";
  }
  if (s.method === "session" && !hasSession) return "Choose a saved PhotoRec session.";
  if (s.method === "script" && (!s.command || s.command.length > 65536 || /[^!-~]|\\|(^|,)\//.test(s.command))) {
    return "Enter a PhotoRec command without spaces or paths, up to 65,536 ASCII characters.";
  }
  return "";
}

export function scopeNote(s: Selection) {
  if (s.method === "fat" || (s.method === "script" && s.command.split(",").includes("status=unformat"))) {
    return "FAT directory recovery saves all eligible records as contiguous .bin estimates. Scan settings and file filters do not apply. Reused clusters may contain unrelated data.";
  }
  const source = s.method === "session" ? "The session" : "The script";
  return source + " sets the partition, file types and pass. Scan settings do not apply. " +
    (s.method === "session" ? "A FAT unformat pass estimates all eligible files regardless of type. " : "") +
    "Estimates can contain unrelated data.";
}

export type Coverage = {
  scanned: number; total: number; skipped_allocated: number; skipped_unselected: number;
};

export function coverage(s: Coverage) {
  // FAT discovery can count all excluded runs before scanning the first one.
  const skipped = s.skipped_allocated + s.skipped_unselected;
  return { skipped, searched: Math.max(0, s.scanned - skipped) };
}
