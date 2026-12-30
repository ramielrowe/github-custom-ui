type Kind = "plain" | "command" | "error" | "warning" | "notice" | "debug";

/** Lines of one kind that follow each other, as one text. */
export interface LogLines {
  kind: Kind;
  text: string;
}

export interface LogGroup {
  title: string;
  parts: LogLines[];
}

export type LogPart = LogLines | LogGroup;

const TIME = /^(\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d)\.?\d*Z ?/;
const MARK = /^(?:##\[(group|endgroup|section|command|error|warning|notice|debug)\]|\[(command)\])/;
/** What programs send to a terminal to set colors, or to make a link. */
const TERMINAL_CODES =
  // biome-ignore lint/suspicious/noControlCharactersInRegex: they are what it looks for
  /\u001b(?:\[[0-?]*[ -/]*[@-~]|[ -/]+[0-~]|\][^\u0007\u001b]*(?:\u0007|\u001b\\))/g;

const isKind = (mark: string | undefined): mark is Kind =>
  mark !== undefined && ["command", "error", "warning", "notice", "debug"].includes(mark);

/** Reads the marks that GitHub puts in the log of a job. */
export function parseLog(log: string, withTimes: boolean): LogPart[] {
  const parts: LogPart[] = [];
  let group: LogGroup | undefined;
  for (const line of log.replace(/\r?\n$/, "").split(/\r?\n/)) {
    const time = TIME.exec(line);
    const clean = line.slice(time?.[0].length ?? 0).replace(TERMINAL_CODES, "");
    const found = MARK.exec(clean);
    const mark = found?.[1] ?? found?.[2];
    // A progress bar writes over itself, so only its last state counts.
    const text =
      clean
        .slice(found?.[0].length ?? 0)
        .split("\r")
        .findLast((state) => state !== "") ?? "";
    if (mark === "group") {
      group = { title: text, parts: [] };
      parts.push(group);
    } else if (mark === "endgroup") {
      group = undefined;
    } else {
      const kind = isKind(mark) ? mark : "plain";
      const whole = withTimes && time?.[1] ? `${time[1].replace("T", " ")}  ${text}` : text;
      const target: LogPart[] = group?.parts ?? parts;
      const last = target.at(-1);
      if (last && "kind" in last && last.kind === kind) last.text += `\n${whole}`;
      else target.push({ kind, text: whole });
    }
  }
  return parts;
}
