//! Core CS2 match analytics and Round Swing simulation engine.

use std::cmp::Ordering;
use std::collections::HashMap;

use cs2_core::{
    BombEventType, Clutches, MatchAnalysis, MatchInfo, MultiKills, ParsedBombEvent, ParsedDamage,
    ParsedKill, ParsedMatch, ParsedRound, PlayerRoundSwing, PlayerStats, RoundAnalysis,
    RoundEndReason, RoundSwingEvent, Side, SidePlayerStats, TeamId, TeamSummary, WinProbPoint,
};

pub use crate::aim::is_utility_weapon;
use crate::aim::{compute_aim_stats, PlayerRef};
use crate::rating::{compute_rating, round2, round4, MultiKillsRef, RatingInput};
use crate::win_prob::{classify_buy_type, compute_econ_diff_ratio, ct_win_prob};

/// Standard HLTV trade window in seconds.
const TRADE_WINDOW_SECONDS: f64 = 5.0;

/// Fraction of raw win-probability delta credited directly to kill actors;
/// the remaining share flows into the round-end team conservation pool.
const KILL_SWING_SCALE: f64 = 0.62;

/// Fraction of raw win-probability delta credited directly to bomb plant / defuse actors.
const BOMB_EVENT_SWING_SCALE: f64 = 0.62;

/// Damping factor applied to positive kill/plant swing earned by the losing side
/// of a round (HLTV Rating 3.0 limits Round Swing gained in lost rounds).
const LOST_ROUND_SWING_DAMP: f64 = 0.35;

/// Share of residual round-end team swing distributed equally across all players
/// on that side (the remaining `1.0 - ROUND_OUTCOME_TEAM_SHARE` goes to survivors /
/// post-plant contributors).
const ROUND_OUTCOME_TEAM_SHARE: f64 = 0.60;

/// Fraction of positive kill swing awarded to the killer when an assister is present.
const KILLER_ASSISTED_SWING_SHARE: f64 = 0.75;

/// Fraction of positive kill swing awarded to an enemy assister / flash assister.
const ASSISTER_SWING_SHARE: f64 = 0.25;

/// HLTV Rating 3.0 minimum effective enemy damage required for a damage assist / KAST assist.
const HLTV_ASSIST_MIN_DAMAGE: u32 = 40;

/// HLTV Rating 3.0 (Oct 2026): kills occurring when fewer than 10 seconds remain on the
/// 40s C4 timer (`> 30s` after plant) do not contribute Round Swing when the bomb explodes.
const LATE_BOMB_CUTOFF_SECONDS: f64 = 30.0;

/// Side-specific accumulator used to compute full CT and T scoreboard splits cleanly.
#[derive(Debug, Default, Clone)]
struct SideAccum {
    rounds: u32,
    kills: u32,
    deaths: u32,
    assists: u32,
    flash_assists: u32,
    headshots: u32,
    damage: u32,
    utility_damage: u32,
    enemies_flashed: u32,
    kast_rounds: u32,
    opening_kills: u32,
    opening_deaths: u32,
    trade_kills: u32,
    traded_deaths: u32,
    multi_kills: MultiKills,
    clutches: Clutches,
    swing_sum: f64,
}

/// Full per-player match accumulator stored densely in a `Vec<PlayerAccum>`.
#[derive(Debug, Clone)]
struct PlayerAccum {
    steam_id: String,
    name: String,
    team: TeamId,
    rounds_played: u32,
    kills: u32,
    deaths: u32,
    assists: u32,
    flash_assists: u32,
    headshots: u32,
    damage: u32,
    utility_damage: u32,
    enemies_flashed: u32,
    kast_rounds: u32,
    opening_kills: u32,
    opening_deaths: u32,
    trade_kills: u32,
    traded_deaths: u32,
    multi_kills: MultiKills,
    clutches: Clutches,
    swing_sum: f64,
    ct: SideAccum,
    t: SideAccum,
    round_swings: Vec<PlayerRoundSwing>,
}

impl PlayerAccum {
    fn new(steam_id: String, name: String, team: TeamId, round_capacity: usize) -> Self {
        Self {
            steam_id,
            name,
            team,
            rounds_played: 0,
            kills: 0,
            deaths: 0,
            assists: 0,
            flash_assists: 0,
            headshots: 0,
            damage: 0,
            utility_damage: 0,
            enemies_flashed: 0,
            kast_rounds: 0,
            opening_kills: 0,
            opening_deaths: 0,
            trade_kills: 0,
            traded_deaths: 0,
            multi_kills: MultiKills::default(),
            clutches: Clutches::default(),
            swing_sum: 0.0,
            ct: SideAccum::default(),
            t: SideAccum::default(),
            round_swings: Vec::with_capacity(round_capacity),
        }
    }

    #[inline]
    fn side_mut(&mut self, side: Side) -> &mut SideAccum {
        match side {
            Side::Ct => &mut self.ct,
            Side::T => &mut self.t,
        }
    }
}

/// Per-player temporary state within a single round (indexed by `player_idx`).
#[derive(Debug, Default, Clone, Copy)]
struct RoundPlayerState {
    kills: u32,
    died: bool,
    died_in_round: bool,
    had_assist: bool,
    was_traded: bool,
    post_plant_contrib: bool,
    damage: u32,
    swing: f64,
}

/// Reusable scratch buffers across rounds to eliminate per-round heap churn.
struct RoundScratch {
    n_players: usize,
    alive_side: Vec<Option<Side>>,
    round_state: Vec<RoundPlayerState>,
    victim_hp: Vec<i32>,
    pair_damage: Vec<u32>,
    recent_deaths: Vec<RecentDeath>,
}

impl RoundScratch {
    fn new(n_players: usize) -> Self {
        Self {
            n_players,
            alive_side: vec![None; n_players],
            round_state: vec![RoundPlayerState::default(); n_players],
            victim_hp: vec![100; n_players],
            pair_damage: vec![0; n_players.saturating_mul(n_players)],
            recent_deaths: Vec::with_capacity(12),
        }
    }

    fn reset(&mut self, accums: &[PlayerAccum], round: &ParsedRound) -> (u8, u8) {
        let mut ct_alive: u8 = 0;
        let mut t_alive: u8 = 0;
        for (idx, acc) in accums.iter().enumerate() {
            let side = side_for_team(round, acc.team);
            self.alive_side[idx] = Some(side);
            match side {
                Side::Ct => ct_alive = ct_alive.saturating_add(1),
                Side::T => t_alive = t_alive.saturating_add(1),
            }
            self.round_state[idx] = RoundPlayerState::default();
            self.victim_hp[idx] = 100;
        }
        self.pair_damage.fill(0);
        self.recent_deaths.clear();
        (ct_alive, t_alive)
    }

    #[inline]
    fn add_pair_damage(&mut self, att_idx: usize, vic_idx: usize, dmg: u32) {
        if let Some(slot) = self.pair_damage.get_mut(att_idx * self.n_players + vic_idx) {
            *slot = slot.saturating_add(dmg);
        }
    }

    #[inline]
    fn get_pair_damage(&self, att_idx: usize, vic_idx: usize) -> u32 {
        self.pair_damage
            .get(att_idx * self.n_players + vic_idx)
            .copied()
            .unwrap_or(0)
    }
}

/// Chronological round event used to merge kills and bomb state transitions.
enum ChronoEvent<'a> {
    Kill(&'a ParsedKill),
    Bomb(&'a ParsedBombEvent),
}

impl<'a> ChronoEvent<'a> {
    #[inline]
    fn sort_key(&self) -> (i32, i64, u8) {
        match self {
            ChronoEvent::Kill(k) => (k.tick, (k.time_seconds * 1000.0).round() as i64, 0),
            ChronoEvent::Bomb(b) => (b.tick, (b.time_seconds * 1000.0).round() as i64, 1),
        }
    }
}

/// Tracked death for 5-second trade detection (zero heap allocations).
#[derive(Debug, Clone, Copy)]
struct RecentDeath {
    time_seconds: f64,
    victim_idx: usize,
    killer_idx: usize,
    victim_side: Side,
    traded: bool,
}

/// Analyzes a normalized [`ParsedMatch`] into full CS2 telemetry, Round Swing
/// timelines, Aim Stats, and HLTV-style composite ratings.
pub fn analyze_match(parsed: &ParsedMatch) -> MatchAnalysis {
    let round_count = parsed.rounds.len();
    let initial_cap = parsed.players.len().max(10);
    let mut accums: Vec<PlayerAccum> = Vec::with_capacity(initial_cap);
    let mut id_to_idx: HashMap<String, usize> = HashMap::with_capacity(initial_cap);

    for p in &parsed.players {
        if p.steam_id.is_empty() || id_to_idx.contains_key(&p.steam_id) {
            continue;
        }
        let idx = accums.len();
        id_to_idx.insert(p.steam_id.clone(), idx);
        accums.push(PlayerAccum::new(
            p.steam_id.clone(),
            p.name.clone(),
            p.team,
            round_count,
        ));
    }

    // Ensure any player referenced in round events also exists in `accums`
    // (guards against partial rosters or missing attacker_side in messy real demos).
    for round in &parsed.rounds {
        ensure_round_players_registered(round, round_count, &mut accums, &mut id_to_idx);
    }

    let first_half_cutoff = detect_first_half_cutoff(&parsed.rounds);

    let mut score_a: u32 = 0;
    let mut score_b: u32 = 0;
    let mut first_half_a: u32 = 0;
    let mut second_half_a: u32 = 0;
    let mut first_half_b: u32 = 0;
    let mut second_half_b: u32 = 0;

    let mut analyzed_rounds = Vec::with_capacity(round_count);
    let mut scratch = RoundScratch::new(accums.len());

    for round in &parsed.rounds {
        match round.winner {
            TeamId::A => {
                score_a += 1;
                if round.round_number <= first_half_cutoff {
                    first_half_a += 1;
                } else {
                    second_half_a += 1;
                }
            }
            TeamId::B => {
                score_b += 1;
                if round.round_number <= first_half_cutoff {
                    first_half_b += 1;
                } else {
                    second_half_b += 1;
                }
            }
        }

        let round_analysis = analyze_round(
            round,
            score_a,
            score_b,
            &mut accums,
            &id_to_idx,
            &mut scratch,
        );
        analyzed_rounds.push(round_analysis);
    }

    // Compute per-player Aim Stats using the finalized dense player index table.
    let roster: Vec<PlayerRef<'_>> = accums
        .iter()
        .map(|a| PlayerRef {
            steam_id: a.steam_id.as_str(),
            name: a.name.as_str(),
            team: a.team,
        })
        .collect();
    let mut aim_stats = compute_aim_stats(parsed, &roster, &id_to_idx);

    let mut players: Vec<PlayerStats> = accums.into_iter().map(finalize_player_stats).collect();

    // Sort players by composite rating descending, then round swing, kills, name.
    players.sort_by(|a, b| {
        cmp_f64_desc(a.rating, b.rating)
            .then_with(|| cmp_f64_desc(a.round_swing_percent, b.round_swing_percent))
            .then_with(|| b.kills.cmp(&a.kills))
            .then_with(|| a.name.cmp(&b.name))
    });

    // Align `aim_stats` to match the sorted `players` order.
    let rank_by_id: HashMap<&str, usize> = players
        .iter()
        .enumerate()
        .map(|(rank, p)| (p.steam_id.as_str(), rank))
        .collect();
    aim_stats.sort_by_key(|a| {
        rank_by_id
            .get(a.steam_id.as_str())
            .copied()
            .unwrap_or(usize::MAX)
    });

    let match_info = MatchInfo {
        filename: parsed.filename.clone(),
        map_name: parsed.map_name.clone(),
        total_rounds: parsed.rounds.len() as u32,
        duration_seconds: round2(parsed.duration_seconds),
        parse_time_ms: parsed.parse_time_ms,
        file_size_bytes: parsed.file_size_bytes,
        is_sample: false,
        team_a: TeamSummary {
            name: parsed.team_a_name.clone(),
            score: score_a,
            first_half_score: first_half_a,
            second_half_score: second_half_a,
            starting_side: parsed.team_a_starting_side,
        },
        team_b: TeamSummary {
            name: parsed.team_b_name.clone(),
            score: score_b,
            first_half_score: first_half_b,
            second_half_score: second_half_b,
            starting_side: parsed.team_a_starting_side.opposite(),
        },
    };

    MatchAnalysis {
        match_info,
        players,
        aim_stats,
        rounds: analyzed_rounds,
    }
}

fn detect_first_half_cutoff(rounds: &[ParsedRound]) -> u32 {
    if let Some(first) = rounds.first() {
        for pair in rounds.windows(2) {
            if pair[1].ct_team != first.ct_team {
                return pair[0].round_number;
            }
        }
    }
    12
}

#[inline]
fn team_for_side(round: &ParsedRound, side: Side) -> TeamId {
    match side {
        Side::Ct => round.ct_team,
        Side::T => round.t_team,
    }
}

#[inline]
fn side_for_team(round: &ParsedRound, team: TeamId) -> Side {
    if team == round.ct_team {
        Side::Ct
    } else {
        Side::T
    }
}

fn ensure_round_players_registered(
    round: &ParsedRound,
    round_count: usize,
    accums: &mut Vec<PlayerAccum>,
    id_to_idx: &mut HashMap<String, usize>,
) {
    let mut register = |steam_id: &str, side: Side| {
        if steam_id.is_empty() || id_to_idx.contains_key(steam_id) {
            return;
        }
        let short_id = if steam_id.len() > 6 {
            &steam_id[steam_id.len() - 6..]
        } else {
            steam_id
        };
        let idx = accums.len();
        id_to_idx.insert(steam_id.to_string(), idx);
        accums.push(PlayerAccum::new(
            steam_id.to_string(),
            format!("Player_{}", short_id),
            team_for_side(round, side),
            round_count,
        ));
    };

    for k in &round.kills {
        register(&k.victim_steam_id, k.victim_side);
        let inferred_att_side = k.attacker_side.unwrap_or_else(|| k.victim_side.opposite());
        if let Some(att) = k.attacker_steam_id.as_deref() {
            register(att, inferred_att_side);
        }
        if let Some(assister) = k.assister_steam_id.as_deref() {
            register(assister, inferred_att_side);
        }
    }
    for d in &round.damages {
        register(&d.victim_steam_id, d.victim_side);
        if let Some(att) = d.attacker_steam_id.as_deref() {
            let inferred_att_side = d.attacker_side.unwrap_or_else(|| d.victim_side.opposite());
            register(att, inferred_att_side);
        }
    }
    for s in &round.shots {
        register(&s.player_steam_id, s.player_side);
    }
    for f in &round.flashes {
        register(&f.attacker_steam_id, f.attacker_side);
        register(&f.victim_steam_id, f.victim_side);
    }
    for b in &round.bomb_events {
        if let Some(pid) = b.player_steam_id.as_deref() {
            let side = match b.event_type {
                BombEventType::Planted | BombEventType::Exploded => Side::T,
                BombEventType::Defused => Side::Ct,
            };
            register(pid, side);
        }
    }
}

fn analyze_round(
    round: &ParsedRound,
    score_a: u32,
    score_b: u32,
    accums: &mut [PlayerAccum],
    id_to_idx: &HashMap<String, usize>,
    scratch: &mut RoundScratch,
) -> RoundAnalysis {
    let (mut ct_alive, mut t_alive) = scratch.reset(accums, round);

    // Aggregate enemy damage up front (capped to each victim's 100 HP pool per round)
    // so per-(attacker, victim) damage is available for HLTV 3.0 40-damage assist checks.
    let has_damage_events = !round.damages.is_empty();
    let mut sorted_damages: Vec<&ParsedDamage> = Vec::with_capacity(round.damages.len());
    sorted_damages.extend(round.damages.iter());
    sorted_damages.sort_by_key(|d| d.tick);

    for dmg in sorted_damages {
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

        let hp = &mut scratch.victim_hp[vic_idx];
        let effective = dmg.dmg_health.min(*hp).max(0);
        *hp -= effective;
        if effective == 0 {
            continue;
        }

        let eff_u32 = effective as u32;
        scratch.round_state[att_idx].damage += eff_u32;
        scratch.add_pair_damage(att_idx, vic_idx, eff_u32);
        let acc = &mut accums[att_idx];
        acc.damage += eff_u32;
        let side = dmg
            .attacker_side
            .unwrap_or_else(|| side_for_team(round, acc.team));
        acc.side_mut(side).damage += eff_u32;
        if is_utility_weapon(&dmg.weapon) {
            acc.utility_damage += eff_u32;
            acc.side_mut(side).utility_damage += eff_u32;
        }
    }

    let econ_ratio = compute_econ_diff_ratio(round.ct_equip_value, round.t_equip_value);
    let mut bomb_planted = false;
    let mut bomb_defused = false;
    let mut round_decided = false;
    let mut current_ct_prob = ct_win_prob(ct_alive.min(5), t_alive.min(5), false, econ_ratio);
    let p_start = current_ct_prob;

    let event_cap = round.kills.len() + round.bomb_events.len();
    let mut win_prob_timeline = Vec::with_capacity(event_cap + 2);
    win_prob_timeline.push(WinProbPoint {
        time_seconds: 0.0,
        ct_win_prob: round4(current_ct_prob),
        label: "Round Start".to_string(),
    });
    let mut swing_events: Vec<RoundSwingEvent> = Vec::with_capacity(event_cap);

    // Merge kills and bomb events in strict chronological order.
    let mut chrono: Vec<ChronoEvent<'_>> = Vec::with_capacity(event_cap);
    for k in &round.kills {
        chrono.push(ChronoEvent::Kill(k));
    }
    for b in &round.bomb_events {
        chrono.push(ChronoEvent::Bomb(b));
    }
    chrono.sort_by_key(|e| e.sort_key());

    let mut opening_recorded = false;
    let mut ct_clutch: Option<(usize, u8)> = None;
    let mut t_clutch: Option<(usize, u8)> = None;

    // Check if a round started in a 1vX state (rare, e.g. DC/small test roster).
    check_clutch_trigger(
        &scratch.alive_side,
        ct_alive,
        t_alive,
        &mut ct_clutch,
        &mut t_clutch,
    );

    let has_valid_end_tick = round.end_tick > round.freeze_end_tick;
    let mut bomb_plant_time: Option<f64> = None;

    for ev in chrono {
        match ev {
            ChronoEvent::Kill(kill) => {
                let Some(&vic_idx) = id_to_idx.get(kill.victim_steam_id.as_str()) else {
                    continue;
                };
                // Deduplicate strictly on whether this victim has already died in this round
                // (never drop a valid kill due to a team/side lookup discrepancy).
                if scratch.round_state[vic_idx].died {
                    continue;
                }

                let is_post_round =
                    round_decided || (has_valid_end_tick && kill.tick > round.end_tick);
                // HLTV Rating 3.0 (Oct 2026): ignore swing on late-bomb kills (<10s left on C4)
                // when the bomb goes on to detonate.
                let is_late_bomb_exit = !is_post_round
                    && bomb_planted
                    && round.end_reason == RoundEndReason::BombExploded
                    && bomb_plant_time
                        .is_some_and(|pt| (kill.time_seconds - pt) > LATE_BOMB_CUTOFF_SECONDS);
                let freeze_prob = is_post_round || is_late_bomb_exit;

                let ct_before = ct_alive.min(5);
                let t_before = t_alive.min(5);
                let p_before = current_ct_prob;

                // Remove victim from whichever alive side currently tracks them.
                let removed_side = scratch.alive_side[vic_idx].take().unwrap_or(kill.victim_side);
                match removed_side {
                    Side::Ct => ct_alive = ct_alive.saturating_sub(1),
                    Side::T => t_alive = t_alive.saturating_sub(1),
                }

                // Post-round / late-bomb exit kills count toward K/D/HS/KAST/multi-kills, while
                // keeping round win-probability locked once the outcome is effectively decided.
                let p_after = if freeze_prob {
                    p_before
                } else {
                    ct_win_prob(ct_alive.min(5), t_alive.min(5), bomb_planted, econ_ratio)
                };
                current_ct_prob = p_after;

                // Raw win-probability delta in percentage points from CT perspective.
                let ct_delta_pct = (p_after - p_before) * 100.0;

                let attacker_id = kill.attacker_steam_id.as_deref().filter(|s| !s.is_empty());
                let att_idx_opt = attacker_id.and_then(|id| id_to_idx.get(id).copied());
                let is_suicide = att_idx_opt.is_none() || att_idx_opt == Some(vic_idx);
                let is_teamkill = !is_suicide && kill.attacker_side == Some(kill.victim_side);
                let is_enemy_kill = !is_suicide && !is_teamkill;

                // Mark victim death.
                scratch.round_state[vic_idx].died = true;
                if !is_post_round {
                    scratch.round_state[vic_idx].died_in_round = true;
                }
                accums[vic_idx].deaths += 1;
                accums[vic_idx].side_mut(kill.victim_side).deaths += 1;

                let mut is_opening = false;
                let mut is_trade = false;
                let event_actor_swing_pct: f64;
                let event_target_swing_pct: f64;

                if is_enemy_kill {
                    let att_idx = att_idx_opt.unwrap();
                    let att_side = kill
                        .attacker_side
                        .unwrap_or_else(|| kill.victim_side.opposite());

                    // Exact win-probability shift for the round ledger (0.0 for post-round /
                    // late-bomb exit kills; never negative on a kill per HLTV Oct 2026).
                    let raw_team_gain_pct = if freeze_prob {
                        0.0
                    } else {
                        match att_side {
                            Side::Ct => ct_delta_pct,
                            Side::T => -ct_delta_pct,
                        }
                        .max(0.0)
                    };
                    // Calibrated player-level credit (scaled for team conservation & damped
                    // when the attacker's side loses the round per HLTV Rating 3.0).
                    let outcome_damp = if att_side == round.winner_side {
                        1.0
                    } else {
                        LOST_ROUND_SWING_DAMP
                    };
                    let team_gain_pct = raw_team_gain_pct * KILL_SWING_SCALE * outcome_damp;

                    // Valid teammate assister check (HLTV Rating 3.0 requires >= 40 damage for
                    // damage assists / KAST assists when damage events are available, while
                    // flash assists count for flash_assists and kill-swing sharing).
                    let valid_assister_idx = kill
                        .assister_steam_id
                        .as_deref()
                        .filter(|aid| !aid.is_empty())
                        .and_then(|aid| id_to_idx.get(aid).copied())
                        .filter(|&a_idx| {
                            a_idx != att_idx
                                && a_idx != vic_idx
                                && side_for_team(round, accums[a_idx].team) == att_side
                        });

                    let actor_credit_pct: f64;
                    if let Some(assister_idx) = valid_assister_idx {
                        let pair_dmg = scratch.get_pair_damage(assister_idx, vic_idx);
                        let meets_dmg_assist =
                            !has_damage_events || pair_dmg >= HLTV_ASSIST_MIN_DAMAGE;
                        if kill.assisted_flash || meets_dmg_assist {
                            actor_credit_pct = team_gain_pct * KILLER_ASSISTED_SWING_SHARE;
                            let assister_swing = team_gain_pct * ASSISTER_SWING_SHARE;
                            scratch.round_state[assister_idx].swing += assister_swing;
                            accums[assister_idx].assists += 1;
                            accums[assister_idx].side_mut(att_side).assists += 1;
                            if kill.assisted_flash {
                                accums[assister_idx].flash_assists += 1;
                                accums[assister_idx].side_mut(att_side).flash_assists += 1;
                            }
                            if meets_dmg_assist {
                                scratch.round_state[assister_idx].had_assist = true;
                            }
                        } else {
                            actor_credit_pct = team_gain_pct;
                        }
                    } else {
                        actor_credit_pct = team_gain_pct;
                    }
                    let target_credit_pct = -team_gain_pct;

                    event_actor_swing_pct = raw_team_gain_pct;
                    event_target_swing_pct = -raw_team_gain_pct;

                    if bomb_planted && att_side == Side::T && !freeze_prob {
                        scratch.round_state[att_idx].post_plant_contrib = true;
                    }

                    // Opening kill / death detection (first in-round enemy kill).
                    if !opening_recorded && !is_post_round {
                        opening_recorded = true;
                        is_opening = true;
                        accums[att_idx].opening_kills += 1;
                        accums[att_idx].side_mut(att_side).opening_kills += 1;
                        accums[vic_idx].opening_deaths += 1;
                        accums[vic_idx].side_mut(kill.victim_side).opening_deaths += 1;
                    }

                    // Trade kill / traded death detection within 5.0 seconds.
                    for prev in &mut scratch.recent_deaths {
                        let dt = kill.time_seconds - prev.time_seconds;
                        if prev.killer_idx == vic_idx
                            && prev.victim_side == att_side
                            && (0.0..=TRADE_WINDOW_SECONDS).contains(&dt)
                        {
                            is_trade = true;
                            if !prev.traded {
                                prev.traded = true;
                                scratch.round_state[prev.victim_idx].was_traded = true;
                                accums[prev.victim_idx].traded_deaths += 1;
                                accums[prev.victim_idx]
                                    .side_mut(prev.victim_side)
                                    .traded_deaths += 1;
                            }
                        }
                    }
                    if is_trade {
                        accums[att_idx].trade_kills += 1;
                        accums[att_idx].side_mut(att_side).trade_kills += 1;
                    }

                    // Credit attacker kill & swing.
                    scratch.round_state[att_idx].kills += 1;
                    scratch.round_state[att_idx].swing += actor_credit_pct;
                    accums[att_idx].kills += 1;
                    if kill.headshot {
                        accums[att_idx].headshots += 1;
                        accums[att_idx].side_mut(att_side).headshots += 1;
                    }
                    accums[att_idx].side_mut(att_side).kills += 1;
                    scratch.round_state[vic_idx].swing += target_credit_pct;

                    scratch.recent_deaths.push(RecentDeath {
                        time_seconds: kill.time_seconds,
                        victim_idx: vic_idx,
                        killer_idx: att_idx,
                        victim_side: kill.victim_side,
                        traded: false,
                    });
                } else if is_teamkill {
                    // Teamkill harms own team's win probability: assign negative swing to attacker
                    // and mirror positive gain to opposing alive players to preserve zero-sum.
                    let own_team_delta = if freeze_prob {
                        0.0
                    } else {
                        match kill.victim_side {
                            Side::Ct => ct_delta_pct,
                            Side::T => -ct_delta_pct,
                        }
                        .min(0.0)
                    };
                    event_actor_swing_pct = own_team_delta;
                    event_target_swing_pct = 0.0;
                    if let Some(att_idx) = att_idx_opt {
                        scratch.round_state[att_idx].swing += own_team_delta;
                    }
                    if own_team_delta < 0.0 {
                        distribute_side_swing(
                            round,
                            accums,
                            scratch,
                            kill.victim_side.opposite(),
                            true,
                            -own_team_delta,
                        );
                    }
                } else {
                    // Suicide harms own team's win probability: assign negative swing to victim
                    // and mirror positive gain to opposing alive players to preserve zero-sum.
                    let own_team_delta = if freeze_prob {
                        0.0
                    } else {
                        match kill.victim_side {
                            Side::Ct => ct_delta_pct,
                            Side::T => -ct_delta_pct,
                        }
                        .min(0.0)
                    };
                    event_actor_swing_pct = 0.0;
                    event_target_swing_pct = own_team_delta;
                    scratch.round_state[vic_idx].swing += own_team_delta;
                    if own_team_delta < 0.0 {
                        distribute_side_swing(
                            round,
                            accums,
                            scratch,
                            kill.victim_side.opposite(),
                            true,
                            -own_team_delta,
                        );
                    }
                }

                let actor_name = att_idx_opt.map(|i| accums[i].name.clone());
                let target_name = Some(accums[vic_idx].name.clone());

                let label = match (actor_name.as_deref(), target_name.as_deref()) {
                    (Some(a), Some(v)) if is_enemy_kill => {
                        format!("{} killed {} ({})", a, v, kill.weapon)
                    }
                    (Some(a), Some(v)) if is_teamkill => format!("{} teamkilled {}", a, v),
                    (_, Some(v)) => format!("{} died", v),
                    _ => "Kill".to_string(),
                };

                win_prob_timeline.push(WinProbPoint {
                    time_seconds: round2(kill.time_seconds),
                    ct_win_prob: round4(p_after),
                    label,
                });

                swing_events.push(RoundSwingEvent {
                    time_seconds: round2(kill.time_seconds),
                    event_type: if is_teamkill {
                        "teamkill".to_string()
                    } else if is_suicide {
                        "suicide".to_string()
                    } else {
                        "kill".to_string()
                    },
                    actor_steam_id: attacker_id.map(str::to_string),
                    actor_name,
                    actor_side: kill.attacker_side,
                    target_steam_id: Some(kill.victim_steam_id.clone()),
                    target_name,
                    target_side: Some(kill.victim_side),
                    weapon: Some(kill.weapon.clone()),
                    headshot: kill.headshot,
                    is_opening,
                    is_trade,
                    ct_alive_before: ct_before,
                    t_alive_before: t_before,
                    ct_win_prob_before: round4(p_before),
                    ct_win_prob_after: round4(p_after),
                    actor_swing_percent: round2(event_actor_swing_pct),
                    target_swing_percent: round2(event_target_swing_pct),
                });

                // Mark round decided if elimination just completed during live play.
                if !is_post_round
                    && ((ct_alive == 0 && t_alive > 0)
                        || (t_alive == 0 && ct_alive > 0 && !bomb_planted))
                {
                    round_decided = true;
                }

                // Check for 1vX clutch initiation only while round outcome is still live.
                if !is_post_round && !round_decided {
                    check_clutch_trigger(
                        &scratch.alive_side,
                        ct_alive,
                        t_alive,
                        &mut ct_clutch,
                        &mut t_clutch,
                    );
                }
            }
            ChronoEvent::Bomb(bomb) => {
                let ct_before = ct_alive.min(5);
                let t_before = t_alive.min(5);
                let p_before = current_ct_prob;
                let actor_idx = bomb
                    .player_steam_id
                    .as_deref()
                    .and_then(|id| id_to_idx.get(id).copied());

                match bomb.event_type {
                    BombEventType::Planted => {
                        if bomb_planted {
                            continue;
                        }
                        bomb_planted = true;
                        bomb_plant_time = Some(bomb.time_seconds);
                        let p_after = if round_decided {
                            p_before
                        } else {
                            ct_win_prob(ct_before, t_before, true, econ_ratio)
                        };
                        current_ct_prob = p_after;

                        let raw_t_gain_pct = ((p_before - p_after) * 100.0).max(0.0);
                        let plant_damp = if round.winner_side == Side::T {
                            1.0
                        } else {
                            LOST_ROUND_SWING_DAMP
                        };
                        let t_gain_pct = raw_t_gain_pct * BOMB_EVENT_SWING_SCALE * plant_damp;
                        if t_gain_pct > 0.0 {
                            if let Some(p_idx) = actor_idx {
                                scratch.round_state[p_idx].swing += t_gain_pct;
                                scratch.round_state[p_idx].post_plant_contrib = true;
                            } else {
                                distribute_side_swing(
                                    round, accums, scratch, Side::T, true, t_gain_pct,
                                );
                            }
                            distribute_side_swing(
                                round,
                                accums,
                                scratch,
                                Side::Ct,
                                true,
                                -t_gain_pct,
                            );
                        } else if let Some(p_idx) = actor_idx {
                            scratch.round_state[p_idx].post_plant_contrib = true;
                        }

                        let actor_name = actor_idx.map(|i| accums[i].name.clone());
                        let label = match (actor_name.as_deref(), bomb.site.as_deref()) {
                            (Some(n), Some(site)) => format!("{} planted C4 ({})", n, site),
                            (Some(n), None) => format!("{} planted C4", n),
                            (None, Some(site)) => format!("Bomb Planted ({})", site),
                            (None, None) => "Bomb Planted".to_string(),
                        };

                        win_prob_timeline.push(WinProbPoint {
                            time_seconds: round2(bomb.time_seconds),
                            ct_win_prob: round4(p_after),
                            label,
                        });
                        swing_events.push(RoundSwingEvent {
                            time_seconds: round2(bomb.time_seconds),
                            event_type: "bomb_planted".to_string(),
                            actor_steam_id: bomb.player_steam_id.clone(),
                            actor_name,
                            actor_side: Some(Side::T),
                            target_steam_id: None,
                            target_name: None,
                            target_side: None,
                            weapon: Some("c4".to_string()),
                            headshot: false,
                            is_opening: false,
                            is_trade: false,
                            ct_alive_before: ct_before,
                            t_alive_before: t_before,
                            ct_win_prob_before: round4(p_before),
                            ct_win_prob_after: round4(p_after),
                            actor_swing_percent: round2(raw_t_gain_pct),
                            target_swing_percent: 0.0,
                        });
                    }
                    BombEventType::Defused => {
                        bomb_defused = true;
                        round_decided = true;
                        let p_after = 1.0;
                        current_ct_prob = p_after;

                        let raw_ct_gain_pct = ((p_after - p_before) * 100.0).max(0.0);
                        let defuse_damp = if round.winner_side == Side::Ct {
                            1.0
                        } else {
                            LOST_ROUND_SWING_DAMP
                        };
                        let ct_gain_pct = raw_ct_gain_pct * BOMB_EVENT_SWING_SCALE * defuse_damp;
                        if ct_gain_pct > 0.0 {
                            if let Some(p_idx) = actor_idx {
                                scratch.round_state[p_idx].swing += ct_gain_pct;
                            } else {
                                distribute_side_swing(
                                    round, accums, scratch, Side::Ct, true, ct_gain_pct,
                                );
                            }
                            distribute_side_swing(
                                round,
                                accums,
                                scratch,
                                Side::T,
                                true,
                                -ct_gain_pct,
                            );
                        }

                        let actor_name = actor_idx.map(|i| accums[i].name.clone());
                        let label = match actor_name.as_deref() {
                            Some(n) => format!("{} defused C4", n),
                            None => "Bomb Defused".to_string(),
                        };

                        win_prob_timeline.push(WinProbPoint {
                            time_seconds: round2(bomb.time_seconds),
                            ct_win_prob: 1.0,
                            label,
                        });
                        swing_events.push(RoundSwingEvent {
                            time_seconds: round2(bomb.time_seconds),
                            event_type: "bomb_defused".to_string(),
                            actor_steam_id: bomb.player_steam_id.clone(),
                            actor_name,
                            actor_side: Some(Side::Ct),
                            target_steam_id: None,
                            target_name: None,
                            target_side: None,
                            weapon: Some("defuser".to_string()),
                            headshot: false,
                            is_opening: false,
                            is_trade: false,
                            ct_alive_before: ct_before,
                            t_alive_before: t_before,
                            ct_win_prob_before: round4(p_before),
                            ct_win_prob_after: 1.0,
                            actor_swing_percent: round2(raw_ct_gain_pct),
                            target_swing_percent: 0.0,
                        });
                    }
                    BombEventType::Exploded => {
                        round_decided = true;
                        let p_after = 0.0;
                        current_ct_prob = p_after;

                        // Explosion player credit is distributed via the exact round-end
                        // conservation closure below (60% winning team, 40% post-plant
                        // contributors); the event records the exact win-probability shift.
                        let raw_t_gain_pct = (p_before * 100.0).max(0.0);

                        win_prob_timeline.push(WinProbPoint {
                            time_seconds: round2(bomb.time_seconds),
                            ct_win_prob: 0.0,
                            label: "Bomb Exploded".to_string(),
                        });
                        swing_events.push(RoundSwingEvent {
                            time_seconds: round2(bomb.time_seconds),
                            event_type: "bomb_exploded".to_string(),
                            actor_steam_id: bomb.player_steam_id.clone(),
                            actor_name: actor_idx.map(|i| accums[i].name.clone()),
                            actor_side: Some(Side::T),
                            target_steam_id: None,
                            target_name: None,
                            target_side: None,
                            weapon: Some("c4".to_string()),
                            headshot: false,
                            is_opening: false,
                            is_trade: false,
                            ct_alive_before: ct_before,
                            t_alive_before: t_before,
                            ct_win_prob_before: round4(p_before),
                            ct_win_prob_after: 0.0,
                            actor_swing_percent: round2(raw_t_gain_pct),
                            target_swing_percent: 0.0,
                        });
                    }
                }
            }
        }
    }

    // Resolve round end onto the win probability timeline and enforce exact team Round Swing
    // conservation: winning side sums to +(1 - p_win_start) * 100%, losing side sums to
    // -(1 - p_win_start) * 100%, and all 10 players sum strictly to 0.00%.
    let final_ct_prob = match round.winner_side {
        Side::Ct => 1.0,
        Side::T => 0.0,
    };

    let p_win_start = match round.winner_side {
        Side::Ct => p_start,
        Side::T => 1.0 - p_start,
    };
    let target_win_total = (1.0 - p_win_start) * 100.0;
    let target_lose_total = -target_win_total;
    let loser_side = round.winner_side.opposite();

    let mut cur_win_total = 0.0;
    let mut cur_lose_total = 0.0;
    for (idx, acc) in accums.iter().enumerate() {
        let side = side_for_team(round, acc.team);
        if side == round.winner_side {
            cur_win_total += scratch.round_state[idx].swing;
        } else {
            cur_lose_total += scratch.round_state[idx].swing;
        }
    }

    let rem_win = target_win_total - cur_win_total;
    let rem_lose = target_lose_total - cur_lose_total;
    let contrib_frac = 1.0 - ROUND_OUTCOME_TEAM_SHARE;

    if rem_win.abs() > 1e-6 {
        distribute_side_swing(
            round,
            accums,
            scratch,
            round.winner_side,
            false,
            rem_win * ROUND_OUTCOME_TEAM_SHARE,
        );
        let win_contrib = rem_win * contrib_frac;
        if round.end_reason == RoundEndReason::BombExploded && round.winner_side == Side::T {
            // HLTV Rating 3.0 (Oct 2026): credit post-plant T contributors on C4 detonation.
            let contrib_count = accums
                .iter()
                .enumerate()
                .filter(|(idx, acc)| {
                    side_for_team(round, acc.team) == Side::T
                        && scratch.round_state[*idx].post_plant_contrib
                })
                .count();
            if contrib_count > 0 {
                let share = win_contrib / contrib_count as f64;
                for (idx, acc) in accums.iter().enumerate() {
                    if side_for_team(round, acc.team) == Side::T
                        && scratch.round_state[idx].post_plant_contrib
                    {
                        scratch.round_state[idx].swing += share;
                    }
                }
            } else {
                distribute_side_swing(round, accums, scratch, Side::T, true, win_contrib);
            }
        } else {
            distribute_side_swing(
                round,
                accums,
                scratch,
                round.winner_side,
                true,
                win_contrib,
            );
        }
    }

    if rem_lose.abs() > 1e-6 {
        distribute_side_swing(
            round,
            accums,
            scratch,
            loser_side,
            false,
            rem_lose * ROUND_OUTCOME_TEAM_SHARE,
        );
        distribute_side_swing(round, accums, scratch, loser_side, true, rem_lose * contrib_frac);
    }

    let last_time = win_prob_timeline
        .last()
        .map(|p| p.time_seconds)
        .unwrap_or(0.0);
    let last_prob = win_prob_timeline
        .last()
        .map(|p| p.ct_win_prob)
        .unwrap_or(current_ct_prob);
    if (last_prob - final_ct_prob).abs() > 1e-4 || win_prob_timeline.len() == 1 {
        let end_label = match (round.winner_side, round.end_reason) {
            (Side::Ct, RoundEndReason::TimeRanOut) => "Time Ran Out (CT Win)",
            (Side::Ct, RoundEndReason::BombDefused) => "Bomb Defused (CT Win)",
            (Side::T, RoundEndReason::BombExploded) => "Bomb Exploded (T Win)",
            (Side::Ct, _) => "CT Win",
            (Side::T, _) => "T Win",
        };
        win_prob_timeline.push(WinProbPoint {
            time_seconds: round2(round.duration_seconds.max(last_time)),
            ct_win_prob: final_ct_prob,
            label: end_label.to_string(),
        });
    }

    // Aggregate enemy flashbang blinds (>= 1.0s).
    for flash in &round.flashes {
        if flash.attacker_side != flash.victim_side
            && flash.attacker_steam_id != flash.victim_steam_id
            && flash.blind_duration >= 1.0
        {
            if let Some(&att_idx) = id_to_idx.get(flash.attacker_steam_id.as_str()) {
                accums[att_idx].enemies_flashed += 1;
                accums[att_idx]
                    .side_mut(flash.attacker_side)
                    .enemies_flashed += 1;
            }
        }
    }

    // Resolve clutches for CT and T sides.
    resolve_clutch(ct_clutch, Side::Ct, round.winner_side, accums);
    resolve_clutch(t_clutch, Side::T, round.winner_side, accums);

    // Commit per-round KAST, multi-kills, swings, and identify Round MVP.
    let mut mvp: Option<(usize, f64, u32, u32)> = None;

    for (idx, acc) in accums.iter_mut().enumerate() {
        let st = scratch.round_state[idx];
        let side = side_for_team(round, acc.team);
        let survived = !st.died;
        let kast = st.kills > 0 || st.had_assist || survived || st.was_traded;

        acc.rounds_played += 1;
        acc.swing_sum += st.swing;
        if kast {
            acc.kast_rounds += 1;
        }

        record_multi_kill(&mut acc.multi_kills, st.kills);

        {
            let side_acc = acc.side_mut(side);
            side_acc.rounds += 1;
            side_acc.swing_sum += st.swing;
            if kast {
                side_acc.kast_rounds += 1;
            }
            record_multi_kill(&mut side_acc.multi_kills, st.kills);
        }

        acc.round_swings.push(PlayerRoundSwing {
            round: round.round_number,
            swing_percent: round2(st.swing),
            kills: st.kills,
            died: st.died,
            damage: st.damage,
            side,
        });

        // Round MVP: highest round swing on the winning team.
        if acc.team == round.winner {
            let is_better = match mvp {
                None => true,
                Some((_, best_sw, best_k, best_d)) => {
                    st.swing > best_sw + 1e-9
                        || ((st.swing - best_sw).abs() <= 1e-9
                            && (st.kills, st.damage) > (best_k, best_d))
                }
            };
            if is_better {
                mvp = Some((idx, st.swing, st.kills, st.damage));
            }
        }
    }

    let (mvp_steam_id, mvp_name, mvp_swing_percent) = match mvp {
        Some((idx, swing, _, _)) => (
            Some(accums[idx].steam_id.clone()),
            Some(accums[idx].name.clone()),
            round2(swing),
        ),
        None => (None, None, 0.0),
    };

    RoundAnalysis {
        round_number: round.round_number,
        winner: round.winner,
        winner_side: round.winner_side,
        end_reason: round.end_reason.as_str().to_string(),
        score_a,
        score_b,
        ct_team: round.ct_team,
        t_team: round.t_team,
        ct_equip_value: round.ct_equip_value,
        t_equip_value: round.t_equip_value,
        buy_type_ct: classify_buy_type(round.round_number, round.ct_equip_value).to_string(),
        buy_type_t: classify_buy_type(round.round_number, round.t_equip_value).to_string(),
        bomb_planted,
        bomb_defused,
        mvp_steam_id,
        mvp_name,
        mvp_swing_percent,
        win_prob_timeline,
        events: swing_events,
        replay: round.replay.clone(),
    }
}

fn check_clutch_trigger(
    alive_side: &[Option<Side>],
    ct_alive: u8,
    t_alive: u8,
    ct_clutch: &mut Option<(usize, u8)>,
    t_clutch: &mut Option<(usize, u8)>,
) {
    if ct_clutch.is_none() && ct_alive == 1 && t_alive > 0 {
        if let Some(idx) = alive_side.iter().position(|&s| s == Some(Side::Ct)) {
            *ct_clutch = Some((idx, t_alive.min(5)));
        }
    }
    if t_clutch.is_none() && t_alive == 1 && ct_alive > 0 {
        if let Some(idx) = alive_side.iter().position(|&s| s == Some(Side::T)) {
            *t_clutch = Some((idx, ct_alive.min(5)));
        }
    }
}

fn resolve_clutch(
    clutch: Option<(usize, u8)>,
    side: Side,
    winner_side: Side,
    accums: &mut [PlayerAccum],
) {
    let Some((idx, opp_count)) = clutch else {
        return;
    };
    let won = winner_side == side;
    let acc = &mut accums[idx];
    record_clutch(&mut acc.clutches, opp_count, won);
    record_clutch(&mut acc.side_mut(side).clutches, opp_count, won);
}

#[inline]
fn record_clutch(clutches: &mut Clutches, opp_count: u8, won: bool) {
    clutches.attempts += 1;
    if won {
        match opp_count {
            1 => clutches.v1 += 1,
            2 => clutches.v2 += 1,
            3 => clutches.v3 += 1,
            4 => clutches.v4 += 1,
            _ => clutches.v5 += 1,
        }
    }
}

#[inline]
fn record_multi_kill(mk: &mut MultiKills, kills_in_round: u32) {
    match kills_in_round {
        0 | 1 => {}
        2 => mk.k2 += 1,
        3 => mk.k3 += 1,
        4 => mk.k4 += 1,
        _ => mk.k5 += 1,
    }
}

fn finalize_side_stats(side: SideAccum) -> SidePlayerStats {
    let rounds = side.rounds;
    let rounds_f = rounds as f64;

    let hs_percent = if side.kills > 0 {
        round2((side.headshots as f64 / side.kills as f64) * 100.0)
    } else {
        0.0
    };
    let adr = if rounds > 0 {
        round2(side.damage as f64 / rounds_f)
    } else {
        0.0
    };
    let kast_percent = if rounds > 0 {
        round2((side.kast_rounds as f64 / rounds_f) * 100.0)
    } else {
        0.0
    };
    let kpr = if rounds > 0 {
        round2(side.kills as f64 / rounds_f)
    } else {
        0.0
    };
    let dpr = if rounds > 0 {
        round2(side.deaths as f64 / rounds_f)
    } else {
        0.0
    };
    let kd_ratio = if side.deaths > 0 {
        round2(side.kills as f64 / side.deaths as f64)
    } else {
        round2(side.kills as f64)
    };
    let kd_diff = side.kills as i32 - side.deaths as i32;
    let avg_swing = if rounds > 0 {
        side.swing_sum / rounds_f
    } else {
        0.0
    };

    let (rating, rating_breakdown) = compute_rating(RatingInput {
        rounds_played: rounds,
        kills: side.kills,
        deaths: side.deaths,
        damage: side.damage,
        kast_rounds: side.kast_rounds,
        multi_kills: MultiKillsRef::from(&side.multi_kills),
        round_swing_percent: avg_swing,
    });

    let clutch_wins = side.clutches.v1
        + side.clutches.v2
        + side.clutches.v3
        + side.clutches.v4
        + side.clutches.v5;

    SidePlayerStats {
        rounds_played: rounds,
        kills: side.kills,
        deaths: side.deaths,
        assists: side.assists,
        flash_assists: side.flash_assists,
        headshots: side.headshots,
        hs_percent,
        damage: side.damage,
        adr,
        utility_damage: side.utility_damage,
        enemies_flashed: side.enemies_flashed,
        kast_percent,
        kpr,
        dpr,
        kd_ratio,
        kd_diff,
        rating,
        rating_breakdown,
        round_swing_percent: round2(avg_swing),
        opening_kills: side.opening_kills,
        opening_deaths: side.opening_deaths,
        trade_kills: side.trade_kills,
        traded_deaths: side.traded_deaths,
        multi_kills: side.multi_kills,
        clutches: side.clutches,
        clutch_wins,
    }
}

fn finalize_player_stats(acc: PlayerAccum) -> PlayerStats {
    let rounds = acc.rounds_played;
    let rounds_f = rounds as f64;

    let hs_percent = if acc.kills > 0 {
        round2((acc.headshots as f64 / acc.kills as f64) * 100.0)
    } else {
        0.0
    };
    let adr = if rounds > 0 {
        round2(acc.damage as f64 / rounds_f)
    } else {
        0.0
    };
    let kast_percent = if rounds > 0 {
        round2((acc.kast_rounds as f64 / rounds_f) * 100.0)
    } else {
        0.0
    };
    let kpr = if rounds > 0 {
        round2(acc.kills as f64 / rounds_f)
    } else {
        0.0
    };
    let dpr = if rounds > 0 {
        round2(acc.deaths as f64 / rounds_f)
    } else {
        0.0
    };
    let kd_ratio = if acc.deaths > 0 {
        round2(acc.kills as f64 / acc.deaths as f64)
    } else {
        round2(acc.kills as f64)
    };
    let kd_diff = acc.kills as i32 - acc.deaths as i32;

    let avg_swing = if rounds > 0 {
        acc.swing_sum / rounds_f
    } else {
        0.0
    };

    let (rating, rating_breakdown) = compute_rating(RatingInput {
        rounds_played: rounds,
        kills: acc.kills,
        deaths: acc.deaths,
        damage: acc.damage,
        kast_rounds: acc.kast_rounds,
        multi_kills: MultiKillsRef::from(&acc.multi_kills),
        round_swing_percent: avg_swing,
    });

    let ct_stats = finalize_side_stats(acc.ct);
    let t_stats = finalize_side_stats(acc.t);
    let ct_rating = ct_stats.rating;
    let t_rating = t_stats.rating;
    let ct_round_swing_percent = ct_stats.round_swing_percent;
    let t_round_swing_percent = t_stats.round_swing_percent;

    let clutch_wins = acc.clutches.v1
        + acc.clutches.v2
        + acc.clutches.v3
        + acc.clutches.v4
        + acc.clutches.v5;

    PlayerStats {
        steam_id: acc.steam_id,
        name: acc.name,
        team: acc.team,
        kills: acc.kills,
        deaths: acc.deaths,
        assists: acc.assists,
        flash_assists: acc.flash_assists,
        headshots: acc.headshots,
        hs_percent,
        damage: acc.damage,
        adr,
        utility_damage: acc.utility_damage,
        enemies_flashed: acc.enemies_flashed,
        kast_percent,
        kpr,
        dpr,
        kd_ratio,
        kd_diff,
        rating,
        rating_breakdown,
        round_swing_percent: round2(avg_swing),
        ct_round_swing_percent,
        t_round_swing_percent,
        opening_kills: acc.opening_kills,
        opening_deaths: acc.opening_deaths,
        trade_kills: acc.trade_kills,
        traded_deaths: acc.traded_deaths,
        multi_kills: acc.multi_kills,
        clutches: acc.clutches,
        clutch_wins,
        ct_rating,
        t_rating,
        ct_stats: Some(ct_stats),
        t_stats: Some(t_stats),
        round_swings: acc.round_swings,
    }
}

#[inline]
fn cmp_f64_desc(a: f64, b: f64) -> Ordering {
    b.partial_cmp(&a).unwrap_or(Ordering::Equal)
}

/// Distributes `delta_pct` equally across players on `target_side`, preferring
/// players alive during the live round when `prefer_alive` is `true` and falling
/// back to all players on `target_side` when none remain alive.
fn distribute_side_swing(
    round: &ParsedRound,
    accums: &[PlayerAccum],
    scratch: &mut RoundScratch,
    target_side: Side,
    prefer_alive: bool,
    delta_pct: f64,
) {
    if delta_pct.abs() < 1e-9 {
        return;
    }

    if prefer_alive {
        let alive_count = accums
            .iter()
            .enumerate()
            .filter(|(idx, acc)| {
                side_for_team(round, acc.team) == target_side
                    && !scratch.round_state[*idx].died_in_round
            })
            .count();
        if alive_count > 0 {
            let share = delta_pct / alive_count as f64;
            for (idx, acc) in accums.iter().enumerate() {
                if side_for_team(round, acc.team) == target_side
                    && !scratch.round_state[idx].died_in_round
                {
                    scratch.round_state[idx].swing += share;
                }
            }
            return;
        }
    }

    let side_count = accums
        .iter()
        .filter(|acc| side_for_team(round, acc.team) == target_side)
        .count();
    if side_count > 0 {
        let share = delta_pct / side_count as f64;
        for (idx, acc) in accums.iter().enumerate() {
            if side_for_team(round, acc.team) == target_side {
                scratch.round_state[idx].swing += share;
            }
        }
    }
}
