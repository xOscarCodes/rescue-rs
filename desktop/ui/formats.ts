import { invoke } from "@tauri-apps/api/core";
import { get, text, input, button, error } from "./common";

type Format = { extension: string; description: string };
const extended = input("extended");
const photorec = input("photorecCompat");
// Alternate output suffixes from catalog::upstream_suffix. Selection always uses the family key.
const suffixes = new Map([["cp", "cp_"], ["db", "DB"], ["dsstore", "DS_Store"], ["myi", "MYI"]]);
const search = input("formatSearch");
const form = get<HTMLFormElement>("#settingsForm");
let standard: Format[] = [];
let full: Format[] = [];
let selected = new Set<string>();
const available = () => extended.checked || photorec.checked ? full : standard;
const checked = () => available().filter(f => selected.has(f.extension));

export async function loadFormats() {
  [standard, full] = await Promise.all([false, true].map(extended =>
    invoke<Format[]>("catalog", { extended })));
  if (!standard.length || full.length < standard.length) throw new Error("Missing format catalog");
  selected = new Set(full.map(f => f.extension));
  showCount();
}

export function signatureSettings() {
  const list = checked();
  return {
    extended: extended.checked,
    photorec_compat: photorec.checked,
    formats: list.length === available().length ? [] : list.map(f => f.extension)
  };
}

function showCount() {
  const count = checked().length;
  const mode = photorec.checked ? "PhotoRec compatibility" : extended.checked ? "Extended" : "Standard";
  text("#selection", count + " of " + available().length + " file types · " + mode);
  if (count && get("#settings").hasAttribute("open")) error("");
}

function render() {
  const list = get("#formatList");
  list.replaceChildren();
  list.scrollTop = 0;
  const filter = search.value.trim().toLowerCase().replace(/^\./, "");
  for (const f of available()) {
    const suffix = photorec.checked && suffixes.get(f.extension);
    const description = suffix ? f.description + " · ." + suffix : f.description;
    if (!(f.extension + " " + description).toLowerCase().includes(filter)) continue;
    const label = document.createElement("label");
    const box = document.createElement("input");
    const key = document.createElement("strong");
    const desc = document.createElement("small");
    key.textContent = f.extension.toUpperCase();
    desc.textContent = description;
    box.type = "checkbox";
    box.checked = selected.has(f.extension);
    box.onchange = () => {
      if (box.checked) selected.add(f.extension);
      else selected.delete(f.extension);
      showCount();
    };
    label.append(box, key, desc);
    list.append(label);
  }
  if (!list.childElementCount) {
    const empty = document.createElement("p");
    empty.textContent = input("standard").checked
      ? "No matching types. Try another search or choose Extended."
      : "No matching types. Try another search.";
    list.append(empty);
  }
  showCount();
}

export function showTypes(open: boolean) {
  get("#fileTypes").hidden = !open;
  get("#scanOptions").hidden = open;
  button("formatsTab").setAttribute("aria-pressed", String(open));
  button("optionsTab").setAttribute("aria-pressed", String(!open));
  if (open) { render(); search.focus(); }
}

export function validSettings() {
  if (!form.checkValidity()) {
    showTypes(false);
    return form.reportValidity();
  }
  if (available().length && !checked().length) {
    showTypes(true);
    error("Choose at least one file type to scan.");
    return false;
  }
  error("");
  return true;
}

button("formatsTab").onclick = button("selection").onclick = () => {
  if (form.reportValidity()) showTypes(true);
};
button("optionsTab").onclick = () => showTypes(false);
button("allFormats").onclick = () => { selected = new Set(full.map(f => f.extension)); render(); };
button("noFormats").onclick = () => { selected.clear(); render(); };
get("#signatures").onchange = render;
search.oninput = render;
search.onkeydown = e => { if (e.key === "Enter") e.preventDefault(); };
