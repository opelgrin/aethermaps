import { cssRgb } from "../../lib/colorscales";
import { plateColor, plateName } from "../../lib/plates";

/** Name of a plate beside its colour on the map. */
export function PlateSwatch({ id }: { id: number }) {
  return (
    <span className="inline-flex items-center gap-1.5 whitespace-nowrap">
      <span
        aria-hidden="true"
        className="h-2.5 w-2.5 rounded-full ring-1 ring-line-strong"
        style={{ background: cssRgb(plateColor(id)) }}
      />
      {plateName(id)}
    </span>
  );
}
