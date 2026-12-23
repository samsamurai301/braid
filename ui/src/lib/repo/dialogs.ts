// Dialogs as data: a title, fields, a submit label built from the values,
// and what to run. One component draws them all.

export type Values = Record<string, string | boolean>;

export type Field =
  | {
      kind: 'text';
      id: string;
      label: string;
      value: string;
      placeholder?: string;
      mono?: boolean;
      help?: string;
      /** A reason the value can't be used, or null. */
      validate?: (v: string, all: Values) => string | null;
      /** Rewrites the value as it's typed (spaces to dashes for names). */
      transform?: (v: string) => string;
      list?: string[];
      /** Values to pick with a button under the field; typing stays free. */
      picks?: { value: string; label: string }[];
    }
  | { kind: 'textarea'; id: string; label: string; value: string; rows?: number; mono?: boolean; help?: string }
  | {
      kind: 'select';
      id: string;
      label: string;
      value: string;
      options: { value: string; label: string }[];
      help?: string;
    }
  | { kind: 'check'; id: string; label: string; value: boolean; help?: string; show?: (all: Values) => boolean }
  | {
      kind: 'note';
      id: string;
      text: string | ((all: Values) => string);
      /** A status, always shown with a word and an icon too. */
      tone?: Tone | ((all: Values) => Tone | undefined);
    }
  /** Read-only text in a fixed font: a command, a file to trust, a preview
   * that follows the other fields. */
  | { kind: 'code'; id: string; label: string; text: string | ((all: Values) => string) }
  /** A link that opens in a new tab. */
  | { kind: 'link'; id: string; label: string; url: string }
  /** A button that tries the values out before they're used, and says how
   * that went. */
  | { kind: 'test'; id: string; label: string; run: (all: Values) => Promise<Tried> };

export interface Tried {
  ok: boolean;
  text: string;
}

export type Tone = 'warn' | 'crit' | 'ok';

export interface DialogSpec {
  title: string;
  fields: Field[];
  /** The primary button's words, from the current values. */
  submit: (v: Values) => string;
  danger?: boolean;
  /** Runs on submit. Returning false keeps the dialog open. */
  run: (v: Values) => Promise<boolean | void>;
}

export function initialValues(fields: Field[]): Values {
  const v: Values = {};
  for (const f of fields) if (f.kind !== 'note' && f.kind !== 'code' && f.kind !== 'link' && f.kind !== 'test') v[f.id] = f.value;
  return v;
}

/** The first reason the values can't be submitted, or null. */
export function invalid(fields: Field[], v: Values): string | null {
  for (const f of fields) {
    if (f.kind !== 'text' || !f.validate) continue;
    const x = v[f.id];
    const why = f.validate(typeof x === 'string' ? x : '', v);
    if (why) return why;
  }
  return null;
}
