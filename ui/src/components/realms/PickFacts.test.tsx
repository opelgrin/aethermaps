import { act, type ReactElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { formatPeople } from "../../lib/units";
import { PlaceReason } from "./PickFacts";

describe("PlaceReason", () => {
  let container: HTMLDivElement;
  let root: Root;

  beforeEach(() => {
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
  });

  afterEach(() => {
    act(() => root.unmount());
    container.remove();
  });

  const renderText = (element: ReactElement) => {
    act(() => root.render(element));
    return container.querySelector('[data-testid="realms-city-reason"]')?.textContent ?? "";
  };

  it("shows farmland and trade split even when trade is under 25%", () => {
    expect(
      renderText(
        <PlaceReason
          site="Meeting of two rivers"
          people={1970}
          tradePopulation={370}
          peopleNearby={24_600}
          partnerName="Cegdell"
        />,
      ),
    ).toContain(
      `Meeting of two rivers · farmland (~${formatPeople(1600)}) & trade (~${formatPeople(370)} via Cegdell).`,
    );
  });

  it("shows mostly trade for trade-dominated settlements", () => {
    expect(
      renderText(
        <PlaceReason
          site="Sheltered coast"
          people={20_000}
          tradePopulation={18_400}
          peopleNearby={1_600}
          partnerName="Benor"
        />,
      ),
    ).toContain(
      `Sheltered coast · mostly trade (~${formatPeople(18_400)} via Benor).`,
    );
  });

  it("shows local food carrying capacity when there is no trade population", () => {
    expect(
      renderText(
        <PlaceReason
          site="River mouth"
          people={50_000}
          tradePopulation={0}
          peopleNearby={1_200_000}
        />,
      ),
    ).toContain(`River mouth · food from about ${formatPeople(1_200_000)} people nearby.`);
  });
});
