/** Settings that can be left out or undefined, so that callers can pass on what they may not have. */
export type Optional<T> = { [Name in keyof T]?: T[Name] | undefined };

/** Leaves out what is undefined, because the API's types do not allow it. */
export function given<T extends object>(settings: Optional<T>): Partial<T> {
  return Object.fromEntries(
    Object.entries(settings).filter(([, value]) => value !== undefined),
  ) as Partial<T>;
}
