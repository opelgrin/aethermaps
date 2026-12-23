//! Stage 1.5 (Part 1) — Köppen-Geiger (30-class), Simplified Climate Zones (14-class),
//! and Ecological Biomes (14-class) classification.
//!
//! Consumes only the solver-agnostic [`SimClimate`] output contract and an effective elevation
//! grid (`>= 0.0 m` land, `< 0.0 m` ocean). Both simulation-grid and high-resolution edit-grid
//! classification stream monthly temperature and Smith–Barstad downscaled precipitation into
//! compact per-cell seasonal accumulators so even `4096×2048` worlds never allocate all 12
//! full-resolution monthly rasters simultaneously.

use rayon::prelude::*;

use crate::climate::{MONTHS_PER_YEAR, SimClimate};
use crate::error::EngineError;
use crate::grid::Grid;

/// Standard 30-class Köppen-Geiger climate classification (`0 = OCEAN`, `1..=30 = land classes`),
/// matching `fixtures/earth_reference.json` IDs identically.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum KoppenClass {
    /// Ocean (`effective_elevation_m < 0.0`).
    Ocean = 0,
    /// Tropical rainforest.
    Af = 1,
    /// Tropical monsoon.
    Am = 2,
    /// Tropical savanna (dry winter/summer).
    Aw = 3,
    /// Hot desert.
    BWh = 4,
    /// Cold desert.
    BWk = 5,
    /// Hot semi-arid steppe.
    BSh = 6,
    /// Cold semi-arid steppe.
    BSk = 7,
    /// Hot-summer Mediterranean.
    Csa = 8,
    /// Warm-summer Mediterranean.
    Csb = 9,
    /// Cold-summer Mediterranean.
    Csc = 10,
    /// Monsoon-influenced humid subtropical.
    Cwa = 11,
    /// Subtropical highland / monsoon oceanic.
    Cwb = 12,
    /// Cold subtropical highland.
    Cwc = 13,
    /// Humid subtropical.
    Cfa = 14,
    /// Temperate oceanic.
    Cfb = 15,
    /// Subpolar oceanic.
    Cfc = 16,
    /// Mediterranean-influenced hot-summer continental.
    Dsa = 17,
    /// Mediterranean-influenced warm-summer continental.
    Dsb = 18,
    /// Mediterranean-influenced subarctic.
    Dsc = 19,
    /// Mediterranean-influenced extremely cold subarctic.
    Dsd = 20,
    /// Monsoon-influenced hot-summer humid continental.
    Dwa = 21,
    /// Monsoon-influenced warm-summer humid continental.
    Dwb = 22,
    /// Monsoon-influenced subarctic.
    Dwc = 23,
    /// Monsoon-influenced extremely cold subarctic.
    Dwd = 24,
    /// Hot-summer humid continental.
    Dfa = 25,
    /// Warm-summer humid continental.
    Dfb = 26,
    /// Subarctic.
    Dfc = 27,
    /// Extremely cold subarctic.
    Dfd = 28,
    /// Tundra.
    Et = 29,
    /// Ice cap.
    Ef = 30,
}

impl KoppenClass {
    /// Maximum valid Köppen-Geiger class ID (`30 = EF`).
    pub const MAX_ID: u8 = 30;

    /// Converts a raw `u8` class ID (`0..=30`) into a [`KoppenClass`].
    #[must_use]
    pub const fn from_id(id: u8) -> Option<Self> {
        match id {
            0 => Some(Self::Ocean),
            1 => Some(Self::Af),
            2 => Some(Self::Am),
            3 => Some(Self::Aw),
            4 => Some(Self::BWh),
            5 => Some(Self::BWk),
            6 => Some(Self::BSh),
            7 => Some(Self::BSk),
            8 => Some(Self::Csa),
            9 => Some(Self::Csb),
            10 => Some(Self::Csc),
            11 => Some(Self::Cwa),
            12 => Some(Self::Cwb),
            13 => Some(Self::Cwc),
            14 => Some(Self::Cfa),
            15 => Some(Self::Cfb),
            16 => Some(Self::Cfc),
            17 => Some(Self::Dsa),
            18 => Some(Self::Dsb),
            19 => Some(Self::Dsc),
            20 => Some(Self::Dsd),
            21 => Some(Self::Dwa),
            22 => Some(Self::Dwb),
            23 => Some(Self::Dwc),
            24 => Some(Self::Dwd),
            25 => Some(Self::Dfa),
            26 => Some(Self::Dfb),
            27 => Some(Self::Dfc),
            28 => Some(Self::Dfd),
            29 => Some(Self::Et),
            30 => Some(Self::Ef),
            _ => None,
        }
    }

    /// Returns the numeric `u8` class ID (`0..=30`).
    #[must_use]
    pub const fn id(self) -> u8 {
        self as u8
    }

    /// Uppercase canonical Köppen code matching `fixtures/earth_reference.json`.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::Ocean => "OCEAN",
            Self::Af => "AF",
            Self::Am => "AM",
            Self::Aw => "AW",
            Self::BWh => "BWH",
            Self::BWk => "BWK",
            Self::BSh => "BSH",
            Self::BSk => "BSK",
            Self::Csa => "CSA",
            Self::Csb => "CSB",
            Self::Csc => "CSC",
            Self::Cwa => "CWA",
            Self::Cwb => "CWB",
            Self::Cwc => "CWC",
            Self::Cfa => "CFA",
            Self::Cfb => "CFB",
            Self::Cfc => "CFC",
            Self::Dsa => "DSA",
            Self::Dsb => "DSB",
            Self::Dsc => "DSC",
            Self::Dsd => "DSD",
            Self::Dwa => "DWA",
            Self::Dwb => "DWB",
            Self::Dwc => "DWC",
            Self::Dwd => "DWD",
            Self::Dfa => "DFA",
            Self::Dfb => "DFB",
            Self::Dfc => "DFC",
            Self::Dfd => "DFD",
            Self::Et => "ET",
            Self::Ef => "EF",
        }
    }

    /// Conventional mixed-case code (`BWh`) for display; [`Self::code`] is the uppercased form.
    #[must_use]
    pub const fn symbol(self) -> &'static str {
        match self {
            Self::Ocean => "Ocean",
            Self::Af => "Af",
            Self::Am => "Am",
            Self::Aw => "Aw",
            Self::BWh => "BWh",
            Self::BWk => "BWk",
            Self::BSh => "BSh",
            Self::BSk => "BSk",
            Self::Csa => "Csa",
            Self::Csb => "Csb",
            Self::Csc => "Csc",
            Self::Cwa => "Cwa",
            Self::Cwb => "Cwb",
            Self::Cwc => "Cwc",
            Self::Cfa => "Cfa",
            Self::Cfb => "Cfb",
            Self::Cfc => "Cfc",
            Self::Dsa => "Dsa",
            Self::Dsb => "Dsb",
            Self::Dsc => "Dsc",
            Self::Dsd => "Dsd",
            Self::Dwa => "Dwa",
            Self::Dwb => "Dwb",
            Self::Dwc => "Dwc",
            Self::Dwd => "Dwd",
            Self::Dfa => "Dfa",
            Self::Dfb => "Dfb",
            Self::Dfc => "Dfc",
            Self::Dfd => "Dfd",
            Self::Et => "ET",
            Self::Ef => "EF",
        }
    }

    /// Human-readable class name shown by the editor.
    #[must_use]
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Ocean => "Ocean",
            Self::Af => "Tropical rainforest",
            Self::Am => "Tropical monsoon",
            Self::Aw => "Tropical savanna",
            Self::BWh => "Hot desert",
            Self::BWk => "Cold desert",
            Self::BSh => "Hot semi-arid",
            Self::BSk => "Cold semi-arid",
            Self::Csa => "Hot-summer Mediterranean",
            Self::Csb => "Warm-summer Mediterranean",
            Self::Csc => "Cold-summer Mediterranean",
            Self::Cwa => "Monsoon humid subtropical",
            Self::Cwb => "Subtropical highland",
            Self::Cwc => "Cold subtropical highland",
            Self::Cfa => "Humid subtropical",
            Self::Cfb => "Temperate oceanic",
            Self::Cfc => "Subpolar oceanic",
            Self::Dsa => "Dry-summer hot continental",
            Self::Dsb => "Dry-summer warm continental",
            Self::Dsc => "Dry-summer subarctic",
            Self::Dsd => "Dry-summer severe subarctic",
            Self::Dwa => "Monsoon hot continental",
            Self::Dwb => "Monsoon warm continental",
            Self::Dwc => "Monsoon subarctic",
            Self::Dwd => "Monsoon severe subarctic",
            Self::Dfa => "Hot-summer continental",
            Self::Dfb => "Warm-summer continental",
            Self::Dfc => "Subarctic",
            Self::Dfd => "Severe subarctic",
            Self::Et => "Tundra",
            Self::Ef => "Ice cap",
        }
    }

    /// Maps each 30-class Köppen-Geiger climate to its 14-class [`ClimateZone`],
    /// matching `fixtures/earth_zone_180x90.png` identically.
    #[must_use]
    pub const fn zone(self) -> ClimateZone {
        match self {
            Self::Ocean => ClimateZone::Ocean,
            Self::Af => ClimateZone::TropicalWet,
            Self::Am => ClimateZone::TropicalMonsoon,
            Self::Aw => ClimateZone::TropicalDry,
            Self::BWh => ClimateZone::HotDesert,
            Self::BWk => ClimateZone::ColdDesert,
            Self::BSh => ClimateZone::HotSteppe,
            Self::BSk => ClimateZone::ColdSteppe,
            Self::Csa | Self::Csb | Self::Csc => ClimateZone::Mediterranean,
            Self::Cwa | Self::Cfa => ClimateZone::Subtropical,
            Self::Cwb | Self::Cwc | Self::Cfb | Self::Cfc => ClimateZone::Oceanic,
            Self::Dsa | Self::Dsb | Self::Dwa | Self::Dwb | Self::Dfa | Self::Dfb => {
                ClimateZone::Continental
            }
            Self::Dsc | Self::Dsd | Self::Dwc | Self::Dwd | Self::Dfc | Self::Dfd => {
                ClimateZone::Subarctic
            }
            Self::Et => ClimateZone::Tundra,
            Self::Ef => ClimateZone::IceCap,
        }
    }

    /// Returns `true` if `self` and `other` are considered a tolerant macro-plausibility match:
    /// identical class, same simplified [`ClimateZone`], or adjacent across a single physical
    /// Köppen threshold (e.g. `Af ↔ Am ↔ Aw`, `BWh ↔ BSh`, `Cfb ↔ Csb`, `Dfb ↔ Dfc`).
    ///
    /// Symmetric (`a.is_tolerant_match(b) == b.is_tolerant_match(a)`).
    #[must_use]
    pub const fn is_tolerant_match(self, other: Self) -> bool {
        if self as u8 == other as u8 {
            return true;
        }
        if matches!(self, Self::Ocean) || matches!(other, Self::Ocean) {
            return false;
        }
        if self.zone() as u8 == other.zone() as u8 {
            return true;
        }
        // Symmetric one-step physical adjacency between simplified zones:
        let (a, b) = if (self.zone() as u8) <= (other.zone() as u8) {
            (self.zone(), other.zone())
        } else {
            (other.zone(), self.zone())
        };
        matches!(
            (a, b),
            // Tropical moisture spectrum
            (
                ClimateZone::TropicalWet,
                ClimateZone::TropicalMonsoon | ClimateZone::TropicalDry
            ) | (ClimateZone::TropicalMonsoon, ClimateZone::TropicalDry)
                // Tropical dry <-> hot steppe / warm monsoon subtropical
                | (
                    ClimateZone::TropicalDry,
                    ClimateZone::HotSteppe | ClimateZone::Subtropical
                )
                // Desert <-> steppe and hot <-> cold arid boundary (18°C MAT)
                | (
                    ClimateZone::HotDesert,
                    ClimateZone::ColdDesert | ClimateZone::HotSteppe
                )
                | (
                    ClimateZone::ColdDesert | ClimateZone::HotSteppe,
                    ClimateZone::ColdSteppe
                )
                // Steppe <-> adjacent temperate / continental margins
                | (
                    ClimateZone::HotSteppe,
                    ClimateZone::Mediterranean | ClimateZone::Subtropical
                )
                | (
                    ClimateZone::ColdSteppe,
                    ClimateZone::Mediterranean
                        | ClimateZone::Subtropical
                        | ClimateZone::Continental
                )
                // Temperate / Continental / Subarctic / Polar single-step transitions
                | (
                    ClimateZone::Mediterranean,
                    ClimateZone::Subtropical | ClimateZone::Oceanic
                )
                | (
                    ClimateZone::Subtropical,
                    ClimateZone::Oceanic | ClimateZone::Continental
                )
                | (
                    ClimateZone::Oceanic,
                    ClimateZone::Continental | ClimateZone::Subarctic
                )
                | (ClimateZone::Continental, ClimateZone::Subarctic)
                | (ClimateZone::Subarctic, ClimateZone::Tundra)
                | (ClimateZone::Tundra, ClimateZone::IceCap)
        )
    }
}

/// 14-class simplified climate zone classification (`0 = OCEAN`, `1..=14 = land zones`),
/// matching `fixtures/earth_reference.json` IDs identically.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum ClimateZone {
    /// Ocean (`effective_elevation_m < 0.0`).
    Ocean = 0,
    /// Tropical rainforest (`Af`).
    TropicalWet = 1,
    /// Tropical monsoon (`Am`).
    TropicalMonsoon = 2,
    /// Tropical savanna (`Aw`).
    TropicalDry = 3,
    /// Hot desert (`BWh`).
    HotDesert = 4,
    /// Cold desert (`BWk`).
    ColdDesert = 5,
    /// Hot steppe (`BSh`).
    HotSteppe = 6,
    /// Cold steppe (`BSk`).
    ColdSteppe = 7,
    /// Mediterranean (`Csa`, `Csb`, `Csc`).
    Mediterranean = 8,
    /// Humid subtropical (`Cfa`, `Cwa`).
    Subtropical = 9,
    /// Oceanic / highland temperate (`Cfb`, `Cfc`, `Cwb`, `Cwc`).
    Oceanic = 10,
    /// Humid continental (`Dsa`, `Dsb`, `Dwa`, `Dwb`, `Dfa`, `Dfb`).
    Continental = 11,
    /// Subarctic (`Dsc`, `Dsd`, `Dwc`, `Dwd`, `Dfc`, `Dfd`).
    Subarctic = 12,
    /// Tundra (`ET`).
    Tundra = 13,
    /// Ice cap (`EF`).
    IceCap = 14,
}

impl ClimateZone {
    /// Maximum valid simplified climate zone ID (`14 = ICE_CAP`).
    pub const MAX_ID: u8 = 14;

    /// Converts a raw `u8` zone ID (`0..=14`) into a [`ClimateZone`].
    #[must_use]
    pub const fn from_id(id: u8) -> Option<Self> {
        match id {
            0 => Some(Self::Ocean),
            1 => Some(Self::TropicalWet),
            2 => Some(Self::TropicalMonsoon),
            3 => Some(Self::TropicalDry),
            4 => Some(Self::HotDesert),
            5 => Some(Self::ColdDesert),
            6 => Some(Self::HotSteppe),
            7 => Some(Self::ColdSteppe),
            8 => Some(Self::Mediterranean),
            9 => Some(Self::Subtropical),
            10 => Some(Self::Oceanic),
            11 => Some(Self::Continental),
            12 => Some(Self::Subarctic),
            13 => Some(Self::Tundra),
            14 => Some(Self::IceCap),
            _ => None,
        }
    }

    /// Returns the numeric `u8` zone ID (`0..=14`).
    #[must_use]
    pub const fn id(self) -> u8 {
        self as u8
    }

    /// Uppercase canonical zone name matching `fixtures/earth_reference.json`.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::Ocean => "OCEAN",
            Self::TropicalWet => "TROPICAL_WET",
            Self::TropicalMonsoon => "TROPICAL_MONSOON",
            Self::TropicalDry => "TROPICAL_DRY",
            Self::HotDesert => "HOT_DESERT",
            Self::ColdDesert => "COLD_DESERT",
            Self::HotSteppe => "HOT_STEPPE",
            Self::ColdSteppe => "COLD_STEPPE",
            Self::Mediterranean => "MEDITERRANEAN",
            Self::Subtropical => "SUBTROPICAL",
            Self::Oceanic => "OCEANIC",
            Self::Continental => "CONTINENTAL",
            Self::Subarctic => "SUBARCTIC",
            Self::Tundra => "TUNDRA",
            Self::IceCap => "ICE_CAP",
        }
    }
}

/// 14-class ecological biome classification (`0 = OCEAN`, `1..=14 = land biomes`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum Biome {
    /// Ocean (`effective_elevation_m < 0.0`).
    Ocean = 0,
    /// Permanent ice sheet & polar glacier.
    IceSheet = 1,
    /// Polar / arctic tundra.
    Tundra = 2,
    /// Boreal forest / taiga.
    BorealForest = 3,
    /// Temperate coastal / montane rainforest.
    TemperateRainforest = 4,
    /// Temperate deciduous & mixed forest.
    TemperateDeciduousForest = 5,
    /// Temperate grassland / prairie / cold steppe.
    TemperateGrassland = 6,
    /// Mediterranean chaparral / sclerophyll woodland.
    Mediterranean = 7,
    /// Subtropical dry scrubland / hot steppe.
    SubtropicalScrub = 8,
    /// Tropical savanna & dry woodland.
    Savanna = 9,
    /// Tropical seasonal / monsoon forest.
    TropicalSeasonalForest = 10,
    /// Equatorial tropical rainforest.
    TropicalRainforest = 11,
    /// Hot subtropical / coastal desert.
    HotDesert = 12,
    /// Cold mid-latitude / rain-shadow desert.
    ColdDesert = 13,
    /// High-elevation alpine meadow & rock.
    Alpine = 14,
}

impl Biome {
    /// Maximum valid ecological biome ID (`14 = ALPINE`).
    pub const MAX_ID: u8 = 14;

    /// Converts a raw `u8` biome ID (`0..=14`) into a [`Biome`].
    #[must_use]
    pub const fn from_id(id: u8) -> Option<Self> {
        match id {
            0 => Some(Self::Ocean),
            1 => Some(Self::IceSheet),
            2 => Some(Self::Tundra),
            3 => Some(Self::BorealForest),
            4 => Some(Self::TemperateRainforest),
            5 => Some(Self::TemperateDeciduousForest),
            6 => Some(Self::TemperateGrassland),
            7 => Some(Self::Mediterranean),
            8 => Some(Self::SubtropicalScrub),
            9 => Some(Self::Savanna),
            10 => Some(Self::TropicalSeasonalForest),
            11 => Some(Self::TropicalRainforest),
            12 => Some(Self::HotDesert),
            13 => Some(Self::ColdDesert),
            14 => Some(Self::Alpine),
            _ => None,
        }
    }

    /// Returns the numeric `u8` biome ID (`0..=14`).
    #[must_use]
    pub const fn id(self) -> u8 {
        self as u8
    }

    /// Uppercase canonical biome name.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::Ocean => "OCEAN",
            Self::IceSheet => "ICE_SHEET",
            Self::Tundra => "TUNDRA",
            Self::BorealForest => "BOREAL_FOREST",
            Self::TemperateRainforest => "TEMPERATE_RAINFOREST",
            Self::TemperateDeciduousForest => "TEMPERATE_DECIDUOUS_FOREST",
            Self::TemperateGrassland => "TEMPERATE_GRASSLAND",
            Self::Mediterranean => "MEDITERRANEAN",
            Self::SubtropicalScrub => "SUBTROPICAL_SCRUB",
            Self::Savanna => "SAVANNA",
            Self::TropicalSeasonalForest => "TROPICAL_SEASONAL_FOREST",
            Self::TropicalRainforest => "TROPICAL_RAINFOREST",
            Self::HotDesert => "HOT_DESERT",
            Self::ColdDesert => "COLD_DESERT",
            Self::Alpine => "ALPINE",
        }
    }

    /// Human-readable biome name shown by the editor.
    #[must_use]
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Ocean => "Ocean",
            Self::IceSheet => "Ice Sheet",
            Self::Tundra => "Tundra",
            Self::BorealForest => "Boreal Forest",
            Self::TemperateRainforest => "Temperate Rainforest",
            Self::TemperateDeciduousForest => "Temperate Deciduous Forest",
            Self::TemperateGrassland => "Temperate Grassland",
            Self::Mediterranean => "Mediterranean",
            Self::SubtropicalScrub => "Subtropical Scrub",
            Self::Savanna => "Savanna",
            Self::TropicalSeasonalForest => "Tropical Seasonal Forest",
            Self::TropicalRainforest => "Tropical Rainforest",
            Self::HotDesert => "Hot Desert",
            Self::ColdDesert => "Cold Desert",
            Self::Alpine => "Alpine",
        }
    }
}

/// Complete categorical climate & ecological classification maps at a single grid resolution.
#[derive(Debug, Clone, PartialEq)]
pub struct ClassificationMaps {
    /// 30-class Köppen-Geiger raster (`0 = OCEAN`, `1..=30 = land`).
    pub koppen: Grid<u8>,
    /// 14-class simplified climate zone raster (`0 = OCEAN`, `1..=14 = land`).
    pub zone: Grid<u8>,
    /// 14-class ecological biome raster (`0 = OCEAN`, `1..=14 = land`).
    pub biome: Grid<u8>,
}

impl ClassificationMaps {
    /// Returns `true` if all 3 rasters match `(width, height)`, stay within valid class bounds,
    /// and share an identical ocean (`0`) vs land (`> 0`) mask.
    #[must_use]
    pub fn is_valid_for(&self, width: usize, height: usize) -> bool {
        if self.koppen.width() != width
            || self.koppen.height() != height
            || self.zone.width() != width
            || self.zone.height() != height
            || self.biome.width() != width
            || self.biome.height() != height
        {
            return false;
        }
        let ks = self.koppen.as_slice();
        let zs = self.zone.as_slice();
        let bs = self.biome.as_slice();
        for i in 0..ks.len() {
            let k = ks[i];
            let z = zs[i];
            let b = bs[i];
            if k > KoppenClass::MAX_ID || z > ClimateZone::MAX_ID || b > Biome::MAX_ID {
                return false;
            }
            let is_ocean = k == 0;
            if (z == 0) != is_ocean || (b == 0) != is_ocean {
                return false;
            }
        }
        true
    }
}

/// Quantitative Köppen-Geiger & climate-zone agreement summary between modeled and reference maps.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct KoppenAgreement {
    /// Number of overlapping land cells (`modeled != OCEAN && reference != OCEAN`) compared.
    pub compared_land_cells: usize,
    /// Spherical-area-weighted exact 30-class Köppen match fraction (`0.0..=1.0`).
    pub exact_koppen_area_frac: f64,
    /// Spherical-area-weighted exact 14-class simplified zone match fraction (`0.0..=1.0`).
    pub exact_zone_area_frac: f64,
    /// Spherical-area-weighted tolerant Köppen match fraction (`0.0..=1.0`; Phase 1 gate `>= 0.70`).
    pub tolerant_koppen_area_frac: f64,
    /// Unweighted cell-count exact 30-class Köppen match fraction (`0.0..=1.0`).
    pub exact_koppen_cell_frac: f64,
    /// Unweighted cell-count tolerant Köppen match fraction (`0.0..=1.0`).
    pub tolerant_koppen_cell_frac: f64,
}

/// Compact per-cell seasonal climate summary accumulated across 12 monthly passes.
#[derive(Debug, Clone, Copy)]
pub(crate) struct SeasonalStats {
    t_sum: f32,
    t_min: f32,
    t_max: f32,
    months_ge_10c: u8,
    p_total: f32,
    p_min: f32,
    p_summer: f32,
    p_winter: f32,
    p_sdry: f32,
    p_swet: f32,
    p_wdry: f32,
    p_wwet: f32,
}

impl Default for SeasonalStats {
    fn default() -> Self {
        Self {
            t_sum: 0.0,
            t_min: f32::INFINITY,
            t_max: f32::NEG_INFINITY,
            months_ge_10c: 0,
            p_total: 0.0,
            p_min: f32::INFINITY,
            p_summer: 0.0,
            p_winter: 0.0,
            p_sdry: f32::INFINITY,
            p_swet: 0.0,
            p_wdry: f32::INFINITY,
            p_wwet: 0.0,
        }
    }
}

impl SeasonalStats {
    #[inline]
    pub(crate) fn push_month(&mut self, temp_c: f32, precip_mm: f32, is_summer_half: bool) {
        let p = precip_mm.max(0.0);
        self.t_sum += temp_c;
        self.t_min = self.t_min.min(temp_c);
        self.t_max = self.t_max.max(temp_c);
        if temp_c >= 10.0 {
            self.months_ge_10c += 1;
        }
        self.p_total += p;
        self.p_min = self.p_min.min(p);
        if is_summer_half {
            self.p_summer += p;
            self.p_sdry = self.p_sdry.min(p);
            self.p_swet = self.p_swet.max(p);
        } else {
            self.p_winter += p;
            self.p_wdry = self.p_wdry.min(p);
            self.p_wwet = self.p_wwet.max(p);
        }
    }

    #[inline]
    fn mean_annual_temp_c(&self) -> f32 {
        self.t_sum / MONTHS_PER_YEAR as f32
    }
}

impl SeasonalStats {
    /// Accumulates 12 monthly temperatures (`°C`) and precipitations (`mm/month`) at `lat_deg`.
    fn from_months(
        temps_c: &[f32; MONTHS_PER_YEAR],
        precips_mm: &[f32; MONTHS_PER_YEAR],
        lat_deg: f64,
    ) -> Self {
        let mut stats = Self::default();
        for month in 0..MONTHS_PER_YEAR {
            stats.push_month(
                temps_c[month],
                precips_mm[month],
                is_summer_month(month, lat_deg),
            );
        }
        stats
    }
}

/// Fills Köppen, zone, and biome rasters in parallel for a `w × h` grid, classifying every cell
/// for which `stats_at(y, idx)` yields seasonal statistics (land) and leaving others `0` (ocean).
fn emit_classification_maps(
    w: usize,
    h: usize,
    elev_s: &[f32],
    stats_at: impl Fn(usize, usize) -> Option<SeasonalStats> + Sync,
) -> Result<ClassificationMaps, EngineError> {
    let n = w * h;
    let mut koppen_out = vec![0_u8; n];
    let mut zone_out = vec![0_u8; n];
    let mut biome_out = vec![0_u8; n];

    koppen_out
        .par_chunks_mut(w)
        .zip(zone_out.par_chunks_mut(w))
        .zip(biome_out.par_chunks_mut(w))
        .enumerate()
        .for_each(|(y, ((k_row, z_row), b_row))| {
            let row_off = y * w;
            for x in 0..w {
                let idx = row_off + x;
                let Some(stats) = stats_at(y, idx) else {
                    continue;
                };
                let k = classify_koppen_from_stats(&stats);
                let b = classify_biome_from_stats(k, &stats, elev_s[idx]);
                k_row[x] = k.id();
                z_row[x] = k.zone().id();
                b_row[x] = b.id();
            }
        });

    Ok(ClassificationMaps {
        koppen: Grid::from_vec(w, h, koppen_out)?,
        zone: Grid::from_vec(w, h, zone_out)?,
        biome: Grid::from_vec(w, h, biome_out)?,
    })
}

/// Returns `true` if `month` (`0..12`) falls in the local high-sun ("summer") half of the year.
///
/// Northern hemisphere (`lat_deg >= 0.0`): April–September (`3..=8`).
/// Southern hemisphere (`lat_deg < 0.0`): October–March (`0..=2` and `9..=11`).
#[inline]
#[must_use]
pub(crate) const fn is_summer_month(month: usize, lat_deg: f64) -> bool {
    let nh_summer = month >= 3 && month <= 8;
    if lat_deg >= 0.0 {
        nh_summer
    } else {
        !nh_summer
    }
}

/// Classifies a single land cell into its 30-class [`KoppenClass`] from 12 monthly temperatures
/// (`°C`), 12 monthly precipitations (`mm/month`), and latitude (`deg`, for hemisphere season).
///
/// Follows the classic Köppen-Geiger / Peel et al. (2007) hierarchy (`E` → `B` → `A` → `C`/`D`)
/// with the standard `-3 °C` temperate/continental (`C`/`D`) coldest-month boundary matching
/// `fixtures/earth_koppen_180x90.png`.
#[must_use]
pub fn classify_koppen(
    temps_c: &[f32; MONTHS_PER_YEAR],
    precips_mm: &[f32; MONTHS_PER_YEAR],
    lat_deg: f64,
) -> KoppenClass {
    classify_koppen_from_stats(&SeasonalStats::from_months(temps_c, precips_mm, lat_deg))
}

/// Classifies a single land cell into its 14-class ecological [`Biome`] from its [`KoppenClass`],
/// 12 monthly temperatures (`°C`), 12 monthly precipitations (`mm/month`), latitude (`deg`), and
/// effective elevation (`m`, `>= 0.0`).
#[must_use]
pub fn classify_biome(
    koppen: KoppenClass,
    temps_c: &[f32; MONTHS_PER_YEAR],
    precips_mm: &[f32; MONTHS_PER_YEAR],
    lat_deg: f64,
    elev_m: f32,
) -> Biome {
    if matches!(koppen, KoppenClass::Ocean) || elev_m < 0.0 {
        return Biome::Ocean;
    }
    let stats = SeasonalStats::from_months(temps_c, precips_mm, lat_deg);
    classify_biome_from_stats(koppen, &stats, elev_m)
}

pub(crate) fn classify_koppen_from_stats(s: &SeasonalStats) -> KoppenClass {
    let mat = s.mean_annual_temp_c();
    let map = s.p_total;
    let t_hot = s.t_max;
    let t_cold = s.t_min;

    // 1. Group E — Polar (warmest month < 10°C)
    if t_hot < 10.0 {
        return if t_hot < 0.0 {
            KoppenClass::Ef
        } else {
            KoppenClass::Et
        };
    }

    // 2. Group B — Arid (Peel/Beck precipitation threshold P_th in mm/yr)
    let p_th = if map > 0.0 && s.p_summer >= 0.7 * map {
        20.0 * mat + 280.0
    } else if map > 0.0 && s.p_winter >= 0.7 * map {
        20.0 * mat
    } else {
        20.0 * mat + 140.0
    };
    if p_th > 0.0 && map < p_th {
        let is_desert = map < 0.5 * p_th;
        let is_hot = mat >= 18.0;
        return match (is_desert, is_hot) {
            (true, true) => KoppenClass::BWh,
            (true, false) => KoppenClass::BWk,
            (false, true) => KoppenClass::BSh,
            (false, false) => KoppenClass::BSk,
        };
    }

    // 3. Group A — Tropical (coldest month >= 18°C)
    if t_cold >= 18.0 {
        if s.p_min >= 60.0 {
            return KoppenClass::Af;
        }
        let am_threshold = 100.0 - map / 25.0;
        if s.p_min >= am_threshold {
            return KoppenClass::Am;
        }
        return KoppenClass::Aw;
    }

    // 4. Groups C (Temperate, T_cold > -3°C) and D (Continental, T_cold <= -3°C)
    let is_temperate = t_cold > -3.0;

    // Precipitation seasonality subtype (`s` dry summer, `w` dry winter, `f` without dry season)
    let dry_summer = s.p_sdry < 40.0 && s.p_sdry < s.p_wwet / 3.0;
    let dry_winter = s.p_wdry < s.p_swet / 10.0;
    let precip_sub = match (dry_summer, dry_winter) {
        (true, true) => {
            if s.p_winter >= s.p_summer {
                's'
            } else {
                'w'
            }
        }
        (true, false) => 's',
        (false, true) => 'w',
        (false, false) => 'f',
    };

    // Temperature subtype (`a` hot summer, `b` warm summer, `d` extreme winter, `c` cool/subarctic)
    if is_temperate {
        let temp_sub = if t_hot >= 22.0 {
            'a'
        } else if s.months_ge_10c >= 4 {
            'b'
        } else {
            'c'
        };
        match (precip_sub, temp_sub) {
            ('s', 'a') => KoppenClass::Csa,
            ('s', 'b') => KoppenClass::Csb,
            ('s', _) => KoppenClass::Csc,
            ('w', 'a') => KoppenClass::Cwa,
            ('w', 'b') => KoppenClass::Cwb,
            ('w', _) => KoppenClass::Cwc,
            (_, 'a') => KoppenClass::Cfa,
            (_, 'b') => KoppenClass::Cfb,
            (_, _) => KoppenClass::Cfc,
        }
    } else {
        let temp_sub = if t_hot >= 22.0 {
            'a'
        } else if s.months_ge_10c >= 4 {
            'b'
        } else if t_cold < -38.0 {
            'd'
        } else {
            'c'
        };
        match (precip_sub, temp_sub) {
            ('s', 'a') => KoppenClass::Dsa,
            ('s', 'b') => KoppenClass::Dsb,
            ('s', 'd') => KoppenClass::Dsd,
            ('s', _) => KoppenClass::Dsc,
            ('w', 'a') => KoppenClass::Dwa,
            ('w', 'b') => KoppenClass::Dwb,
            ('w', 'd') => KoppenClass::Dwd,
            ('w', _) => KoppenClass::Dwc,
            (_, 'a') => KoppenClass::Dfa,
            (_, 'b') => KoppenClass::Dfb,
            (_, 'd') => KoppenClass::Dfd,
            (_, _) => KoppenClass::Dfc,
        }
    }
}

pub(crate) fn classify_biome_from_stats(
    koppen: KoppenClass,
    s: &SeasonalStats,
    elev_m: f32,
) -> Biome {
    let map = s.p_total;
    let t_hot = s.t_max;

    match koppen {
        KoppenClass::Ocean => Biome::Ocean,
        KoppenClass::Ef => Biome::IceSheet,
        KoppenClass::Et => {
            if elev_m >= 2_200.0 {
                Biome::Alpine
            } else {
                Biome::Tundra
            }
        }
        KoppenClass::BWh => Biome::HotDesert,
        KoppenClass::BWk => {
            if elev_m >= 3_200.0 && t_hot < 14.0 {
                Biome::Alpine
            } else {
                Biome::ColdDesert
            }
        }
        KoppenClass::BSh => Biome::SubtropicalScrub,
        KoppenClass::BSk => {
            if elev_m >= 3_200.0 && t_hot < 14.0 {
                Biome::Alpine
            } else {
                Biome::TemperateGrassland
            }
        }
        KoppenClass::Af => Biome::TropicalRainforest,
        KoppenClass::Am => {
            if map >= 2_000.0 && s.p_min >= 35.0 {
                Biome::TropicalRainforest
            } else {
                Biome::TropicalSeasonalForest
            }
        }
        KoppenClass::Aw => {
            if map >= 1_200.0 {
                Biome::TropicalSeasonalForest
            } else {
                Biome::Savanna
            }
        }
        KoppenClass::Csa
        | KoppenClass::Csb
        | KoppenClass::Csc
        | KoppenClass::Cfa
        | KoppenClass::Cfb
        | KoppenClass::Cfc
        | KoppenClass::Cwa
        | KoppenClass::Cwb
        | KoppenClass::Cwc => classify_temperate_biome(koppen, map, t_hot, elev_m),
        KoppenClass::Dsc
        | KoppenClass::Dsd
        | KoppenClass::Dwc
        | KoppenClass::Dwd
        | KoppenClass::Dfc
        | KoppenClass::Dfd => {
            if elev_m >= 2_600.0 && t_hot < 13.0 {
                Biome::Alpine
            } else {
                Biome::BorealForest
            }
        }
        KoppenClass::Dsa
        | KoppenClass::Dsb
        | KoppenClass::Dwa
        | KoppenClass::Dwb
        | KoppenClass::Dfa
        | KoppenClass::Dfb => classify_continental_biome(s, map, t_hot, elev_m),
    }
}

fn classify_temperate_biome(koppen: KoppenClass, map: f32, t_hot: f32, elev_m: f32) -> Biome {
    if elev_m >= 2_800.0 && t_hot < 14.0 {
        return Biome::Alpine;
    }
    if matches!(
        koppen,
        KoppenClass::Csa | KoppenClass::Csb | KoppenClass::Csc
    ) {
        if matches!(koppen, KoppenClass::Csb | KoppenClass::Csc) && map >= 1_400.0 && t_hot < 22.0 {
            Biome::TemperateRainforest
        } else {
            Biome::Mediterranean
        }
    } else if map >= 1_500.0 && t_hot < 24.0 {
        Biome::TemperateRainforest
    } else if matches!(koppen, KoppenClass::Cfc | KoppenClass::Cwc) {
        Biome::BorealForest
    } else {
        Biome::TemperateDeciduousForest
    }
}

fn classify_continental_biome(s: &SeasonalStats, map: f32, t_hot: f32, elev_m: f32) -> Biome {
    let mat = s.mean_annual_temp_c();
    if elev_m >= 2_800.0 && t_hot < 14.0 {
        Biome::Alpine
    } else if map >= 1_500.0 && t_hot < 24.0 && mat >= 4.0 {
        Biome::TemperateRainforest
    } else if mat < 2.0 {
        Biome::BorealForest
    } else if map < 520.0 {
        Biome::TemperateGrassland
    } else {
        Biome::TemperateDeciduousForest
    }
}

/// Classifies the simulation grid (`180×90` default) into Köppen-Geiger, simplified zones,
/// and ecological biomes directly from [`SimClimate`].
///
/// Ocean cells are determined by `climate.ocean_mask` (`!= 0` is ocean, matching `sim_elevation_m < 0.0`).
pub fn classify_sim_grid(climate: &SimClimate) -> Result<ClassificationMaps, EngineError> {
    let w = climate.sim_elevation_m.width();
    let h = climate.sim_elevation_m.height();
    let mask_s = climate.ocean_mask.as_slice();

    emit_classification_maps(w, h, climate.sim_elevation_m.as_slice(), |y, idx| {
        if mask_s[idx] != 0 {
            return None;
        }
        let lat_deg = climate.sim_elevation_m.lat_deg(y);
        let mut stats = SeasonalStats::default();
        for month in 0..MONTHS_PER_YEAR {
            let t_c = climate.temperature.surface_temp_monthly_c[month].as_slice()[idx];
            let p_mm = climate.moisture.precip_synoptic_monthly_mm[month].as_slice()[idx];
            stats.push_month(t_c, p_mm, is_summer_month(month, lat_deg));
        }
        Some(stats)
    })
}

/// Classifies a high-resolution edit grid (`512×256` .. `4096×2048`) into Köppen-Geiger,
/// simplified zones, and ecological biomes using downscaled lapse-rate temperatures and
/// Smith & Barstad (2004) orographic precipitation.
///
/// Streams one month at a time into compact per-cell seasonal accumulators so memory stays
/// bounded even at `4096×2048`. When hydrology is also needed, prefer
/// [`compute_edit_products`](crate::compute_edit_products), which shares a single monthly
/// downscale pass between both products.
pub fn classify_edit_grid(
    climate: &SimClimate,
    edit_effective_elev_m: &Grid<f32>,
) -> Result<ClassificationMaps, EngineError> {
    let mut seasonal = EditSeasonalAccumulator::new(edit_effective_elev_m);
    crate::edit_products::stream_downscaled_months(
        climate,
        edit_effective_elev_m,
        false,
        |month, t, p| {
            seasonal.push_month(month, edit_effective_elev_m, t, p);
        },
    )?;
    seasonal.finish(edit_effective_elev_m)
}

/// Per-cell edit-grid [`SeasonalStats`] accumulated one downscaled month at a time.
pub(crate) struct EditSeasonalAccumulator {
    stats: Vec<SeasonalStats>,
}

impl EditSeasonalAccumulator {
    /// Allocates empty seasonal accumulators for every cell of `edit_effective_elev_m`.
    pub(crate) fn new(edit_effective_elev_m: &Grid<f32>) -> Self {
        Self {
            stats: vec![SeasonalStats::default(); edit_effective_elev_m.as_slice().len()],
        }
    }

    /// Accumulates month `month` from full-grid downscaled temperature (`°C`) and precipitation
    /// (`mm/month`) slices.
    pub(crate) fn push_month(
        &mut self,
        month: usize,
        edit_effective_elev_m: &Grid<f32>,
        temp_c: &[f32],
        precip_mm: &[f32],
    ) {
        let w = edit_effective_elev_m.width();
        let elev_s = edit_effective_elev_m.as_slice();
        self.stats
            .par_chunks_mut(w)
            .enumerate()
            .for_each(|(y, stats_row)| {
                let row = y * w..(y + 1) * w;
                Self::push_month_row(
                    month,
                    edit_effective_elev_m.lat_deg(y),
                    stats_row,
                    &elev_s[row.clone()],
                    &temp_c[row.clone()],
                    &precip_mm[row],
                );
            });
    }

    /// Accumulates one row of month `month` at latitude `lat_deg` (land cells only).
    #[inline]
    pub(crate) fn push_month_row(
        month: usize,
        lat_deg: f64,
        stats_row: &mut [SeasonalStats],
        elev_row_m: &[f32],
        temp_row_c: &[f32],
        precip_row_mm: &[f32],
    ) {
        let is_summer = is_summer_month(month, lat_deg);
        for (((stats, &elev_m), &t_c), &p_mm) in stats_row
            .iter_mut()
            .zip(elev_row_m)
            .zip(temp_row_c)
            .zip(precip_row_mm)
        {
            if elev_m >= 0.0 {
                stats.push_month(t_c, p_mm, is_summer);
            }
        }
    }

    /// Mutable per-cell accumulators (row-major), for fused multi-product streaming passes.
    pub(crate) fn stats_mut(&mut self) -> &mut [SeasonalStats] {
        &mut self.stats
    }

    /// Classifies every land cell from its 12 accumulated months.
    pub(crate) fn finish(
        self,
        edit_effective_elev_m: &Grid<f32>,
    ) -> Result<ClassificationMaps, EngineError> {
        let w = edit_effective_elev_m.width();
        let h = edit_effective_elev_m.height();
        let elev_s = edit_effective_elev_m.as_slice();
        let stats = self.stats;
        emit_classification_maps(w, h, elev_s, |_, idx| {
            (elev_s[idx] >= 0.0).then_some(stats[idx])
        })
    }
}

/// Computes exact, zone-level, and tolerant Köppen-Geiger agreement between two identically-sized
/// categorical `Grid<u8>` rasters across all overlapping land cells (`!= 0` in both grids).
pub fn koppen_agreement(
    modeled: &Grid<u8>,
    reference: &Grid<u8>,
) -> Result<KoppenAgreement, EngineError> {
    let w = modeled.width();
    let h = modeled.height();
    if reference.width() != w || reference.height() != h {
        return Err(EngineError::BufferLengthMismatch {
            expected: w * h,
            actual: reference.width() * reference.height(),
        });
    }

    let mut compared_land_cells = 0_usize;
    let mut exact_cells = 0_usize;
    let mut tolerant_cells = 0_usize;

    let mut weight_total = 0.0_f64;
    let mut exact_weight = 0.0_f64;
    let mut zone_weight = 0.0_f64;
    let mut tolerant_weight = 0.0_f64;

    let mod_s = modeled.as_slice();
    let ref_s = reference.as_slice();

    for y in 0..h {
        let cell_weight = modeled.cos_lat(y).max(0.0);
        let row_off = y * w;
        for x in 0..w {
            let idx = row_off + x;
            let Some(m) = KoppenClass::from_id(mod_s[idx]) else {
                continue;
            };
            let Some(r) = KoppenClass::from_id(ref_s[idx]) else {
                continue;
            };
            if matches!(m, KoppenClass::Ocean) || matches!(r, KoppenClass::Ocean) {
                continue;
            }
            compared_land_cells += 1;
            weight_total += cell_weight;

            if m == r {
                exact_cells += 1;
                exact_weight += cell_weight;
            }
            if m.zone() == r.zone() {
                zone_weight += cell_weight;
            }
            if m.is_tolerant_match(r) {
                tolerant_cells += 1;
                tolerant_weight += cell_weight;
            }
        }
    }

    let inv_w = if weight_total > 0.0 {
        1.0 / weight_total
    } else {
        0.0
    };
    let inv_c = if compared_land_cells > 0 {
        1.0 / compared_land_cells as f64
    } else {
        0.0
    };

    Ok(KoppenAgreement {
        compared_land_cells,
        exact_koppen_area_frac: exact_weight * inv_w,
        exact_zone_area_frac: zone_weight * inv_w,
        tolerant_koppen_area_frac: tolerant_weight * inv_w,
        exact_koppen_cell_frac: exact_cells as f64 * inv_c,
        tolerant_koppen_cell_frac: tolerant_cells as f64 * inv_c,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_labels_agree_with_canonical_codes() {
        for class in (0..=KoppenClass::MAX_ID).filter_map(KoppenClass::from_id) {
            assert_eq!(class.symbol().to_ascii_uppercase(), class.code());
        }
        for biome in (0..=Biome::MAX_ID).filter_map(Biome::from_id) {
            let code = biome.display_name().to_ascii_uppercase().replace(' ', "_");
            assert_eq!(code, biome.code());
        }
    }
    use crate::climate::{NoopObserver, SimConfig};
    use crate::climate_25d::simulate_climate;
    use crate::params::PlanetParams;
    use crate::terrain::{SyntheticWorldKind, generate_synthetic_world};

    #[test]
    fn koppen_rules_cover_major_climate_archetypes_and_hemisphere_seasonality() {
        // Af: Amazon equatorial rainforest
        let af = classify_koppen(&[26.5; 12], &[220.0; 12], -3.0);
        assert_eq!(af, KoppenClass::Af);
        assert_eq!(af.zone(), ClimateZone::TropicalWet);

        // Aw: Tropical summer monsoon with dry winter (NH: Jul wet, Jan dry)
        let aw_p = [
            2.0, 2.0, 5.0, 15.0, 40.0, 180.0, 240.0, 210.0, 140.0, 60.0, 15.0, 5.0,
        ];
        assert_eq!(classify_koppen(&[24.0; 12], &aw_p, 18.5), KoppenClass::Aw);

        // BWh: Sahara hot desert
        let sahara_t = [
            14.0, 17.0, 21.0, 26.0, 31.0, 36.0, 38.5, 37.0, 33.0, 27.0, 20.0, 15.0,
        ];
        assert_eq!(
            classify_koppen(&sahara_t, &[1.0; 12], 27.0),
            KoppenClass::BWh
        );

        // BWk: Gobi cold desert
        let gobi_t = [
            -13.0, -9.0, 0.0, 9.0, 16.0, 21.0, 23.5, 21.0, 15.0, 7.0, -3.0, -11.0,
        ];
        let gobi_p = [
            2.0, 2.0, 4.0, 8.0, 12.0, 22.0, 27.0, 24.0, 14.0, 8.0, 4.0, 2.0,
        ];
        assert_eq!(classify_koppen(&gobi_t, &gobi_p, 43.6), KoppenClass::BWk);

        // Csa: Northern Hemisphere Mediterranean (dry summer Jul, wet winter Jan)
        let med_t = [
            11.0, 12.0, 15.0, 17.0, 20.0, 24.0, 27.0, 27.0, 24.0, 19.0, 14.0, 11.5,
        ];
        let med_p = [
            70.0, 60.0, 50.0, 45.0, 25.0, 8.0, 2.0, 3.0, 20.0, 60.0, 75.0, 80.0,
        ];
        assert_eq!(classify_koppen(&med_t, &med_p, 37.4), KoppenClass::Csa);

        // Same monthly precip/temp shifted 6 months in Southern Hemisphere -> also Csa!
        let mut sh_t = [0.0; 12];
        let mut sh_p = [0.0; 12];
        for m in 0..12 {
            sh_t[(m + 6) % 12] = med_t[m];
            sh_p[(m + 6) % 12] = med_p[m];
        }
        assert_eq!(classify_koppen(&sh_t, &sh_p, -33.5), KoppenClass::Csa);

        // Cfb: Paris oceanic
        let paris_t = [
            4.5, 5.2, 8.3, 11.2, 15.0, 18.0, 19.8, 19.5, 16.5, 12.4, 7.8, 5.1,
        ];
        assert_eq!(
            classify_koppen(&paris_t, &[60.0; 12], 48.9),
            KoppenClass::Cfb
        );

        // Dfc: Subarctic Yakutsk-like (coldest > -38°C) and Dfd (coldest < -38°C)
        let sub_t = [
            -35.0, -30.0, -18.0, -5.0, 6.0, 14.0, 18.0, 14.0, 6.0, -6.0, -22.0, -32.0,
        ];
        assert_eq!(classify_koppen(&sub_t, &[35.0; 12], 62.0), KoppenClass::Dfc);
        let mut extreme_t = sub_t;
        extreme_t[0] = -41.0;
        assert_eq!(
            classify_koppen(&extreme_t, &[35.0; 12], 62.0),
            KoppenClass::Dfd
        );

        // ET (Tundra) vs EF (Ice cap)
        assert_eq!(
            classify_koppen(&[4.0; 12], &[25.0; 12], 70.0),
            KoppenClass::Et
        );
        assert_eq!(
            classify_koppen(&[-10.0; 12], &[10.0; 12], -80.0),
            KoppenClass::Ef
        );
    }

    #[test]
    fn tolerant_matching_is_symmetric_and_rejects_distant_climates() {
        for a_id in 0..=KoppenClass::MAX_ID {
            let a = KoppenClass::from_id(a_id).unwrap();
            assert!(a.is_tolerant_match(a));
            for b_id in 0..=KoppenClass::MAX_ID {
                let b = KoppenClass::from_id(b_id).unwrap();
                assert_eq!(
                    a.is_tolerant_match(b),
                    b.is_tolerant_match(a),
                    "asymmetric tolerant match between {a:?} and {b:?}"
                );
            }
        }
        assert!(KoppenClass::Af.is_tolerant_match(KoppenClass::Am));
        assert!(KoppenClass::Cfb.is_tolerant_match(KoppenClass::Csb));
        assert!(KoppenClass::Dfb.is_tolerant_match(KoppenClass::Dfc));
        assert!(!KoppenClass::Af.is_tolerant_match(KoppenClass::BWh));
        assert!(!KoppenClass::BWh.is_tolerant_match(KoppenClass::Ef));
        assert!(!KoppenClass::Ocean.is_tolerant_match(KoppenClass::Af));
    }

    #[test]
    fn biome_elev_gating_distinguishes_alpine_from_polar_tundra() {
        let cold_t = [
            -8.0, -7.0, -4.0, 0.0, 4.0, 7.0, 8.0, 7.0, 4.0, 0.0, -4.0, -7.0,
        ];
        let p = [40.0; 12];
        assert_eq!(
            classify_biome(KoppenClass::Et, &cold_t, &p, 70.0, 150.0),
            Biome::Tundra
        );
        assert_eq!(
            classify_biome(KoppenClass::Et, &cold_t, &p, 35.0, 3_600.0),
            Biome::Alpine
        );
    }

    #[test]
    fn sim_and_edit_classification_preserve_masks_and_respond_to_global_temp_offset() {
        let world = generate_synthetic_world(
            SyntheticWorldKind::Cordillera,
            128,
            64,
            SyntheticWorldKind::Cordillera.default_seed(),
        )
        .unwrap();
        let cfg = SimConfig::new(72, 36);

        let baseline_sim =
            simulate_climate(&world, &PlanetParams::default(), &cfg, &mut NoopObserver).unwrap();
        let sim_maps = classify_sim_grid(&baseline_sim).unwrap();
        assert!(sim_maps.is_valid_for(72, 36));

        let edit_elev = world.effective_grid(0.0);
        let edit_maps = classify_edit_grid(&baseline_sim, &edit_elev).unwrap();
        assert!(edit_maps.is_valid_for(128, 64));

        // Self-agreement must be exactly 1.0 on non-empty land
        let self_score = koppen_agreement(&sim_maps.koppen, &sim_maps.koppen).unwrap();
        assert!(self_score.compared_land_cells > 100);
        assert!((self_score.exact_koppen_area_frac - 1.0).abs() < 1.0e-12);
        assert!((self_score.tolerant_koppen_area_frac - 1.0).abs() < 1.0e-12);

        // Cooling the planet by -6°C must increase Polar/Ice/Tundra area compared to +6°C warming
        let cold_sim = simulate_climate(
            &world,
            &PlanetParams {
                global_temp_offset_c: -6.0,
                ..PlanetParams::default()
            },
            &cfg,
            &mut NoopObserver,
        )
        .unwrap();
        let warm_sim = simulate_climate(
            &world,
            &PlanetParams {
                global_temp_offset_c: 6.0,
                ..PlanetParams::default()
            },
            &cfg,
            &mut NoopObserver,
        )
        .unwrap();

        let cold_maps = classify_sim_grid(&cold_sim).unwrap();
        let warm_maps = classify_sim_grid(&warm_sim).unwrap();
        let polar_count = |maps: &ClassificationMaps| -> usize {
            maps.koppen
                .as_slice()
                .iter()
                .filter(|&&id| id == KoppenClass::Et.id() || id == KoppenClass::Ef.id())
                .count()
        };
        assert!(
            polar_count(&cold_maps) > polar_count(&warm_maps),
            "expected more polar cells on cold planet ({}) than warm planet ({})",
            polar_count(&cold_maps),
            polar_count(&warm_maps)
        );
    }
}
