import { test } from "node:test";
import assert from "node:assert/strict";
import { buildSync } from "esbuild";

// Load the same TypeScript as the webview without a second JS build tree.
const { outputFiles } = buildSync({
  entryPoints: ["ui/batchPlan.ts"], bundle: true, format: "esm", write: false
});
const { selection, conflict, coverage, scopeNote } =
  await import("data:text/javascript;base64," + Buffer.from(outputFiles[0].contents).toString("base64"));

const session = selection("session", "unused", true, false);
const script = selection("script", "partition_none,search", false, false);
const fat = selection("fat", "unused", true, true);

test("each IPC selection contains only the active controls", () => {
  assert.deepEqual(session, { method: "session", compat: true });
  assert.deepEqual(script, { method: "script", command: "partition_none,search", compat: false });
  assert.deepEqual(fat, { method: "fat", require_map: true });
  assert.throws(() => selection("unknown", "", true, false));
});

test("PhotoRec requires a whole disk and a picked session when importing", () => {
  for (const selection of [script, session]) {
    assert.match(conflict({ selection, partition: 0 }, true), /Whole image/);
    assert.equal(conflict({ selection, partition: null }, true), "");
  }
  assert.match(conflict({ selection: session, partition: null }, false), /Choose/);
  assert.equal(conflict({ selection: fat, partition: 0 }, false), "");
});

test("paste errors reject paths, spaces and oversized commands without truncating", () => {
  const mov = { ...script, command: "fileopt,mov/mdat,enable,search" };
  assert.equal(conflict({ selection: mov, partition: null }, false), "");
  for (const command of ["", "search\n", "x y", "/cmd,x", "C:\\image,search", "ŝearch", "s".repeat(65537)]) {
    assert.match(conflict({ selection: { ...script, command }, partition: null }, false), /command/);
  }
});

test("preflight explains carving scope and unfiltered unformat estimates", () => {
  assert.match(scopeNote(session), /regardless of type/);
  assert.match(scopeNote(script), /file types/);
  assert.match(scopeNote(fat), /contiguous/);
  assert.equal(scopeNote({ ...script, command: "search,status=unformat" }), scopeNote(fat));
});

test("speed excludes both kinds of skipped bytes and never goes negative", () => {
  const stats = { total: 4096, scanned: 4096, skipped_allocated: 512, skipped_unselected: 1024 };
  assert.deepEqual(coverage(stats), { skipped: 1536, searched: 2560 });
  assert.equal(coverage({ ...stats, scanned: 512 }).searched, 0);
});
