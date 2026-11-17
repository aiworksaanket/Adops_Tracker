import { findIssues } from "./engine";
import { applyIssue, type ProofChoice, type ProofIssue, type ProofMode } from "./rules";

let popup: HTMLElement | null = null;

export function attachProof(
  input: HTMLInputElement | HTMLTextAreaElement,
  mode: ProofMode,
  ignored: { has(key: string): boolean; add(key: string): void },
): void {
  const shell = document.createElement("div");
  shell.className = mode === "notes" && input instanceof HTMLTextAreaElement ? "proof proof-notes" : "proof";
  const back = document.createElement("div");
  back.className = "proof-back";
  back.setAttribute("aria-hidden", "true");
  input.classList.add("proof-input");
  input.spellcheck = false;
  input.autocomplete = "off";
  const parent = input.parentElement;
  if (!parent) {
    return;
  }
  parent.insertBefore(shell, input);
  shell.append(back, input);

  let issues: ProofIssue[] = [];
  let request = 0;
  let timer = 0;

  const paint = () => {
    if (!input.isConnected) {
      return;
    }
    const visible = issues.filter((issue) => issue.start >= 0 && issue.end <= input.value.length);
    back.innerHTML = renderMarks(input.value, visible);
    back.scrollTop = input.scrollTop;
    back.scrollLeft = input.scrollLeft;
  };

  const refresh = () => {
    const token = ++request;
    const value = input.value;
    void findIssues(value, ignored)
      .then((next) => {
        if (token !== request || !input.isConnected || input.value !== value) {
          return;
        }
        issues = next;
        paint();
      })
      .catch(() => {
        if (token !== request || !input.isConnected) {
          return;
        }
        issues = [];
        paint();
      });
  };

  const schedule = () => {
    window.clearTimeout(timer);
    if (!input.value.trim()) {
      request += 1;
      issues = [];
      paint();
      return;
    }
    timer = window.setTimeout(refresh, 180);
  };

  input.addEventListener("input", () => {
    issues = [];
    paint();
    schedule();
  });
  input.addEventListener("scroll", paint);
  input.addEventListener("click", () => openAtCaret(input, issues, ignored, refresh));
  input.addEventListener("keyup", (event) => {
    if (!(event instanceof KeyboardEvent)) {
      return;
    }
    if (event.key === "Escape") {
      closePopup();
      return;
    }
    if (
      event.key === "ArrowLeft" ||
      event.key === "ArrowRight" ||
      event.key === "ArrowUp" ||
      event.key === "ArrowDown"
    ) {
      openAtCaret(input, issues, ignored, refresh);
    }
  });
  paint();
  refresh();
}

function openAtCaret(
  input: HTMLInputElement | HTMLTextAreaElement,
  issues: ProofIssue[],
  ignored: { has(key: string): boolean; add(key: string): void },
  refresh: () => void,
): void {
  const caret = input.selectionStart ?? 0;
  const issue = issues.find((item) => caret >= item.start && caret <= item.end);
  if (!issue) {
    closePopup();
    return;
  }
  showPopup(input, issue, issue.suggestions, (choice) => {
    input.value = applyIssue(input.value, issue, choice);
    input.dispatchEvent(new Event("input", { bubbles: true }));
    const next = choice.action === "insert-after" ? issue.end + choice.text.length : issue.start + choice.text.length;
    input.setSelectionRange(next, next);
    refresh();
    closePopup();
  }, () => {
    ignored.add(issue.ignore);
    refresh();
    closePopup();
  });
}

function showPopup(
  input: HTMLElement,
  issue: ProofIssue,
  suggestions: ProofChoice[],
  apply: (choice: ProofChoice) => void,
  ignore: () => void,
): void {
  closePopup();
  const box = document.createElement("div");
  box.className = "proof-pop";
  const title = document.createElement("p");
  title.textContent = issue.message;
  box.append(title);
  if (suggestions.length === 0) {
    const empty = document.createElement("p");
    empty.textContent = "No suggestion";
    box.append(empty);
  }
  for (const suggestion of suggestions) {
    const button = document.createElement("button");
    button.type = "button";
    button.className = "proof-suggest";
    button.textContent = suggestion.label;
    button.addEventListener("mousedown", (event) => {
      event.preventDefault();
      input.focus();
      apply(suggestion);
    });
    box.append(button);
  }
  const dismiss = document.createElement("button");
  dismiss.type = "button";
  dismiss.className = "proof-ignore";
  dismiss.textContent = "Ignore";
  dismiss.addEventListener("mousedown", (event) => {
    event.preventDefault();
    ignore();
  });
  box.append(dismiss);
  document.body.append(box);
  const rect = input.getBoundingClientRect();
  const top = Math.min(rect.bottom + 4, window.innerHeight - box.offsetHeight - 8);
  const left = Math.min(rect.left, window.innerWidth - box.offsetWidth - 8);
  box.style.top = `${Math.max(8, top)}px`;
  box.style.left = `${Math.max(8, left)}px`;
  popup = box;
}

function closePopup(): void {
  popup?.remove();
  popup = null;
}

document.addEventListener("mousedown", (event) => {
  if (popup && event.target instanceof Node && !popup.contains(event.target)) {
    closePopup();
  }
});

function renderMarks(text: string, issues: ProofIssue[]): string {
  let html = "";
  let cursor = 0;
  for (const issue of issues) {
    if (issue.start < cursor) {
      continue;
    }
    html += escape(text.slice(cursor, issue.start));
    const mark = issue.kind === "spelling" ? "proof-spell" : "proof-grammar";
    const slice = text.slice(issue.start, issue.end);
    html += slice
      ? `<span class="${mark}">${escape(slice)}</span>`
      : `<span class="${mark} proof-point"></span>`;
    cursor = issue.end;
  }
  html += escape(text.slice(cursor));
  return html;
}

function escape(text: string): string {
  return text.replaceAll("&", "&amp;").replaceAll("<", "&lt;").replaceAll(">", "&gt;");
}
