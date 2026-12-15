// The settings screen's logic, apart from drawing it (docs/08 §7.6): the lines a
// section shows, which of them can be changed, and what a change makes of a value.

import type { Field, Section, Spec } from "../settings";

export type Line =
  | { kind: "field"; field: Field }
  /** A set's name, above its options; it is not itself changed. */
  | { kind: "label"; field: Field }
  | { kind: "option"; field: Field; option: string };

export function linesOf(section: Section): Line[] {
  return section.fields.flatMap((field): Line[] =>
    field.spec.type === "set"
      ? [{ kind: "label", field }, ...field.spec.options.map((option) => ({ kind: "option" as const, field, option }))]
      : [{ kind: "field", field }],
  );
}

/** The lines a person can select: all but a set's name. */
export function selectable(lines: Line[]): number[] {
  return lines.flatMap((l, i) => (l.kind === "label" ? [] : [i]));
}

/** The value after one press of space: a switch flips, a choice moves on, an option toggles. */
export function pressed(spec: Spec, value: unknown, option?: string): unknown {
  switch (spec.type) {
    case "bool":
      return !value;
    case "enum": {
      const i = spec.options.indexOf(value as string);
      return spec.options[(i + 1) % spec.options.length];
    }
    case "set": {
      const now = new Set(value as string[]);
      if (option === undefined) return value;
      if (now.has(option)) now.delete(option);
      else now.add(option);
      return spec.options.filter((o) => now.has(o));
    }
    default:
      return value;
  }
}

/** A typed answer as the value of an int or string key; undefined when it cannot be one. */
export function typed(spec: Spec, text: string): unknown {
  if (spec.type === "int") {
    const t = text.trim();
    return /^-?\d+$/.test(t) ? Number(t) : undefined;
  }
  if (spec.type === "string") return text.trim();
  return undefined;
}

/** How a value is shown. */
export function shown(spec: Spec, value: unknown): string {
  switch (spec.type) {
    case "bool":
      return value ? "on" : "off";
    case "set":
      return (value as string[]).join(", ");
    default:
      return String(value);
  }
}

/** `2-5,10-13`, as the lock crate writes a CPU list. */
export function ranges(cpus: number[]): string {
  const sorted = [...new Set(cpus)].sort((a, b) => a - b);
  const out: string[] = [];
  for (let i = 0; i < sorted.length; ) {
    let j = i;
    while (j + 1 < sorted.length && sorted[j + 1] === sorted[j]! + 1) j++;
    out.push(i === j ? `${sorted[i]}` : `${sorted[i]}-${sorted[j]}`);
    i = j + 1;
  }
  return out.join(",");
}
