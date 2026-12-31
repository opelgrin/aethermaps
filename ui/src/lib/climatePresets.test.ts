import { describe, expect, it } from "vitest";

import {
  CLIMATE_PRESETS,
  formatClimatePresetDesc,
  matchingClimatePreset,
} from "./climatePresets";

describe("climatePresets", () => {
  it("matches every preset to itself", () => {
    for (const preset of CLIMATE_PRESETS) {
      expect(matchingClimatePreset(preset.params)).toBe(preset.id);
    }
  });

  it("matches within floating-point tolerance and returns null for custom tweaks", () => {
    const earth = CLIMATE_PRESETS.find((p) => p.id === "earth");
    expect(earth).toBeDefined();
    if (!earth) return;

    expect(
      matchingClimatePreset({
        ...earth.params,
        axial_tilt_deg: earth.params.axial_tilt_deg + 5e-5,
      }),
    ).toBe("earth");

    expect(
      matchingClimatePreset({
        ...earth.params,
        global_temp_offset_c: earth.params.global_temp_offset_c + 0.5,
      }),
    ).toBeNull();
  });

  it("formats preset descriptions in metric and imperial units", () => {
    const iceAge = CLIMATE_PRESETS.find((p) => p.id === "ice_age");
    expect(iceAge).toBeDefined();
    if (!iceAge) return;

    expect(formatClimatePresetDesc(iceAge, "metric")).toContain("-5 °C");
    expect(formatClimatePresetDesc(iceAge, "metric")).toContain("-100 m");
    expect(formatClimatePresetDesc(iceAge, "imperial")).toContain("-9 °F");
    expect(formatClimatePresetDesc(iceAge, "imperial")).toContain("-328 ft");

    const highTilt = CLIMATE_PRESETS.find((p) => p.id === "high_tilt");
    expect(highTilt).toBeDefined();
    if (!highTilt) return;
    expect(formatClimatePresetDesc(highTilt, "metric")).toBe("0 °C · 35° tilt · 1.0× moisture");
  });
});
