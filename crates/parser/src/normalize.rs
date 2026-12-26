//! Normalization helpers converting raw `awpy` CS2 demo datasets into `cs2-core` IR.

use std::collections::HashMap;

use awpy::{Blind, BombEvent, Damage, Kill, Player, Shot};
use cs2_core::{
    BombEventType, Hitgroup, ParsedBombEvent, ParsedDamage, ParsedFlash, ParsedKill, ParsedMatch,
    ParsedPlayer, ParsedRound, ParsedShot, ParsedSpottedEvent, REPLAY_FLAG_ALIVE,
    REPLAY_FLAG_HAS_BOMB, ReplayBombAction, ReplayFrame, ReplayKill, ReplayPlayer, ReplayUtility,
    RoundEndReason, RoundReplay, Side, TeamId,
};

use crate::ParseError;
use crate::rounds::{
    CompetitiveRound, find_round_index, parse_side, resolve_stable_teams, resolve_team_name,
    side_for_team, ticks_to_round_seconds,
};
use crate::telemetry::{RawReplaySample, RawSpottedEvent, ShotKinematics, TickTelemetry};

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

/// Raw utility detonation/active window extracted from legacy game events.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RawUtilityEvent {
    /// One of `"smoke"`, `"molotov"`, `"he"`, `"flash"`.
    pub kind: &'static str,
    pub start_tick: i32,
    pub end_tick: i32,
    pub x: i32,
    pub y: i32,
    pub z: i32,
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

/// Resolves shooter kinematics across `(tick - 1, tick)` to account for CS2 subtick
/// firing where a player fires while counter-strafed and begins accelerating before
/// the end of the server tick.
///
/// Prefers grounded samples over airborne samples, and when both are grounded
/// (or neither is grounded) picks the sample with the smaller finite `velocity_2d`.
pub(crate) fn resolve_subtick_shot_kinematics(
    shot_kinematics: &HashMap<(i32, u64), ShotKinematics>,
    tick: i32,
    player_id: u64,
) -> ShotKinematics {
    let curr = shot_kinematics.get(&(tick, player_id)).copied();
    let prev = if tick > 0 {
        shot_kinematics
            .get(&(tick.saturating_sub(1), player_id))
            .copied()
    } else {
        None
    };

    match (prev, curr) {
        (Some(p), Some(c)) => pick_better_shot_kinematics(p, c),
        (Some(p), None) => p,
        (None, Some(c)) => c,
        (None, None) => ShotKinematics::default(),
    }
}

fn pick_better_shot_kinematics(prev: ShotKinematics, curr: ShotKinematics) -> ShotKinematics {
    let p_vel = prev.velocity_2d.filter(|v| v.is_finite() && *v >= 0.0);
    let c_vel = curr.velocity_2d.filter(|v| v.is_finite() && *v >= 0.0);
    match (p_vel, c_vel) {
        (Some(pv), Some(cv)) => {
            let p_grounded = prev.on_ground.unwrap_or(true);
            let c_grounded = curr.on_ground.unwrap_or(true);
            match (p_grounded, c_grounded) {
                (true, false) => prev,
                (false, true) => curr,
                _ => {
                    if pv < cv {
                        prev
                    } else {
                        curr
                    }
                }
            }
        }
        (Some(_), None) => prev,
        (None, Some(_)) => curr,
        (None, None) => {
            if prev.on_ground == Some(true) && curr.on_ground != Some(true) {
                prev
            } else {
                curr
            }
        }
    }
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

/// Round a timestamp in seconds to 2 decimal places for compact JSON output.
#[inline]
fn round2(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

/// Convert an optional finite world coordinate (`f32`) to an integer Hammer unit.
#[inline]
fn opt_coord(v: Option<f32>) -> Option<i32> {
    v.filter(|x| x.is_finite()).map(|x| x.round() as i32)
}

/// Look up a player's `(x, y, z)` in a single `ReplayFrame` (whose `p` slice is sorted by `player_idx`).
#[inline]
fn frame_player_pos(frame: &ReplayFrame, player_idx: usize) -> Option<(i32, i32, i32)> {
    let target = player_idx as i32;
    let pos = frame.p.binary_search_by_key(&target, |t| t[0]).ok()?;
    let tuple = frame.p[pos];
    Some((tuple[1], tuple[2], tuple[3]))
}

/// Look up or linearly interpolate a player's `(x, y, z)` at `target_tick` from sampled frames.
fn interpolate_player_pos(
    frame_ticks: &[i32],
    frames: &[ReplayFrame],
    player_idx: usize,
    target_tick: i32,
) -> Option<(i32, i32, i32)> {
    if frames.is_empty() {
        return None;
    }
    let pos = frame_ticks.partition_point(|&t| t < target_tick);

    // Exact tick match.
    if pos < frames.len() && frame_ticks[pos] == target_tick {
        if let Some(coords) = frame_player_pos(&frames[pos], player_idx) {
            return Some(coords);
        }
    }

    // Nearest frame strictly before `target_tick` containing `player_idx`.
    let prev = (0..pos.min(frames.len())).rev().find_map(|i| {
        frame_player_pos(&frames[i], player_idx).map(|coords| (frame_ticks[i], coords))
    });

    // Nearest frame at or after `target_tick` containing `player_idx`.
    let next = (pos..frames.len()).find_map(|i| {
        frame_player_pos(&frames[i], player_idx).map(|coords| (frame_ticks[i], coords))
    });

    match (prev, next) {
        (Some((t0, (x0, y0, z0))), Some((t1, (x1, y1, z1)))) if t1 > t0 => {
            let alpha = f64::from(target_tick - t0) / f64::from(t1 - t0);
            let lerp = |a: i32, b: i32| (f64::from(a) + alpha * f64::from(b - a)).round() as i32;
            Some((lerp(x0, x1), lerp(y0, y1), lerp(z0, z1)))
        }
        (Some((_, coords)), None) | (None, Some((_, coords))) => Some(coords),
        (Some((_, coords)), Some(_)) => Some(coords),
        (None, None) => None,
    }
}

/// Determine who spawned carrying the C4 at `freeze_end_tick`, using pre-round freeze-time
/// `bomb_pickup`/`bomb_dropped` events first and falling back to inferring from the round's
/// first live bomb drop/plant action when freeze-time pickups were omitted.
fn resolve_initial_bomb_carrier(
    round_idx: usize,
    comp_rounds: &[CompetitiveRound],
    raw_bombs: &[BombEvent],
    round_bombs: &[&BombEvent],
    round_sides: &HashMap<u64, Side>,
    tickrate: f64,
) -> Option<u64> {
    let comp = &comp_rounds[round_idx];
    let safe_tickrate = if tickrate.is_finite() && tickrate > 0.0 {
        tickrate
    } else {
        64.0
    };
    let prev_end = if round_idx == 0 {
        0
    } else {
        comp_rounds[round_idx - 1].window_end_tick
    };
    let freeze_search_start =
        prev_end.max(comp.live_start_tick.saturating_sub((60.0 * safe_tickrate) as i32));

    let mut freeze_events: Vec<&BombEvent> = raw_bombs
        .iter()
        .filter(|b| b.tick >= freeze_search_start && b.tick < comp.live_start_tick)
        .collect();
    freeze_events.sort_by_key(|b| b.tick);

    let mut carrier: Option<u64> = None;
    for b in freeze_events {
        match b.event.as_str() {
            "pickup" => {
                carrier = valid_steam_id(b.steamid);
            }
            "drop" => {
                let dropper = valid_steam_id(b.steamid);
                if dropper.is_none() || carrier == dropper {
                    carrier = None;
                }
            }
            "finish_plant" | "defuse" => {
                carrier = None;
            }
            _ => {}
        }
    }

    // Only accept a freeze-time carrier if they are on the T side this round.
    carrier = carrier.filter(|sid| round_sides.get(sid).copied() != Some(Side::Ct));

    if carrier.is_none() {
        if let Some(first) = round_bombs.first() {
            if matches!(
                first.event.as_str(),
                "drop" | "start_plant" | "interrupt_plant" | "finish_plant"
            ) {
                carrier = valid_steam_id(first.steamid)
                    .filter(|sid| round_sides.get(sid).copied() != Some(Side::Ct));
            }
        }
    }

    carrier
}

/// Assemble a compact [`RoundReplay`] for one competitive round when position samples
/// or spatial kill/bomb coordinates are available.
#[allow(clippy::too_many_arguments)]
fn build_round_replay(
    round_idx: usize,
    comp_rounds: &[CompetitiveRound],
    duration_seconds: f64,
    tickrate: f64,
    ct_team: TeamId,
    t_team: TeamId,
    player_teams: &HashMap<u64, TeamId>,
    player_names: &HashMap<u64, String>,
    round_obs: &HashMap<u64, Side>,
    round_samples: &mut [RawReplaySample],
    round_kills: &[&Kill],
    round_bombs: &[&BombEvent],
    raw_bombs: &[BombEvent],
    round_utilities: &mut [&RawUtilityEvent],
    id_cache: &mut SteamIdCache,
) -> Option<RoundReplay> {
    let has_samples = !round_samples.is_empty();
    let has_kill_coords = round_kills
        .iter()
        .any(|k| opt_coord(k.victim_x).is_some() && opt_coord(k.victim_y).is_some());
    let has_bomb_coords = round_bombs
        .iter()
        .any(|b| opt_coord(b.x).is_some() && opt_coord(b.y).is_some());

    if !has_samples && !has_kill_coords && !has_bomb_coords {
        return None;
    }

    let comp = &comp_rounds[round_idx];

    // Collect every player participating in this round with their round-specific side.
    let mut round_sides: HashMap<u64, Side> = HashMap::with_capacity(12);
    for sample in round_samples.iter() {
        if sample.steam_id > 0 {
            round_sides.entry(sample.steam_id).or_insert(sample.side);
        }
    }
    for (&sid, &side) in round_obs {
        round_sides.entry(sid).or_insert(side);
    }
    let resolve_side = |sid: u64, raw_side: Option<&str>| {
        raw_side.and_then(parse_side).or_else(|| {
            player_teams
                .get(&sid)
                .map(|&team| side_for_team(team, ct_team, t_team))
        })
    };
    for k in round_kills {
        if let Some(vid) = valid_steam_id(k.victim_steamid) {
            if let Some(side) = resolve_side(vid, k.victim_side.as_deref()) {
                round_sides.entry(vid).or_insert(side);
            }
        }
        if let Some(aid) = valid_steam_id(k.attacker_steamid) {
            if let Some(side) = resolve_side(aid, k.attacker_side.as_deref()) {
                round_sides.entry(aid).or_insert(side);
            }
        }
    }
    for b in round_bombs {
        if let Some(sid) = valid_steam_id(b.steamid) {
            if let Some(side) = resolve_side(sid, None) {
                round_sides.entry(sid).or_insert(side);
            }
        }
    }

    // Sort players: CT then T, alphabetical by display name (case-insensitive), tie-break SteamID.
    let mut player_entries: Vec<(u64, ReplayPlayer)> = Vec::with_capacity(round_sides.len());
    for (&sid, &side) in &round_sides {
        let steam_id = id_cache.get(sid);
        let name = player_names.get(&sid).cloned().unwrap_or_else(|| {
            format!("Player {}", &steam_id[steam_id.len().saturating_sub(4)..])
        });
        player_entries.push((
            sid,
            ReplayPlayer {
                steam_id,
                name,
                side,
            },
        ));
    }
    let side_rank = |s: Side| match s {
        Side::Ct => 0u8,
        Side::T => 1u8,
    };
    player_entries.sort_by(|a, b| {
        (side_rank(a.1.side), a.1.name.to_ascii_lowercase(), &a.1.steam_id).cmp(&(
            side_rank(b.1.side),
            b.1.name.to_ascii_lowercase(),
            &b.1.steam_id,
        ))
    });

    let mut steam_to_idx: HashMap<u64, usize> = HashMap::with_capacity(player_entries.len());
    let mut players: Vec<ReplayPlayer> = Vec::with_capacity(player_entries.len());
    for (idx, (sid, rp)) in player_entries.into_iter().enumerate() {
        steam_to_idx.insert(sid, idx);
        players.push(rp);
    }

    // Group position/status samples by tick and apply REPLAY_FLAG_HAS_BOMB tracking.
    round_samples.sort_by_key(|s| (s.tick, steam_to_idx.get(&s.steam_id).copied().unwrap_or(usize::MAX)));

    let mut carrier = resolve_initial_bomb_carrier(
        round_idx,
        comp_rounds,
        raw_bombs,
        round_bombs,
        &round_sides,
        tickrate,
    );
    let mut bomb_cursor = 0usize;
    let mut frame_ticks: Vec<i32> = Vec::new();
    let mut frames: Vec<ReplayFrame> = Vec::new();

    let mut i = 0usize;
    while i < round_samples.len() {
        let tick = round_samples[i].tick;
        let mut j = i + 1;
        while j < round_samples.len() && round_samples[j].tick == tick {
            j += 1;
        }

        while bomb_cursor < round_bombs.len() && round_bombs[bomb_cursor].tick <= tick {
            let b = round_bombs[bomb_cursor];
            match b.event.as_str() {
                "pickup" => {
                    carrier = valid_steam_id(b.steamid);
                }
                "drop" => {
                    let dropper = valid_steam_id(b.steamid);
                    if dropper.is_none() || carrier == dropper {
                        carrier = None;
                    }
                }
                "finish_plant" | "defuse" => {
                    carrier = None;
                }
                _ => {}
            }
            bomb_cursor += 1;
        }

        let mut tuples: Vec<[i32; 7]> = Vec::with_capacity(j - i);
        for sample in &round_samples[i..j] {
            let Some(&pidx) = steam_to_idx.get(&sample.steam_id) else {
                continue;
            };
            let mut flags = sample.flags;
            if (flags & REPLAY_FLAG_ALIVE) != 0 && carrier == Some(sample.steam_id) {
                flags |= REPLAY_FLAG_HAS_BOMB;
            }
            let tuple = [
                pidx as i32,
                sample.x,
                sample.y,
                sample.z,
                sample.yaw_deg,
                sample.hp,
                flags,
            ];
            if let Some(last) = tuples.last_mut() {
                if last[0] == tuple[0] {
                    *last = tuple;
                    continue;
                }
            }
            tuples.push(tuple);
        }

        if !tuples.is_empty() {
            frame_ticks.push(tick);
            frames.push(ReplayFrame {
                t: round2(ticks_to_round_seconds(tick, comp.freeze_end_tick, tickrate)),
                p: tuples,
            });
        }

        i = j;
    }

    // Build bomb actions (pickup, drop, plant, defuse, explode) with nearest-player fallback.
    let mut replay_bomb_events: Vec<ReplayBombAction> = Vec::with_capacity(round_bombs.len() + 1);
    for b in round_bombs {
        let kind = match b.event.as_str() {
            "pickup" => "pickup",
            "drop" => "drop",
            "finish_plant" => "plant",
            "defuse" => "defuse",
            "explode" => "explode",
            _ => continue,
        };
        let player_idx = valid_steam_id(b.steamid).and_then(|sid| steam_to_idx.get(&sid).copied());
        let mut x = opt_coord(b.x);
        let mut y = opt_coord(b.y);
        let mut z = opt_coord(b.z);
        if x.is_none() || y.is_none() {
            if let Some((fx, fy, fz)) =
                player_idx.and_then(|pidx| interpolate_player_pos(&frame_ticks, &frames, pidx, b.tick))
            {
                x = Some(fx);
                y = Some(fy);
                if z.is_none() {
                    z = Some(fz);
                }
            }
        }
        replay_bomb_events.push(ReplayBombAction {
            t: round2(ticks_to_round_seconds(b.tick, comp.freeze_end_tick, tickrate)),
            kind: kind.to_string(),
            player_idx,
            x,
            y,
            z,
            site: b.bombsite.clone(),
        });
    }

    if comp.end_reason == RoundEndReason::BombExploded
        && !replay_bomb_events.iter().any(|e| e.kind == "explode")
    {
        let planted = replay_bomb_events.iter().rev().find(|e| e.kind == "plant");
        replay_bomb_events.push(ReplayBombAction {
            t: round2(duration_seconds),
            kind: "explode".to_string(),
            player_idx: planted.and_then(|p| p.player_idx),
            x: planted.and_then(|p| p.x),
            y: planted.and_then(|p| p.y),
            z: planted.and_then(|p| p.z),
            site: planted.and_then(|p| p.site.clone()),
        });
    }

    // Build spatial kill markers using Kill.attacker_x/y & victim_x/y or frame interpolation.
    let mut replay_kills: Vec<ReplayKill> = Vec::with_capacity(round_kills.len());
    for k in round_kills {
        let Some(victim_id) = valid_steam_id(k.victim_steamid) else {
            continue;
        };
        let Some(&victim_idx) = steam_to_idx.get(&victim_id) else {
            continue;
        };
        let victim_pos = match (opt_coord(k.victim_x), opt_coord(k.victim_y)) {
            (Some(vx), Some(vy)) => Some((vx, vy)),
            _ => interpolate_player_pos(&frame_ticks, &frames, victim_idx, k.tick)
                .map(|(x, y, _)| (x, y)),
        };
        let Some((vx, vy)) = victim_pos else {
            continue;
        };

        let attacker_idx =
            valid_steam_id(k.attacker_steamid).and_then(|aid| steam_to_idx.get(&aid).copied());
        let attacker_pos = match (opt_coord(k.attacker_x), opt_coord(k.attacker_y)) {
            (Some(ax), Some(ay)) => Some((ax, ay)),
            _ => attacker_idx
                .and_then(|aidx| interpolate_player_pos(&frame_ticks, &frames, aidx, k.tick))
                .map(|(x, y, _)| (x, y)),
        };
        let (ax, ay) = match attacker_pos {
            Some((ax, ay)) => (Some(ax), Some(ay)),
            None => (None, None),
        };

        replay_kills.push(ReplayKill {
            t: round2(ticks_to_round_seconds(k.tick, comp.freeze_end_tick, tickrate)),
            attacker_idx,
            victim_idx,
            ax,
            ay,
            vx,
            vy,
            weapon: normalize_weapon_name(&k.weapon),
            headshot: k.headshot,
        });
    }

    let replay_duration = round2(duration_seconds)
        .max(frames.last().map_or(0.0, |f| f.t))
        .max(replay_bomb_events.last().map_or(0.0, |b| b.t))
        .max(replay_kills.last().map_or(0.0, |k| k.t));

    // Build utility windows clamped cleanly to [0.0, replay_duration].
    round_utilities.sort_by_key(|u| u.start_tick);
    let mut replay_utilities: Vec<ReplayUtility> = Vec::with_capacity(round_utilities.len());
    for u in round_utilities.iter() {
        let raw_start = ticks_to_round_seconds(u.start_tick, comp.freeze_end_tick, tickrate);
        let raw_end =
            ticks_to_round_seconds(u.end_tick.max(u.start_tick), comp.freeze_end_tick, tickrate);
        let start_t = round2(raw_start.clamp(0.0, replay_duration));
        let end_t = round2(raw_end.clamp(start_t, replay_duration));
        replay_utilities.push(ReplayUtility {
            kind: u.kind.to_string(),
            start_t,
            end_t,
            x: u.x,
            y: u.y,
            z: u.z,
        });
    }

    Some(RoundReplay {
        duration_seconds: replay_duration,
        players,
        frames,
        bomb_events: replay_bomb_events,
        utilities: replay_utilities,
        kills: replay_kills,
    })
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
    raw_utilities: &[RawUtilityEvent],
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

    let mut replay_samples_by_round: Vec<Vec<RawReplaySample>> =
        (0..n_rounds).map(|_| Vec::new()).collect();
    for &sample in &telemetry.replay_samples {
        if sample.steam_id > 0 {
            if let Some(idx) = find_round_index(comp_rounds, sample.tick) {
                round_observations[idx]
                    .entry(sample.steam_id)
                    .or_insert(sample.side);
                replay_samples_by_round[idx].push(sample);
            }
        }
    }

    let mut utilities_by_round: Vec<Vec<&RawUtilityEvent>> =
        (0..n_rounds).map(|_| Vec::new()).collect();
    for u in raw_utilities {
        if let Some(idx) = find_round_index(comp_rounds, u.start_tick) {
            utilities_by_round[idx].push(u);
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
            let kin = resolve_subtick_shot_kinematics(&telemetry.shot_kinematics, s.tick, player_id);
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

        let replay = build_round_replay(
            idx,
            comp_rounds,
            duration_seconds,
            meta.tickrate,
            ct_team,
            t_team,
            &player_teams,
            &player_names,
            &round_observations[idx],
            &mut replay_samples_by_round[idx],
            &kills_by_round[idx],
            &bombs_by_round[idx],
            raw_bombs,
            &mut utilities_by_round[idx],
            &mut id_cache,
        );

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
            replay,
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
