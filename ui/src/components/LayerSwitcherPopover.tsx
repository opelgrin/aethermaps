import { memo } from "react";
import { Eye, Layers, X } from "lucide-react";

import { LAYER_GROUPS, REGION_LAYER_GROUPS } from "../bridge";
import type { LayerId } from "../bridge";
import { shortcutLabel } from "../lib/shortcuts";
import type { OverlayOptions } from "../webgl/types";

const NEEDS_SIMULATION_HINT = `Run simulation first (${shortcutLabel("world.simulate")})`;
const NEEDS_PLATES_HINT = "Only worlds built from plates have them";

const OVERLAY_TOGGLES: readonly {
  key: keyof OverlayOptions;
  label: string;
  requiresSimulation: boolean;
  worldOnly?: boolean;
  requiresPlates?: boolean;
}[] = [
  { key: "hillshade", label: "Hillshade", requiresSimulation: false },
  { key: "coastlines", label: "Coastlines", requiresSimulation: false },
  { key: "isolines", label: "Isolines", requiresSimulation: false },
  { key: "graticule", label: "Graticule", requiresSimulation: false },
  {
    key: "plateBoundaries",
    label: "Plate Lines",
    requiresSimulation: false,
    worldOnly: true,
    requiresPlates: true,
  },
  { key: "lakes", label: "Lakes", requiresSimulation: true },
  { key: "rivers", label: "Rivers", requiresSimulation: true },
  { key: "winds", label: "Wind Flow", requiresSimulation: true, worldOnly: true },
  { key: "oceanCurrents", label: "Ocean Gyres", requiresSimulation: true, worldOnly: true },
];

interface LayerSwitcherPopoverProps {
  /** Offers only what regional maps show. */
  regional?: boolean;
  hasSimulation: boolean;
  /** Whether the world has tectonic plates to view. */
  hasPlates?: boolean;
  /** Whether the read-only Plates base layer is active. */
  platesLayerActive?: boolean;
  onSelectPlatesLayer?: () => void;
  activeLayer: LayerId;
  overlays: OverlayOptions;
  onSelectLayer: (layer: LayerId) => void;
  onToggleOverlay: (key: keyof OverlayOptions) => void;
  onClose: () => void;
}

export const LayerSwitcherPopover = memo(function LayerSwitcherPopover({
  regional = false,
  hasSimulation,
  hasPlates = false,
  platesLayerActive = false,
  onSelectPlatesLayer,
  activeLayer,
  overlays,
  onSelectLayer,
  onToggleOverlay,
  onClose,
}: LayerSwitcherPopoverProps) {
  const groups = regional ? REGION_LAYER_GROUPS : LAYER_GROUPS;
  const toggles = OVERLAY_TOGGLES.filter((item) => !(regional && item.worldOnly));
  return (
    <div
      role="dialog"
      aria-label="Layers and Overlays"
      data-testid="layers-popover"
      className="pointer-events-auto flex max-h-[calc(100vh-120px)] w-64 flex-col overflow-hidden rounded-md border border-line-strong bg-panel-raised/96 shadow-atlas backdrop-blur-md"
    >
      <div className="flex items-center justify-between border-b border-line px-3 py-1.5">
        <div className="flex items-center gap-1.5 text-[10px] font-semibold tracking-[0.14em] text-ink-muted uppercase">
          <Layers className="h-3.5 w-3.5 text-verdigris" />
          <span>Layers &amp; Overlays</span>
        </div>
        <div className="flex items-center gap-1.5">
          <kbd className="rounded-xs border border-line bg-sunken px-1 py-0.5 font-mono text-[9px] text-ink-subtle">
            L
          </kbd>
          <button
            type="button"
            title="Close (Esc / L)"
            onClick={onClose}
            className="rounded-xs p-0.5 text-ink-muted transition hover:bg-hover hover:text-ink"
          >
            <X className="h-3.5 w-3.5" />
          </button>
        </div>
      </div>

      <div className="flex min-h-0 flex-1 flex-col gap-2 overflow-y-auto p-2">
        <section aria-label="Data Layer" className="flex flex-col gap-1.5">
          {groups.map((group) => (
            <div key={group.label} className="flex flex-col gap-0.5">
              <div className="px-1.5 pb-0.5 text-[9px] font-semibold tracking-[0.14em] text-ink-subtle uppercase">
                {group.label}
              </div>
              {group.layers.map((layer) => {
                const disabled = layer.requiresSimulation && !hasSimulation;
                const active = !platesLayerActive && activeLayer === layer.id;
                return (
                  <button
                    key={layer.id}
                    type="button"
                    data-testid={`layer-btn-${layer.id}`}
                    disabled={disabled}
                    title={disabled ? NEEDS_SIMULATION_HINT : undefined}
                    onClick={() => onSelectLayer(layer.id)}
                    className={`flex items-center gap-2 rounded-sm border px-2 py-1 text-left text-xs font-medium transition ${
                      active
                        ? "border-verdigris-line bg-verdigris-soft text-ink"
                        : "border-transparent text-ink-muted hover:bg-hover hover:text-ink"
                    } disabled:cursor-not-allowed disabled:opacity-40`}
                  >
                    <span
                      aria-hidden="true"
                      className={`h-1.5 w-1.5 shrink-0 rounded-full transition ${
                        active ? "bg-verdigris" : "bg-line-strong"
                      }`}
                    />
                    <span className="truncate">{layer.label}</span>
                  </button>
                );
              })}
              {!regional && group.label === "Terrain" && onSelectPlatesLayer && (
                <button
                  type="button"
                  data-testid="layer-btn-plates"
                  disabled={!hasPlates}
                  title={hasPlates ? undefined : NEEDS_PLATES_HINT}
                  onClick={onSelectPlatesLayer}
                  className={`flex items-center gap-2 rounded-sm border px-2 py-1 text-left text-xs font-medium transition ${
                    platesLayerActive && hasPlates
                      ? "border-verdigris-line bg-verdigris-soft text-ink"
                      : "border-transparent text-ink-muted hover:bg-hover hover:text-ink"
                  } disabled:cursor-not-allowed disabled:opacity-40`}
                >
                  <span
                    aria-hidden="true"
                    className={`h-1.5 w-1.5 shrink-0 rounded-full transition ${
                      platesLayerActive && hasPlates ? "bg-verdigris" : "bg-line-strong"
                    }`}
                  />
                  <span className="truncate">Plates</span>
                </button>
              )}
            </div>
          ))}
        </section>

        <section aria-label="Overlays" className="border-t border-line pt-2">
          <div className="mb-1.5 flex items-center gap-1.5 px-1 text-[9px] font-semibold tracking-[0.14em] text-ink-subtle uppercase">
            <Eye className="h-3 w-3" />
            <span>Overlays</span>
          </div>
          <div className="grid grid-cols-2 gap-1">
            {toggles.map((item) => {
              const disabled =
                (item.requiresSimulation && !hasSimulation) || (item.requiresPlates && !hasPlates);
              const hint =
                item.requiresSimulation && !hasSimulation
                  ? NEEDS_SIMULATION_HINT
                  : item.requiresPlates && !hasPlates
                    ? NEEDS_PLATES_HINT
                    : undefined;
              const enabled = overlays[item.key] && !disabled;
              return (
                <button
                  key={item.key}
                  type="button"
                  data-testid={`overlay-btn-${item.key}`}
                  disabled={disabled}
                  title={hint}
                  onClick={() => onToggleOverlay(item.key)}
                  className={`flex items-center gap-1.5 rounded-sm border px-2 py-1 text-left text-[11px] font-medium transition ${
                    enabled
                      ? "border-verdigris-line bg-verdigris-soft text-ink"
                      : "border-line bg-sunken/60 text-ink-muted hover:border-line-strong hover:text-ink"
                  } disabled:cursor-not-allowed disabled:opacity-40`}
                >
                  <span
                    aria-hidden="true"
                    className={`h-1.5 w-1.5 shrink-0 rounded-full ${
                      enabled ? "bg-verdigris" : "bg-line-strong/80"
                    }`}
                  />
                  <span className="truncate">{item.label}</span>
                </button>
              );
            })}
          </div>
        </section>
      </div>
    </div>
  );
});
