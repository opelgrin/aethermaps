/** How far a scale is on the way between two scales: `0` at `far` and beyond, `1` at `near`. */
export function share(kmPerPx: number, far: number, near: number): number {
  return Math.max(0, Math.min(1, Math.log(far / kmPerPx) / Math.log(far / near)));
}

/** How far a view is zoomed in: `0` when it shows the whole world, `1` when it shows a country. */
export function closeness(kmPerPx: number): number {
  return share(kmPerPx, 26, 5);
}

/** How far a view is zoomed in beyond that: `1` when it shows a town and the villages around it. */
export function detail(kmPerPx: number): number {
  return share(kmPerPx, 1.5, 0.15);
}
