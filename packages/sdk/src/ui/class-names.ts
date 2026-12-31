/** Joins class names, and leaves out the ones that are missing. */
export const classNames = (...names: (string | false | undefined)[]): string =>
  names.filter(Boolean).join(" ");
