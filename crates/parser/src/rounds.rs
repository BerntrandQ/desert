//! Competitive round filtering, tick-window mapping, and stable team resolution.

use std::collections::HashMap;

use awpy::Round;
use cs2_core::{RoundEndReason, Side, TeamId};

/// Parse an `awpy` side string or numeric team ID into a normalized [`Side`].
pub(crate) fn parse_side(raw: &str) -> Option<Side> {
    let trimmed = raw.trim();
    if trimmed.eq_ignore_ascii_case("counter-terrorist")
        || trimmed.eq_ignore_ascii_case("ct")
        || trimmed == "3"
    {
        Some(Side::Ct)
    } else if trimmed.eq_ignore_ascii_case("terrorist")
        || trimmed.eq_ignore_ascii_case("t")
        || trimmed == "2"
    {
        Some(Side::T)
    } else {
        None
    }
}

/// Map a CS2 `RoundEndReason_t` code/name into a normalized [`RoundEndReason`].
pub(crate) fn parse_round_end_reason(reason_code: i32, reason_name: &str) -> RoundEndReason {
    match reason_code {
        1 => RoundEndReason::BombExploded,
        7 => RoundEndReason::BombDefused,
        8 | 9 => RoundEndReason::Elimination,
        12 => RoundEndReason::TimeRanOut,
        _ => {
            let trimmed = reason_name.trim();
            if trimmed.eq_ignore_ascii_case("target_bombed") {
                RoundEndReason::BombExploded
            } else if trimmed.eq_ignore_ascii_case("bomb_defused") {
                RoundEndReason::BombDefused
            } else if trimmed.eq_ignore_ascii_case("ct_win")
                || trimmed.eq_ignore_ascii_case("terrorists_win")
                || trimmed.eq_ignore_ascii_case("t_win")
            {
                RoundEndReason::Elimination
            } else if trimmed.eq_ignore_ascii_case("target_saved") {
                RoundEndReason::TimeRanOut
            } else {
                RoundEndReason::Unknown
            }
        }
    }
}

/// Convert a tick into seconds elapsed since a round's freeze-end tick (clamped `>= 0.0`).
#[inline]
pub(crate) fn ticks_to_round_seconds(tick: i32, freeze_end_tick: i32, tickrate: f64) -> f64 {
    let safe_tickrate = if tickrate.is_finite() && tickrate > 0.0 {
        tickrate
    } else {
        64.0
    };
    let delta = tick.saturating_sub(freeze_end_tick).max(0);
    f64::from(delta) / safe_tickrate
}

/// A competitive round after filtering warmup/knife/non-competitive entries.
#[derive(Debug, Clone)]
pub(crate) struct CompetitiveRound {
    pub round_number: u32,
    /// First live tick of this round (`freeze_end_tick` when observed, else `start_tick`).
    /// Events strictly before this tick (inside `[start_tick, freeze_end_tick)`) are
    /// freeze-time artifacts (e.g. warmup restarts or tech-pause respawn `world` deaths).
    pub live_start_tick: i32,
    pub freeze_end_tick: i32,
    pub end_tick: i32,
    /// Exclusive upper bound (`tick < window_end_tick`) covering both live play and
    /// post-round exit kills up to the next round's freeze start (or `i32::MAX` for the
    /// final round so match-ending and post-round kills are never dropped).
    pub window_end_tick: i32,
    pub winner_side: Side,
    pub end_reason: RoundEndReason,
}

/// Filter out genuine knife rounds, `game_start` resets, and undecided rounds, then build
/// clean non-overlapping tick windows in chronological order.
///
/// Key CS2 invariants preserved here:
/// 1. **Post-round & deciding-round kills count**: CS2 credits kills occurring between
///    `end_tick` and the next round's freeze start (`official_end_tick`), AND on the final
///    round `awpy` can set `official_end_tick == end_tick` because post-game freeze starts on
///    the exact deciding tick. Using `i32::MAX` for the final round and requiring
///    `window_end_tick >= end_tick + 1` ensures the deciding kill and all post-round kills
///    are always retained.
/// 2. **Freeze-time artifacts excluded**: Deaths in `[start_tick, freeze_end_tick)` (such as
///    tech-pause server respawns with `weapon == "world"` or pre-match warmup inside round 1's
///    freeze window) are excluded so they cannot corrupt alive rosters or cause real deaths
///    later in the round to be skipped.
/// 3. **Mid-match knife kill rounds preserved**: `awpy`'s `mark_knife_rounds` flags any round
///    whose only kills are knife kills; only pre-match knife rounds (`round_num <= 1` or
///    followed by a round-number reset) are filtered out.
pub(crate) fn filter_competitive_rounds(raw_rounds: &[Round]) -> Vec<CompetitiveRound> {
    let mut chronological: Vec<&Round> = raw_rounds
        .iter()
        .filter(|r| r.reason != 16 && parse_side(&r.winner_side).is_some())
        .collect();
    chronological.sort_by_key(|r| r.end_tick);

    // Determine whether each round marked `is_knife_round` is a genuine pre-match knife round
    // rather than a mid-match competitive round that happened to only contain a knife kill.
    let mut valid: Vec<&Round> = Vec::with_capacity(chronological.len());
    for (idx, &r) in chronological.iter().enumerate() {
        if r.is_knife_round {
            let has_later_reset = chronological[idx + 1..]
                .iter()
                .any(|later| later.round_num <= r.round_num);
            if r.round_num <= 1 || has_later_reset {
                continue;
            }
        }
        valid.push(r);
    }

    let mut out = Vec::with_capacity(valid.len());
    let mut prev_window_end = i32::MIN;

    for (idx, r) in valid.iter().enumerate() {
        let Some(winner_side) = parse_side(&r.winner_side) else {
            continue;
        };

        let freeze_end_tick = r.freeze_end_tick.or(r.start_tick).unwrap_or(r.end_tick);
        let raw_live_start = r
            .freeze_end_tick
            .or(r.start_tick)
            .unwrap_or(if idx == 0 { 0 } else { prev_window_end });
        let live_start_tick = raw_live_start.max(prev_window_end).min(r.end_tick);

        let window_end_tick = if idx + 1 == valid.len() {
            // Final competitive round: no next round exists. Never cap at `official_end_tick`,
            // which `awpy` sets equal to `end_tick` when post-game freeze starts on the exact
            // match-deciding tick.
            i32::MAX
        } else {
            let next_boundary = valid[idx + 1]
                .start_tick
                .or(valid[idx + 1].freeze_end_tick);
            // Post-round kills up to next freeze start count; ignore `official_end_tick <= end_tick`
            // so a kill on `end_tick` itself is never excluded by strict `< window_end_tick`.
            r.official_end_tick
                .filter(|&oe| oe > r.end_tick)
                .or_else(|| next_boundary.filter(|&nb| nb > r.end_tick))
                .unwrap_or_else(|| r.end_tick.saturating_add(1))
                .max(r.end_tick.saturating_add(1))
        };

        prev_window_end = window_end_tick;
        out.push(CompetitiveRound {
            round_number: (out.len() + 1) as u32,
            live_start_tick,
            freeze_end_tick,
            end_tick: r.end_tick,
            window_end_tick,
            winner_side,
            end_reason: parse_round_end_reason(r.reason, &r.reason_name),
        });
    }

    out
}

/// Map a tick to the matching competitive round index, or `None` if the tick falls
/// in warmup, freeze time, a knife round, or outside any competitive round window.
#[inline]
pub(crate) fn find_round_index(rounds: &[CompetitiveRound], tick: i32) -> Option<usize> {
    let pos = rounds.partition_point(|r| r.live_start_tick <= tick);
    let idx = pos.checked_sub(1)?;
    let round = &rounds[idx];
    if tick >= round.live_start_tick && tick < round.window_end_tick {
        Some(idx)
    } else {
        None
    }
}

/// Resolve each round's `(ct_team, t_team)` and every player's stable [`TeamId`]
/// across halftime and overtime side switches using per-round side observations.
pub(crate) fn resolve_stable_teams(
    round_observations: &[HashMap<u64, Side>],
) -> (Vec<(TeamId, TeamId)>, HashMap<u64, TeamId>) {
    let mut player_teams: HashMap<u64, TeamId> = HashMap::with_capacity(12);
    let mut round_sides: Vec<(TeamId, TeamId)> = Vec::with_capacity(round_observations.len());
    let mut last_assignment = (TeamId::A, TeamId::B);

    for obs in round_observations {
        let (ct_team, t_team) = if player_teams.is_empty() {
            // Seed Team A as the starting CT side in the first observed round.
            (TeamId::A, TeamId::B)
        } else {
            let mut votes_ct_is_a: usize = 0;
            let mut votes_ct_is_b: usize = 0;
            for (&steam_id, &side) in obs {
                if let Some(&team) = player_teams.get(&steam_id) {
                    match (team, side) {
                        (TeamId::A, Side::Ct) | (TeamId::B, Side::T) => votes_ct_is_a += 1,
                        (TeamId::B, Side::Ct) | (TeamId::A, Side::T) => votes_ct_is_b += 1,
                    }
                }
            }
            if votes_ct_is_a > votes_ct_is_b {
                (TeamId::A, TeamId::B)
            } else if votes_ct_is_b > votes_ct_is_a {
                (TeamId::B, TeamId::A)
            } else {
                last_assignment
            }
        };

        for (&steam_id, &side) in obs {
            let team = match side {
                Side::Ct => ct_team,
                Side::T => t_team,
            };
            player_teams.entry(steam_id).or_insert(team);
        }

        last_assignment = (ct_team, t_team);
        round_sides.push((ct_team, t_team));
    }

    (round_sides, player_teams)
}

/// Return the in-game [`Side`] for `team` during a round with `(ct_team, t_team)`.
#[inline]
pub(crate) fn side_for_team(team: TeamId, ct_team: TeamId, _t_team: TeamId) -> Side {
    if team == ct_team { Side::Ct } else { Side::T }
}

/// Choose the most frequent non-empty clan team name for players on `team`, falling
/// back to `default_name` when no clan names are recorded (e.g. standard matchmaking).
pub(crate) fn resolve_team_name(
    team: TeamId,
    player_teams: &HashMap<u64, TeamId>,
    player_clans: &HashMap<u64, String>,
    default_name: &str,
) -> String {
    let mut counts: HashMap<&str, usize> = HashMap::new();
    for (&steam_id, &t) in player_teams {
        if t == team {
            if let Some(clan) = player_clans.get(&steam_id) {
                if !clan.is_empty() {
                    *counts.entry(clan.as_str()).or_insert(0) += 1;
                }
            }
        }
    }
    counts
        .into_iter()
        .max_by(|(name_a, count_a), (name_b, count_b)| {
            count_a.cmp(count_b).then_with(|| name_b.cmp(name_a))
        })
        .map(|(name, _)| name.to_string())
        .unwrap_or_else(|| default_name.to_string())
}
