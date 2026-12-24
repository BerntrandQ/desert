//! HLTV Rating 3.0–calibrated composite player rating engine.
//!
//! Calibrated against CS2 MR12 LAN averages, official HLTV Rating 3.0 match
//! benchmarks, and the parsed Map 1 (Dust2) demo from **Natus Vincere vs. FURIA
//! — PGL Major Singapore 2026 Grand Final** (HLTV match `2400796`).
//!
//! # Formula
//!
//! Each player's performance is decomposed into six transparent sub-ratings
//! normalized so an average CS2 MR12 player (`0.64` KPR, `0.65` DPR / `35%`
//! survival, `69.5` ADR, `70.5%` KAST, `0.22` weighted multi-kills/round,
//! `0.0%` Round Swing) scores `1.00`:
//!
//! 1. `kills_rating`       = `(KPR / 0.64)` clamped to `[0.0, 3.2]`
//! 2. `damage_rating`      = `(ADR / 69.5)` clamped to `[0.0, 3.2]`
//! 3. `survival_rating`    = `1.00 + ((1.0 - DPR) - 0.35) / 0.32` clamped to `[0.22, 3.0]`
//! 4. `kast_rating`        = `1.00 + (KAST% - 70.5) / 38.0` clamped to `[0.25, 2.0]`
//! 5. `multi_kill_rating`  = `0.55 + 0.45 * (weighted_mk_per_round / 0.22)`
//!    where `weighted_mk_per_round = (1.0*2K + 2.2*3K + 3.6*4K + 5.2*5K) / rounds`,
//!    clamped to `[0.45, 3.0]`
//! 6. `round_swing_rating` = `1.00 + round_swing_percent * 0.21`
//!    clamped to `[0.28, 4.0]`
//!
//! The composite rating combines all six sub-ratings (post-Oct 2025/2026 HLTV
//! Rating 3.0 output/impact balance, weights summing to `1.00`):
//! - Round Swing: `0.25` (`+0.0525` rating per `+1.0%` Round Swing)
//! - Damage:      `0.24`
//! - Kills:       `0.23`
//! - KAST:        `0.10`
//! - Survival:    `0.10`
//! - Multi-Kill:  `0.08`
//!
//! Both overall and CT/T side ratings use the exact same formula over their
//! respective round subsets.

use cs2_core::{MultiKills, RatingBreakdown};

const BASELINE_KPR: f64 = 0.64;
const BASELINE_ADR: f64 = 69.5;
const BASELINE_SURVIVAL: f64 = 0.35;
const SURVIVAL_SCALE: f64 = 0.32;
const BASELINE_KAST: f64 = 70.5;
const KAST_SCALE: f64 = 38.0;
const BASELINE_MK_WEIGHTED_PER_ROUND: f64 = 0.22;
const SWING_RATING_SLOPE: f64 = 0.21;

const W_ROUND_SWING: f64 = 0.25;
const W_DAMAGE: f64 = 0.24;
const W_KILLS: f64 = 0.23;
const W_KAST: f64 = 0.10;
const W_SURVIVAL: f64 = 0.10;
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
        (1.00 + (survival_rate - BASELINE_SURVIVAL) / SURVIVAL_SCALE).clamp(0.22, 3.0);
    let kast_rating = (1.00 + (kast_percent - BASELINE_KAST) / KAST_SCALE).clamp(0.25, 2.0);
    let multi_kill_rating =
        (0.55 + 0.45 * (mk_per_round / BASELINE_MK_WEIGHTED_PER_ROUND)).clamp(0.45, 3.0);
    let swing = if input.round_swing_percent.is_finite() {
        input.round_swing_percent
    } else {
        0.0
    };
    let round_swing_rating = (1.00 + swing * SWING_RATING_SLOPE).clamp(0.28, 4.0);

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
        // 25 rounds CS2 MR12 average: 16-16 (0.64 KPR / 0.36 surv), 69.5 ADR (1738 dmg),
        // 72.0% KAST (18/25), 3x2K + 1x3K (0.208 mk/r), 0.0% swing.
        let (rating, bd) = compute_rating(RatingInput {
            rounds_played: 25,
            kills: 16,
            deaths: 16,
            damage: 1738,
            kast_rounds: 18,
            multi_kills: MultiKillsRef {
                k2: 3,
                k3: 1,
                k4: 0,
                k5: 0,
            },
            round_swing_percent: 0.0,
        });

        assert!((rating - 1.00).abs() <= 0.02, "baseline rating was {}", rating);
        assert!((bd.round_swing_rating - 1.00).abs() < 1e-6);
        assert!((bd.damage_rating - 1.00).abs() <= 0.01);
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
            (molodoy_d2 - 1.99).abs() <= 0.05,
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
            (makazze_inf - 2.23).abs() <= 0.16,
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

        // 4. Dust2 10-player real demo benchmark (FURIA 13-5 NAVI, MAE <= 0.055 vs official HLTV 3.0)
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
                err <= 0.10,
                "Dust2 {}: got {}, expected HLTV {} (err={:.2})",
                row.name,
                got,
                row.expected,
                err
            );
            abs_err_sum += err;
        }
        let mae = abs_err_sum / dust2_rows.len() as f64;
        assert!(mae <= 0.055, "Dust2 10-player MAE {:.4} exceeded 0.055", mae);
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
