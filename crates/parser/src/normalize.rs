//! Normalization helpers converting raw `awpy` CS2 demo datasets into `cs2-core` IR.

use std::collections::HashMap;

use awpy::{Blind, BombEvent, Damage, Kill, Player, PlayerState, Round};
use cs2_core::{
    BombEventType, ParsedBombEvent, ParsedDamage, ParsedFlash, ParsedKill, ParsedMatch,
    ParsedPlayer, ParsedRound, RoundEndReason, Side, TeamId,
};

use crate::ParseError;

/// Raw demo metadata extracted alongside `awpy` datasets.
#[derive(Debug, Clone)]
pub(crate) struct MatchMetadata {
    pub filename: String,
    pub map_name: String,
    pub tickrate: f64,
    pub playback_time_seconds: Option<f64>,
    pub file_size_bytes: u64,
    pub parse_time_ms: u64,
}

/// Parse an `awpy` side string or numeric team ID into a normalized [`Side`].
pub(crate) fn parse_side(raw: &str) -> Option<Side> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "counter-terrorist" | "ct" | "3" => Some(Side::Ct),
        "terrorist" | "t" | "2" => Some(Side::T),
        _ => None,
    }
}

/// Map a CS2 `RoundEndReason_t` code/name into a normalized [`RoundEndReason`].
pub(crate) fn parse_round_end_reason(reason_code: i32, reason_name: &str) -> RoundEndReason {
    match reason_code {
        1 => RoundEndReason::BombExploded,
        7 => RoundEndReason::BombDefused,
        8 | 9 => RoundEndReason::Elimination,
        12 => RoundEndReason::TimeRanOut,
        _ => match reason_name.trim().to_ascii_lowercase().as_str() {
            "target_bombed" => RoundEndReason::BombExploded,
            "bomb_defused" => RoundEndReason::BombDefused,
            "ct_win" | "terrorists_win" | "t_win" => RoundEndReason::Elimination,
            "target_saved" => RoundEndReason::TimeRanOut,
            _ => RoundEndReason::Unknown,
        },
    }
}

/// Convert a SteamID64 (`Option<u64>`) into `Option<String>`, treating `0` as absent (bot/world).
fn steam_id_string(steam_id: Option<u64>) -> Option<String> {
    steam_id.filter(|&id| id > 0).map(|id| id.to_string())
}

/// Convert a tick into seconds elapsed since a round's freeze-end tick (clamped `>= 0.0`).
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
    pub window_start_tick: i32,
    pub freeze_end_tick: i32,
    pub end_tick: i32,
    pub window_end_tick: i32,
    pub winner_side: Side,
    pub end_reason: RoundEndReason,
}

/// Filter out knife rounds, `game_start` resets, and undecided rounds, then build
/// clean non-overlapping tick windows in chronological order.
pub(crate) fn filter_competitive_rounds(raw_rounds: &[Round]) -> Vec<CompetitiveRound> {
    let mut valid: Vec<&Round> = raw_rounds
        .iter()
        .filter(|r| {
            !r.is_knife_round
                && r.reason != 16 // game_start
                && parse_side(&r.winner_side).is_some()
        })
        .collect();

    valid.sort_by_key(|r| r.end_tick);

    let mut out = Vec::with_capacity(valid.len());
    for (idx, r) in valid.iter().enumerate() {
        let Some(winner_side) = parse_side(&r.winner_side) else {
            continue;
        };
        let freeze_end_tick = r.freeze_end_tick.or(r.start_tick).unwrap_or(r.end_tick);
        let prev_end = if idx > 0 {
            valid[idx - 1]
                .official_end_tick
                .unwrap_or(valid[idx - 1].end_tick.saturating_add(1))
        } else {
            i32::MIN
        };
        let window_start_tick = r
            .start_tick
            .or(r.freeze_end_tick)
            .unwrap_or(prev_end.max(0))
            .max(prev_end);
        let next_start = valid
            .get(idx + 1)
            .and_then(|next| next.start_tick.or(next.freeze_end_tick));
        let window_end_tick = r
            .official_end_tick
            .or(next_start)
            .unwrap_or(i32::MAX);

        out.push(CompetitiveRound {
            round_number: (out.len() + 1) as u32,
            window_start_tick,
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
/// in warmup, a knife round, or outside any competitive round window.
pub(crate) fn find_round_index(rounds: &[CompetitiveRound], tick: i32) -> Option<usize> {
    let pos = rounds.partition_point(|r| r.window_start_tick <= tick);
    let idx = pos.checked_sub(1)?;
    let round = &rounds[idx];
    if tick >= round.window_start_tick && tick < round.window_end_tick {
        Some(idx)
    } else {
        None
    }
}

/// Resolve each round's `(ct_team, t_team)` and every player's stable [`TeamId`]
/// across halftime and overtime side switches using per-round side observations.
pub(crate) fn resolve_stable_teams(
    round_observations: &[HashMap<String, Side>],
) -> (Vec<(TeamId, TeamId)>, HashMap<String, TeamId>) {
    let mut player_teams: HashMap<String, TeamId> = HashMap::new();
    let mut round_sides: Vec<(TeamId, TeamId)> = Vec::with_capacity(round_observations.len());
    let mut last_assignment = (TeamId::A, TeamId::B);

    for obs in round_observations {
        let (ct_team, t_team) = if player_teams.is_empty() {
            // Seed Team A as the starting CT side in the first observed round.
            (TeamId::A, TeamId::B)
        } else {
            let mut votes_ct_is_a: usize = 0;
            let mut votes_ct_is_b: usize = 0;
            for (steam_id, &side) in obs {
                if let Some(&team) = player_teams.get(steam_id) {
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

        for (steam_id, &side) in obs {
            let team = match side {
                Side::Ct => ct_team,
                Side::T => t_team,
            };
            player_teams.entry(steam_id.clone()).or_insert(team);
        }

        last_assignment = (ct_team, t_team);
        round_sides.push((ct_team, t_team));
    }

    (round_sides, player_teams)
}

/// Normalize damage events for a single round:
/// - Tracks every victim's true remaining HP (initialized to `100`) across all hits
///   (including world/fall/self/team damage) so lethal overkill (e.g. 440 AWP headshot)
///   is capped to the victim's exact remaining HP.
/// - Emits only enemy-inflicted health damage (`> 0`).
pub(crate) fn normalize_round_damages(
    raw_damages: &[&Damage],
    freeze_end_tick: i32,
    tickrate: f64,
) -> Vec<ParsedDamage> {
    let mut sorted: Vec<&Damage> = raw_damages.to_vec();
    sorted.sort_by_key(|d| d.tick);

    let mut victim_hp: HashMap<String, i32> = HashMap::new();
    let mut out = Vec::new();

    for dmg in sorted {
        let Some(victim_id) = steam_id_string(dmg.victim_steamid) else {
            continue;
        };
        let current_hp = *victim_hp.entry(victim_id.clone()).or_insert(100);
        let effective_dmg = dmg.dmg_health.max(0).min(current_hp.max(0));

        // Always update the victim's HP from ground-truth post-hit health, even for
        // world/fall/team damage, so subsequent enemy hits cap accurately.
        victim_hp.insert(victim_id.clone(), dmg.health_post.clamp(0, 100));

        if effective_dmg <= 0 {
            continue;
        }

        let Some(victim_side) = dmg.victim_side.as_deref().and_then(parse_side) else {
            continue;
        };
        let attacker_id = steam_id_string(dmg.attacker_steamid);
        let attacker_side = dmg.attacker_side.as_deref().and_then(parse_side);

        // Ignore world/unattributed damage, self-damage, and team damage.
        let Some(ref atk_id) = attacker_id else {
            continue;
        };
        if atk_id == &victim_id {
            continue;
        }
        if let Some(atk_side) = attacker_side {
            if atk_side == victim_side {
                continue;
            }
        }

        out.push(ParsedDamage {
            tick: dmg.tick,
            time_seconds: ticks_to_round_seconds(dmg.tick, freeze_end_tick, tickrate),
            attacker_steam_id: attacker_id,
            victim_steam_id: victim_id,
            attacker_side,
            victim_side,
            dmg_health: effective_dmg,
            weapon: dmg.weapon.to_ascii_lowercase(),
        });
    }

    out
}

/// Normalize all raw `awpy` datasets into a complete [`ParsedMatch`].
#[allow(clippy::too_many_arguments)]
pub(crate) fn build_parsed_match(
    meta: MatchMetadata,
    raw_rounds: &[Round],
    raw_players: &[Player],
    raw_kills: &[Kill],
    raw_damages: &[Damage],
    raw_blinds: &[Blind],
    raw_bombs: &[BombEvent],
    freeze_snapshots: &[PlayerState],
) -> Result<ParsedMatch, ParseError> {
    let comp_rounds = filter_competitive_rounds(raw_rounds);
    if comp_rounds.is_empty() {
        return Err(ParseError::NoCompetitiveRounds);
    }

    let n_rounds = comp_rounds.len();
    let mut round_observations: Vec<HashMap<String, Side>> = vec![HashMap::new(); n_rounds];
    let mut round_equip: Vec<(u32, u32)> = vec![(0, 0); n_rounds];
    let mut player_names: HashMap<String, String> = HashMap::new();
    let mut player_clans: HashMap<String, String> = HashMap::new();

    for p in raw_players {
        if let Some(id) = steam_id_string(p.steamid) {
            if let Some(name) = p.name.as_deref().filter(|s| !s.trim().is_empty()) {
                player_names.insert(id.clone(), name.to_string());
            }
            if let Some(clan) = p.team_clan_name.as_deref().filter(|s| !s.trim().is_empty()) {
                player_clans.insert(id, clan.trim().to_string());
            }
        }
    }

    // Index freeze-end ticks -> competitive round index (handles duplicate ticks by keeping latest).
    let mut freeze_tick_to_round: HashMap<i32, usize> = HashMap::with_capacity(n_rounds);
    for (idx, r) in comp_rounds.iter().enumerate() {
        freeze_tick_to_round.insert(r.freeze_end_tick, idx);
    }

    // Aggregate per-round freeze-end equipment values and player side observations.
    for snap in freeze_snapshots {
        let Some(&round_idx) = freeze_tick_to_round.get(&snap.tick) else {
            continue;
        };
        let Some(side) = snap.side.and_then(parse_side) else {
            continue;
        };
        let equip = snap.equipment_value.max(0) as u32;
        match side {
            Side::Ct => round_equip[round_idx].0 = round_equip[round_idx].0.saturating_add(equip),
            Side::T => round_equip[round_idx].1 = round_equip[round_idx].1.saturating_add(equip),
        }
        if let Some(id) = steam_id_string(snap.steamid) {
            round_observations[round_idx].insert(id.clone(), side);
            if let Some(name) = snap.name.as_deref().filter(|s| !s.trim().is_empty()) {
                player_names.entry(id).or_insert_with(|| name.to_string());
            }
        }
    }

    // Bucket events into competitive rounds and supplement side observations + names.
    let mut kills_by_round: Vec<Vec<&Kill>> = vec![Vec::new(); n_rounds];
    for k in raw_kills {
        let Some(idx) = find_round_index(&comp_rounds, k.tick) else {
            continue;
        };
        if let (Some(id), Some(side)) = (
            steam_id_string(k.attacker_steamid),
            k.attacker_side.as_deref().and_then(parse_side),
        ) {
            round_observations[idx].entry(id.clone()).or_insert(side);
            if let Some(name) = k.attacker_name.as_deref().filter(|s| !s.trim().is_empty()) {
                player_names.entry(id).or_insert_with(|| name.to_string());
            }
        }
        if let (Some(id), Some(side)) = (
            steam_id_string(k.victim_steamid),
            k.victim_side.as_deref().and_then(parse_side),
        ) {
            round_observations[idx].entry(id.clone()).or_insert(side);
            if let Some(name) = k.victim_name.as_deref().filter(|s| !s.trim().is_empty()) {
                player_names.entry(id).or_insert_with(|| name.to_string());
            }
        }
        if let (Some(id), Some(side)) = (
            steam_id_string(k.assister_steamid),
            k.assister_side.as_deref().and_then(parse_side),
        ) {
            round_observations[idx].entry(id.clone()).or_insert(side);
            if let Some(name) = k.assister_name.as_deref().filter(|s| !s.trim().is_empty()) {
                player_names.entry(id).or_insert_with(|| name.to_string());
            }
        }
        kills_by_round[idx].push(k);
    }

    let mut damages_by_round: Vec<Vec<&Damage>> = vec![Vec::new(); n_rounds];
    for d in raw_damages {
        let Some(idx) = find_round_index(&comp_rounds, d.tick) else {
            continue;
        };
        if let (Some(id), Some(side)) = (
            steam_id_string(d.attacker_steamid),
            d.attacker_side.as_deref().and_then(parse_side),
        ) {
            round_observations[idx].entry(id.clone()).or_insert(side);
            if let Some(name) = d.attacker_name.as_deref().filter(|s| !s.trim().is_empty()) {
                player_names.entry(id).or_insert_with(|| name.to_string());
            }
        }
        if let (Some(id), Some(side)) = (
            steam_id_string(d.victim_steamid),
            d.victim_side.as_deref().and_then(parse_side),
        ) {
            round_observations[idx].entry(id.clone()).or_insert(side);
            if let Some(name) = d.victim_name.as_deref().filter(|s| !s.trim().is_empty()) {
                player_names.entry(id).or_insert_with(|| name.to_string());
            }
        }
        damages_by_round[idx].push(d);
    }

    let mut blinds_by_round: Vec<Vec<&Blind>> = vec![Vec::new(); n_rounds];
    for b in raw_blinds {
        let Some(idx) = find_round_index(&comp_rounds, b.tick) else {
            continue;
        };
        if let (Some(id), Some(side)) = (
            steam_id_string(b.attacker_steamid),
            b.attacker_side.as_deref().and_then(parse_side),
        ) {
            round_observations[idx].entry(id.clone()).or_insert(side);
            if let Some(name) = b.attacker_name.as_deref().filter(|s| !s.trim().is_empty()) {
                player_names.entry(id).or_insert_with(|| name.to_string());
            }
        }
        if let (Some(id), Some(side)) = (
            steam_id_string(b.victim_steamid),
            b.victim_side.as_deref().and_then(parse_side),
        ) {
            round_observations[idx].entry(id.clone()).or_insert(side);
            if let Some(name) = b.victim_name.as_deref().filter(|s| !s.trim().is_empty()) {
                player_names.entry(id).or_insert_with(|| name.to_string());
            }
        }
        blinds_by_round[idx].push(b);
    }

    let mut bombs_by_round: Vec<Vec<&BombEvent>> = vec![Vec::new(); n_rounds];
    for b in raw_bombs {
        if let Some(idx) = find_round_index(&comp_rounds, b.tick) {
            bombs_by_round[idx].push(b);
        }
    }

    let (round_team_sides, mut player_teams) = resolve_stable_teams(&round_observations);

    // Assign any roster players seen only in `raw_players` (e.g., quiet player with last known side).
    let last_round_sides = round_team_sides
        .last()
        .copied()
        .unwrap_or((TeamId::A, TeamId::B));
    for p in raw_players {
        if let Some(id) = steam_id_string(p.steamid) {
            if let std::collections::hash_map::Entry::Vacant(entry) = player_teams.entry(id) {
                if let Some(side) = p.side.as_deref().and_then(parse_side) {
                    let team = match side {
                        Side::Ct => last_round_sides.0,
                        Side::T => last_round_sides.1,
                    };
                    entry.insert(team);
                }
            }
        }
    }

    let team_a_name = resolve_team_name(TeamId::A, &player_teams, &player_clans, "Team A");
    let team_b_name = resolve_team_name(TeamId::B, &player_teams, &player_clans, "Team B");
    let team_a_starting_side = match round_team_sides.first().copied() {
        Some((TeamId::A, _)) => Side::Ct,
        Some((_, TeamId::A)) => Side::T,
        _ => Side::Ct,
    };

    // Build normalized rounds.
    let mut parsed_rounds = Vec::with_capacity(n_rounds);
    for (idx, comp) in comp_rounds.iter().enumerate() {
        let (ct_team, t_team) = round_team_sides[idx];
        let winner = match comp.winner_side {
            Side::Ct => ct_team,
            Side::T => t_team,
        };
        let duration_seconds =
            ticks_to_round_seconds(comp.end_tick, comp.freeze_end_tick, meta.tickrate);

        // Normalize kills in chronological order.
        kills_by_round[idx].sort_by_key(|k| k.tick);
        let kills: Vec<ParsedKill> = kills_by_round[idx]
            .iter()
            .filter_map(|k| {
                let victim_steam_id = steam_id_string(k.victim_steamid)?;
                let victim_side = k.victim_side.as_deref().and_then(parse_side)?;
                Some(ParsedKill {
                    tick: k.tick,
                    time_seconds: ticks_to_round_seconds(
                        k.tick,
                        comp.freeze_end_tick,
                        meta.tickrate,
                    ),
                    attacker_steam_id: steam_id_string(k.attacker_steamid),
                    victim_steam_id,
                    assister_steam_id: steam_id_string(k.assister_steamid),
                    attacker_side: k.attacker_side.as_deref().and_then(parse_side),
                    victim_side,
                    weapon: k.weapon.to_ascii_lowercase(),
                    headshot: k.headshot,
                    assisted_flash: k.assist_flash,
                    penetrated: k.penetrated > 0,
                    thru_smoke: k.thrusmoke,
                })
            })
            .collect();

        // Normalize damages (enemy only, lethal overkill capped).
        let damages =
            normalize_round_damages(&damages_by_round[idx], comp.freeze_end_tick, meta.tickrate);

        // Normalize flashes in chronological order.
        blinds_by_round[idx].sort_by_key(|b| b.tick);
        let flashes: Vec<ParsedFlash> = blinds_by_round[idx]
            .iter()
            .filter_map(|b| {
                if !b.duration.is_finite() || b.duration <= 0.0 {
                    return None;
                }
                let attacker_steam_id = steam_id_string(b.attacker_steamid)?;
                let victim_steam_id = steam_id_string(b.victim_steamid)?;
                let attacker_side = b.attacker_side.as_deref().and_then(parse_side)?;
                let victim_side = b.victim_side.as_deref().and_then(parse_side)?;
                Some(ParsedFlash {
                    tick: b.tick,
                    time_seconds: ticks_to_round_seconds(
                        b.tick,
                        comp.freeze_end_tick,
                        meta.tickrate,
                    ),
                    attacker_steam_id,
                    victim_steam_id,
                    attacker_side,
                    victim_side,
                    blind_duration: f64::from(b.duration),
                })
            })
            .collect();

        // Normalize bomb events (Planted, Defused, Exploded).
        bombs_by_round[idx].sort_by_key(|b| b.tick);
        let mut bomb_events: Vec<ParsedBombEvent> = bombs_by_round[idx]
            .iter()
            .filter_map(|b| {
                let event_type = match b.event.as_str() {
                    "finish_plant" => BombEventType::Planted,
                    "defuse" => BombEventType::Defused,
                    _ => return None,
                };
                Some(ParsedBombEvent {
                    tick: b.tick,
                    time_seconds: ticks_to_round_seconds(
                        b.tick,
                        comp.freeze_end_tick,
                        meta.tickrate,
                    ),
                    event_type,
                    player_steam_id: steam_id_string(b.steamid),
                    site: b.bombsite.clone(),
                })
            })
            .collect();

        if comp.end_reason == RoundEndReason::BombExploded
            && !bomb_events
                .iter()
                .any(|e| e.event_type == BombEventType::Exploded)
        {
            let planted = bomb_events
                .iter()
                .rev()
                .find(|e| e.event_type == BombEventType::Planted);
            let planter_id = planted.and_then(|p| p.player_steam_id.clone());
            let planted_site = planted.and_then(|p| p.site.clone());
            bomb_events.push(ParsedBombEvent {
                tick: comp.end_tick,
                time_seconds: duration_seconds,
                event_type: BombEventType::Exploded,
                player_steam_id: planter_id,
                site: planted_site,
            });
        }

        let (ct_equip_value, t_equip_value) = round_equip[idx];
        parsed_rounds.push(ParsedRound {
            round_number: comp.round_number,
            ct_team,
            t_team,
            winner,
            winner_side: comp.winner_side,
            end_reason: comp.end_reason,
            freeze_end_tick: comp.freeze_end_tick,
            end_tick: comp.end_tick,
            duration_seconds,
            ct_equip_value,
            t_equip_value,
            kills,
            damages,
            flashes,
            bomb_events,
        });
    }

    // Build deterministic sorted roster.
    let mut players: Vec<ParsedPlayer> = player_teams
        .into_iter()
        .map(|(steam_id, team)| {
            let name = player_names
                .get(&steam_id)
                .cloned()
                .unwrap_or_else(|| format!("Player {}", &steam_id[steam_id.len().saturating_sub(4)..]));
            ParsedPlayer {
                steam_id,
                name,
                team,
            }
        })
        .collect();
    players.sort_by(|a, b| {
        (a.team.as_str(), a.name.to_ascii_lowercase(), &a.steam_id).cmp(&(
            b.team.as_str(),
            b.name.to_ascii_lowercase(),
            &b.steam_id,
        ))
    });

    let duration_seconds = meta
        .playback_time_seconds
        .filter(|d| d.is_finite() && *d > 0.0)
        .unwrap_or_else(|| parsed_rounds.iter().map(|r| r.duration_seconds).sum());

    Ok(ParsedMatch {
        filename: meta.filename,
        map_name: meta.map_name,
        tickrate: meta.tickrate,
        duration_seconds,
        file_size_bytes: meta.file_size_bytes,
        parse_time_ms: meta.parse_time_ms,
        team_a_name,
        team_b_name,
        team_a_starting_side,
        players,
        rounds: parsed_rounds,
    })
}

/// Choose the most frequent non-empty clan team name for players on `team`, falling
/// back to `default_name` when no clan names are recorded (e.g. standard matchmaking).
fn resolve_team_name(
    team: TeamId,
    player_teams: &HashMap<String, TeamId>,
    player_clans: &HashMap<String, String>,
    default_name: &str,
) -> String {
    let mut counts: HashMap<&str, usize> = HashMap::new();
    for (steam_id, &t) in player_teams {
        if t == team {
            if let Some(clan) = player_clans.get(steam_id) {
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
