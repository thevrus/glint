import { h } from "./dom";

type K = Node | string | null | false | undefined;

/** A label, an optional control on the right, and an optional hint under the label (text, or a `<small>` to update later). */
export function row(label: K, right?: K, sub?: string | HTMLElement): HTMLElement {
  const hint = typeof sub === "string" ? h("small", { text: sub }) : sub;
  return h("div", { class: "row" }, h("div", { class: "label" }, label, hint), right ? h("div", { class: "right" }, right) : null);
}

/** Full-width row (slider etc.) with a title line and a value on the right. */
export function stack(label: string, value: HTMLElement | null, control: Node): HTMLElement {
  return h("div", { class: "row stack" }, h("div", { class: "line" }, h("span", { class: "label", text: label }), value), control);
}

/** A toggle button's pressed state, for assistive tech and for the filled style. */
export const setPressed = (b: HTMLElement, on: boolean) => {
  b.setAttribute("aria-pressed", String(on));
  b.classList.toggle("on", on);
};

export const value = () => h("span", { class: "value" });

/** "250 lm": a number and its unit, joined so they never wrap apart. */
export const unit = (v: number, u: string) => `${v}\u00a0${u}`;
