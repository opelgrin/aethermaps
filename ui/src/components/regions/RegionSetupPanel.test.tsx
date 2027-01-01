import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import type { RegionMeta } from "../../bridge";
import type { RegionMode } from "../../hooks/useRegionMode";
import { RegionSetupPanel } from "./RegionSetupPanel";

const SAVED_REGION: RegionMeta = {
  id: "region-1",
  name: "Westmark",
  center_lat_deg: 10,
  center_lon_deg: 20,
  width_km: 400,
  height_km: 300,
  variation: 7,
  ruggedness: 1,
  detail: "standard",
  revision: 1,
  cell_m: 250,
  width: 1600,
  height: 1200,
  outdated: true,
};

function makeMode(overrides: Partial<RegionMode> = {}): RegionMode {
  return {
    available: true,
    picking: true,
    viewed: null,
    savedRegions: [],
    frame: { center_lat_deg: 0, center_lon_deg: 0, width_km: 400, height_km: 300 },
    setFrame: vi.fn(),
    cellM: 250,
    draft: { name: "", ruggedness: 1, variation: "1", detail: "standard" },
    changeDraft: vi.fn(),
    defaultName: "Region 1",
    simulationIssue: null,
    canCreate: true,
    canUpdate: true,
    create: vi.fn(async () => {}),
    update: vi.fn(async () => {}),
    rename: vi.fn(async () => true),
    remove: vi.fn(async () => true),
    busy: false,
    build: null,
    updating: null,
    opening: null,
    cancelBuild: vi.fn(),
    toggle: vi.fn(),
    startFromFocus: vi.fn(async () => {}),
    open: vi.fn(async () => {}),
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
          mode={makeMode({ simulationIssue: "outdated", canCreate: false })}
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
          mode={makeMode({ simulationIssue: "running", canCreate: false })}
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
          onShowFrame={vi.fn()}
        />,
      ),
    );
    expect(find("region-grid-summary")?.textContent).toContain("1600 × 1200");
    expect(find("region-grid-summary")?.textContent).toContain("250 m cells");
    await act(async () => find("region-detail-draft")?.click());
    expect(changeDraft).toHaveBeenCalledWith({ detail: "draft" });
  });

  it("lists saved regions with open, outdated badge, update, rename, and delete actions", async () => {
    const open = vi.fn(async () => {});
    const update = vi.fn(async () => {});
    const rename = vi.fn(async () => true);
    const remove = vi.fn(async () => true);
    await act(async () =>
      root.render(
        <RegionSetupPanel
          mode={makeMode({ savedRegions: [SAVED_REGION], frame: null, open, update, rename, remove })}
          onShowFrame={vi.fn()}
        />,
      ),
    );
    expect(find("region-not-saved")).toBeNull();
    expect(find("region-list")).not.toBeNull();
    expect(find("region-row-outdated")?.textContent).toBe("Outdated");

    await act(async () => find("region-open")?.click());
    expect(open).toHaveBeenCalledWith("region-1");

    await act(async () => find("region-update")?.click());
    expect(update).toHaveBeenCalledWith("region-1");

    await act(async () => find("region-delete")?.click());
    await act(async () => find("region-delete-confirm")?.click());
    expect(remove).toHaveBeenCalledWith("region-1");
  });

  it("disables update when the simulation is outdated and shows progress while updating", async () => {
    await act(async () =>
      root.render(
        <RegionSetupPanel
          mode={makeMode({ savedRegions: [SAVED_REGION], frame: null, canUpdate: false })}
          onShowFrame={vi.fn()}
        />,
      ),
    );
    expect((find("region-update") as HTMLButtonElement).disabled).toBe(true);

    await act(async () =>
      root.render(
        <RegionSetupPanel
          mode={makeMode({
            savedRegions: [SAVED_REGION],
            frame: null,
            busy: true,
            updating: { id: "region-1", fraction: 0.42 },
          })}
          onShowFrame={vi.fn()}
        />,
      ),
    );
    expect(find("region-progress")?.textContent).toContain("Updating Westmark");
    expect(find("region-progress")?.textContent).toContain("42%");
  });
});
