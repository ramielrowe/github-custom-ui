import type { SearchParams } from "./navigation.tsx";

/** Turns one value into text for the address, and back. */
export interface Param<T> {
  /** Gives the default for text that makes no sense, because anyone can edit an address. */
  read(text: string | undefined): T;
  /** Gives undefined for the default, which stays out of the address. */
  write(value: T): string | undefined;
}

function param<T>(fallback: T, read: (text: string) => T | undefined): Param<T> {
  return {
    read: (text) => (text === undefined ? undefined : read(text)) ?? fallback,
    write: (value) => (value === fallback || value === undefined ? undefined : String(value)),
  };
}

/** Without a default, empty text counts as missing, so that clearing a text field clears the filter. */
function text(): Param<string | undefined>;
function text(fallback: string): Param<string>;
function text(fallback?: string): Param<string | undefined> {
  if (fallback !== undefined) return param(fallback, (given) => given);
  return { read: (given) => given || undefined, write: (value) => value || undefined };
}

function number(): Param<number | undefined>;
function number(fallback: number): Param<number>;
function number(fallback?: number): Param<number | undefined> {
  const { read, write } = param(fallback, (given) => {
    const value = Number(given);
    return given.trim() !== "" && Number.isFinite(value) ? value : undefined;
  });
  // An empty number field gives `NaN`.
  return { read, write: (value) => (Number.isFinite(value) ? write(value) : undefined) };
}

function choice<const T extends string>(options: readonly T[]): Param<T | undefined>;
function choice<const T extends string>(options: readonly T[], fallback: NoInfer<T>): Param<T>;
function choice<T extends string>(options: readonly T[], fallback?: T): Param<T | undefined> {
  return param(fallback, (given) => options.find((option) => option === given));
}

/** False unless it is in the address. */
const flag = (): Param<boolean> => param(false, (given) => given === "true");

/** The kinds of values that `defineFilters` takes. */
export const params = { text, number, choice, flag };

export interface Filters<Values extends object> {
  read: (search: SearchParams) => Values;
  /** Gives the `search` of a link. What is left out gets its default. */
  write: (values: Partial<Values>) => SearchParams;
}

/** Describes what a page keeps in the address after `?`. Use it with `useFilters`. */
export function defineFilters<Values extends object>(
  fields: {
    [Name in keyof Values]: Param<Values[Name]>;
  },
): Filters<Values> {
  const names = Object.keys(fields) as (keyof Values & string)[];
  return {
    read: (search) =>
      Object.fromEntries(
        names.map((name) => [
          name,
          fields[name].read(Object.hasOwn(search, name) ? search[name] : undefined),
        ]),
      ) as Values,
    write: (values) =>
      Object.fromEntries(
        names
          .filter((name) => Object.hasOwn(values, name))
          .map((name) => [name, fields[name].write(values[name] as Values[typeof name])]),
      ),
  };
}
