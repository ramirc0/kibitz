const MOST = 30;

const simple = (text) => text.toLowerCase().replace(/[-_.]/g, " ");

function matches(query) {
  const words = simple(query).split(/\s+/).filter(Boolean);
  if (!words.length) return [];
  const rank = ({ place, text }) => {
    const [title, all] = [simple(text || place.split(" › ").at(-1)), simple(`${place} ${text}`)];
    if (!words.every((word) => all.includes(word))) return -1;
    if (title.startsWith(words.join(" "))) return text ? 2 : 3;
    return words.every((word) => simple(text).includes(word)) ? 1 : 0;
  };
  return ENTRIES.map((entry) => [rank(entry), entry])
    .filter(([rank]) => rank >= 0)
    .sort(([one], [other]) => other - one)
    .map(([, entry]) => entry);
}

/** The text around the first match, with every match marked. */
function excerpt(text, query) {
  const words = simple(query).split(/\s+/).filter(Boolean);
  const first = Math.max(0, Math.min(...words.map((word) => simple(text).indexOf(word)).filter((at) => at >= 0), text.length) - 50);
  const start = first && text.lastIndexOf(" ", first) + 1;
  const shown = (start ? "… " : "") + text.slice(start, start + 150) + (text.length > start + 150 ? " …" : "");
  const pattern = words.map((word) => word.replace(/[^\p{L}\p{N}]/gu, "\\$&")).join("|");
  return shown.split(new RegExp(`(${pattern})`, "i")).map((part, place) => {
    if (place % 2 === 0) return part;
    const mark = document.createElement("mark");
    mark.textContent = part;
    return mark;
  });
}

const box = document.createElement("search");
box.innerHTML = `<input type="search" placeholder="Search" aria-label="Search" autocomplete="off" spellcheck="false"><kbd>/</kbd><div aria-live="polite"></div>`;
document.querySelector("nav").prepend(box);
const [input, , list] = box.children;

function show() {
  const found = matches(input.value);
  list.replaceChildren(
    ...found.slice(0, MOST).map(({ link, place, text }) => {
      const row = document.createElement("a");
      row.href = link;
      const where = document.createElement("small");
      where.textContent = place;
      row.append(...(text ? [where, ...excerpt(text, input.value)] : excerpt(place, input.value)));
      return row;
    }),
  );
  if (input.value.trim() && !found.length) {
    const nothing = document.createElement("p");
    nothing.textContent = "Nothing found";
    list.append(nothing);
  }
}

function close() {
  list.replaceChildren();
}

input.addEventListener("input", show);
input.addEventListener("focus", show);
list.addEventListener("click", (event) => event.target.closest("a") && close());
document.addEventListener("pointerdown", (event) => box.contains(event.target) || close());

box.addEventListener("keydown", (event) => {
  const rows = [...list.querySelectorAll("a")];
  const at = rows.indexOf(document.activeElement);
  if (event.key === "ArrowDown") (rows[at + 1] ?? rows.at(-1))?.focus();
  else if (event.key === "ArrowUp") (rows[at - 1] ?? input).focus();
  else if (event.key === "Enter" && at < 0) rows[0]?.click();
  else if (event.key === "Escape") {
    input.value = "";
    input.blur();
    document.activeElement.blur();
    close();
  } else return;
  event.preventDefault();
});

document.addEventListener("keydown", (event) => {
  if (event.key !== "/" || event.ctrlKey || event.metaKey || event.altKey || event.target === input) return;
  event.preventDefault();
  input.focus();
  input.select();
});
