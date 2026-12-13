// The update window: what the new version brings, and Install, Later or Skip.
import "./style.css";
import "./update.css";
import iconUrl from "../src-tauri/icons/128x128@2x.png";
import { call, on, setErrorHandler, type UpdateView } from "./api";
import { h } from "./dom";

const title = h("h1");
const sub = h("p", { class: "sub" });
const notes = h("div", { class: "notes", tabindex: "0", "aria-label": "Release notes" });
const status = h("p", { class: "status", role: "status" });
const bar = h("div", { class: "bar", hidden: true, role: "progressbar", "aria-label": "Download progress" }, h("span"));
const fill = bar.firstElementChild as HTMLElement;

const btn = (text: string, onClick: () => void, cls = "btn") => h("button", { type: "button", class: cls, text, onClick }) as HTMLButtonElement;
const skip = btn("Skip This Version", () => void call("update_skip"), "btn quiet");
const later = btn("Later", () => void call("update_later"), "btn later");
const install = btn("Install and Restart", () => void call("update_click"), "btn primary");
const actions = h("div", { class: "actions" }, skip, later, install);

setErrorHandler((m) => { status.textContent = m; });

document.getElementById("app")!.append(
  h("img", { class: "appicon", src: iconUrl, alt: "", width: 64, height: 64 }),
  h("div", { class: "body" }, title, sub, notes, h("div", { class: "foot" }, bar, status), actions),
);

/** Release notes are plain text or light Markdown: headings, bullets and paragraphs, shown as text. */
function paintNotes(src: string) {
  notes.replaceChildren();
  notes.hidden = !src;
  let list: HTMLUListElement | null = null;
  for (const raw of src.split(/\r?\n/)) {
    const line = raw.trim().replace(/\*\*(.+?)\*\*/g, "$1").replace(/`([^`]+)`/g, "$1");
    if (!line) { list = null; continue; }
    const bullet = line.match(/^[-*•]\s+(.*)$/);
    if (bullet) {
      if (!list) notes.append((list = h("ul")));
      list.append(h("li", { text: bullet[1] }));
      continue;
    }
    list = null;
    const head = line.match(/^#{1,6}\s+(.*)$/);
    notes.append(head ? h("h2", { text: head[1] }) : h("p", { text: line }));
  }
}

const mb = (b: number) => (b / 1_000_000).toFixed(1);

function paintProgress(done: number, total: number | null) {
  if (total && total > 0) {
    const pct = Math.min(100, Math.round((done / total) * 100));
    fill.style.width = `${pct}%`;
    bar.setAttribute("aria-valuenow", String(pct));
    status.textContent = done >= total ? "Installing…" : `Downloading ${mb(done)} of ${mb(total)} MB`;
  } else {
    status.textContent = done > 0 ? `Downloading ${mb(done)} MB` : "Downloading…";
  }
}

let lastNotes: string | null = null;
function render(u: UpdateView) {
  const busy = u.phase === "installing" || u.phase === "checking";
  if (u.next) {
    title.textContent = `Glint ${u.next} is available`;
    sub.textContent = `You have ${u.version}.`;
  }
  if (u.notes !== lastNotes) { lastNotes = u.notes; paintNotes(u.notes); }

  bar.hidden = u.phase !== "installing";
  if (u.phase === "installing") paintProgress(u.downloaded, u.total);
  else if (u.phase === "checking") status.textContent = "Checking…";
  else if (u.phase === "failed") status.textContent = u.next ? "The update could not be installed. Check your connection and try again." : "Could not check for updates. Check your connection and try again.";
  else if (u.phase === "upToDate") status.textContent = `Glint ${u.version} is the newest version.`;
  else status.textContent = "";

  install.textContent = u.phase === "failed" ? "Try Again" : "Install and Restart";
  install.disabled = busy;
  skip.hidden = u.phase !== "available";
  later.textContent = u.phase === "available" || busy ? "Later" : "Close";
  later.disabled = u.phase === "installing";
  install.hidden = u.phase === "upToDate";
}

// Return picks the default button and Escape picks Later, as in a macOS alert. No button takes
// focus on open: an alert shows no focus ring until Tab is pressed.
document.addEventListener("keydown", (e) => {
  if (e.key === "Escape") later.click();
  // a focused button already answers Return itself
  if (e.key === "Enter" && document.activeElement === document.body && !install.hidden) install.click();
});

void (async () => {
  await Promise.all([
    on<UpdateView>("update", render),
    on<[number, number | null]>("update-progress", ([done, total]) => paintProgress(done, total)),
  ]);
  const u = await call<UpdateView>("get_update");
  if (u) render(u);
})();
