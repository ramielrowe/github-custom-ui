import { expect, test } from "vitest";
import { parseLog } from "../src/log.ts";
import { duration, timeAgo } from "../src/time.ts";

const time = "2026-12-30T12:00:00.1234567Z";

test("a log has groups, marks and lines", () => {
  const log = [
    `${time} ##[group]Run npm test`,
    `${time} \u001b[36;1mnpm test\u001b[0m`,
    `${time} shell: bash`,
    `${time} ##[endgroup]`,
    `${time} 10%\r50%\r100%`,
    "no time on this line",
    `${time} [command]/usr/bin/git version`,
    `${time} [error] printed by a program`,
    `${time} ##[error]Process completed with exit code 1.`,
    "",
  ].join("\r\n");
  expect(parseLog(log, false)).toEqual([
    { title: "Run npm test", parts: [{ kind: "plain", text: "npm test\nshell: bash" }] },
    { kind: "plain", text: "100%\nno time on this line" },
    { kind: "command", text: "/usr/bin/git version" },
    { kind: "plain", text: "[error] printed by a program" },
    { kind: "error", text: "Process completed with exit code 1." },
  ]);
  expect(parseLog(`${time} a\nb`, true)).toEqual([{ kind: "plain", text: "2026-12-30 12:00:00  a\nb" }]);
});

test("times read well", () => {
  expect(duration(0, 12_400)).toBe("12s");
  expect(duration(0, 65_000)).toBe("1m 5s");
  expect(duration(0, 3_900_000)).toBe("1h 5m");
  expect(duration(5000, 0)).toBe("0s");
  const day = 24 * 3600 * 1000;
  expect([-5000, 59_000, 60_000, day, 3 * day].map((ago) => timeAgo(0, ago))).toEqual([
    "just now",
    "just now",
    "1 minute ago",
    "yesterday",
    "3 days ago",
  ]);
});
