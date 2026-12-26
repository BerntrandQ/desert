//! CS2 Aim & Mechanical Accuracy Telemetry Engine.
//!
//! Computes per-player [`PlayerAimStats`] from normalized firearm shots,
//! hitgroup-tagged enemy damages, kills, and enemy spotting rising edges:
//!
//! - **Time to Damage (`avg_time_to_damage_ms`)**: 10%-trimmed mean elapsed
//!   milliseconds between an attacker spotting an enemy (`ParsedSpottedEvent`,
//!   anchored at or before the opening shot of the hitting burst and coalescing
//!   `< 1500ms` cover/radar-mask flickers) and landing the first firearm hit of
//!   that engagement, filtered to `[200ms, 3500ms]` to exclude blind wallbangs,
//!   smoke spam, prefires, late radar-spot artifacts, and stale cross-map spots.
//!   Returns `None` when no spotting telemetry is available.
//! - **Time to Kill (`avg_time_to_kill_ms`)**: 10%-trimmed mean elapsed
//!   milliseconds from the same enemy-spotted engagement start to the fatal
//!   firearm kill tick (so instant 1-taps / AWP kills record their full
//!   spotted-to-kill latency while multi-hit sprays properly lift the average
//!   instead of being erased by a median collapse).
//! - **Shot Accuracy %**, **Head Accuracy %**, **Headshot Kill %**,
//!   **First-Bullet Accuracy %**, **Counter-Strafe %** (CS2 34% accurate
//!   movement-speed rule + grounded check), **Avg Damage per Shot**, and
//!   **Hitgroup Breakdown** (`head`, `chest`, `stomach`, `arms`, `legs`).

use std::collections::HashMap;

use cs2_core::{Hitgroup, HitgroupBreakdown, ParsedMatch, PlayerAimStats, TeamId};

use crate::rating::round2;

/// Maximum gap (ms) between consecutive hits on the same target to remain inside
/// the same combat engagement.
const ENGAGEMENT_GAP_MS: f64 = 2500.0;

/// Minimum spotted-to-damage interval (ms) retained in TTD/TTK (filters prefires,
/// blind wallbang/smoke hits, and late server radar-spot bit updates below human
/// visual reaction + input pipeline latency).
const MIN_TTD_MS: f64 = 200.0;

/// Maximum spotted-to-damage interval (ms) retained in TTD/TTK (filters stale
/// cross-map spots and extreme trigger-discipline holds without truncating long
/// duels or missed-first-burst recoveries).
const MAX_TTD_MS: f64 = 3500.0;

/// Coalescing window (ms) for consecutive spotted rising edges on the same
/// target so brief cover strafes and radar-mask flickers do not reset the timer.
const SPOT_DEBOUNCE_MS: f64 = 1500.0;

/// Maximum span (ms) tracked from engagement spot to kill tick for Time to Kill.
const MAX_TTK_MS: f64 = 5000.0;

/// Minimum pause (ms) between firearm shots to treat the next shot as a fresh
/// burst-opening ("first bullet") attempt.
const BURST_RESET_MS: f64 = 450.0;

/// Compact player descriptor shared between `stats` and `aim` engines.
#[derive(Debug, Clone, Copy)]
pub(crate) struct PlayerRef<'a> {
    pub steam_id: &'a str,
    pub name: &'a str,
    pub team: TeamId,
}

/// Zero-allocation ASCII case-insensitive substring check.
#[inline]
pub(crate) fn contains_ascii_ignore_case(haystack: &str, needle: &str) -> bool {
    let h = haystack.as_bytes();
    let n = needle.as_bytes();
    if n.is_empty() {
        return true;
    }
    if n.len() > h.len() {
        return false;
    }
    h.windows(n.len()).any(|w| w.eq_ignore_ascii_case(n))
}

/// Returns `true` if `weapon` corresponds to CS2 utility / grenade damage.
#[inline]
pub fn is_utility_weapon(weapon: &str) -> bool {
    contains_ascii_ignore_case(weapon, "hegrenade")
        || contains_ascii_ignore_case(weapon, "inferno")
        || contains_ascii_ignore_case(weapon, "molotov")
        || contains_ascii_ignore_case(weapon, "incgrenade")
        || contains_ascii_ignore_case(weapon, "flashbang")
        || contains_ascii_ignore_case(weapon, "smokegrenade")
        || contains_ascii_ignore_case(weapon, "decoy")
}

/// Returns `true` if `weapon` is a firearm (excludes utility, knives, C4, and world).
#[inline]
pub fn is_firearm_weapon(weapon: &str) -> bool {
    let w = weapon.trim();
    if w.is_empty() || is_utility_weapon(w) {
        return false;
    }
    !(contains_ascii_ignore_case(w, "knife")
        || contains_ascii_ignore_case(w, "bayonet")
        || contains_ascii_ignore_case(w, "taser")
        || contains_ascii_ignore_case(w, "c4")
        || contains_ascii_ignore_case(w, "world")
        || contains_ascii_ignore_case(w, "trigger_hurt")
        || contains_ascii_ignore_case(w, "planted_c4")
        || contains_ascii_ignore_case(w, "prop_"))
}

/// CS2 accurate movement speed threshold (Hammer units/sec, ~34% of weapon max speed).
#[inline]
fn weapon_counter_strafe_threshold(weapon: &str) -> f32 {
    if contains_ascii_ignore_case(weapon, "awp")
        || contains_ascii_ignore_case(weapon, "scar20")
        || contains_ascii_ignore_case(weapon, "g3sg1")
    {
        68.0
    } else if contains_ascii_ignore_case(weapon, "ak47")
        || contains_ascii_ignore_case(weapon, "m4a1")
        || contains_ascii_ignore_case(weapon, "m4a4")
        || contains_ascii_ignore_case(weapon, "galil")
        || contains_ascii_ignore_case(weapon, "famas")
        || contains_ascii_ignore_case(weapon, "aug")
        || contains_ascii_ignore_case(weapon, "sg556")
        || contains_ascii_ignore_case(weapon, "ssg08")
    {
        75.0
    } else if contains_ascii_ignore_case(weapon, "usp")
        || contains_ascii_ignore_case(weapon, "hkp2000")
        || contains_ascii_ignore_case(weapon, "glock")
        || contains_ascii_ignore_case(weapon, "deagle")
        || contains_ascii_ignore_case(weapon, "p250")
        || contains_ascii_ignore_case(weapon, "fiveseven")
        || contains_ascii_ignore_case(weapon, "tec9")
        || contains_ascii_ignore_case(weapon, "cz75")
        || contains_ascii_ignore_case(weapon, "elite")
        || contains_ascii_ignore_case(weapon, "revolver")
    {
        80.0
    } else {
        // SMGs, shotguns, and heavy weapons have slightly higher accurate move speed.
        85.0
    }
}

#[inline]
fn round1(v: f64) -> f64 {
    if !v.is_finite() {
        return 0.0;
    }
    (v * 10.0).round() / 10.0
}

/// Per-player match-wide aim accumulator indexed by `player_idx`.
#[derive(Debug, Default)]
struct AimAccum {
    shots_fired: u32,
    shots_hit_ticks: u32,
    shots_with_velocity: u32,
    counter_strafed_shots: u32,
    burst_opening_shots: u32,
    burst_opening_hits: u32,
    firearm_damage: u32,
    total_kills: u32,
    headshot_kills: u32,
    hitgroups: HitgroupBreakdown,
    spotted_ttd_ms: Vec<f64>,
    ttk_ms: Vec<f64>,
}

/// Computes [`PlayerAimStats`] for every player in `roster` using O(1) indexed
/// player arrays and reused per-round scratch buffers.
pub(crate) fn compute_aim_stats(
    parsed: &ParsedMatch,
    roster: &[PlayerRef<'_>],
    id_to_idx: &HashMap<String, usize>,
) -> Vec<PlayerAimStats> {
    let n_players = roster.len();
    if n_players == 0 {
        return Vec::new();
    }

    let tickrate = if parsed.tickrate.is_finite() && parsed.tickrate > 0.0 {
        parsed.tickrate
    } else {
        64.0
    };
    let ms_per_tick = 1000.0 / tickrate;
    let engagement_gap_ticks = ((ENGAGEMENT_GAP_MS / 1000.0) * tickrate).round() as i32;
    let max_ttd_ticks = ((MAX_TTD_MS / 1000.0) * tickrate).round() as i32;
    let spot_debounce_ticks = ((SPOT_DEBOUNCE_MS / 1000.0) * tickrate).round() as i32;
    let max_ttk_ticks = ((MAX_TTK_MS / 1000.0) * tickrate).round() as i32;
    let burst_reset_ticks = ((BURST_RESET_MS / 1000.0) * tickrate).round() as i32;

    let mut accums: Vec<AimAccum> = (0..n_players)
        .map(|_| AimAccum {
            spotted_ttd_ms: Vec::with_capacity(parsed.rounds.len()),
            ttk_ms: Vec::with_capacity(parsed.rounds.len()),
            ..AimAccum::default()
        })
        .collect();

    // Reusable per-round scratch buffers to avoid repeated heap allocations.
    let mut victim_hp: Vec<i32> = vec![100; n_players];
    let mut victim_died: Vec<bool> = vec![false; n_players];
    let mut shot_ticks_by_player: Vec<Vec<i32>> = vec![Vec::new(); n_players];
    let mut hit_ticks_by_player: Vec<Vec<i32>> = vec![Vec::new(); n_players];
    let mut pair_dmg_ticks: HashMap<(usize, usize), Vec<i32>> = HashMap::with_capacity(32);
    let mut pair_spot_ticks: HashMap<(usize, usize), Vec<i32>> = HashMap::with_capacity(32);
    let mut sorted_damages: Vec<&cs2_core::ParsedDamage> = Vec::new();
    let mut sorted_kills: Vec<&cs2_core::ParsedKill> = Vec::new();

    for round in &parsed.rounds {
        victim_hp.fill(100);
        victim_died.fill(false);
        for v in &mut shot_ticks_by_player {
            v.clear();
        }
        for v in &mut hit_ticks_by_player {
            v.clear();
        }
        pair_dmg_ticks.clear();
        pair_spot_ticks.clear();

        // 1. Process firearm shots (shots_fired, counter-strafing, burst tracking).
        for shot in &round.shots {
            if !is_firearm_weapon(&shot.weapon) {
                continue;
            }
            let Some(&p_idx) = id_to_idx.get(shot.player_steam_id.as_str()) else {
                continue;
            };
            let acc = &mut accums[p_idx];
            acc.shots_fired += 1;
            shot_ticks_by_player[p_idx].push(shot.tick);

            if let Some(vel) = shot.velocity_2d {
                if vel.is_finite() && vel >= 0.0 {
                    acc.shots_with_velocity += 1;
                    let threshold = weapon_counter_strafe_threshold(&shot.weapon);
                    if vel <= threshold && shot.on_ground.unwrap_or(true) {
                        acc.counter_strafed_shots += 1;
                    }
                }
            }
        }
        for ticks in &mut shot_ticks_by_player {
            ticks.sort_unstable();
        }

        // 2. Index enemy spotting rising edges by (spotter_idx, spotted_idx).
        for sp in &round.spotted_events {
            let (Some(&spotter_idx), Some(&spotted_idx)) = (
                id_to_idx.get(sp.spotter_steam_id.as_str()),
                id_to_idx.get(sp.spotted_steam_id.as_str()),
            ) else {
                continue;
            };
            if spotter_idx == spotted_idx {
                continue;
            }
            pair_spot_ticks
                .entry((spotter_idx, spotted_idx))
                .or_default()
                .push(sp.tick);
        }
        for ticks in pair_spot_ticks.values_mut() {
            ticks.sort_unstable();
            ticks.dedup();
        }

        // 3. Process enemy firearm damages in chronological order (HP-capped, hitgroups, hit ticks).
        sorted_damages.clear();
        sorted_damages.extend(round.damages.iter());
        sorted_damages.sort_by_key(|d| d.tick);

        for dmg in &sorted_damages {
            let Some(att_id) = dmg.attacker_steam_id.as_deref().filter(|s| !s.is_empty()) else {
                continue;
            };
            if att_id == dmg.victim_steam_id || dmg.attacker_side == Some(dmg.victim_side) {
                continue;
            }
            if dmg.dmg_health <= 0 {
                continue;
            }
            let (Some(&att_idx), Some(&vic_idx)) = (
                id_to_idx.get(att_id),
                id_to_idx.get(dmg.victim_steam_id.as_str()),
            ) else {
                continue;
            };
            if att_idx == vic_idx {
                continue;
            }

            let hp = &mut victim_hp[vic_idx];
            let effective = dmg.dmg_health.min(*hp).max(0);
            *hp -= effective;
            if effective == 0 {
                continue;
            }

            if !is_firearm_weapon(&dmg.weapon) {
                continue;
            }

            let acc = &mut accums[att_idx];
            acc.firearm_damage += effective as u32;
            match dmg.hitgroup {
                Hitgroup::Head | Hitgroup::Neck => acc.hitgroups.head += 1,
                Hitgroup::Chest => acc.hitgroups.chest += 1,
                Hitgroup::Stomach => acc.hitgroups.stomach += 1,
                Hitgroup::LeftArm | Hitgroup::RightArm => acc.hitgroups.arms += 1,
                Hitgroup::LeftLeg | Hitgroup::RightLeg => acc.hitgroups.legs += 1,
                Hitgroup::Generic => {}
            }

            hit_ticks_by_player[att_idx].push(dmg.tick);
            pair_dmg_ticks
                .entry((att_idx, vic_idx))
                .or_default()
                .push(dmg.tick);
        }

        // 4. Deduplicate per-player hit ticks and evaluate unique shots_hit & first-bullet accuracy.
        for p_idx in 0..n_players {
            let hits = &mut hit_ticks_by_player[p_idx];
            hits.sort_unstable();
            hits.dedup();
            accums[p_idx].shots_hit_ticks += hits.len() as u32;

            let shots = &shot_ticks_by_player[p_idx];
            if shots.is_empty() {
                continue;
            }
            let mut prev_tick: Option<i32> = None;
            for &s_tick in shots {
                let is_burst_opening = match prev_tick {
                    None => true,
                    Some(prev) => s_tick.saturating_sub(prev) >= burst_reset_ticks,
                };
                prev_tick = Some(s_tick);
                if is_burst_opening {
                    accums[p_idx].burst_opening_shots += 1;
                    if hit_matches_shot_tick(hits, s_tick) {
                        accums[p_idx].burst_opening_hits += 1;
                    }
                }
            }
        }

        // 5. Compute Time to Damage (TTD) per engagement for each (attacker, victim) pair.
        for (&(att_idx, vic_idx), dmg_ticks) in &pair_dmg_ticks {
            let Some(spots) = pair_spot_ticks.get(&(att_idx, vic_idx)) else {
                continue;
            };
            let att_shots = &shot_ticks_by_player[att_idx];

            let mut prev_eng_end_tick: Option<i32> = None;
            let mut idx = 0;
            while idx < dmg_ticks.len() {
                let first_dmg_tick = dmg_ticks[idx];
                let mut end_idx = idx;
                while end_idx + 1 < dmg_ticks.len()
                    && dmg_ticks[end_idx + 1].saturating_sub(dmg_ticks[end_idx])
                        <= engagement_gap_ticks
                {
                    end_idx += 1;
                }
                let eng_end_tick = dmg_ticks[end_idx];

                let anchor_tick = find_burst_start_tick(
                    att_shots,
                    first_dmg_tick,
                    burst_reset_ticks,
                    max_ttd_ticks,
                );

                if let Some(spot_tick) = find_engagement_spot_tick(
                    spots,
                    anchor_tick,
                    first_dmg_tick,
                    prev_eng_end_tick,
                    spot_debounce_ticks,
                    max_ttd_ticks,
                ) {
                    let delta_ms =
                        f64::from(first_dmg_tick.saturating_sub(spot_tick)) * ms_per_tick;
                    if (MIN_TTD_MS..=MAX_TTD_MS).contains(&delta_ms) {
                        accums[att_idx].spotted_ttd_ms.push(delta_ms);
                    }
                }

                prev_eng_end_tick = Some(eng_end_tick);
                idx = end_idx + 1;
            }
        }

        // 6. Process enemy kills for HS Kill % and Time to Kill (TTK: spotted -> kill).
        sorted_kills.clear();
        sorted_kills.extend(round.kills.iter());
        sorted_kills.sort_by_key(|k| k.tick);

        for kill in &sorted_kills {
            let Some(&vic_idx) = id_to_idx.get(kill.victim_steam_id.as_str()) else {
                continue;
            };
            if victim_died[vic_idx] {
                continue;
            }
            victim_died[vic_idx] = true;

            let Some(att_id) = kill.attacker_steam_id.as_deref().filter(|s| !s.is_empty()) else {
                continue;
            };
            if att_id == kill.victim_steam_id || kill.attacker_side == Some(kill.victim_side) {
                continue;
            }
            let Some(&att_idx) = id_to_idx.get(att_id) else {
                continue;
            };
            if att_idx == vic_idx {
                continue;
            }

            accums[att_idx].total_kills += 1;
            if kill.headshot {
                accums[att_idx].headshot_kills += 1;
            }

            if !is_firearm_weapon(&kill.weapon) {
                continue;
            }

            let Some(spots) = pair_spot_ticks.get(&(att_idx, vic_idx)) else {
                continue;
            };

            // Walk backwards through attacker -> victim hits in the lethal engagement to find
            // both the first hit of the lethal fight and the end of any prior separated fight.
            let mut first_hit_tick = kill.tick;
            let mut prev_eng_end_tick: Option<i32> = None;
            if let Some(dmg_ticks) = pair_dmg_ticks.get(&(att_idx, vic_idx)) {
                let end_pos = dmg_ticks.partition_point(|&t| t <= kill.tick);
                let mut anchor = kill.tick;
                for &t in dmg_ticks[..end_pos].iter().rev() {
                    if anchor.saturating_sub(t) <= engagement_gap_ticks
                        && kill.tick.saturating_sub(t) <= max_ttk_ticks
                    {
                        first_hit_tick = t;
                        anchor = t;
                    } else {
                        prev_eng_end_tick = Some(t);
                        break;
                    }
                }
            }

            let anchor_tick = find_burst_start_tick(
                &shot_ticks_by_player[att_idx],
                first_hit_tick,
                burst_reset_ticks,
                max_ttd_ticks,
            );

            if let Some(spot_tick) = find_engagement_spot_tick(
                spots,
                anchor_tick,
                first_hit_tick,
                prev_eng_end_tick,
                spot_debounce_ticks,
                max_ttd_ticks,
            ) {
                let ttd_ms = f64::from(first_hit_tick.saturating_sub(spot_tick)) * ms_per_tick;
                let ttk_ms = f64::from(kill.tick.saturating_sub(spot_tick)) * ms_per_tick;
                if (MIN_TTD_MS..=MAX_TTD_MS).contains(&ttd_ms)
                    && (MIN_TTD_MS..=MAX_TTK_MS).contains(&ttk_ms)
                {
                    accums[att_idx].ttk_ms.push(ttk_ms);
                }
            }
        }
    }

    // Finalize per-player aim stats in roster order.
    let mut out = Vec::with_capacity(n_players);
    for (p_idx, player) in roster.iter().enumerate() {
        let mut acc = std::mem::take(&mut accums[p_idx]);

        let shots_fired = acc.shots_fired;
        let shots_hit = if shots_fired > 0 {
            acc.shots_hit_ticks.min(shots_fired)
        } else {
            acc.shots_hit_ticks
        };
        let accuracy_percent = if shots_fired > 0 {
            round2((f64::from(shots_hit) / f64::from(shots_fired)) * 100.0)
        } else {
            0.0
        };

        let head_hits = acc.hitgroups.head;
        let total_body_hits = acc.hitgroups.head
            + acc.hitgroups.chest
            + acc.hitgroups.stomach
            + acc.hitgroups.arms
            + acc.hitgroups.legs;
        let head_accuracy_percent = if total_body_hits > 0 {
            round2((f64::from(head_hits) / f64::from(total_body_hits)) * 100.0)
        } else {
            0.0
        };

        let headshot_kill_percent = if acc.total_kills > 0 {
            round2((f64::from(acc.headshot_kills) / f64::from(acc.total_kills)) * 100.0)
        } else {
            0.0
        };

        let avg_time_to_damage_ms = if !acc.spotted_ttd_ms.is_empty() {
            Some(round1(trimmed_mean(&mut acc.spotted_ttd_ms)))
        } else {
            None
        };

        let avg_time_to_kill_ms = if !acc.ttk_ms.is_empty() {
            Some(round1(trimmed_mean(&mut acc.ttk_ms)))
        } else {
            None
        };

        let counter_strafe_percent = if acc.shots_with_velocity > 0 {
            Some(round2(
                (f64::from(acc.counter_strafed_shots) / f64::from(acc.shots_with_velocity)) * 100.0,
            ))
        } else {
            None
        };

        let first_bullet_accuracy_percent = if acc.burst_opening_shots > 0 {
            round2(
                (f64::from(acc.burst_opening_hits) / f64::from(acc.burst_opening_shots)) * 100.0,
            )
        } else {
            0.0
        };

        let avg_damage_per_shot = if shots_fired > 0 {
            round2(f64::from(acc.firearm_damage) / f64::from(shots_fired))
        } else {
            0.0
        };

        out.push(PlayerAimStats {
            steam_id: player.steam_id.to_string(),
            name: player.name.to_string(),
            team: player.team,
            shots_fired,
            shots_hit,
            accuracy_percent,
            head_hits,
            head_accuracy_percent,
            headshot_kill_percent,
            avg_time_to_damage_ms,
            avg_time_to_kill_ms,
            counter_strafe_percent,
            first_bullet_accuracy_percent,
            avg_damage_per_shot,
            hitgroups: acc.hitgroups,
        });
    }

    out
}

/// Locate the opening shot tick of the firing burst that produced `hit_tick`.
///
/// Anchoring the spotting lookup at or before the burst's first shot prevents
/// late mid-spray `m_bSpottedByMask` server updates from producing artificially
/// low TTD/TTK readings when the attacker had already begun firing.
fn find_burst_start_tick(
    sorted_shots: &[i32],
    hit_tick: i32,
    burst_reset_ticks: i32,
    max_walkback_ticks: i32,
) -> i32 {
    if sorted_shots.is_empty() {
        return hit_tick;
    }
    let pos = sorted_shots.partition_point(|&t| t <= hit_tick.saturating_add(1));
    let Some(mut idx) = pos.checked_sub(1) else {
        return hit_tick;
    };
    if hit_tick.saturating_sub(sorted_shots[idx]) > burst_reset_ticks {
        return hit_tick;
    }
    while idx > 0 {
        let prev = sorted_shots[idx - 1];
        if sorted_shots[idx].saturating_sub(prev) <= burst_reset_ticks
            && hit_tick.saturating_sub(prev) <= max_walkback_ticks
        {
            idx -= 1;
        } else {
            break;
        }
    }
    sorted_shots[idx].min(hit_tick)
}

/// Locate the start tick of the enemy-spotted encounter leading up to `first_dmg_tick`.
///
/// Requires the matched rising edge to occur at or before `anchor_tick` (the burst's
/// opening shot), and walks backwards across consecutive rising edges separated by at
/// most `debounce_ticks` so brief cover/radar-mask flickers do not reset the timer,
/// while stopping before `prev_eng_end_tick` and respecting `max_ttd_ticks`.
fn find_engagement_spot_tick(
    spots: &[i32],
    anchor_tick: i32,
    first_dmg_tick: i32,
    prev_eng_end_tick: Option<i32>,
    debounce_ticks: i32,
    max_ttd_ticks: i32,
) -> Option<i32> {
    let pos = spots.partition_point(|&t| t <= anchor_tick);
    let mut idx = pos.checked_sub(1)?;
    if prev_eng_end_tick.is_some_and(|prev_end| spots[idx] <= prev_end) {
        return None;
    }
    while idx > 0 {
        let prev = spots[idx - 1];
        if prev_eng_end_tick.is_some_and(|prev_end| prev <= prev_end) {
            break;
        }
        if spots[idx].saturating_sub(prev) <= debounce_ticks
            && first_dmg_tick.saturating_sub(prev) <= max_ttd_ticks
        {
            idx -= 1;
        } else {
            break;
        }
    }
    Some(spots[idx])
}

/// Checks whether a sorted slice of hit ticks contains a hit on `shot_tick`
/// (with `+1` tick tolerance for subtick event ordering).
#[inline]
fn hit_matches_shot_tick(sorted_hits: &[i32], shot_tick: i32) -> bool {
    let pos = sorted_hits.partition_point(|&t| t < shot_tick);
    if let Some(&hit_tick) = sorted_hits.get(pos) {
        hit_tick <= shot_tick.saturating_add(1)
    } else {
        false
    }
}

/// Computes a 10%-trimmed arithmetic mean of `samples` (or exact mean when `len < 8`).
///
/// Preserves the natural right-skew of gunfights and multi-hit spray kill times
/// (unlike a raw median, which collapses TTK onto 1-taps) while still resisting
/// single extreme outliers in small match samples.
fn trimmed_mean(samples: &mut [f64]) -> f64 {
    if samples.is_empty() {
        return 0.0;
    }
    samples.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let trim = if samples.len() >= 8 {
        (samples.len() / 10).max(1)
    } else {
        0
    };
    let slice = &samples[trim..samples.len() - trim];
    slice.iter().sum::<f64>() / slice.len() as f64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn weapon_classification_is_case_insensitive_and_accurate() {
        assert!(is_utility_weapon("HEGrenade"));
        assert!(is_utility_weapon("inferno"));
        assert!(is_utility_weapon("molotov"));
        assert!(!is_utility_weapon("ak47"));

        assert!(is_firearm_weapon("ak47"));
        assert!(is_firearm_weapon("M4A1_Silencer"));
        assert!(is_firearm_weapon("awp"));
        assert!(is_firearm_weapon("usp_silencer"));
        assert!(!is_firearm_weapon("hegrenade"));
        assert!(!is_firearm_weapon("knife_karambit"));
        assert!(!is_firearm_weapon("bayonet"));
        assert!(!is_firearm_weapon("c4"));
        assert!(!is_firearm_weapon("world"));
        assert!(!is_firearm_weapon(""));
    }

    #[test]
    fn trimmed_mean_preserves_right_skew_and_trims_single_outliers() {
        // Small sample (< 8): exact arithmetic mean so multi-hit kills lift TTK above 1-taps.
        let mut small = vec![400.0, 400.0, 400.0, 800.0, 800.0];
        assert!((trimmed_mean(&mut small) - 560.0).abs() < 1e-6);

        // Larger sample (>= 8): trims bottom 10% and top 10% (1 each from 10 items).
        let mut ten = vec![
            180.0, 460.0, 480.0, 500.0, 520.0, 540.0, 580.0, 620.0, 700.0, 3400.0,
        ];
        // Central 8 average = (460+480+500+520+540+580+620+700) / 8 = 4400 / 8 = 550.0
        assert!((trimmed_mean(&mut ten) - 550.0).abs() < 1e-6);
    }

    #[test]
    fn spot_debounce_coalesces_brief_cover_flickers_and_ignores_mid_spray_late_spots() {
        // Stale spot at tick 100 (long ago), fresh encounter at 1000, brief flicker re-spot at 1060 (~940ms),
        // burst opens at 1072, hit lands at 1084.
        let spots = [100, 1000, 1060, 1078];
        let shots = [1072, 1078, 1084];
        let anchor = find_burst_start_tick(&shots, 1084, 29, 224);
        assert_eq!(anchor, 1072);
        // Ignores mid-spray late spot (1078 > anchor 1072) and coalesces 1060 back to 1000!
        let found = find_engagement_spot_tick(&spots, anchor, 1084, None, 96, 224);
        assert_eq!(found, Some(1000));
    }
}
