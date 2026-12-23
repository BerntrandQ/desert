//! Normalization helpers converting raw `awpy` CS2 demo datasets into `cs2-core` IR.

use std::collections::HashMap;

use awpy::{Blind, BombEvent, Damage, Kill, Player, Shot};
use cs2_core::{
    BombEventType, Hitgroup, ParsedBombEvent, ParsedDamage, ParsedFlash, ParsedKill, ParsedMatch,
    ParsedPlayer, ParsedRound, ParsedShot, ParsedSpottedEvent, RoundEndReason, Side, TeamId,
};

use crate::ParseError;
use crate::rounds::{
    CompetitiveRound, find_round_index, parse_side, resolve_stable_teams, resolve_team_name,
    side_for_team, ticks_to_round_seconds,
};
use crate::telemetry::{RawSpottedEvent, ShotKinematics, TickTelemetry};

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

/// Filter an optional SteamID64 (`Option<u64>`), treating `0` as absent (bot/world).
#[inline]
pub(crate) fn valid_steam_id(steam_id: Option<u64>) -> Option<u64> {
    steam_id.filter(|&id| id > 0)
}

/// Small cache mapping numeric SteamID64s to formatted decimal strings so each
/// player's ID is allocated once per match instead of once per event.
struct SteamIdCache {
    map: HashMap<u64, String>,
}

impl SteamIdCache {
    fn new() -> Self {
        Self {
            map: HashMap::with_capacity(16),
        }
    }

    #[inline]
    fn get(&mut self, id: u64) -> String {
        self.map
            .entry(id)
            .or_insert_with(|| id.to_string())
            .clone()
    }
}

/// Normalize a CS2 weapon name: lowercase and strip any leading `weapon_` prefix
/// (which `weapon_fire` includes while `player_death`/`player_hurt` omit).
pub(crate) fn normalize_weapon_name(raw: &str) -> String {
    let trimmed = raw.trim();
    let stripped = if trimmed.len() >= 7 && trimmed[..7].eq_ignore_ascii_case("weapon_") {
        &trimmed[7..]
    } else {
        trimmed
    };
    stripped.to_ascii_lowercase()
}

/// Returns `true` if a normalized (lowercase, prefix-stripped) weapon name represents
/// a projectile firearm (rifles, pistols, SMGs, shotguns, snipers, LMGs) rather than
/// melee, grenades, C4, Zeus/taser, or world damage.
pub(crate) fn is_firearm_weapon(weapon: &str) -> bool {
    if weapon.is_empty() {
        return false;
    }
    !(weapon.contains("knife")
        || weapon.contains("bayonet")
        || weapon.contains("grenade")
        || weapon.contains("flashbang")
        || weapon.contains("molotov")
        || weapon.contains("incendiary")
        || weapon.contains("inferno")
        || weapon.contains("decoy")
        || weapon.contains("c4")
        || weapon == "taser"
        || weapon == "world"
        || weapon == "healthshot"
        || weapon == "snowball"
        || weapon == "breachcharge"
        || weapon == "bumpmine")
}

/// Map a CS2 `HitGroup_t` code/name into a normalized [`Hitgroup`].
pub(crate) fn parse_hitgroup(hitgroup_code: i32, hitgroup_name: &str) -> Hitgroup {
    match hitgroup_code {
        1 => Hitgroup::Head,
        2 => Hitgroup::Chest,
        3 => Hitgroup::Stomach,
        4 => Hitgroup::LeftArm,
        5 => Hitgroup::RightArm,
        6 => Hitgroup::LeftLeg,
        7 => Hitgroup::RightLeg,
        8 => Hitgroup::Neck,
        _ => {
            let trimmed = hitgroup_name.trim();
            if trimmed.eq_ignore_ascii_case("head") {
                Hitgroup::Head
            } else if trimmed.eq_ignore_ascii_case("chest") {
                Hitgroup::Chest
            } else if trimmed.eq_ignore_ascii_case("stomach") {
                Hitgroup::Stomach
            } else if trimmed.eq_ignore_ascii_case("left_arm")
                || trimmed.eq_ignore_ascii_case("leftarm")
            {
                Hitgroup::LeftArm
            } else if trimmed.eq_ignore_ascii_case("right_arm")
                || trimmed.eq_ignore_ascii_case("rightarm")
            {
                Hitgroup::RightArm
            } else if trimmed.eq_ignore_ascii_case("left_leg")
                || trimmed.eq_ignore_ascii_case("leftleg")
            {
                Hitgroup::LeftLeg
            } else if trimmed.eq_ignore_ascii_case("right_leg")
                || trimmed.eq_ignore_ascii_case("rightleg")
            {
                Hitgroup::RightLeg
            } else if trimmed.eq_ignore_ascii_case("neck") {
                Hitgroup::Neck
            } else {
                Hitgroup::Generic
            }
        }
    }
}

/// Normalize damage events for a single round:
/// - Tracks every victim's true remaining HP (initialized to `100`) across all hits
///   (including world/fall/self/team damage) so lethal overkill (e.g. 440 AWP headshot)
///   is capped to the victim's exact remaining HP.
/// - Emits only enemy-inflicted health damage (`> 0`), tagged with normalized [`Hitgroup`].
pub(crate) fn normalize_round_damages(
    raw_damages: &[&Damage],
    freeze_end_tick: i32,
    tickrate: f64,
    player_teams: &HashMap<u64, TeamId>,
    ct_team: TeamId,
    t_team: TeamId,
) -> Vec<ParsedDamage> {
    let mut sorted: Vec<&Damage> = raw_damages.to_vec();
    sorted.sort_by_key(|d| d.tick);

    let mut victim_hp: HashMap<u64, i32> = HashMap::with_capacity(10);
    let mut id_cache = SteamIdCache::new();
    let mut out = Vec::with_capacity(sorted.len());

    for dmg in sorted {
        let Some(victim_id) = valid_steam_id(dmg.victim_steamid) else {
            continue;
        };
        let current_hp = *victim_hp.entry(victim_id).or_insert(100);
        let effective_dmg = dmg.dmg_health.max(0).min(current_hp.max(0));

        // Always update the victim's HP from ground-truth post-hit health, even for
        // world/fall/team damage, so subsequent enemy hits cap accurately.
        victim_hp.insert(victim_id, dmg.health_post.clamp(0, 100));

        if effective_dmg <= 0 {
            continue;
        }

        let Some(victim_side) = dmg
            .victim_side
            .as_deref()
            .and_then(parse_side)
            .or_else(|| {
                player_teams
                    .get(&victim_id)
                    .map(|&team| side_for_team(team, ct_team, t_team))
            })
        else {
            continue;
        };

        let Some(attacker_id) = valid_steam_id(dmg.attacker_steamid) else {
            continue;
        };
        if attacker_id == victim_id {
            continue;
        }
        let attacker_side = dmg
            .attacker_side
            .as_deref()
            .and_then(parse_side)
            .or_else(|| {
                player_teams
                    .get(&attacker_id)
                    .map(|&team| side_for_team(team, ct_team, t_team))
            });
        if attacker_side == Some(victim_side) {
            continue;
        }

        out.push(ParsedDamage {
            tick: dmg.tick,
            time_seconds: ticks_to_round_seconds(dmg.tick, freeze_end_tick, tickrate),
            attacker_steam_id: Some(id_cache.get(attacker_id)),
            victim_steam_id: id_cache.get(victim_id),
            attacker_side,
            victim_side,
            dmg_health: effective_dmg,
            weapon: normalize_weapon_name(&dmg.weapon),
            hitgroup: parse_hitgroup(dmg.hitgroup, &dmg.hitgroup_name),
        });
    }

    out
}

/// Record a player side observation and fallback name into per-round/match maps.
#[inline]
fn record_observation(
    round_obs: &mut HashMap<u64, Side>,
    player_names: &mut HashMap<u64, String>,
    steam_id: Option<u64>,
    side_str: Option<&str>,
    name_str: Option<&str>,
) {
    if let (Some(id), Some(side)) = (valid_steam_id(steam_id), side_str.and_then(parse_side)) {
        round_obs.entry(id).or_insert(side);
        if let Some(name) = name_str.filter(|s| !s.trim().is_empty()) {
            player_names.entry(id).or_insert_with(|| name.to_string());
        }
    }
}

/// Normalize all raw `awpy` datasets and entity telemetry into a complete [`ParsedMatch`].
#[allow(clippy::too_many_arguments)]
pub(crate) fn build_parsed_match(
    meta: MatchMetadata,
    comp_rounds: &[CompetitiveRound],
    raw_players: &[Player],
    raw_kills: &[Kill],
    raw_damages: &[Damage],
    raw_blinds: &[Blind],
    raw_bombs: &[BombEvent],
    raw_shots: &[Shot],
    telemetry: &TickTelemetry,
) -> Result<ParsedMatch, ParseError> {
    if comp_rounds.is_empty() {
        return Err(ParseError::NoCompetitiveRounds);
    }

    let n_rounds = comp_rounds.len();
    let mut round_observations: Vec<HashMap<u64, Side>> =
        (0..n_rounds).map(|_| HashMap::with_capacity(12)).collect();
    let mut round_equip: Vec<(u32, u32)> = vec![(0, 0); n_rounds];
    let mut player_names: HashMap<u64, String> = HashMap::with_capacity(16);
    let mut player_clans: HashMap<u64, String> = HashMap::with_capacity(16);

    for p in raw_players {
        if let Some(id) = valid_steam_id(p.steamid) {
            if let Some(name) = p.name.as_deref().filter(|s| !s.trim().is_empty()) {
                player_names.insert(id, name.to_string());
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
    for snap in &telemetry.freeze_snapshots {
        let Some(&round_idx) = freeze_tick_to_round.get(&snap.tick) else {
            continue;
        };
        match snap.side {
            Side::Ct => {
                round_equip[round_idx].0 =
                    round_equip[round_idx].0.saturating_add(snap.equipment_value);
            }
            Side::T => {
                round_equip[round_idx].1 =
                    round_equip[round_idx].1.saturating_add(snap.equipment_value);
            }
        }
        if let Some(id) = valid_steam_id(snap.steam_id) {
            round_observations[round_idx].insert(id, snap.side);
            if let Some(name) = snap.name.as_deref().filter(|s| !s.trim().is_empty()) {
                player_names.entry(id).or_insert_with(|| name.to_string());
            }
        }
    }

    // Bucket events into competitive rounds and supplement side observations + names.
    let mut kills_by_round: Vec<Vec<&Kill>> =
        (0..n_rounds).map(|_| Vec::with_capacity(8)).collect();
    for k in raw_kills {
        let Some(idx) = find_round_index(comp_rounds, k.tick) else {
            continue;
        };
        let obs = &mut round_observations[idx];
        record_observation(
            obs,
            &mut player_names,
            k.attacker_steamid,
            k.attacker_side.as_deref(),
            k.attacker_name.as_deref(),
        );
        record_observation(
            obs,
            &mut player_names,
            k.victim_steamid,
            k.victim_side.as_deref(),
            k.victim_name.as_deref(),
        );
        record_observation(
            obs,
            &mut player_names,
            k.assister_steamid,
            k.assister_side.as_deref(),
            k.assister_name.as_deref(),
        );
        kills_by_round[idx].push(k);
    }

    let mut damages_by_round: Vec<Vec<&Damage>> =
        (0..n_rounds).map(|_| Vec::with_capacity(24)).collect();
    for d in raw_damages {
        let Some(idx) = find_round_index(comp_rounds, d.tick) else {
            continue;
        };
        let obs = &mut round_observations[idx];
        record_observation(
            obs,
            &mut player_names,
            d.attacker_steamid,
            d.attacker_side.as_deref(),
            d.attacker_name.as_deref(),
        );
        record_observation(
            obs,
            &mut player_names,
            d.victim_steamid,
            d.victim_side.as_deref(),
            d.victim_name.as_deref(),
        );
        damages_by_round[idx].push(d);
    }

    let mut blinds_by_round: Vec<Vec<&Blind>> =
        (0..n_rounds).map(|_| Vec::with_capacity(8)).collect();
    for b in raw_blinds {
        let Some(idx) = find_round_index(comp_rounds, b.tick) else {
            continue;
        };
        let obs = &mut round_observations[idx];
        record_observation(
            obs,
            &mut player_names,
            b.attacker_steamid,
            b.attacker_side.as_deref(),
            b.attacker_name.as_deref(),
        );
        record_observation(
            obs,
            &mut player_names,
            b.victim_steamid,
            b.victim_side.as_deref(),
            b.victim_name.as_deref(),
        );
        blinds_by_round[idx].push(b);
    }

    let mut bombs_by_round: Vec<Vec<&BombEvent>> =
        (0..n_rounds).map(|_| Vec::with_capacity(4)).collect();
    for b in raw_bombs {
        if let Some(idx) = find_round_index(comp_rounds, b.tick) {
            bombs_by_round[idx].push(b);
        }
    }

    let mut shots_by_round: Vec<Vec<&Shot>> =
        (0..n_rounds).map(|_| Vec::with_capacity(64)).collect();
    for s in raw_shots {
        let Some(idx) = find_round_index(comp_rounds, s.tick) else {
            continue;
        };
        record_observation(
            &mut round_observations[idx],
            &mut player_names,
            s.steamid,
            s.side.as_deref(),
            s.name.as_deref(),
        );
        shots_by_round[idx].push(s);
    }

    let mut spotted_by_round: Vec<Vec<RawSpottedEvent>> =
        (0..n_rounds).map(|_| Vec::with_capacity(32)).collect();
    for &sp in &telemetry.spotted_events {
        if let Some(idx) = find_round_index(comp_rounds, sp.tick) {
            spotted_by_round[idx].push(sp);
        }
    }

    let (round_team_sides, mut player_teams) = resolve_stable_teams(&round_observations);

    // Assign any roster players seen only in `raw_players` (e.g., quiet player with last known side).
    let last_round_sides = round_team_sides
        .last()
        .copied()
        .unwrap_or((TeamId::A, TeamId::B));
    for p in raw_players {
        if let Some(id) = valid_steam_id(p.steamid) {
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

    let mut id_cache = SteamIdCache::new();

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
        // Fall back to resolved roster side whenever `k.victim_side` or `k.attacker_side`
        // is absent/unresolved (e.g. player disconnected on kill tick) so real kills are never dropped.
        kills_by_round[idx].sort_by_key(|k| k.tick);
        let mut kills = Vec::with_capacity(kills_by_round[idx].len());
        for k in &kills_by_round[idx] {
            let Some(victim_id) = valid_steam_id(k.victim_steamid) else {
                continue;
            };
            let Some(victim_side) = k
                .victim_side
                .as_deref()
                .and_then(parse_side)
                .or_else(|| {
                    player_teams
                        .get(&victim_id)
                        .map(|&team| side_for_team(team, ct_team, t_team))
                })
            else {
                continue;
            };
            let attacker_id = valid_steam_id(k.attacker_steamid);
            let attacker_side = k
                .attacker_side
                .as_deref()
                .and_then(parse_side)
                .or_else(|| {
                    attacker_id.and_then(|aid| {
                        player_teams
                            .get(&aid)
                            .map(|&team| side_for_team(team, ct_team, t_team))
                    })
                });

            kills.push(ParsedKill {
                tick: k.tick,
                time_seconds: ticks_to_round_seconds(k.tick, comp.freeze_end_tick, meta.tickrate),
                attacker_steam_id: attacker_id.map(|id| id_cache.get(id)),
                victim_steam_id: id_cache.get(victim_id),
                assister_steam_id: valid_steam_id(k.assister_steamid).map(|id| id_cache.get(id)),
                attacker_side,
                victim_side,
                weapon: normalize_weapon_name(&k.weapon),
                headshot: k.headshot,
                assisted_flash: k.assist_flash,
                penetrated: k.penetrated > 0,
                thru_smoke: k.thrusmoke,
            });
        }

        // Normalize damages (enemy only, lethal overkill capped, with hitgroup).
        let damages = normalize_round_damages(
            &damages_by_round[idx],
            comp.freeze_end_tick,
            meta.tickrate,
            &player_teams,
            ct_team,
            t_team,
        );

        // Normalize firearm shots in chronological order, enriched with velocity/ground kinematics.
        shots_by_round[idx].sort_by_key(|s| s.tick);
        let mut shots = Vec::with_capacity(shots_by_round[idx].len());
        for s in &shots_by_round[idx] {
            let weapon = normalize_weapon_name(&s.weapon);
            if !is_firearm_weapon(&weapon) {
                continue;
            }
            let Some(player_id) = valid_steam_id(s.steamid) else {
                continue;
            };
            let Some(player_side) = s
                .side
                .as_deref()
                .and_then(parse_side)
                .or_else(|| {
                    player_teams
                        .get(&player_id)
                        .map(|&team| side_for_team(team, ct_team, t_team))
                })
            else {
                continue;
            };
            let kin: ShotKinematics = telemetry
                .shot_kinematics
                .get(&(s.tick, player_id))
                .copied()
                .unwrap_or_default();
            shots.push(ParsedShot {
                tick: s.tick,
                time_seconds: ticks_to_round_seconds(s.tick, comp.freeze_end_tick, meta.tickrate),
                player_steam_id: id_cache.get(player_id),
                player_side,
                weapon,
                velocity_2d: kin.velocity_2d,
                on_ground: kin.on_ground,
            });
        }

        // Normalize spotted rising edges in chronological order.
        spotted_by_round[idx].sort_by_key(|sp| sp.tick);
        let mut spotted_events = Vec::with_capacity(spotted_by_round[idx].len());
        for sp in &spotted_by_round[idx] {
            spotted_events.push(ParsedSpottedEvent {
                tick: sp.tick,
                time_seconds: ticks_to_round_seconds(sp.tick, comp.freeze_end_tick, meta.tickrate),
                spotter_steam_id: id_cache.get(sp.spotter_steam_id),
                spotted_steam_id: id_cache.get(sp.spotted_steam_id),
            });
        }

        // Normalize flashes in chronological order.
        blinds_by_round[idx].sort_by_key(|b| b.tick);
        let mut flashes = Vec::with_capacity(blinds_by_round[idx].len());
        for b in &blinds_by_round[idx] {
            if !b.duration.is_finite() || b.duration <= 0.0 {
                continue;
            }
            let Some(attacker_id) = valid_steam_id(b.attacker_steamid) else {
                continue;
            };
            let Some(victim_id) = valid_steam_id(b.victim_steamid) else {
                continue;
            };
            let Some(attacker_side) = b
                .attacker_side
                .as_deref()
                .and_then(parse_side)
                .or_else(|| {
                    player_teams
                        .get(&attacker_id)
                        .map(|&team| side_for_team(team, ct_team, t_team))
                })
            else {
                continue;
            };
            let Some(victim_side) = b
                .victim_side
                .as_deref()
                .and_then(parse_side)
                .or_else(|| {
                    player_teams
                        .get(&victim_id)
                        .map(|&team| side_for_team(team, ct_team, t_team))
                })
            else {
                continue;
            };
            flashes.push(ParsedFlash {
                tick: b.tick,
                time_seconds: ticks_to_round_seconds(b.tick, comp.freeze_end_tick, meta.tickrate),
                attacker_steam_id: id_cache.get(attacker_id),
                victim_steam_id: id_cache.get(victim_id),
                attacker_side,
                victim_side,
                blind_duration: f64::from(b.duration),
            });
        }

        // Normalize bomb events (Planted, Defused, Exploded).
        bombs_by_round[idx].sort_by_key(|b| b.tick);
        let mut bomb_events = Vec::with_capacity(bombs_by_round[idx].len() + 1);
        for b in &bombs_by_round[idx] {
            let event_type = match b.event.as_str() {
                "finish_plant" => BombEventType::Planted,
                "defuse" => BombEventType::Defused,
                _ => continue,
            };
            bomb_events.push(ParsedBombEvent {
                tick: b.tick,
                time_seconds: ticks_to_round_seconds(b.tick, comp.freeze_end_tick, meta.tickrate),
                event_type,
                player_steam_id: valid_steam_id(b.steamid).map(|id| id_cache.get(id)),
                site: b.bombsite.clone(),
            });
        }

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
            shots,
            spotted_events,
            flashes,
            bomb_events,
        });
    }

    // Build deterministic sorted roster.
    let mut players: Vec<ParsedPlayer> = Vec::with_capacity(player_teams.len());
    for (id, team) in player_teams {
        let steam_id = id_cache.get(id);
        let name = player_names.remove(&id).unwrap_or_else(|| {
            format!("Player {}", &steam_id[steam_id.len().saturating_sub(4)..])
        });
        players.push(ParsedPlayer {
            steam_id,
            name,
            team,
        });
    }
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
