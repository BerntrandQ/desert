//! Empirically calibrated CS2 win-probability model and economy classifier.
//!
//! # Methodology
//!
//! The Round Swing model estimates the CT side's instantaneous round win
//! probability `P(CT win | ct_alive, t_alive, bomb_planted, econ_diff_ratio)`
//! at every state transition in a round:
//!
//! 1. **Base state probabilities**: Two empirically calibrated `6 × 6` lookup
//!    tables (`0..=5` alive per side) for pre-plant and post-plant states.
//!    - Pre-plant `5v5` starts at `51.5%` CT (reflecting slight CT defender
//!      advantage in CS2 MR12), `5v4` is `73.0%` CT, `4v5` is `29.0%` CT,
//!      and `1v1` is `50.0%` CT.
//!    - Post-plant shifts probability strongly toward T: `5v5` drops to
//!      `34.0%` CT, `1v1` drops to `40.0%` CT, and even `Xv0` leaves a small
//!      defusal margin (`92.0%`–`97.0%` CT) until the defuse actually completes
//!      (`100%`) or the bomb explodes (`0%`).
//!    - Terminal elimination states resolve immediately: `0` CTs alive -> `0.0`,
//!      `0` Ts alive pre-plant -> `1.0`.
//!
//! 2. **Economy adjustment**: Equipment disparity shifts win probability in
//!    log-odds (logit) space so probabilities remain strictly within `(0, 1)`
//!    and monotonicity with respect to player counts and bomb plant is
//!    preserved across all economy levels. Calibrated against CS2 pro economy
//!    win rates and PGL Major Singapore 2026 Round Swing team totals: at `5v5`,
//!    a full buy vs. full eco (`$25k` vs `$4k`) shifts to `~78%` win probability
//!    and a full buy vs. force buy (`$25k` vs `$12k`) shifts to `~66%`, tapering
//!    linearly as players die and weapons change hands.

/// Pre-plant CT win probability lookup table indexed by `[ct_alive][t_alive]`.
///
/// Indices are `0..=5`.
const PRE_PLANT_CT_PROB: [[f64; 6]; 6] = [
    // t = 0,     1,     2,     3,     4,     5
    [0.500, 0.000, 0.000, 0.000, 0.000, 0.000], // ct = 0
    [1.000, 0.500, 0.220, 0.085, 0.030, 0.012], // ct = 1
    [1.000, 0.790, 0.505, 0.255, 0.110, 0.045], // ct = 2
    [1.000, 0.925, 0.765, 0.510, 0.275, 0.130], // ct = 3
    [1.000, 0.975, 0.900, 0.745, 0.515, 0.290], // ct = 4
    [1.000, 0.990, 0.960, 0.885, 0.730, 0.515], // ct = 5
];

/// Post-plant CT win probability lookup table indexed by `[ct_alive][t_alive]`.
///
/// Indices are `0..=5`. When `t_alive == 0` and `ct_alive >= 1`, CTs still need
/// to complete the defuse before detonation; completing the defuse transitions
/// the round to `1.0` and attributes the closing swing to the defuser.
const POST_PLANT_CT_PROB: [[f64; 6]; 6] = [
    // t = 0,     1,     2,     3,     4,     5
    [0.000, 0.000, 0.000, 0.000, 0.000, 0.000], // ct = 0
    [0.935, 0.400, 0.155, 0.055, 0.020, 0.008], // ct = 1
    [0.955, 0.660, 0.380, 0.165, 0.065, 0.025], // ct = 2
    [0.970, 0.825, 0.610, 0.365, 0.170, 0.075], // ct = 3
    [0.980, 0.920, 0.785, 0.580, 0.350, 0.175], // ct = 4
    [0.986, 0.955, 0.895, 0.760, 0.560, 0.340], // ct = 5
];

/// Maximum logit shift from full economy advantage (`±1.0` ratio at `5v5`).
/// Calibrated so a `$25k` full buy vs. `$4k` eco (`ratio = 0.724`) yields `~78%`
/// win probability and a `$25k` vs. `$12k` force (`ratio = 0.351`) yields `~66%`,
/// while strictly preserving player-count monotonicity across all alive states.
const MAX_ECON_LOGIT_SHIFT: f64 = 1.70;

/// Computes normalized CT vs T economy difference ratio in `[-1.0, 1.0]`.
///
/// Positive values favor CT; negative values favor T.
pub fn compute_econ_diff_ratio(ct_equip_value: u32, t_equip_value: u32) -> f64 {
    let ct = ct_equip_value as f64;
    let t = t_equip_value as f64;
    let total = (ct + t).max(1000.0);
    ((ct - t) / total).clamp(-1.0, 1.0)
}

/// Computes the instantaneous CT win probability in `[0.0, 1.0]`.
///
/// - `ct_alive`, `t_alive`: players alive on each side (clamped to `0..=5`).
/// - `bomb_planted`: whether C4 is currently planted.
/// - `econ_diff_ratio`: normalized equipment advantage `(ct - t) / max(ct + t, 1000)`
///   clamped to `[-1.0, 1.0]`.
pub fn ct_win_prob(ct_alive: u8, t_alive: u8, bomb_planted: bool, econ_diff_ratio: f64) -> f64 {
    let ct = ct_alive.min(5) as usize;
    let t = t_alive.min(5) as usize;

    // Terminal alive states: no uncertainty remaining from player counts.
    if ct == 0 && t > 0 {
        return 0.0;
    }
    if t == 0 && ct > 0 && !bomb_planted {
        return 1.0;
    }
    if ct == 0 && t == 0 {
        return if bomb_planted { 0.0 } else { 0.5 };
    }

    let base = if bomb_planted {
        POST_PLANT_CT_PROB[ct][t]
    } else {
        PRE_PLANT_CT_PROB[ct][t]
    };

    // Once all Ts are eliminated post-plant, defusal depends on timer/kit rather
    // than rifle disparity, so skip economy adjustment.
    if bomb_planted && t == 0 {
        return base;
    }

    let ratio = if econ_diff_ratio.is_finite() {
        econ_diff_ratio.clamp(-1.0, 1.0)
    } else {
        0.0
    };

    if ratio.abs() < 1e-9 {
        return base;
    }

    // Taper economy impact smoothly as players die (full impact at 5v5 = 10 alive).
    let alive_factor = ((ct + t) as f64 / 10.0).clamp(0.1, 1.0);
    let logit_base = (base / (1.0 - base)).ln();
    let adjusted_logit = logit_base + ratio * MAX_ECON_LOGIT_SHIFT * alive_factor;
    let adjusted = 1.0 / (1.0 + (-adjusted_logit).exp());

    adjusted.clamp(0.002, 0.998)
}

/// Classifies a team's buy tier for a round into `"pistol"`, `"eco"`, `"force"`,
/// or `"full"` based on CS2 MR12 round number and total team equipment value.
pub fn classify_buy_type(round_number: u32, equip_value: u32) -> &'static str {
    if (round_number == 1 || round_number == 13) && equip_value <= 6500 {
        return "pistol";
    }
    if equip_value < 7_500 {
        "eco"
    } else if equip_value < 18_500 {
        "force"
    } else {
        "full"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terminal_states_resolve_to_zero_or_one() {
        for alive in 1..=5 {
            assert_eq!(ct_win_prob(0, alive, false, 0.0), 0.0);
            assert_eq!(ct_win_prob(0, alive, true, 0.0), 0.0);
            assert_eq!(ct_win_prob(0, alive, false, 1.0), 0.0);
            assert_eq!(ct_win_prob(alive, 0, false, 0.0), 1.0);
            assert_eq!(ct_win_prob(alive, 0, false, -1.0), 1.0);
        }
    }

    #[test]
    fn win_prob_is_strictly_monotonic_in_alive_counts() {
        for &bomb_planted in &[false, true] {
            for &econ in &[-1.0, -0.5, 0.0, 0.5, 1.0] {
                // Adding a CT strictly increases CT win prob whenever >= 1 T is alive
                // (or post-plant with 0 Ts alive).
                for t in 1..=5 {
                    for ct in 0..5 {
                        let p_less = ct_win_prob(ct, t, bomb_planted, econ);
                        let p_more = ct_win_prob(ct + 1, t, bomb_planted, econ);
                        assert!(
                            p_more > p_less,
                            "expected ct_win_prob({}, {}, {}, {}) > ct_win_prob({}, {}, {}, {}): {} <= {}",
                            ct + 1, t, bomb_planted, econ, ct, t, bomb_planted, econ, p_more, p_less
                        );
                    }
                }
                // Adding a T strictly decreases CT win prob whenever >= 1 CT is alive.
                for ct in 1..=5 {
                    for t in 0..5 {
                        let p_less_t = ct_win_prob(ct, t, bomb_planted, econ);
                        let p_more_t = ct_win_prob(ct, t + 1, bomb_planted, econ);
                        assert!(
                            p_more_t < p_less_t,
                            "expected ct_win_prob({}, {}, {}, {}) < ct_win_prob({}, {}, {}, {}): {} >= {}",
                            ct, t + 1, bomb_planted, econ, ct, t, bomb_planted, econ, p_more_t, p_less_t
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn bomb_plant_always_helps_t_side() {
        for &econ in &[-1.0, -0.4, 0.0, 0.4, 1.0] {
            for ct in 1..=5 {
                for t in 0..=5 {
                    let pre = ct_win_prob(ct, t, false, econ);
                    let post = ct_win_prob(ct, t, true, econ);
                    assert!(
                        post < pre,
                        "expected post-plant < pre-plant for {}v{} econ={}: {} >= {}",
                        ct, t, econ, post, pre
                    );
                }
            }
        }
    }

    #[test]
    fn economy_adjustment_is_bounded_and_directional() {
        let even = ct_win_prob(5, 5, false, 0.0);
        let ct_rich = ct_win_prob(5, 5, false, 1.0);
        let t_rich = ct_win_prob(5, 5, false, -1.0);

        assert!((even - 0.515).abs() < 1e-6);
        assert!(ct_rich > even);
        assert!(t_rich < even);
        assert!(ct_rich - even <= 0.36);
        assert!(even - t_rich <= 0.36);

        // Full buy ($25k) vs full eco ($4k) should sit around 75%–82% win probability.
        let full_vs_eco = ct_win_prob(5, 5, false, compute_econ_diff_ratio(25_000, 4_000));
        assert!(
            (0.75..=0.82).contains(&full_vs_eco),
            "full buy vs eco was {:.4}",
            full_vs_eco
        );

        // Full buy ($25k) vs force buy ($12k) should sit around 62%–70%.
        let full_vs_force = ct_win_prob(5, 5, false, compute_econ_diff_ratio(25_000, 12_000));
        assert!(
            (0.62..=0.70).contains(&full_vs_force),
            "full buy vs force was {:.4}",
            full_vs_force
        );

        // Economy influence tapers substantially in late-round 1v1 compared to 5v5.
        let shift_5v5 = ct_win_prob(5, 5, false, 1.0) - ct_win_prob(5, 5, false, 0.0);
        let shift_1v1 = ct_win_prob(1, 1, false, 1.0) - ct_win_prob(1, 1, false, 0.0);
        assert!(shift_5v5 > shift_1v1 * 3.0);
    }

    #[test]
    fn buy_type_classification_matches_cs2_tiers() {
        assert_eq!(classify_buy_type(1, 4200), "pistol");
        assert_eq!(classify_buy_type(13, 4500), "pistol");
        assert_eq!(classify_buy_type(2, 4200), "eco");
        assert_eq!(classify_buy_type(3, 12500), "force");
        assert_eq!(classify_buy_type(4, 24800), "full");
    }
}
