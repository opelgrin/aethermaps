export function labelRuggedness(v: number): string {
  if (v < 0.2) return "Smooth";
  if (v < 0.4) return "Gentle";
  if (v < 0.6) return "Organic";
  if (v < 0.8) return "Rugged";
  return "Jagged";
}

export function labelShelfWidth(v: number): string {
  if (v < 0.2) return "Drop-off";
  if (v < 0.4) return "Narrow";
  if (v < 0.6) return "Earth-like";
  if (v < 0.8) return "Broad";
  return "Shallow seas";
}
