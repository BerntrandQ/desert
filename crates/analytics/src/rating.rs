//! HLTV Rating 3.0 / 2.1 inspired composite player rating engine.
//!
//! # Formula
//!
//! Each player's performance is decomposed into six transparent sub-ratings
//! normalized so an average CS2 competitive player scores `1.00`:
//!
//! 1. `kills_rating`      = `(KPR / 0.68)` clamped to `[0.0, 2.5]`
//! 2. `damage_rating`     = `(ADR / 74.0)` clamped to `[0.0, 2.5]`
//! 3. `survival_rating`   = `((1.0 - DPR) / 0.32)` clamped to `[0.0, 2.5]`
//! 4. `kast_rating`       = `(KAST% / 70.0)` clamped to `[0.0, 2.0]`
//! 5. `multi_kill_rating` = `0.55 + 0.45 * (weighted_mk_per_round / 0.24)`
//!    where `weighted_mk_per_round = (1.0*2K + 2.2*3K + 3.6*4K + 5.2*5K) / rounds`,
//!    clamped to `[0.45, 2.5]`
//! 6. `round_swing_rating` = `1.00 + round_swing_percent * 0.09`
//!    clamped to `[0.20, 2.5]`
//!
//! The composite rating combines all six sub-ratings with weights summing to `1.00`:
//! - Round Swing: `0.26`
//! - Kills:       `0.22`
//! - Damage:      `0.20`
//! - KAST:        `0.14`
//! - Survival:    `0.10`
//! - Multi-Kill:  `0.08`
//!
//! This calibration places average performances near `1.00`, strong carries in
//! `1.25–1.55`, and quiet games in `0.60–0.85`. Both overall and CT/T side
//! ratings use the exact same formula over their respective round subsets.

use cs2_core::{MultiKills, RatingBreakdown};

const BASELINE_KPR: f64 = 0.68;
const BASELINE_ADR: f64 = 74.0;
const BASELINE_SURVIVAL: f64 = 0.32;
const BASELINE_KAST: f64 = 70.0;
const BASELINE_MK_WEIGHTED_PER_ROUND: f64 = 0.24;
const SWING_RATING_SLOPE: f64 = 0.09;

const W_ROUND_SWING: f64 = 0.26;
const W_KILLS: f64 = 0.22;
const W_DAMAGE: f64 = 0.20;
const W_KAST: f64 = 0.14;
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

    let kills_rating = (kpr / BASELINE_KPR).clamp(0.0, 2.5);
    let damage_rating = (adr / BASELINE_ADR).clamp(0.0, 2.5);
    let survival_rating = (survival_rate / BASELINE_SURVIVAL).clamp(0.0, 2.5);
    let kast_rating = (kast_percent / BASELINE_KAST).clamp(0.0, 2.0);
    let multi_kill_rating =
        (0.55 + 0.45 * (mk_per_round / BASELINE_MK_WEIGHTED_PER_ROUND)).clamp(0.45, 2.5);
    let swing = if input.round_swing_percent.is_finite() {
        input.round_swing_percent
    } else {
        0.0
    };
    let round_swing_rating = (1.00 + swing * SWING_RATING_SLOPE).clamp(0.20, 2.5);

    let composite = W_ROUND_SWING * round_swing_rating
        + W_KILLS * kills_rating
        + W_DAMAGE * damage_rating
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
        // 24 rounds: ~16.3 kills, ~16.3 deaths, 1776 dmg (74 ADR), 17 KAST (70.8%),
        // 3x2K + 1x3K + 0.0% swing.
        let (rating, bd) = compute_rating(RatingInput {
            rounds_played: 24,
            kills: 16,
            deaths: 16,
            damage: 1776,
            kast_rounds: 17,
            multi_kills: MultiKillsRef {
                k2: 3,
                k3: 1,
                k4: 0,
                k5: 0,
            },
            round_swing_percent: 0.0,
        });

        assert!((rating - 1.00).abs() <= 0.04, "baseline rating was {}", rating);
        assert!((bd.round_swing_rating - 1.00).abs() < 1e-6);
        assert!((bd.damage_rating - 1.00).abs() < 1e-6);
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

        assert!((1.25..=1.65).contains(&carry), "carry rating = {}", carry);
        assert!((0.55..=0.85).contains(&weak), "weak rating = {}", weak);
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
