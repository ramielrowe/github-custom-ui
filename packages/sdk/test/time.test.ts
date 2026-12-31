import { expect, test } from "vitest";
import { duration, timeAgo } from "../src/ui/time.ts";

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
