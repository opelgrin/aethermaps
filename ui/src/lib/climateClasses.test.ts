import { readFileSync } from "node:fs";
import path from "node:path";
import { describe, expect, it } from "vitest";

import {
  BIOME_NAMES,
  biomeNameById,
  KOPPEN_CLASSES,
  KOPPEN_GROUPS,
  koppenByCode,
  koppenById,
  presentClassIds,
} from "./climateClasses";

const classificationRs = readFileSync(
  path.resolve(import.meta.dirname, "../../../crates/engine/src/classification.rs"),
  "utf8",
);

/** Reads `Variant = id,` and `Self::Variant => "CODE",` pairs from one engine enum. */
function engineCodes(enumName: string): string[] {
  const enumBody = new RegExp(`pub enum ${enumName} \\{([\\s\\S]*?)\\n\\}`).exec(
    classificationRs,
  )?.[1];
  const afterImpl = classificationRs.split(`impl ${enumName} {`)[1] ?? "";
  const codeBody = /fn code\(self\)[\s\S]*?match self \{([\s\S]*?)\}/.exec(afterImpl)?.[1];
  const codes: string[] = [];
  for (const [, variant, id] of (enumBody ?? "").matchAll(/(\w+) = (\d+),/g)) {
    const code = new RegExp(`Self::${variant} => "([A-Z_]+)"`).exec(codeBody ?? "")?.[1];
    codes[Number(id)] = code ?? "";
  }
  return codes;
}

describe("climate class names", () => {
  it("lists Köppen classes in the engine's id order", () => {
    expect(engineCodes("KoppenClass")).toEqual([
      "OCEAN",
      ...KOPPEN_CLASSES.map((c) => c.code.toUpperCase()),
    ]);
  });

  it("lists biomes in the engine's id order", () => {
    expect(engineCodes("Biome")).toEqual([
      "OCEAN",
      ...BIOME_NAMES.map((n) => n.toUpperCase().replaceAll(" ", "_")),
    ]);
  });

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
