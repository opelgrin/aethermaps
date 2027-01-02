//! Partition of planar, spherical, and polar-merged grids into rectangular tiles, shared by the
//! parallel solvers that work tile by tile and then relax across the seams.

/// One latitude band of consecutive rows sharing the same cell count `row_w`.
#[derive(Debug, Clone, Copy)]
pub(crate) struct BandSpec {
    pub(crate) y_start: usize,
    pub(crate) row_count: usize,
    pub(crate) row_w: usize,
    pub(crate) cell_offset: usize,
}

/// Topology of a planar, unmerged spherical, or polar-merged spherical grid.
#[derive(Debug, Clone)]
pub(crate) struct TiledTopology {
    pub(crate) bands: Vec<BandSpec>,
    pub(crate) wraps: bool,
    pub(crate) total_cells: usize,
    pub(crate) total_rows: usize,
}

impl TiledTopology {
    /// Planar `w × h` grid with open outer edges.
    pub(crate) fn planar(w: usize, h: usize) -> Self {
        Self {
            bands: vec![BandSpec {
                y_start: 0,
                row_count: h,
                row_w: w,
                cell_offset: 0,
            }],
            wraps: false,
            total_cells: w * h,
            total_rows: h,
        }
    }

    /// Unmerged spherical `w × h` grid wrapping east–west across the antimeridian.
    pub(crate) fn spherical_uniform(w: usize, h: usize) -> Self {
        Self {
            bands: vec![BandSpec {
                y_start: 0,
                row_count: h,
                row_w: w,
                cell_offset: 0,
            }],
            wraps: true,
            total_cells: w * h,
            total_rows: h,
        }
    }

    /// Spherical grid with polar row-merging described by `(row_start, row_count)` per raster row.
    pub(crate) fn spherical_banded(row_spans: impl IntoIterator<Item = (usize, usize)>) -> Self {
        let mut bands: Vec<BandSpec> = Vec::new();
        let mut total_rows = 0_usize;
        let mut total_cells = 0_usize;

        for (y, (start, count)) in row_spans.into_iter().enumerate() {
            debug_assert_eq!(start, total_cells);
            total_rows = y + 1;
            total_cells += count;
            if let Some(last) = bands.last_mut()
                && last.row_w == count
            {
                last.row_count += 1;
                continue;
            }
            bands.push(BandSpec {
                y_start: y,
                row_count: 1,
                row_w: count,
                cell_offset: start,
            });
        }

        Self {
            bands,
            wraps: true,
            total_cells,
            total_rows,
        }
    }
}

/// One non-overlapping rectangular tile `[x0..x0+tw) × [y0_in_band..y0_in_band+th)` inside a band.
#[derive(Debug, Clone, Copy)]
pub(crate) struct TileRect {
    pub(crate) band: usize,
    pub(crate) band_w: usize,
    pub(crate) band_offset: usize,
    pub(crate) band_y_start: usize,
    pub(crate) x0: usize,
    pub(crate) y0_in_band: usize,
    pub(crate) tw: usize,
    pub(crate) th: usize,
    pub(crate) tx: usize,
    pub(crate) ty: usize,
}

impl TileRect {
    #[inline]
    pub(crate) const fn cell_count(&self) -> usize {
        self.tw * self.th
    }

    /// Number of cells along the tile's 1-cell-thick perimeter (`tw >= 1, th >= 1`).
    #[inline]
    pub(crate) const fn perim_count(&self) -> usize {
        if self.th == 1 {
            self.tw
        } else if self.tw == 1 {
            self.th
        } else {
            2 * self.tw + 2 * (self.th - 2)
        }
    }

    #[inline]
    pub(crate) const fn top_perim(&self, lx: usize) -> usize {
        if self.tw == 1 { 0 } else { lx }
    }

    #[inline]
    pub(crate) const fn bottom_perim(&self, lx: usize) -> usize {
        if self.th == 1 {
            lx
        } else if self.tw == 1 {
            self.th - 1
        } else {
            self.tw + lx
        }
    }

    #[inline]
    pub(crate) const fn left_perim(&self, ly: usize) -> usize {
        if self.th == 1 {
            0
        } else if self.tw == 1 {
            ly
        } else if ly == 0 {
            0
        } else if ly + 1 == self.th {
            self.tw
        } else {
            2 * self.tw + (ly - 1)
        }
    }

    #[inline]
    pub(crate) const fn right_perim(&self, ly: usize) -> usize {
        if self.th == 1 {
            self.tw - 1
        } else if self.tw == 1 {
            ly
        } else if ly == 0 {
            self.tw - 1
        } else if ly + 1 == self.th {
            2 * self.tw - 1
        } else {
            2 * self.tw + (self.th - 2) + (ly - 1)
        }
    }

    #[inline]
    pub(crate) const fn perim_to_local(&self, k: usize) -> (usize, usize) {
        if self.th == 1 {
            (k, 0)
        } else if self.tw == 1 {
            (0, k)
        } else if k < self.tw {
            (k, 0)
        } else if k < 2 * self.tw {
            (k - self.tw, self.th - 1)
        } else if k < 2 * self.tw + (self.th - 2) {
            (0, 1 + (k - 2 * self.tw))
        } else {
            (self.tw - 1, 1 + (k - 2 * self.tw - (self.th - 2)))
        }
    }

    #[inline]
    pub(crate) const fn global_idx(&self, lx: usize, ly: usize) -> usize {
        self.band_offset + (self.y0_in_band + ly) * self.band_w + (self.x0 + lx)
    }
}

/// Tile partition metadata for one latitude band.
pub(crate) struct BandTiles {
    pub(crate) spec: BandSpec,
    pub(crate) tx_count: usize,
    pub(crate) ty_count: usize,
    pub(crate) tile_start: usize,
    /// Local tile row (`ty`) for each row offset `0..spec.row_count` in this band.
    pub(crate) row_to_ty: Vec<usize>,
}

impl BandTiles {
    #[inline]
    pub(crate) const fn tile_idx(&self, tx: usize, ty: usize) -> usize {
        self.tile_start + ty * self.tx_count + tx
    }

    /// Tile column `tx` owning column `x` in `0..self.spec.row_w`.
    #[inline]
    pub(crate) fn tx_for_col(&self, x: usize) -> usize {
        let w = self.spec.row_w;
        let tc = self.tx_count;
        let mut tx = ((x * tc) / w).min(tc - 1);
        while tx + 1 < tc && x >= ((tx + 1) * w) / tc {
            tx += 1;
        }
        while tx > 0 && x < (tx * w) / tc {
            tx -= 1;
        }
        tx
    }
}

/// Full tiled partition across all bands of a [`TiledTopology`].
pub(crate) struct TileGrid {
    pub(crate) wraps: bool,
    pub(crate) total_rows: usize,
    pub(crate) bands: Vec<BandTiles>,
    pub(crate) row_to_band: Vec<usize>,
    pub(crate) tiles: Vec<TileRect>,
    /// Global vertex offset in the boundary graph for each tile (`base + 0` is `GLOBAL_OUTLET`,
    /// `base + 1 + k` is perimeter cell `k`).
    pub(crate) vertex_base: Vec<usize>,
    pub(crate) total_vertices: usize,
}

impl TileGrid {
    pub(crate) fn new(topo: &TiledTopology, target_side: usize) -> Self {
        let target = target_side.max(2);
        let mut bands = Vec::with_capacity(topo.bands.len());
        let mut row_to_band = vec![0_usize; topo.total_rows];
        let mut tiles = Vec::new();
        let mut vertex_base = Vec::new();
        let mut total_vertices = 0_usize;

        for (b_idx, &spec) in topo.bands.iter().enumerate() {
            row_to_band[spec.y_start..spec.y_start + spec.row_count].fill(b_idx);
            let tx_count = spec
                .row_w
                .div_ceil(target)
                .clamp(1, (spec.row_w / 2).max(1));
            let ty_count = if spec.row_count == 1 {
                1
            } else {
                spec.row_count
                    .div_ceil(target)
                    .clamp(1, (spec.row_count / 2).max(1))
            };
            let tile_start = tiles.len();
            let mut row_to_ty = vec![0_usize; spec.row_count];

            for ty in 0..ty_count {
                let y0 = ty * spec.row_count / ty_count;
                let y1 = (ty + 1) * spec.row_count / ty_count;
                row_to_ty[y0..y1].fill(ty);
                for tx in 0..tx_count {
                    let x0 = tx * spec.row_w / tx_count;
                    let x1 = (tx + 1) * spec.row_w / tx_count;
                    let rect = TileRect {
                        band: b_idx,
                        band_w: spec.row_w,
                        band_offset: spec.cell_offset,
                        band_y_start: spec.y_start,
                        x0,
                        y0_in_band: y0,
                        tw: x1 - x0,
                        th: y1 - y0,
                        tx,
                        ty,
                    };
                    vertex_base.push(total_vertices);
                    total_vertices += 1 + rect.perim_count();
                    tiles.push(rect);
                }
            }

            bands.push(BandTiles {
                spec,
                tx_count,
                ty_count,
                tile_start,
                row_to_ty,
            });
        }

        Self {
            wraps: topo.wraps,
            total_rows: topo.total_rows,
            bands,
            row_to_band,
            tiles,
            vertex_base,
            total_vertices,
        }
    }

    /// Visits every D8 neighbor cell index of `(gx, gy)` in band `b_idx`, matching both
    /// `D8Geometry::for_each_neighbor` and `RoutingGrid::neighbors`.
    #[inline]
    pub(crate) fn for_each_cell_neighbor(
        &self,
        b_idx: usize,
        gy: usize,
        gx: usize,
        mut visit: impl FnMut(usize),
    ) {
        let spec = self.bands[b_idx].spec;
        let w = spec.row_w;
        let row_start = spec.cell_offset + (gy - spec.y_start) * w;

        // West and East in the same row.
        if gx > 0 {
            visit(row_start + gx - 1);
        } else if self.wraps {
            visit(row_start + w - 1);
        }
        if gx + 1 < w {
            visit(row_start + gx + 1);
        } else if self.wraps {
            visit(row_start);
        }

        // North (`gy - 1`) and South (`gy + 1`) rows, including polar band transitions.
        for ny in [
            gy.checked_sub(1),
            (gy + 1 < self.total_rows).then_some(gy + 1),
        ]
        .into_iter()
        .flatten()
        {
            let nb_spec = self.bands[self.row_to_band[ny]].spec;
            let other_w = nb_spec.row_w;
            let other_start = nb_spec.cell_offset + (ny - nb_spec.y_start) * other_w;
            if other_w == w {
                if gx > 0 {
                    visit(other_start + gx - 1);
                } else if self.wraps {
                    visit(other_start + w - 1);
                }
                visit(other_start + gx);
                if gx + 1 < w {
                    visit(other_start + gx + 1);
                } else if self.wraps {
                    visit(other_start);
                }
            } else {
                let west = gx * other_w;
                let first = (west / w).cast_signed() - isize::from(west.is_multiple_of(w));
                let last = ((gx + 1) * other_w / w).cast_signed();
                for j in first..=last {
                    let n = j.rem_euclid(other_w.cast_signed()).cast_unsigned();
                    visit(other_start + n);
                }
            }
        }
    }
}

#[inline]
pub(crate) const fn is_bit_set(bits: &[u64], idx: usize) -> bool {
    (bits[idx >> 6] & (1_u64 << (idx & 63))) != 0
}

#[inline]
pub(crate) const fn set_bit(bits: &mut [u64], idx: usize) {
    bits[idx >> 6] |= 1_u64 << (idx & 63);
}

/// Whether any tile touching `tile` changed its perimeter in the previous round.
pub(crate) fn neighbor_tile_changed(
    grid: &TileGrid,
    tile: TileRect,
    prev_changed: &[bool],
) -> bool {
    let band = &grid.bands[tile.band];
    let (tx, ty) = (tile.tx, tile.ty);
    let y0 = ty.saturating_sub(1);
    let y1 = (ty + 1).min(band.ty_count - 1);

    // Same-band neighboring tiles (including east–west wrap, and self-wrap when `tx_count == 1`).
    for ny in y0..=y1 {
        if grid.wraps && band.tx_count == 1 {
            if prev_changed[band.tile_idx(0, ny)] {
                return true;
            }
            continue;
        }
        let x_offsets: [isize; 3] = [-1, 0, 1];
        for dx in x_offsets {
            let nx = if grid.wraps {
                (tx.cast_signed() + dx)
                    .rem_euclid(band.tx_count.cast_signed())
                    .cast_unsigned()
            } else {
                let cand = tx.cast_signed() + dx;
                if cand < 0 || cand >= band.tx_count.cast_signed() {
                    continue;
                }
                cand.cast_unsigned()
            };
            if (nx != tx || ny != ty) && prev_changed[band.tile_idx(nx, ny)] {
                return true;
            }
        }
    }

    // Touching row of the band above or below.
    if ty == 0 && tile.band > 0 {
        let above = &grid.bands[tile.band - 1];
        let bottom_ty = above.ty_count - 1;
        for nx in 0..above.tx_count {
            if prev_changed[above.tile_idx(nx, bottom_ty)] {
                return true;
            }
        }
    }
    if ty + 1 == band.ty_count && tile.band + 1 < grid.bands.len() {
        let below = &grid.bands[tile.band + 1];
        for nx in 0..below.tx_count {
            if prev_changed[below.tile_idx(nx, 0)] {
                return true;
            }
        }
    }

    false
}
