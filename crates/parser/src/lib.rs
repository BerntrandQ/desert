//! Counter-Strike 2 Source 2 (`.dem`) parser backed by pure-Rust `awpy`.

mod normalize;
mod rounds;
mod telemetry;

use std::collections::{HashMap, HashSet};
use std::time::Instant;

use awpy::{EventDatasetSelection, Kill, Parser};
use cs2_core::ParsedMatch;
use thiserror::Error;

use crate::normalize::{MatchMetadata, build_parsed_match, is_firearm_weapon, normalize_weapon_name};
use crate::rounds::{CompetitiveRound, filter_competitive_rounds, find_round_index};
use crate::telemetry::extract_tick_telemetry;

/// Magic header for Source 2 (CS2) demo files.
const SOURCE2_MAGIC: &[u8; 8] = b"PBDEMS2\0";
/// Magic header prefix for legacy Source 1 (CS:GO) demo files.
const SOURCE1_MAGIC_PREFIX: &[u8; 7] = b"HL2DEMO";
/// Minimum byte size of a valid Source 2 demo file header.
const SOURCE2_HEADER_SIZE: usize = 16;

/// User-facing errors returned when parsing a CS2 demo file fails.
#[derive(Debug, Error)]
pub enum ParseError {
    #[error("The uploaded demo file is empty.")]
    EmptyFile,

    #[error("This is a CS:GO (Source 1 / HL2DEMO) demo file. Only Counter-Strike 2 (Source 2 / PBDEMS2) demo files are supported.")]
    Source1DemoUnsupported,

    #[error("Invalid demo file format: expected a Counter-Strike 2 Source 2 header (PBDEMS2).")]
    InvalidHeader,

    #[error("The demo file appears truncated or corrupted: {0}")]
    CorruptDemo(String),

    #[error("No competitive rounds were found in this demo file.")]
    NoCompetitiveRounds,
}

/// Validate the leading magic bytes and header length of a raw demo buffer.
pub fn validate_demo_header(bytes: &[u8]) -> Result<(), ParseError> {
    if bytes.is_empty() {
        return Err(ParseError::EmptyFile);
    }
    if bytes.starts_with(SOURCE1_MAGIC_PREFIX) {
        return Err(ParseError::Source1DemoUnsupported);
    }
    if bytes.starts_with(SOURCE2_MAGIC) {
        if bytes.len() < SOURCE2_HEADER_SIZE {
            return Err(ParseError::CorruptDemo(
                "file is truncated before the 16-byte Source 2 demo header completes".to_string(),
            ));
        }
        return Ok(());
    }
    Err(ParseError::InvalidHeader)
}

/// Check if any live competitive non-world/non-C4 kill failed to resolve its attacker
/// (which can happen when an attacker disconnects before their molotov/HE kills an enemy).
fn has_unresolved_combat_attacker(kills: &[Kill], comp_rounds: &[CompetitiveRound]) -> bool {
    kills.iter().any(|k| {
        k.attacker_steamid.is_none()
            && k.victim_steamid.is_some_and(|id| id > 0)
            && !k.weapon.is_empty()
            && !k.weapon.eq_ignore_ascii_case("world")
            && !k.weapon.eq_ignore_ascii_case("worldspawn")
            && !k.weapon.eq_ignore_ascii_case("planted_c4")
            && !k.weapon.eq_ignore_ascii_case("c4")
            && find_round_index(comp_rounds, k.tick).is_some()
    })
}

/// Targeted fallback using `awpy`'s `events_with_players` (`userinfo` string-table lookup)
/// ONLY when a competitive kill lost its attacker pawn handle (e.g. post-disconnect grenade kill).
fn patch_unresolved_kill_attackers(
    parser: &Parser,
    kills: &[Kill],
    comp_rounds: &[CompetitiveRound],
) -> Option<Vec<Kill>> {
    if !has_unresolved_combat_attacker(kills, comp_rounds) {
        return None;
    }
    let names = HashSet::from(["player_death"]);
    let resolved = parser.events_with_players(&names).ok()?;

    struct ResolvedAttacker {
        steam_id: u64,
        name: Option<String>,
        side: Option<String>,
    }

    // Index resolved (tick, victim_steamid) -> attacker identity.
    let mut by_tick_victim: HashMap<(i32, u64), ResolvedAttacker> = HashMap::new();
    for ev in resolved {
        let victim_id = ev
            .players
            .iter()
            .find(|p| p.role == "userid")
            .and_then(|p| p.steamid)
            .filter(|&id| id > 0);
        let attacker = ev.players.iter().find(|p| p.role == "attacker");
        if let (Some(vid), Some(att)) = (victim_id, attacker) {
            if let Some(aid) = att.steamid.filter(|&id| id > 0) {
                by_tick_victim.insert(
                    (ev.tick, vid),
                    ResolvedAttacker {
                        steam_id: aid,
                        name: att.name.clone(),
                        side: att.side.clone(),
                    },
                );
            }
        }
    }

    if by_tick_victim.is_empty() {
        return None;
    }

    let mut patched = kills.to_vec();
    for k in &mut patched {
        if k.attacker_steamid.is_none() {
            if let Some(vid) = k.victim_steamid {
                if let Some(att) = by_tick_victim.get(&(k.tick, vid)) {
                    k.attacker_steamid = Some(att.steam_id);
                    if k.attacker_name.is_none() {
                        k.attacker_name.clone_from(&att.name);
                    }
                    if k.attacker_side.is_none() {
                        k.attacker_side.clone_from(&att.side);
                    }
                }
            }
        }
    }
    Some(patched)
}

/// Parse raw bytes of a Counter-Strike 2 `.dem` file into a normalized [`ParsedMatch`].
pub fn parse_demo_bytes(bytes: &[u8], filename: &str) -> Result<ParsedMatch, ParseError> {
    let started = Instant::now();
    validate_demo_header(bytes)?;

    let parser = Parser::from_bytes(bytes.to_vec());
    parser
        .verify()
        .map_err(|e| ParseError::CorruptDemo(e.to_string()))?;

    let header = parser
        .file_header()
        .map_err(|e| ParseError::CorruptDemo(e.to_string()))?;
    let map_name = header
        .map_name
        .filter(|m| !m.trim().is_empty())
        .unwrap_or_else(|| "unknown".to_string());

    let raw_tickrate = f64::from(parser.tickrate());
    let tickrate = if raw_tickrate.is_finite() && raw_tickrate > 0.0 {
        raw_tickrate
    } else {
        64.0
    };

    let playback_time_seconds = parser
        .file_info()
        .ok()
        .and_then(|info| info.playback_time)
        .map(f64::from)
        .filter(|t| t.is_finite() && *t > 0.0);

    // Pass 1 (single filtered pass): rounds, player roster, kills, damages (with hitgroups),
    // blinds, bomb actions, and weapon_fire shots.
    let stats_inputs = parser
        .player_stats_inputs_selected(
            None,
            EventDatasetSelection {
                bomb: true,
                ..Default::default()
            },
        )
        .map_err(|e| ParseError::CorruptDemo(e.to_string()))?;

    let comp_rounds = filter_competitive_rounds(stats_inputs.rounds());
    if comp_rounds.is_empty() {
        return Err(ParseError::NoCompetitiveRounds);
    }

    let events = stats_inputs.event_datasets();

    // Only query velocity on ticks where a live competitive firearm shot occurred.
    let mut shot_ticks: HashSet<i32> = HashSet::with_capacity(events.shots.len().min(4096));
    for s in &events.shots {
        if find_round_index(&comp_rounds, s.tick).is_some()
            && is_firearm_weapon(&normalize_weapon_name(&s.weapon))
        {
            shot_ticks.insert(s.tick);
        }
    }

    // Pass 2 (parallel property-filtered pass over CCSPlayerPawn + CCSPlayerController only):
    // extracts freeze-end buy values, per-shot horizontal velocity (counter-strafing),
    // and spotted rising-edge transitions (Time to Damage) simultaneously.
    let telemetry = extract_tick_telemetry(&parser, &comp_rounds, &shot_ticks);

    // Rare fallback: recover attacker SteamID via `userinfo` only if a non-world kill lost its pawn.
    let patched_kills = patch_unresolved_kill_attackers(&parser, &events.kills, &comp_rounds);
    let kills_slice = patched_kills.as_deref().unwrap_or(&events.kills);

    let meta = MatchMetadata {
        filename: filename.to_string(),
        map_name,
        tickrate,
        playback_time_seconds,
        file_size_bytes: bytes.len() as u64,
        parse_time_ms: started.elapsed().as_millis() as u64,
    };

    build_parsed_match(
        meta,
        &comp_rounds,
        stats_inputs.players(),
        kills_slice,
        &events.damages,
        &events.blinds,
        &events.bomb,
        &events.shots,
        &telemetry,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::normalize::{normalize_round_damages, parse_hitgroup};
    use crate::rounds::{parse_round_end_reason, parse_side, resolve_stable_teams};
    use crate::telemetry::{
        FreezeSnapshot, RawSpottedEvent, ShotKinematics, TickTelemetry, rising_spotted_slots,
    };
    use awpy::{Blind, BombEvent, Damage, Kill, Player, Round, Shot};
    use cs2_core::{BombEventType, Hitgroup, RoundEndReason, Side, TeamId};

    #[test]
    fn rejects_empty_bytes() {
        let err = parse_demo_bytes(&[], "empty.dem").unwrap_err();
        assert!(matches!(err, ParseError::EmptyFile));
    }

    #[test]
    fn rejects_source1_hl2demo_with_clear_message() {
        let mut bytes = b"HL2DEMO\0".to_vec();
        bytes.extend_from_slice(&[0u8; 64]);
        let err = parse_demo_bytes(&bytes, "csgo.dem").unwrap_err();
        assert!(matches!(err, ParseError::Source1DemoUnsupported));
        let msg = err.to_string();
        assert!(msg.contains("Source 1") || msg.contains("HL2DEMO"));
        assert!(msg.contains("Source 2") || msg.contains("PBDEMS2"));
    }

    #[test]
    fn rejects_invalid_magic_header() {
        let err = parse_demo_bytes(b"NOT_A_DEMO_FILE_AT_ALL", "bad.dem").unwrap_err();
        assert!(matches!(err, ParseError::InvalidHeader));
    }

    #[test]
    fn rejects_truncated_pbdems2_header() {
        let bytes = b"PBDEMS2\0\x01\x02"; // 10 bytes < 16 byte header
        let err = parse_demo_bytes(bytes, "short.dem").unwrap_err();
        assert!(matches!(err, ParseError::CorruptDemo(_)));
    }

    #[test]
    fn rejects_truncated_pbdems2_command_stream() {
        let mut bytes = vec![0u8; 16];
        bytes[..8].copy_from_slice(b"PBDEMS2\0");
        // Incomplete varint command header triggers parser error.
        bytes.push(0x80);
        let err = parse_demo_bytes(&bytes, "truncated.dem").unwrap_err();
        assert!(matches!(err, ParseError::CorruptDemo(_)));
    }

    #[test]
    fn parses_sides_round_end_reasons_and_hitgroups() {
        assert_eq!(parse_side("counter-terrorist"), Some(Side::Ct));
        assert_eq!(parse_side("CT"), Some(Side::Ct));
        assert_eq!(parse_side("terrorist"), Some(Side::T));
        assert_eq!(parse_side("T"), Some(Side::T));
        assert_eq!(parse_side("spectator"), None);

        assert_eq!(
            parse_round_end_reason(1, "target_bombed"),
            RoundEndReason::BombExploded
        );
        assert_eq!(
            parse_round_end_reason(7, "bomb_defused"),
            RoundEndReason::BombDefused
        );
        assert_eq!(
            parse_round_end_reason(8, "ct_win"),
            RoundEndReason::Elimination
        );
        assert_eq!(
            parse_round_end_reason(9, "terrorists_win"),
            RoundEndReason::Elimination
        );
        assert_eq!(
            parse_round_end_reason(12, "target_saved"),
            RoundEndReason::TimeRanOut
        );
        assert_eq!(parse_round_end_reason(99, "other"), RoundEndReason::Unknown);

        assert_eq!(parse_hitgroup(1, "head"), Hitgroup::Head);
        assert_eq!(parse_hitgroup(2, "chest"), Hitgroup::Chest);
        assert_eq!(parse_hitgroup(3, "stomach"), Hitgroup::Stomach);
        assert_eq!(parse_hitgroup(4, "left_arm"), Hitgroup::LeftArm);
        assert_eq!(parse_hitgroup(5, "right_arm"), Hitgroup::RightArm);
        assert_eq!(parse_hitgroup(6, "left_leg"), Hitgroup::LeftLeg);
        assert_eq!(parse_hitgroup(7, "right_leg"), Hitgroup::RightLeg);
        assert_eq!(parse_hitgroup(8, "neck"), Hitgroup::Neck);
        assert_eq!(parse_hitgroup(0, "generic"), Hitgroup::Generic);
        assert_eq!(parse_hitgroup(-1, "head"), Hitgroup::Head);
    }

    #[test]
    fn resolves_stable_teams_across_halftime_and_overtime_swaps() {
        // Players 101,102 start CT (Team A); 201,202 start T (Team B).
        let r1 = HashMap::from([
            (101, Side::Ct),
            (102, Side::Ct),
            (201, Side::T),
            (202, Side::T),
        ]);
        // Second half: teams swap sides, and sub 203 joins Team B on CT.
        let r2 = HashMap::from([
            (101, Side::T),
            (102, Side::T),
            (201, Side::Ct),
            (202, Side::Ct),
            (203, Side::Ct),
        ]);
        // Overtime swap back: Team A returns to CT, Team B returns to T.
        let r3 = HashMap::from([(101, Side::Ct), (201, Side::T), (203, Side::T)]);

        let (sides, player_teams) = resolve_stable_teams(&[r1, r2, r3]);
        assert_eq!(
            sides,
            vec![
                (TeamId::A, TeamId::B),
                (TeamId::B, TeamId::A),
                (TeamId::A, TeamId::B),
            ]
        );
        assert_eq!(player_teams.get(&101), Some(&TeamId::A));
        assert_eq!(player_teams.get(&102), Some(&TeamId::A));
        assert_eq!(player_teams.get(&201), Some(&TeamId::B));
        assert_eq!(player_teams.get(&202), Some(&TeamId::B));
        assert_eq!(player_teams.get(&203), Some(&TeamId::B));
    }

    #[test]
    fn caps_lethal_overkill_preserves_hitgroup_and_ignores_team_and_world_damage() {
        let fall_dmg = Damage {
            tick: 1000,
            attacker_steamid: None,
            attacker_side: None,
            victim_steamid: Some(201),
            victim_side: Some("terrorist".into()),
            weapon: "world".into(),
            dmg_health: 20,
            health_post: 80,
            ..Default::default()
        };
        let team_dmg = Damage {
            tick: 1050,
            attacker_steamid: Some(202),
            attacker_side: Some("terrorist".into()),
            victim_steamid: Some(201),
            victim_side: Some("terrorist".into()),
            weapon: "hegrenade".into(),
            dmg_health: 15,
            health_post: 65,
            ..Default::default()
        };
        let rifle_hit = Damage {
            tick: 1100,
            attacker_steamid: Some(101),
            attacker_side: Some("counter-terrorist".into()),
            victim_steamid: Some(201),
            victim_side: Some("terrorist".into()),
            weapon: "M4A1_Silencer".into(),
            dmg_health: 27,
            health_post: 38,
            hitgroup: 2,
            hitgroup_name: "chest".into(),
            ..Default::default()
        };
        let awp_overkill = Damage {
            tick: 1164,
            attacker_steamid: Some(102),
            attacker_side: Some("counter-terrorist".into()),
            victim_steamid: Some(201),
            victim_side: Some("terrorist".into()),
            weapon: "AWP".into(),
            dmg_health: 440,
            health_post: 0,
            hitgroup: 1,
            hitgroup_name: "head".into(),
            ..Default::default()
        };

        let teams = HashMap::from([(101, TeamId::A), (102, TeamId::A), (201, TeamId::B)]);
        let normalized = normalize_round_damages(
            &[&fall_dmg, &team_dmg, &rifle_hit, &awp_overkill],
            1000,
            64.0,
            &teams,
            TeamId::A,
            TeamId::B,
        );
        assert_eq!(normalized.len(), 2);
        assert_eq!(normalized[0].dmg_health, 27);
        assert_eq!(normalized[0].weapon, "m4a1_silencer");
        assert_eq!(normalized[0].hitgroup, Hitgroup::Chest);
        assert_eq!(normalized[1].dmg_health, 38); // capped to remaining HP, not 440!
        assert_eq!(normalized[1].weapon, "awp");
        assert_eq!(normalized[1].hitgroup, Hitgroup::Head);
        assert!((normalized[1].time_seconds - (164.0 / 64.0)).abs() < 1e-6);
    }

    #[test]
    fn retains_final_round_deciding_kill_when_official_end_equals_end_tick() {
        // Regression test for the 22-vs-23 kill count bug:
        // In awpy's RoundTracker, when the match-deciding kill happens on the final round,
        // CS2 transitions into post-game freeze on the exact same tick (`end_tick`), so
        // `awpy` sets `official_end_tick == Some(end_tick)`. Strict `tick < window_end_tick`
        // previously dropped this deciding kill!
        let raw_rounds = vec![
            Round {
                round_num: 1,
                start_tick: Some(1000),
                freeze_end_tick: Some(1500),
                end_tick: 4000,
                official_end_tick: Some(4320),
                winner: 3,
                winner_side: "counter-terrorist".into(),
                reason: 8,
                reason_name: "ct_win".into(),
                is_knife_round: false,
            },
            Round {
                round_num: 2,
                start_tick: Some(4320),
                freeze_end_tick: Some(4820),
                end_tick: 8000,
                // Post-game freeze starts on the exact deciding tick!
                official_end_tick: Some(8000),
                winner: 3,
                winner_side: "counter-terrorist".into(),
                reason: 8,
                reason_name: "ct_win".into(),
                is_knife_round: false,
            },
        ];

        let comp_rounds = filter_competitive_rounds(&raw_rounds);
        assert_eq!(comp_rounds.len(), 2);

        // Post-round exit kill in Round 1 (after end_tick 4000, before official_end_tick 4320).
        assert_eq!(find_round_index(&comp_rounds, 4150), Some(0));
        // Exact round 1 end_tick kill.
        assert_eq!(find_round_index(&comp_rounds, 4000), Some(0));
        // Exact final-round deciding kill at tick == end_tick == official_end_tick (8000).
        assert_eq!(find_round_index(&comp_rounds, 8000), Some(1));
        // Final-round post-round kill at tick 8064 (e.g., lingering grenade/trade).
        assert_eq!(find_round_index(&comp_rounds, 8064), Some(1));
    }

    #[test]
    fn retains_post_round_kills_and_excludes_freeze_time_artifact_deaths() {
        let raw_rounds = vec![
            Round {
                round_num: 1,
                start_tick: Some(1000),
                freeze_end_tick: Some(1600),
                end_tick: 4000,
                official_end_tick: Some(4400),
                winner: 3,
                winner_side: "counter-terrorist".into(),
                reason: 7,
                reason_name: "bomb_defused".into(),
                is_knife_round: false,
            },
            Round {
                round_num: 2,
                start_tick: Some(4400),
                freeze_end_tick: Some(5000),
                end_tick: 7500,
                official_end_tick: None,
                winner: 2,
                winner_side: "terrorist".into(),
                reason: 9,
                reason_name: "terrorists_win".into(),
                is_knife_round: false,
            },
        ];

        let comp_rounds = filter_competitive_rounds(&raw_rounds);
        // Freeze-time artifact death in Round 1 (e.g. warmup restart / tech pause respawn) excluded.
        assert_eq!(find_round_index(&comp_rounds, 1200), None);
        // Exact freeze_end_tick is live play -> included.
        assert_eq!(find_round_index(&comp_rounds, 1600), Some(0));
        // Post-round exit kill between end_tick (4000) and official_end_tick (4400) -> included.
        assert_eq!(find_round_index(&comp_rounds, 4250), Some(0));
        // Freeze-time artifact death in Round 2 (between 4400 and 5000) -> excluded.
        assert_eq!(find_round_index(&comp_rounds, 4400), None);
        assert_eq!(find_round_index(&comp_rounds, 4999), None);
        // Exact Round 2 live start -> included.
        assert_eq!(find_round_index(&comp_rounds, 5000), Some(1));
    }

    #[test]
    fn preserves_mid_match_knife_only_round_and_recovers_missing_kill_sides() {
        let raw_rounds = vec![
            // Genuine pre-match knife round (round_num 1 before restart) -> excluded.
            Round {
                round_num: 1,
                start_tick: Some(100),
                freeze_end_tick: Some(200),
                end_tick: 500,
                official_end_tick: Some(800),
                winner: 3,
                winner_side: "counter-terrorist".into(),
                reason: 8,
                reason_name: "ct_win".into(),
                is_knife_round: true,
            },
            // Real Round 1.
            Round {
                round_num: 1,
                start_tick: Some(1000),
                freeze_end_tick: Some(1500),
                end_tick: 3000,
                official_end_tick: Some(3400),
                winner: 3,
                winner_side: "counter-terrorist".into(),
                reason: 8,
                reason_name: "ct_win".into(),
                is_knife_round: false,
            },
            // Real Round 2 where only a knife kill occurred -> awpy flags is_knife_round = true,
            // but since round_num > 1 with no later reset, it MUST be kept!
            Round {
                round_num: 2,
                start_tick: Some(3400),
                freeze_end_tick: Some(3900),
                end_tick: 6000,
                official_end_tick: Some(6000),
                winner: 2,
                winner_side: "terrorist".into(),
                reason: 1,
                reason_name: "target_bombed".into(),
                is_knife_round: true,
            },
        ];

        let comp_rounds = filter_competitive_rounds(&raw_rounds);
        assert_eq!(comp_rounds.len(), 2);

        let raw_players = vec![
            Player {
                steamid: Some(1001),
                name: Some("Alpha".into()),
                side: Some("counter-terrorist".into()),
                team_clan_name: None,
            },
            Player {
                steamid: Some(2001),
                name: Some("Bravo".into()),
                side: Some("terrorist".into()),
                team_clan_name: None,
            },
        ];

        // Round 1 kill with normal sides establishes roster teams;
        // Round 2 knife kill has `victim_side: None` and `attacker_side: None` (disconnect edge case)
        // on exact deciding tick 6000 — MUST NOT be dropped!
        let kills = vec![
            Kill {
                tick: 2000,
                attacker_steamid: Some(1001),
                attacker_side: Some("counter-terrorist".into()),
                victim_steamid: Some(2001),
                victim_side: Some("terrorist".into()),
                weapon: "usp_silencer".into(),
                ..Default::default()
            },
            Kill {
                tick: 6000,
                attacker_steamid: Some(2001),
                attacker_side: None,
                victim_steamid: Some(1001),
                victim_side: None,
                weapon: "knife".into(),
                ..Default::default()
            },
        ];

        let meta = MatchMetadata {
            filename: "edge_cases.dem".into(),
            map_name: "de_mirage".into(),
            tickrate: 64.0,
            playback_time_seconds: Some(300.0),
            file_size_bytes: 1024,
            parse_time_ms: 10,
        };

        let parsed = build_parsed_match(
            meta,
            &comp_rounds,
            &raw_players,
            &kills,
            &[],
            &[],
            &[],
            &[],
            &TickTelemetry::default(),
        )
        .expect("normalize cleanly");

        assert_eq!(parsed.rounds.len(), 2);
        assert_eq!(parsed.rounds[0].kills.len(), 1);
        assert_eq!(parsed.rounds[1].kills.len(), 1);
        assert_eq!(parsed.rounds[1].kills[0].attacker_side, Some(Side::T));
        assert_eq!(parsed.rounds[1].kills[0].victim_side, Side::Ct);
    }

    #[test]
    fn builds_full_normalized_match_with_aim_shots_kinematics_and_spotted_events() {
        let raw_rounds = vec![
            // Knife round — must be filtered out
            Round {
                round_num: 1,
                start_tick: Some(500),
                freeze_end_tick: Some(600),
                end_tick: 1200,
                official_end_tick: Some(1500),
                winner: 3,
                winner_side: "counter-terrorist".into(),
                reason: 8,
                reason_name: "ct_win".into(),
                is_knife_round: true,
            },
            // Competitive Round 1 (Team A on CT wins by defuse)
            Round {
                round_num: 1,
                start_tick: Some(2000),
                freeze_end_tick: Some(2500),
                end_tick: 5700,
                official_end_tick: Some(6000),
                winner: 3,
                winner_side: "counter-terrorist".into(),
                reason: 7,
                reason_name: "bomb_defused".into(),
                is_knife_round: false,
            },
            // Competitive Round 2 (Halftime swap: Team B now CT, Team A on T wins by explosion)
            Round {
                round_num: 2,
                start_tick: Some(6000),
                freeze_end_tick: Some(6500),
                end_tick: 9700,
                official_end_tick: None,
                winner: 2,
                winner_side: "terrorist".into(),
                reason: 1,
                reason_name: "target_bombed".into(),
                is_knife_round: false,
            },
        ];
        let comp_rounds = filter_competitive_rounds(&raw_rounds);

        let raw_players = vec![
            Player {
                steamid: Some(1001),
                name: Some("Alpha".into()),
                side: Some("terrorist".into()),
                team_clan_name: Some("NAVI".into()),
            },
            Player {
                steamid: Some(2001),
                name: Some("Bravo".into()),
                side: Some("counter-terrorist".into()),
                team_clan_name: Some("FaZe".into()),
            },
        ];

        let warmup_kill = Kill {
            tick: 200,
            attacker_steamid: Some(1001),
            attacker_side: Some("counter-terrorist".into()),
            victim_steamid: Some(2001),
            victim_side: Some("terrorist".into()),
            weapon: "ak47".into(),
            ..Default::default()
        };
        let r1_kill = Kill {
            tick: 3140,
            attacker_steamid: Some(1001),
            attacker_name: Some("Alpha".into()),
            attacker_side: Some("counter-terrorist".into()),
            victim_steamid: Some(2001),
            victim_name: Some("Bravo".into()),
            victim_side: Some("terrorist".into()),
            weapon: "usp_silencer".into(),
            headshot: true,
            penetrated: 1,
            thrusmoke: true,
            ..Default::default()
        };

        let raw_shots = vec![
            Shot {
                tick: 3130,
                steamid: Some(1001),
                side: Some("counter-terrorist".into()),
                weapon: "weapon_usp_silencer".into(),
                ..Default::default()
            },
            // Knife swing — must be filtered out of firearm shots
            Shot {
                tick: 3135,
                steamid: Some(1001),
                side: Some("counter-terrorist".into()),
                weapon: "weapon_knife".into(),
                ..Default::default()
            },
        ];

        let raw_blinds = vec![Blind {
            tick: 3000,
            attacker_steamid: Some(1001),
            attacker_side: Some("counter-terrorist".into()),
            victim_steamid: Some(2001),
            victim_side: Some("terrorist".into()),
            duration: 2.4,
            ..Default::default()
        }];

        let raw_bombs = vec![
            BombEvent {
                tick: 4000,
                event: "finish_plant".into(),
                steamid: Some(2001),
                bombsite: Some("A".into()),
                ..Default::default()
            },
            BombEvent {
                tick: 5700,
                event: "defuse".into(),
                steamid: Some(1001),
                bombsite: Some("A".into()),
                ..Default::default()
            },
            BombEvent {
                tick: 7100,
                event: "finish_plant".into(),
                steamid: Some(1001),
                bombsite: Some("B".into()),
                ..Default::default()
            },
        ];

        let telemetry = TickTelemetry {
            freeze_snapshots: vec![
                FreezeSnapshot {
                    tick: 2500,
                    steam_id: Some(1001),
                    name: Some("Alpha".into()),
                    side: Side::Ct,
                    equipment_value: 4300,
                },
                FreezeSnapshot {
                    tick: 2500,
                    steam_id: Some(2001),
                    name: Some("Bravo".into()),
                    side: Side::T,
                    equipment_value: 4100,
                },
                FreezeSnapshot {
                    tick: 6500,
                    steam_id: Some(1001),
                    name: Some("Alpha".into()),
                    side: Side::T,
                    equipment_value: 24500,
                },
                FreezeSnapshot {
                    tick: 6500,
                    steam_id: Some(2001),
                    name: Some("Bravo".into()),
                    side: Side::Ct,
                    equipment_value: 26200,
                },
            ],
            shot_kinematics: HashMap::from([(
                (3130, 1001),
                ShotKinematics {
                    velocity_2d: Some(14.5),
                    on_ground: Some(true),
                },
            )]),
            spotted_events: vec![RawSpottedEvent {
                tick: 3100,
                spotter_steam_id: 1001,
                spotted_steam_id: 2001,
            }],
        };

        let meta = MatchMetadata {
            filename: "navi_vs_faze.dem".into(),
            map_name: "de_mirage".into(),
            tickrate: 64.0,
            playback_time_seconds: Some(1800.0),
            file_size_bytes: 50_000_000,
            parse_time_ms: 120,
        };

        let parsed = build_parsed_match(
            meta,
            &comp_rounds,
            &raw_players,
            &[warmup_kill, r1_kill],
            &[],
            &raw_blinds,
            &raw_bombs,
            &raw_shots,
            &telemetry,
        )
        .expect("should normalize cleanly");

        assert_eq!(parsed.map_name, "de_mirage");
        assert_eq!(parsed.team_a_name, "NAVI");
        assert_eq!(parsed.team_b_name, "FaZe");
        assert_eq!(parsed.team_a_starting_side, Side::Ct);
        assert_eq!(parsed.rounds.len(), 2);

        let r1 = &parsed.rounds[0];
        assert_eq!(r1.round_number, 1);
        assert_eq!(r1.ct_team, TeamId::A);
        assert_eq!(r1.t_team, TeamId::B);
        assert_eq!(r1.winner, TeamId::A);
        assert_eq!(r1.winner_side, Side::Ct);
        assert_eq!(r1.end_reason, RoundEndReason::BombDefused);
        assert_eq!(r1.ct_equip_value, 4300);
        assert_eq!(r1.t_equip_value, 4100);
        assert_eq!(r1.kills.len(), 1); // warmup kill excluded
        assert!(r1.kills[0].penetrated);
        assert!(r1.kills[0].thru_smoke);
        assert_eq!(r1.shots.len(), 1); // knife swing excluded
        assert_eq!(r1.shots[0].weapon, "usp_silencer");
        assert_eq!(r1.shots[0].velocity_2d, Some(14.5));
        assert_eq!(r1.shots[0].on_ground, Some(true));
        assert_eq!(r1.spotted_events.len(), 1);
        assert_eq!(r1.spotted_events[0].spotter_steam_id, "1001");
        assert_eq!(r1.spotted_events[0].spotted_steam_id, "2001");
        assert_eq!(r1.flashes.len(), 1);
        assert_eq!(r1.bomb_events.len(), 2);
        assert_eq!(r1.bomb_events[0].event_type, BombEventType::Planted);
        assert_eq!(r1.bomb_events[1].event_type, BombEventType::Defused);

        let r2 = &parsed.rounds[1];
        assert_eq!(r2.round_number, 2);
        assert_eq!(r2.ct_team, TeamId::B);
        assert_eq!(r2.t_team, TeamId::A);
        assert_eq!(r2.winner, TeamId::A);
        assert_eq!(r2.winner_side, Side::T);
        assert_eq!(r2.end_reason, RoundEndReason::BombExploded);
        assert_eq!(r2.ct_equip_value, 26200);
        assert_eq!(r2.t_equip_value, 24500);
        assert_eq!(r2.bomb_events.len(), 2);
        assert_eq!(r2.bomb_events[0].event_type, BombEventType::Planted);
        assert_eq!(r2.bomb_events[1].event_type, BombEventType::Exploded);
        assert_eq!(r2.bomb_events[1].site.as_deref(), Some("B"));
        assert_eq!(r2.bomb_events[1].player_steam_id.as_deref(), Some("1001"));
    }

    #[test]
    fn decodes_rising_spotted_bitmask_across_both_32bit_words() {
        let prev = (1u64 << 2) | (1u64 << 35);
        let cur = (1u64 << 0) | (1u64 << 2) | (1u64 << 7) | (1u64 << 35) | (1u64 << 40);
        let slots: Vec<u32> = rising_spotted_slots(prev, cur).collect();
        assert_eq!(slots, vec![0, 7, 40]);
    }

    #[test]
    fn errors_when_no_competitive_rounds_exist() {
        let knife_only = vec![Round {
            round_num: 1,
            start_tick: Some(100),
            freeze_end_tick: Some(200),
            end_tick: 800,
            winner: 3,
            winner_side: "counter-terrorist".into(),
            reason: 8,
            reason_name: "ct_win".into(),
            is_knife_round: true,
            ..Default::default()
        }];
        let comp_rounds = filter_competitive_rounds(&knife_only);
        let meta = MatchMetadata {
            filename: "knife_only.dem".into(),
            map_name: "de_inferno".into(),
            tickrate: 64.0,
            playback_time_seconds: None,
            file_size_bytes: 1024,
            parse_time_ms: 5,
        };
        let err = build_parsed_match(
            meta,
            &comp_rounds,
            &[],
            &[],
            &[],
            &[],
            &[],
            &[],
            &TickTelemetry::default(),
        )
        .unwrap_err();
        assert!(matches!(err, ParseError::NoCompetitiveRounds));
    }
}
