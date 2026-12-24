import { describe, expect, it } from "vitest";
import { parsePageRange } from "./printRange";

describe("parsePageRange", () => {
  it("reads single pages and ranges", () => {
    expect(parsePageRange("1-3, 7", 10)).toEqual([0, 1, 2, 6]);
    expect(parsePageRange(" 5 ", 10)).toEqual([4]);
  });
  it("reads open-ended ranges", () => {
    expect(parsePageRange("8-", 10)).toEqual([7, 8, 9]);
    expect(parsePageRange("-2", 10)).toEqual([0, 1]);
  });
  it("keeps the order written and drops repeats", () => {
    expect(parsePageRange("3-1, 2, 4", 10)).toEqual([2, 1, 0, 3]);
  });
  it("rejects nonsense and pages that do not exist", () => {
    expect(parsePageRange("", 10)).toBeNull();
    expect(parsePageRange("a-b", 10)).toBeNull();
    expect(parsePageRange("0", 10)).toBeNull();
    expect(parsePageRange("11", 10)).toBeNull();
    expect(parsePageRange("2-12", 10)).toBeNull();
    expect(parsePageRange("-", 10)).toBeNull();
  });
});
