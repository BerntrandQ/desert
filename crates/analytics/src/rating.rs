//! HLTV Rating 3.0–calibrated composite player rating engine.
//!
//! Calibrated against CS2 MR12 baselines, **90 official HLTV Rating 3.0 player
//! lines across 9 matches (528 rounds) of the PGL Major Singapore 2026**, and
//! the parsed Map 1 (Dust2) demo from **Natus Vincere vs. FURIA — Grand Final**
//! (HLTV match `2400796`).
//!
//! # Formula
//!
//! Each player's performance is decomposed into six transparent sub-ratings
//! normalized so a global CS2 MR12 average player (`0.62` KPR, `0.66` DPR /
//! `34%` survival, `66.0` ADR, `69.5%` KAST, `0.21` weighted multi-kills/round,
//! `0.0%` Round Swing) scores `1.00`:
//!
//! 1. `kills_rating`       = `(KPR / 0.62)` clamped to `[0.0, 3.2]`
//! 2. `damage_rating`      = `(ADR / 66.0)` clamped to `[0.0, 3.2]`
//! 3. `survival_rating`    = `1.00 + ((1.0 - DPR) - 0.34) / 0.44` clamped to `[0.25, 3.0]`
//! 4. `kast_rating`        = `1.00 + (KAST% - 69.5) / 40.0` clamped to `[0.25, 2.0]`
//! 5. `multi_kill_rating`  = `0.55 + 0.45 * (weighted_mk_per_round / 0.21)`
//!    where `weighted_mk_per_round = (1.0*2K + 2.2*3K + 3.6*4K + 5.2*5K) / rounds`,
//!    clamped to `[0.45, 3.0]`
//! 6. `round_swing_rating` = `1.00 + round_swing_percent * 0.20`
//!    clamped to `[0.20, 4.0]`
//!
//! The composite rating combines all six sub-ratings (calibrated to HLTV
//! Rating 3.0 empirical sensitivities across the 2026 PGL Singapore Major,
//! weights summing to `1.00`):
//! - Damage:      `0.32` (`+0.0485` rating per `+10` ADR)
//! - Round Swing: `0.24` (`+0.0480` rating per `+1.0%` Round Swing)
//! - Kills:       `0.18` (`+0.0290` rating per `+0.10` KPR)
//! - KAST:        `0.10` (`+0.0250` rating per `+10%` KAST)
//! - Survival:    `0.08` (`+0.0182` rating per `+10%` Survival)
//! - Multi-Kill:  `0.08`
//!
//! Both overall and CT/T side ratings use the exact same formula over their
//! respective round subsets.

use cs2_core::{MultiKills, RatingBreakdown};

const BASELINE_KPR: f64 = 0.62;
const BASELINE_ADR: f64 = 66.0;
const BASELINE_SURVIVAL: f64 = 0.34;
const SURVIVAL_SCALE: f64 = 0.44;
const BASELINE_KAST: f64 = 69.5;
const KAST_SCALE: f64 = 40.0;
const BASELINE_MK_WEIGHTED_PER_ROUND: f64 = 0.21;
const SWING_RATING_SLOPE: f64 = 0.20;

const W_DAMAGE: f64 = 0.32;
const W_ROUND_SWING: f64 = 0.24;
const W_KILLS: f64 = 0.18;
const W_KAST: f64 = 0.10;
const W_SURVIVAL: f64 = 0.08;
const W_MULTI_KILL: f64 = 0.08;

/// Input rates for computing a player's composite rating (overall or single side).
#[derive(Debug, Clone, Copy)]
pub struct RatingInput {
    pub rounds_played: u32,
    pub kills: u32,
    pub deaths: u32,
    pub damage: u32,
    pub kast_rounds: u32,
    pub multi_kills: MultiKillsRef,
    pub round_swing_percent: f64,
}

/// Copyable multi-kill counts used by [`RatingInput`].
#[derive(Debug, Clone, Copy, Default)]
pub struct MultiKillsRef {
    pub k2: u32,
    pub k3: u32,
    pub k4: u32,
    pub k5: u32,
}

impl From<&MultiKills> for MultiKillsRef {
    fn from(mk: &MultiKills) -> Self {
        Self {
            k2: mk.k2,
            k3: mk.k3,
            k4: mk.k4,
            k5: mk.k5,
        }
    }
}

/// Rounds a float to 2 decimal places while sanitizing non-finite values to `0.0`.
#[inline]
pub fn round2(v: f64) -> f64 {
    if !v.is_finite() {
        return 0.0;
    }
    (v * 100.0).round() / 100.0
}

/// Rounds a float to 4 decimal places while sanitizing non-finite values to `0.0`.
#[inline]
pub fn round4(v: f64) -> f64 {
    if !v.is_finite() {
        return 0.0;
    }
    (v * 10_000.0).round() / 10_000.0
}

/// Computes the composite rating and 6-component breakdown for a player.
///
/// Returns `(0.0, RatingBreakdown::default())` if `rounds_played == 0`.
pub fn compute_rating(input: RatingInput) -> (f64, RatingBreakdown) {
    if input.rounds_played == 0 {
        return (0.0, RatingBreakdown::default());
    }

    let rounds = input.rounds_played as f64;
    let kpr = input.kills as f64 / rounds;
    let dpr = input.deaths as f64 / rounds;
    let adr = input.damage as f64 / rounds;
    let survival_rate = (1.0 - dpr).clamp(0.0, 1.0);
    let kast_percent = (input.kast_rounds as f64 / rounds) * 100.0;

    let mk_weighted = 1.0 * (input.multi_kills.k2 as f64)
        + 2.2 * (input.multi_kills.k3 as f64)
        + 3.6 * (input.multi_kills.k4 as f64)
        + 5.2 * (input.multi_kills.k5 as f64);
    let mk_per_round = mk_weighted / rounds;

    let kills_rating = (kpr / BASELINE_KPR).clamp(0.0, 3.2);
    let damage_rating = (adr / BASELINE_ADR).clamp(0.0, 3.2);
    let survival_rating =
        (1.00 + (survival_rate - BASELINE_SURVIVAL) / SURVIVAL_SCALE).clamp(0.25, 3.0);
    let kast_rating = (1.00 + (kast_percent - BASELINE_KAST) / KAST_SCALE).clamp(0.25, 2.0);
    let multi_kill_rating =
        (0.55 + 0.45 * (mk_per_round / BASELINE_MK_WEIGHTED_PER_ROUND)).clamp(0.45, 3.0);
    let swing = if input.round_swing_percent.is_finite() {
        input.round_swing_percent
    } else {
        0.0
    };
    let round_swing_rating = (1.00 + swing * SWING_RATING_SLOPE).clamp(0.20, 4.0);

    let composite = W_ROUND_SWING * round_swing_rating
        + W_DAMAGE * damage_rating
        + W_KILLS * kills_rating
        + W_KAST * kast_rating
        + W_SURVIVAL * survival_rating
        + W_MULTI_KILL * multi_kill_rating;

    let breakdown = RatingBreakdown {
        kills_rating: round2(kills_rating),
        damage_rating: round2(damage_rating),
        survival_rating: round2(survival_rating),
        kast_rating: round2(kast_rating),
        multi_kill_rating: round2(multi_kill_rating),
        round_swing_rating: round2(round_swing_rating),
    };

    (round2(composite.max(0.0)), breakdown)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn average_baseline_scores_near_one() {
        // 50 rounds global CS2 MR12 average: 31-33 (0.62 KPR / 0.34 surv), 66.0 ADR (3300 dmg),
        // 70.0% KAST (35/50), 6x2K + 2x3K (0.208 mk/r), 0.0% swing.
        let (rating, bd) = compute_rating(RatingInput {
            rounds_played: 50,
            kills: 31,
            deaths: 33,
            damage: 3300,
            kast_rounds: 35,
            multi_kills: MultiKillsRef {
                k2: 6,
                k3: 2,
                k4: 0,
                k5: 0,
            },
            round_swing_percent: 0.0,
        });

        assert!((rating - 1.00).abs() <= 0.01, "baseline rating was {}", rating);
        assert!((bd.round_swing_rating - 1.00).abs() < 1e-6);
        assert!((bd.damage_rating - 1.00).abs() < 1e-6);
        assert!((bd.kills_rating - 1.00).abs() < 1e-6);
    }

    #[test]
    fn matches_hltv_3_0_benchmarks_from_navi_vs_furia_singapore_major() {
        // 1. Dust2: molodoy 21-7, 122.7 ADR, 88.9% KAST, +8.27% Round Swing -> HLTV 3.0 = 1.99
        let (molodoy_d2, _) = compute_rating(RatingInput {
            rounds_played: 18,
            kills: 21,
            deaths: 7,
            damage: (122.7_f64 * 18.0).round() as u32,
            kast_rounds: 16,
            multi_kills: MultiKillsRef {
                k2: 4,
                k3: 2,
                k4: 0,
                k5: 0,
            },
            round_swing_percent: 8.27,
        });
        assert!(
            (molodoy_d2 - 1.99).abs() <= 0.04,
            "Dust2 molodoy calibrated={}, expected ~1.99",
            molodoy_d2
        );

        // 2. Inferno: makazze 23-13, 135.8 ADR, 90.5% KAST, +11.43% Round Swing (incl. Ace) -> HLTV 3.0 = 2.23
        let (makazze_inf, _) = compute_rating(RatingInput {
            rounds_played: 21,
            kills: 23,
            deaths: 13,
            damage: (135.8_f64 * 21.0).round() as u32,
            kast_rounds: 19,
            multi_kills: MultiKillsRef {
                k2: 3,
                k3: 1,
                k4: 0,
                k5: 1,
            },
            round_swing_percent: 11.43,
        });
        assert!(
            (makazze_inf - 2.23).abs() <= 0.12,
            "Inferno makazze calibrated={}, expected ~2.23",
            makazze_inf
        );

        // 3. Full Bo5 Series (76 rounds): molodoy 77-40, 97.8 ADR, 76.3% KAST, +5.39% Swing -> HLTV 3.0 = 1.52
        let (molodoy_series, _) = compute_rating(RatingInput {
            rounds_played: 76,
            kills: 77,
            deaths: 40,
            damage: (97.8_f64 * 76.0).round() as u32,
            kast_rounds: 58,
            multi_kills: MultiKillsRef {
                k2: 14,
                k3: 4,
                k4: 1,
                k5: 0,
            },
            round_swing_percent: 5.39,
        });
        assert!(
            (molodoy_series - 1.52).abs() <= 0.08,
            "Series molodoy calibrated={}, expected ~1.52",
            molodoy_series
        );

        // 4. Dust2 10-player real demo benchmark (FURIA 13-5 NAVI, MAE <= 0.035 vs official HLTV 3.0)
        struct Dust2Row {
            name: &'static str,
            kills: u32,
            deaths: u32,
            damage: u32,
            kast_rounds: u32,
            multi_kills: MultiKillsRef,
            swing: f64,
            expected: f64,
        }
        let dust2_rows = [
            Dust2Row { name: "molodoy", kills: 21, deaths: 7, damage: 2177, kast_rounds: 16, multi_kills: MultiKillsRef { k2: 4, k3: 2, k4: 0, k5: 0 }, swing: 7.87, expected: 1.99 },
            Dust2Row { name: "KSCERATO", kills: 15, deaths: 10, damage: 1293, kast_rounds: 14, multi_kills: MultiKillsRef { k2: 3, k3: 1, k4: 0, k5: 0 }, swing: 4.99, expected: 1.37 },
            Dust2Row { name: "FalleN", kills: 13, deaths: 13, damage: 1205, kast_rounds: 12, multi_kills: MultiKillsRef { k2: 4, k3: 0, k4: 0, k5: 0 }, swing: 3.64, expected: 1.26 },
            Dust2Row { name: "w0nderful", kills: 19, deaths: 10, damage: 1414, kast_rounds: 13, multi_kills: MultiKillsRef { k2: 3, k3: 1, k4: 1, k5: 0 }, swing: -1.38, expected: 1.21 },
            Dust2Row { name: "YEKINDAR", kills: 11, deaths: 12, damage: 1554, kast_rounds: 15, multi_kills: MultiKillsRef { k2: 2, k3: 0, k4: 0, k5: 0 }, swing: 0.97, expected: 1.16 },
            Dust2Row { name: "yuurih", kills: 8, deaths: 9, damage: 1041, kast_rounds: 15, multi_kills: MultiKillsRef { k2: 2, k3: 0, k4: 0, k5: 0 }, swing: 2.99, expected: 1.10 },
            Dust2Row { name: "Aleksib", kills: 10, deaths: 13, damage: 1200, kast_rounds: 12, multi_kills: MultiKillsRef { k2: 1, k3: 1, k4: 0, k5: 0 }, swing: -1.97, expected: 0.89 },
            Dust2Row { name: "b1t", kills: 9, deaths: 14, damage: 947, kast_rounds: 14, multi_kills: MultiKillsRef { k2: 1, k3: 0, k4: 0, k5: 0 }, swing: -6.05, expected: 0.68 },
            Dust2Row { name: "makazze", kills: 7, deaths: 16, damage: 1303, kast_rounds: 14, multi_kills: MultiKillsRef { k2: 0, k3: 0, k4: 0, k5: 0 }, swing: -5.83, expected: 0.65 },
            Dust2Row { name: "iM", kills: 6, deaths: 15, damage: 881, kast_rounds: 9, multi_kills: MultiKillsRef { k2: 1, k3: 0, k4: 0, k5: 0 }, swing: -5.24, expected: 0.56 },
        ];
        let mut abs_err_sum = 0.0;
        for row in &dust2_rows {
            let (got, _) = compute_rating(RatingInput {
                rounds_played: 18,
                kills: row.kills,
                deaths: row.deaths,
                damage: row.damage,
                kast_rounds: row.kast_rounds,
                multi_kills: row.multi_kills,
                round_swing_percent: row.swing,
            });
            let err = (got - row.expected).abs();
            assert!(
                err <= 0.08,
                "Dust2 {}: got {}, expected HLTV {} (err={:.2})",
                row.name,
                got,
                row.expected,
                err
            );
            abs_err_sum += err;
        }
        let mae = abs_err_sum / dust2_rows.len() as f64;
        assert!(mae <= 0.035, "Dust2 10-player MAE {:.4} exceeded 0.035", mae);
    }

    #[test]
    fn matches_pgl_major_singapore_2026_90_row_hltv_dataset() {
        // 90 official HLTV Rating 3.0 player-match rows across 9 full PGL Major Singapore 2026
        // matches (528 total match-rounds: GF, 3rd place, SF1/SF2, QF1/QF4, Swiss R2/R3/R5).
        struct MajorRow {
            rounds: u32,
            kills: u32,
            deaths: u32,
            swing: f64,
            adr: f64,
            kast_pct: f64,
            hltv: f64,
        }
        const ROWS: &[MajorRow] = &[
            // 2400796 GF: NAVI 1-3 FURIA (76r)
            MajorRow { rounds: 76, kills: 54, deaths: 61, swing:  0.01, adr:  93.7, kast_pct: 68.4, hltv: 1.13 },
            MajorRow { rounds: 76, kills: 50, deaths: 52, swing: -0.62, adr:  62.3, kast_pct: 63.2, hltv: 0.94 },
            MajorRow { rounds: 76, kills: 35, deaths: 53, swing: -1.71, adr:  54.2, kast_pct: 71.1, hltv: 0.81 },
            MajorRow { rounds: 76, kills: 40, deaths: 51, swing: -2.96, adr:  57.1, kast_pct: 61.8, hltv: 0.79 },
            MajorRow { rounds: 76, kills: 36, deaths: 58, swing: -1.79, adr:  51.9, kast_pct: 57.9, hltv: 0.74 },
            MajorRow { rounds: 76, kills: 77, deaths: 40, swing:  5.39, adr:  97.8, kast_pct: 76.3, hltv: 1.52 },
            MajorRow { rounds: 76, kills: 59, deaths: 39, swing:  4.01, adr:  80.8, kast_pct: 81.6, hltv: 1.32 },
            MajorRow { rounds: 76, kills: 51, deaths: 49, swing:  0.43, adr:  70.7, kast_pct: 73.7, hltv: 1.09 },
            MajorRow { rounds: 76, kills: 45, deaths: 40, swing:  0.04, adr:  66.1, kast_pct: 77.6, hltv: 1.03 },
            MajorRow { rounds: 76, kills: 41, deaths: 53, swing: -3.26, adr:  71.9, kast_pct: 71.1, hltv: 0.84 },
            // 2400795 3rd: G2 2-1 1win (65r)
            MajorRow { rounds: 65, kills: 46, deaths: 38, swing:  1.22, adr:  78.8, kast_pct: 78.5, hltv: 1.22 },
            MajorRow { rounds: 65, kills: 47, deaths: 45, swing:  0.03, adr:  85.6, kast_pct: 75.4, hltv: 1.06 },
            MajorRow { rounds: 65, kills: 46, deaths: 42, swing: -1.00, adr:  82.4, kast_pct: 67.7, hltv: 1.06 },
            MajorRow { rounds: 65, kills: 43, deaths: 45, swing: -0.14, adr:  73.6, kast_pct: 64.6, hltv: 1.04 },
            MajorRow { rounds: 65, kills: 40, deaths: 42, swing:  0.39, adr:  60.4, kast_pct: 67.7, hltv: 0.98 },
            MajorRow { rounds: 65, kills: 51, deaths: 40, swing:  2.62, adr:  80.1, kast_pct: 72.3, hltv: 1.27 },
            MajorRow { rounds: 65, kills: 44, deaths: 36, swing:  1.23, adr:  63.8, kast_pct: 67.7, hltv: 1.03 },
            MajorRow { rounds: 65, kills: 39, deaths: 49, swing: -1.39, adr:  80.9, kast_pct: 73.8, hltv: 0.97 },
            MajorRow { rounds: 65, kills: 40, deaths: 46, swing: -0.17, adr:  60.2, kast_pct: 60.0, hltv: 0.91 },
            MajorRow { rounds: 65, kills: 38, deaths: 51, swing: -2.79, adr:  64.5, kast_pct: 64.6, hltv: 0.79 },
            // 2400794 SF2: 1win 0-2 FURIA (37r)
            MajorRow { rounds: 37, kills: 22, deaths: 24, swing:  1.24, adr:  65.7, kast_pct: 70.3, hltv: 0.98 },
            MajorRow { rounds: 37, kills: 24, deaths: 30, swing: -2.72, adr:  84.0, kast_pct: 62.2, hltv: 0.95 },
            MajorRow { rounds: 37, kills: 22, deaths: 27, swing: -4.86, adr:  70.8, kast_pct: 70.3, hltv: 0.85 },
            MajorRow { rounds: 37, kills: 20, deaths: 27, swing: -5.75, adr:  53.6, kast_pct: 62.2, hltv: 0.71 },
            MajorRow { rounds: 37, kills: 13, deaths: 30, swing: -4.61, adr:  43.4, kast_pct: 64.9, hltv: 0.65 },
            MajorRow { rounds: 37, kills: 28, deaths: 16, swing:  9.58, adr:  77.6, kast_pct: 81.1, hltv: 1.71 },
            MajorRow { rounds: 37, kills: 34, deaths: 16, swing:  5.97, adr:  76.6, kast_pct: 83.8, hltv: 1.43 },
            MajorRow { rounds: 37, kills: 25, deaths: 16, swing:  4.35, adr:  74.2, kast_pct: 86.5, hltv: 1.35 },
            MajorRow { rounds: 37, kills: 26, deaths: 25, swing: -0.49, adr:  85.9, kast_pct: 86.5, hltv: 1.15 },
            MajorRow { rounds: 37, kills: 22, deaths: 30, swing: -3.06, adr:  80.3, kast_pct: 62.2, hltv: 0.78 },
            // 2400793 SF1: G2 0-2 NAVI (39r)
            MajorRow { rounds: 39, kills: 23, deaths: 32, swing: -0.30, adr:  82.6, kast_pct: 66.7, hltv: 1.05 },
            MajorRow { rounds: 39, kills: 24, deaths: 29, swing:  3.38, adr:  61.7, kast_pct: 59.0, hltv: 1.03 },
            MajorRow { rounds: 39, kills: 25, deaths: 30, swing:  0.24, adr:  59.9, kast_pct: 59.0, hltv: 0.92 },
            MajorRow { rounds: 39, kills: 16, deaths: 34, swing: -7.46, adr:  63.0, kast_pct: 56.4, hltv: 0.53 },
            MajorRow { rounds: 39, kills: 12, deaths: 35, swing: -6.54, adr:  41.6, kast_pct: 51.3, hltv: 0.44 },
            MajorRow { rounds: 39, kills: 39, deaths: 24, swing:  4.92, adr: 101.2, kast_pct: 79.5, hltv: 1.59 },
            MajorRow { rounds: 39, kills: 44, deaths: 20, swing:  3.13, adr: 106.3, kast_pct: 84.6, hltv: 1.56 },
            MajorRow { rounds: 39, kills: 30, deaths: 19, swing:  3.15, adr:  74.3, kast_pct: 82.1, hltv: 1.27 },
            MajorRow { rounds: 39, kills: 28, deaths: 21, swing:  1.34, adr:  76.5, kast_pct: 87.2, hltv: 1.19 },
            MajorRow { rounds: 39, kills: 19, deaths: 18, swing: -1.85, adr:  61.6, kast_pct: 82.1, hltv: 0.94 },
            // 2400792 QF4: FURIA 2-1 Spirit (74r)
            MajorRow { rounds: 74, kills: 58, deaths: 42, swing:  3.27, adr:  75.7, kast_pct: 73.0, hltv: 1.29 },
            MajorRow { rounds: 74, kills: 53, deaths: 55, swing:  2.08, adr:  74.6, kast_pct: 66.2, hltv: 1.16 },
            MajorRow { rounds: 74, kills: 46, deaths: 51, swing:  0.15, adr:  71.0, kast_pct: 77.0, hltv: 1.07 },
            MajorRow { rounds: 74, kills: 49, deaths: 44, swing: -0.31, adr:  72.0, kast_pct: 77.0, hltv: 1.03 },
            MajorRow { rounds: 74, kills: 40, deaths: 58, swing: -2.30, adr:  68.3, kast_pct: 68.9, hltv: 0.79 },
            MajorRow { rounds: 74, kills: 59, deaths: 43, swing:  1.47, adr:  73.6, kast_pct: 73.0, hltv: 1.20 },
            MajorRow { rounds: 74, kills: 56, deaths: 47, swing:  0.64, adr:  77.7, kast_pct: 75.7, hltv: 1.13 },
            MajorRow { rounds: 74, kills: 51, deaths: 49, swing:  0.79, adr:  75.1, kast_pct: 73.0, hltv: 1.11 },
            MajorRow { rounds: 74, kills: 44, deaths: 54, swing: -1.58, adr:  73.0, kast_pct: 73.0, hltv: 0.95 },
            MajorRow { rounds: 74, kills: 38, deaths: 56, swing: -4.21, adr:  65.6, kast_pct: 67.6, hltv: 0.74 },
            // 2400789 QF1: G2 2-0 NIP (45r)
            MajorRow { rounds: 45, kills: 40, deaths: 27, swing:  5.10, adr:  90.1, kast_pct: 80.0, hltv: 1.54 },
            MajorRow { rounds: 45, kills: 33, deaths: 31, swing:  1.66, adr:  87.1, kast_pct: 77.8, hltv: 1.26 },
            MajorRow { rounds: 45, kills: 35, deaths: 31, swing:  0.57, adr:  79.8, kast_pct: 73.3, hltv: 1.16 },
            MajorRow { rounds: 45, kills: 31, deaths: 27, swing:  0.23, adr:  71.1, kast_pct: 84.4, hltv: 1.12 },
            MajorRow { rounds: 45, kills: 32, deaths: 34, swing: -1.31, adr:  77.0, kast_pct: 73.3, hltv: 1.02 },
            MajorRow { rounds: 45, kills: 36, deaths: 29, swing:  4.20, adr:  80.4, kast_pct: 68.9, hltv: 1.34 },
            MajorRow { rounds: 45, kills: 35, deaths: 33, swing:  0.04, adr:  83.3, kast_pct: 66.7, hltv: 1.00 },
            MajorRow { rounds: 45, kills: 26, deaths: 35, swing: -1.42, adr:  69.6, kast_pct: 71.1, hltv: 0.86 },
            MajorRow { rounds: 45, kills: 24, deaths: 36, swing: -4.22, adr:  65.3, kast_pct: 73.3, hltv: 0.85 },
            MajorRow { rounds: 45, kills: 25, deaths: 38, swing: -4.85, adr:  63.8, kast_pct: 60.0, hltv: 0.71 },
            // 2400788 R5: MOUZ 1-2 Spirit (59r)
            MajorRow { rounds: 59, kills: 51, deaths: 40, swing:  1.78, adr:  85.2, kast_pct: 72.9, hltv: 1.32 },
            MajorRow { rounds: 59, kills: 48, deaths: 43, swing:  1.39, adr:  96.8, kast_pct: 67.8, hltv: 1.31 },
            MajorRow { rounds: 59, kills: 26, deaths: 43, swing: -1.08, adr:  56.2, kast_pct: 64.4, hltv: 0.80 },
            MajorRow { rounds: 59, kills: 33, deaths: 49, swing: -3.79, adr:  58.7, kast_pct: 71.2, hltv: 0.75 },
            MajorRow { rounds: 59, kills: 24, deaths: 46, swing: -5.28, adr:  46.2, kast_pct: 57.6, hltv: 0.52 },
            MajorRow { rounds: 59, kills: 61, deaths: 38, swing:  2.47, adr: 111.0, kast_pct: 79.7, hltv: 1.56 },
            MajorRow { rounds: 59, kills: 44, deaths: 38, swing:  2.12, adr:  75.4, kast_pct: 72.9, hltv: 1.15 },
            MajorRow { rounds: 59, kills: 41, deaths: 34, swing:  0.61, adr:  65.0, kast_pct: 81.4, hltv: 1.15 },
            MajorRow { rounds: 59, kills: 41, deaths: 33, swing:  1.77, adr:  73.4, kast_pct: 83.1, hltv: 1.12 },
            MajorRow { rounds: 59, kills: 34, deaths: 39, swing:  0.01, adr:  68.9, kast_pct: 81.4, hltv: 1.02 },
            // 2400776 R3: FUT 2-1 Spirit (60r)
            MajorRow { rounds: 60, kills: 43, deaths: 35, swing:  3.61, adr:  74.0, kast_pct: 65.0, hltv: 1.37 },
            MajorRow { rounds: 60, kills: 48, deaths: 39, swing:  1.27, adr:  89.1, kast_pct: 70.0, hltv: 1.24 },
            MajorRow { rounds: 60, kills: 31, deaths: 33, swing:  0.87, adr:  60.5, kast_pct: 81.7, hltv: 1.03 },
            MajorRow { rounds: 60, kills: 31, deaths: 38, swing: -1.69, adr:  64.0, kast_pct: 68.3, hltv: 0.91 },
            MajorRow { rounds: 60, kills: 34, deaths: 47, swing: -2.09, adr:  63.4, kast_pct: 65.0, hltv: 0.86 },
            MajorRow { rounds: 60, kills: 41, deaths: 38, swing:  1.52, adr:  74.5, kast_pct: 71.7, hltv: 1.15 },
            MajorRow { rounds: 60, kills: 37, deaths: 36, swing:  0.98, adr:  76.6, kast_pct: 73.3, hltv: 1.09 },
            MajorRow { rounds: 60, kills: 39, deaths: 38, swing: -0.59, adr:  61.1, kast_pct: 78.3, hltv: 0.94 },
            MajorRow { rounds: 60, kills: 43, deaths: 39, swing: -1.41, adr:  74.7, kast_pct: 60.0, hltv: 0.94 },
            MajorRow { rounds: 60, kills: 32, deaths: 36, swing: -2.47, adr:  63.4, kast_pct: 63.3, hltv: 0.84 },
            // 2400773 R2: G2 2-1 Legacy (73r)
            MajorRow { rounds: 73, kills: 50, deaths: 44, swing:  4.27, adr:  76.2, kast_pct: 75.3, hltv: 1.31 },
            MajorRow { rounds: 73, kills: 51, deaths: 46, swing:  2.02, adr:  77.3, kast_pct: 71.2, hltv: 1.24 },
            MajorRow { rounds: 73, kills: 52, deaths: 49, swing:  2.56, adr:  74.0, kast_pct: 65.8, hltv: 1.21 },
            MajorRow { rounds: 73, kills: 47, deaths: 43, swing:  3.00, adr:  69.1, kast_pct: 68.5, hltv: 1.20 },
            MajorRow { rounds: 73, kills: 25, deaths: 49, swing: -5.72, adr:  51.1, kast_pct: 58.9, hltv: 0.60 },
            MajorRow { rounds: 73, kills: 57, deaths: 44, swing:  0.98, adr:  78.8, kast_pct: 82.2, hltv: 1.26 },
            MajorRow { rounds: 73, kills: 45, deaths: 44, swing: -0.51, adr:  69.8, kast_pct: 72.6, hltv: 0.99 },
            MajorRow { rounds: 73, kills: 43, deaths: 51, swing: -1.34, adr:  68.6, kast_pct: 69.9, hltv: 0.97 },
            MajorRow { rounds: 73, kills: 48, deaths: 42, swing: -0.73, adr:  72.5, kast_pct: 78.1, hltv: 0.96 },
            MajorRow { rounds: 73, kills: 35, deaths: 47, swing: -5.10, adr:  55.6, kast_pct: 61.6, hltv: 0.66 },
        ];

        let mut abs_sum = 0.0;
        let mut sq_sum = 0.0;
        let mut signed_sum = 0.0;
        let mut max_err = 0.0_f64;

        for row in ROWS {
            // Expected multi-kill counts from KPR using Binomial(5, KPR/5) * 1.25 clustering.
            let kpr = row.kills as f64 / row.rounds as f64;
            let p = (kpr / 5.0).clamp(0.0, 0.99);
            let q = 1.0 - p;
            let p2 = 10.0 * p.powi(2) * q.powi(3);
            let p3 = 10.0 * p.powi(3) * q.powi(2);
            let p4 = 5.0 * p.powi(4) * q;
            let p5 = p.powi(5);
            let scale = 1.25 * row.rounds as f64;
            let (pred, _) = compute_rating(RatingInput {
                rounds_played: row.rounds,
                kills: row.kills,
                deaths: row.deaths,
                damage: (row.adr * row.rounds as f64).round() as u32,
                kast_rounds: ((row.kast_pct / 100.0) * row.rounds as f64).round() as u32,
                multi_kills: MultiKillsRef {
                    k2: (p2 * scale).round() as u32,
                    k3: (p3 * scale).round() as u32,
                    k4: (p4 * scale).round() as u32,
                    k5: (p5 * scale).round() as u32,
                },
                round_swing_percent: row.swing,
            });
            let diff = pred - row.hltv;
            abs_sum += diff.abs();
            sq_sum += diff * diff;
            signed_sum += diff;
            max_err = max_err.max(diff.abs());
        }

        let n = ROWS.len() as f64;
        let mae = abs_sum / n;
        let rmse = (sq_sum / n).sqrt();
        let bias = signed_sum / n;

        assert!(mae <= 0.038, "90-row Major MAE {:.4} exceeded 0.038", mae);
        assert!(rmse <= 0.049, "90-row Major RMSE {:.4} exceeded 0.049", rmse);
        assert!(bias.abs() <= 0.010, "90-row Major bias {:+.4} exceeded ±0.010", bias);
        assert!(max_err <= 0.14, "90-row Major max error {:.2} exceeded 0.14", max_err);
    }

    #[test]
    fn carry_and_struggling_profiles_separate_cleanly() {
        let (carry, _) = compute_rating(RatingInput {
            rounds_played: 24,
            kills: 26,
            deaths: 13,
            damage: 2420,
            kast_rounds: 20,
            multi_kills: MultiKillsRef {
                k2: 4,
                k3: 2,
                k4: 1,
                k5: 0,
            },
            round_swing_percent: 4.5,
        });

        let (weak, _) = compute_rating(RatingInput {
            rounds_played: 24,
            kills: 9,
            deaths: 19,
            damage: 1220,
            kast_rounds: 13,
            multi_kills: MultiKillsRef {
                k2: 1,
                k3: 0,
                k4: 0,
                k5: 0,
            },
            round_swing_percent: -3.4,
        });

        assert!((1.40..=1.80).contains(&carry), "carry rating = {}", carry);
        assert!((0.50..=0.80).contains(&weak), "weak rating = {}", weak);
    }

    #[test]
    fn zero_rounds_returns_zero_without_nan() {
        let (rating, bd) = compute_rating(RatingInput {
            rounds_played: 0,
            kills: 0,
            deaths: 0,
            damage: 0,
            kast_rounds: 0,
            multi_kills: MultiKillsRef::default(),
            round_swing_percent: 0.0,
        });
        assert_eq!(rating, 0.0);
        assert_eq!(bd, RatingBreakdown::default());
    }
}
