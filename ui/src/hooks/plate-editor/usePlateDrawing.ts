import { useCallback, useMemo, useRef, useState } from "react";

import type { ContinentGeology, PlateEdit } from "../../bridge";
import { CONTINENT_GEOLOGIES, DEFAULT_PLATE_EDIT } from "../../lib/engine.generated";
import type { LatLon } from "../../lib/globe";
import {
  extendStroke,
  strokeWidthKm,
  type DrawPhase,
  type LandStroke,
  type PlateTool,
} from "../../lib/plates";

function paintEdit({ points, widthKm }: LandStroke, geology: ContinentGeology): PlateEdit {
  return {
    kind: "paint_continent",
    points: points.map(({ lat, lon }) => [lat, lon] as const),
    width_km: widthKm,
    geology,
  };
}

/** The tool in hand with its settings, and what is being drawn with it. */
export function usePlateDrawing() {
  const [tool, setTool] = useState<PlateTool>("select");
  /** Ends of the line being drawn with the split tool. */
  const [drawnLine, setDrawnLine] = useState<readonly [LatLon, LatLon] | null>(null);
  /** The land being painted with the continent tool; the ref holds the latest, also between renders. */
  const [stroke, setStroke] = useState<LandStroke | null>(null);
  const strokeRef = useRef<LandStroke | null>(null);
  const [geology, setGeology] = useState<ContinentGeology>(CONTINENT_GEOLOGIES[0].id);
  const [widthKm, setAnyWidthKm] = useState<number>(DEFAULT_PLATE_EDIT.continent_width_km);
  const setWidthKm = useCallback((next: number) => setAnyWidthKm(strokeWidthKm(next)), []);

  /** The stroke being painted, as the change it would make. */
  const draft = useMemo(() => (stroke ? paintEdit(stroke, geology) : null), [geology, stroke]);

  /** Takes the stroke on to a point; returns the change it makes once it is "done". */
  const extendLand = useCallback(
    (from: LatLon, to: LatLon, phase: DrawPhase): PlateEdit | null => {
      const begun = strokeRef.current ?? {
        points: [{ lat: from.lat, lon: from.lon }],
        widthKm,
      };
      const drawn = extendStroke(begun, to);
      strokeRef.current = phase === "drawing" ? drawn : null;
      setStroke(strokeRef.current);
      return phase === "done" ? paintEdit(drawn, geology) : null;
    },
    [geology, widthKm],
  );

  /** Forgets the stroke or line being drawn: its tool may be gone before the pointer is let go. */
  const dropDrawing = useCallback(() => {
    strokeRef.current = null;
    setStroke(null);
    setDrawnLine(null);
  }, []);

  /** Puts down the tool in hand, along with what was being drawn with it. */
  const putDownTool = useCallback(() => {
    dropDrawing();
    setTool("select");
  }, [dropDrawing]);

  /** Takes up a tool, or puts it down if it is already in use. */
  const toggleTool = useCallback(
    (next: PlateTool) => {
      dropDrawing();
      setTool((current) => (current === next ? "select" : next));
    },
    [dropDrawing],
  );

  return {
    tool,
    setTool,
    toggleTool,
    putDownTool,
    drawnLine,
    setDrawnLine,
    stroke,
    draft,
    extendLand,
    geology,
    setGeology,
    widthKm,
    setWidthKm,
  };
}

export type PlateDrawing = ReturnType<typeof usePlateDrawing>;
