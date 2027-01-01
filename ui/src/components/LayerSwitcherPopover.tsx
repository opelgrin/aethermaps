import { memo } from "react";
import { Eye, Layers, X } from "lucide-react";

import { LAYER_GROUPS, POLITICAL_LAYERS, REGION_LAYER_GROUPS } from "../bridge";
import type { LayerId, LayerSpec } from "../bridge";
import { shortcutLabel } from "../lib/shortcuts";
import type { OverlayOptions } from "../webgl/types";

const NEEDS_SIMULATION_HINT = `Run simulation first (${shortcutLabel("world.simulate")})`;
const NEEDS_REALMS_HINT = "Make realms first (K)";
const NEEDS_PLATES_HINT = "Only worlds built from plates have them";

interface OverlayItem {
  key: keyof OverlayOptions;
  label: string;
  requiresSimulation: boolean;
  worldOnly?: boolean;
  requiresRealms?: boolean;
  requiresPlates?: boolean;
}

const OVERLAY_GROUPS: readonly { label: string; items: readonly OverlayItem[] }[] = [
  {
    label: "Surface",
    items: [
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
    ],
  },
  {
    label: "Water & Air",
    items: [
      { key: "lakes", label: "Lakes", requiresSimulation: true },
      { key: "rivers", label: "Rivers", requiresSimulation: true },
      { key: "winds", label: "Wind Flow", requiresSimulation: true, worldOnly: true },
      { key: "oceanCurrents", label: "Ocean Gyres", requiresSimulation: true, worldOnly: true },
    ],
  },
  {
    label: "Political",
    items: [
      { key: "borders", label: "Borders", requiresSimulation: false, requiresRealms: true },
      { key: "routes", label: "Routes", requiresSimulation: false, requiresRealms: true },
      { key: "cities", label: "Cities", requiresSimulation: false, requiresRealms: true },
      { key: "labels", label: "Names", requiresSimulation: false, requiresRealms: true },
    ],
  },
];

interface LayerSwitcherPopoverProps {
  /** Offers only what regional maps show. */
  regional?: boolean;
  hasSimulation: boolean;
  activeLayer: LayerId;
  overlays: OverlayOptions;
  /** Whether the world has cities, provinces, and realms. */
  hasRealms?: boolean;
  /** Whether the world has tectonic plates to view. */
  hasPlates?: boolean;
  /** Whether the read-only Plates base layer is active. */
  platesLayerActive?: boolean;
  onSelectPlatesLayer?: () => void;
  onSelectLayer: (layer: LayerId) => void;
  onToggleOverlay: (key: keyof OverlayOptions) => void;
  onClose: () => void;
}

interface LayerButtonProps {
  layer: LayerSpec;
  /** What the layer still needs before it can be shown. */
  missingHint: string | null;
  isActive: boolean;
  onSelect: (layer: LayerId) => void;
}

function LayerButton({ layer, missingHint, isActive, onSelect }: LayerButtonProps) {
  return (
    <button
      type="button"
      data-testid={`layer-btn-${layer.id}`}
      disabled={missingHint !== null}
      title={missingHint ?? undefined}
      onClick={() => onSelect(layer.id)}
      className={`flex min-w-0 items-center gap-1.5 rounded-sm border px-2 py-0.5 text-left text-[11px] font-medium transition ${
        isActive
          ? "border-verdigris-line bg-verdigris-soft text-ink"
          : "border-transparent text-ink-muted hover:bg-hover hover:text-ink"
      } disabled:cursor-not-allowed disabled:opacity-40`}
    >
      <span
        aria-hidden="true"
        className={`h-1.5 w-1.5 shrink-0 rounded-full transition ${
          isActive ? "bg-verdigris" : "bg-line-strong"
        }`}
      />
      <span className="truncate">{layer.label}</span>
    </button>
  );
}

export const LayerSwitcherPopover = memo(function LayerSwitcherPopover({
  regional = false,
  hasSimulation,
  activeLayer,
  overlays,
  hasRealms = false,
  hasPlates = false,
  platesLayerActive = false,
  onSelectPlatesLayer,
  onSelectLayer,
  onToggleOverlay,
  onClose,
}: LayerSwitcherPopoverProps) {
  const groups = regional ? REGION_LAYER_GROUPS : LAYER_GROUPS;
  const layerGroups = [...groups, { label: "Political", layers: POLITICAL_LAYERS }];
  const overlayGroups = OVERLAY_GROUPS.map((group) => ({
    label: group.label,
    items: group.items.filter((item) => !(regional && item.worldOnly)),
  })).filter((group) => group.items.length > 0);
  const missing = (needs: {
    id?: LayerId;
    requiresSimulation: boolean;
    requiresRealms?: boolean;
    requiresPlates?: boolean;
  }) =>
    needs.requiresSimulation && !hasSimulation
      ? NEEDS_SIMULATION_HINT
      : (needs.requiresRealms || (regional && needs.id === "population")) && !hasRealms
        ? NEEDS_REALMS_HINT
        : needs.requiresPlates && !hasPlates
          ? NEEDS_PLATES_HINT
          : null;
  const layerButton = (layer: LayerSpec) => ({
    missingHint: missing(layer),
    isActive: !platesLayerActive && activeLayer === layer.id,
    onSelect: onSelectLayer,
  });
  return (
    <div
      role="dialog"
      aria-label="Layers and Overlays"
      data-testid="layers-popover"
      className="pointer-events-auto flex max-h-[calc(100vh-104px)] w-72 flex-col overflow-hidden rounded-md border border-line-strong bg-panel-raised/96 shadow-atlas backdrop-blur-md"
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

      <div className="flex min-h-0 flex-1 flex-col gap-1.5 overflow-y-auto p-1.5">
        <section aria-label="Data Layer" className="flex flex-col gap-1">
          {layerGroups.map((group) => (
            <div key={group.label} className="flex flex-col gap-0.5">
              <div className="px-1.5 text-[9px] font-semibold tracking-[0.14em] text-ink-subtle uppercase">
                {group.label}
              </div>
              <div className="grid grid-cols-2 gap-0.5">
                {group.layers.map((layer) => (
                  <LayerButton key={layer.id} layer={layer} {...layerButton(layer)} />
                ))}
                {!regional && group.label === "Terrain" && onSelectPlatesLayer && (
                  <button
                    type="button"
                    data-testid="layer-btn-plates"
                    disabled={!hasPlates}
                    title={hasPlates ? undefined : NEEDS_PLATES_HINT}
                    onClick={onSelectPlatesLayer}
                    className={`flex min-w-0 items-center gap-1.5 rounded-sm border px-2 py-0.5 text-left text-[11px] font-medium transition ${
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
            </div>
          ))}
        </section>

        <section aria-label="Overlays" className="flex flex-col gap-1 border-t border-line pt-1.5">
          <div className="flex items-center gap-1.5 px-1 text-[9px] font-semibold tracking-[0.14em] text-ink-subtle uppercase">
            <Eye className="h-3 w-3" />
            <span>Overlays</span>
          </div>
          {overlayGroups.map((group) => (
            <div key={group.label} className="flex flex-col gap-0.5">
              <div className="px-1.5 text-[9px] font-medium text-ink-subtle/90">{group.label}</div>
              <div className="grid grid-cols-2 gap-1">
                {group.items.map((item) => {
                  const missingHint = missing(item);
                  const disabled = missingHint !== null;
                  const enabled = overlays[item.key] && !disabled;
                  return (
                    <button
                      key={item.key}
                      type="button"
                      data-testid={`overlay-btn-${item.key}`}
                      disabled={disabled}
                      title={missingHint ?? undefined}
                      onClick={() => onToggleOverlay(item.key)}
                      className={`flex min-w-0 items-center gap-1.5 rounded-sm border px-2 py-0.5 text-left text-[11px] font-medium transition ${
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
            </div>
          ))}
        </section>
      </div>
    </div>
  );
});
