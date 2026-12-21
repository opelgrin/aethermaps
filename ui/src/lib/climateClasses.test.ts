import { describe, expect, it } from "vitest";

import {
  biomeNameById,
  KOPPEN_CLASSES,
  KOPPEN_GROUPS,
  koppenByCode,
  koppenById,
  presentClassIds,
} from "./climateClasses";

describe("climate class names", () => {
  it("puts every Köppen class in exactly one group", () => {
    expect(KOPPEN_GROUPS.flatMap((g) => g.classes)).toEqual(KOPPEN_CLASSES);
  });

  it("looks up classes by id and engine code", () => {
    expect(koppenById(4)?.code).toBe("BWh");
    expect(koppenById(0)).toBeNull();
    expect(koppenByCode("CFB")?.name).toBe("Temperate oceanic");
    expect(koppenByCode("OCEAN")).toBeNull();
    expect(biomeNameById(0)).toBe("Ocean");
    expect(biomeNameById(12)).toBe("Hot Desert");
  });

  it("collects the land classes present in a raster", () => {
    expect([...presentClassIds(new Uint8Array([0, 15, 4, 15, 0]))]).toEqual([4, 15]);
    expect(presentClassIds(new Uint8Array(8)).size).toBe(0);
  });
});
