import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import type { RegionMode } from "../../hooks/useRegionMode";
import { RegionSetupPanel } from "./RegionSetupPanel";

function makeMode(overrides: Partial<RegionMode> = {}): RegionMode {
  return {
    picking: true,
    viewed: null,
    existing: null,
    frame: { center_lat_deg: 0, center_lon_deg: 0, width_km: 400, height_km: 300 },
    setFrame: vi.fn(),
    cellM: 250,
    editHeight: 512,
    draft: { name: "", ruggedness: 1, variation: "1", detail: "standard" },
    changeDraft: vi.fn(),
    defaultName: "Region 1",
    canCreate: true,
    create: vi.fn(async () => {}),
    build: null,
    cancelBuild: vi.fn(),
    toggle: vi.fn(),
    open: vi.fn(),
    leave: vi.fn(() => true),
    blocks: vi.fn(() => false),
    blocksWorld: vi.fn(() => false),
    escape: vi.fn(() => true),
    canvasView: null,
    ...overrides,
  };
}

describe("RegionSetupPanel", () => {
  let root: Root;
  let container: HTMLDivElement;

  const find = (testId: string) => container.querySelector<HTMLElement>(`[data-testid="${testId}"]`);

  beforeEach(() => {
    vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
    vi.stubGlobal(
      "ResizeObserver",
      class {
        observe() {}
        unobserve() {}
        disconnect() {}
      },
    );
    container = document.createElement("div");
    document.body.append(container);
    root = createRoot(container);
  });

  afterEach(async () => {
    await act(async () => root.unmount());
    container.remove();
    vi.unstubAllGlobals();
  });

  it("enables map creation when the simulation is up to date", async () => {
    await act(async () =>
      root.render(
        <RegionSetupPanel
          mode={makeMode()}
          simulation={{ has: true, stale: false, running: false, blocked: false }}
          onShowFrame={vi.fn()}
        />,
      ),
    );
    expect(find("region-needs-simulation")).toBeNull();
    expect(find("region-simulate")).toBeNull();
    expect((find("region-create") as HTMLButtonElement).disabled).toBe(false);
  });

  it("disables creation with a note instead of a second simulate button when stale", async () => {
    await act(async () =>
      root.render(
        <RegionSetupPanel
          mode={makeMode()}
          simulation={{ has: true, stale: true, running: false, blocked: false }}
          onShowFrame={vi.fn()}
        />,
      ),
    );
    expect(find("region-simulate")).toBeNull();
    expect(find("region-needs-simulation")?.textContent).toContain("changed since its last simulation");
    expect((find("region-create") as HTMLButtonElement).disabled).toBe(true);
  });

  it("tells the user to wait while a simulation is running", async () => {
    await act(async () =>
      root.render(
        <RegionSetupPanel
          mode={makeMode()}
          simulation={{ has: true, stale: true, running: true, blocked: false }}
          onShowFrame={vi.fn()}
        />,
      ),
    );
    expect(find("region-simulate")).toBeNull();
    expect(find("region-needs-simulation")?.textContent).toContain("Wait for the simulation");
    expect((find("region-create") as HTMLButtonElement).disabled).toBe(true);
  });

  it("lets the user pick a detail tier and shows grid dimensions", async () => {
    const changeDraft = vi.fn();
    await act(async () =>
      root.render(
        <RegionSetupPanel
          mode={makeMode({ changeDraft })}
          simulation={{ has: true, stale: false, running: false, blocked: false }}
          onShowFrame={vi.fn()}
        />,
      ),
    );
    expect(find("region-grid-summary")?.textContent).toContain("1600 × 1200");
    expect(find("region-grid-summary")?.textContent).toContain("250 m cells");
    await act(async () => find("region-detail-draft")?.click());
    expect(changeDraft).toHaveBeenCalledWith({ detail: "draft" });
  });
});
