import { describe, expect, it } from "vitest";

import { MAX_WAITING_STAMPS, queueStamp } from "./stampQueue";

const queueUpTo = (count: number) =>
  Array.from({ length: count }, (_, i) => i).reduce<number[]>(queueStamp, []);

describe("queueStamp", () => {
  it("keeps every stamp, in order, while the engine keeps up", () => {
    const waiting = queueUpTo(MAX_WAITING_STAMPS);
    expect(waiting).toEqual(Array.from({ length: MAX_WAITING_STAMPS }, (_, i) => i));
  });

  it("thins a long backlog evenly and keeps its newest stamps", () => {
    const waiting = queueUpTo(MAX_WAITING_STAMPS + 1);
    expect(waiting).toHaveLength(MAX_WAITING_STAMPS / 2 + 1);
    expect(waiting.slice(-2)).toEqual([MAX_WAITING_STAMPS - 1, MAX_WAITING_STAMPS]);
    const gaps = waiting.slice(1, -1).map((stamp, i) => stamp - (waiting[i] ?? 0));
    expect(new Set(gaps)).toEqual(new Set([2]));
  });
});
