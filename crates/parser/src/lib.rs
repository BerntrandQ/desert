//! Counter-Strike 2 Source 2 (`.dem`) parser backed by pure-Rust `awpy`.

mod normalize;

use std::collections::HashSet;
use std::time::Instant;

use awpy::{EventDatasetSelection, Parser};
use cs2_core::ParsedMatch;
use thiserror::Error;

use crate::normalize::{build_parsed_match, filter_competitive_rounds, MatchMetadata};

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

    // Single-pass extraction of kills, damages, blinds, bomb actions, rounds, and player roster.
    let stats_inputs = parser
        .player_stats_inputs_selected(
            None,
            EventDatasetSelection {
                bomb: true,
                ..Default::default()
            },
        )
        .map_err(|e| ParseError::CorruptDemo(e.to_string()))?;

    let raw_rounds = stats_inputs.rounds();
    let comp_rounds = filter_competitive_rounds(raw_rounds);
    if comp_rounds.is_empty() {
        return Err(ParseError::NoCompetitiveRounds);
    }

    // Sample player state at each competitive round's freeze-end tick to obtain
    // exact post-buy equipment values and side assignments across halftime/overtime.
    let freeze_ticks: HashSet<i32> = comp_rounds.iter().map(|r| r.freeze_end_tick).collect();
    let freeze_snapshots = parser
        .snapshots_query(None, &freeze_ticks, i32::MIN, i32::MAX)
        .unwrap_or_default();

    let events = stats_inputs.event_datasets();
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
        raw_rounds,
        stats_inputs.players(),
        &events.kills,
        &events.damages,
        &events.blinds,
        &events.bomb,
        &freeze_snapshots,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::normalize::{
        normalize_round_damages, parse_round_end_reason, parse_side, resolve_stable_teams,
    };
    use awpy::{Blind, BombEvent, Damage, Kill, Player, PlayerState, Round};
    use cs2_core::{BombEventType, RoundEndReason, Side, TeamId};
    use std::collections::HashMap;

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
    fn parses_sides_and_round_end_reasons() {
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
    }

    #[test]
    fn resolves_stable_teams_across_halftime_and_overtime_swaps() {
        // Players p1,p2 start CT (Team A); p3,p4 start T (Team B).
        let r1 = HashMap::from([
            ("101".to_string(), Side::Ct),
            ("102".to_string(), Side::Ct),
            ("201".to_string(), Side::T),
            ("202".to_string(), Side::T),
        ]);
        // Second half: teams swap sides, and sub "203" joins Team B on CT.
        let r2 = HashMap::from([
            ("101".to_string(), Side::T),
            ("102".to_string(), Side::T),
            ("201".to_string(), Side::Ct),
            ("202".to_string(), Side::Ct),
            ("203".to_string(), Side::Ct),
        ]);
        // Overtime swap back: Team A returns to CT, Team B returns to T.
        let r3 = HashMap::from([
            ("101".to_string(), Side::Ct),
            ("201".to_string(), Side::T),
            ("203".to_string(), Side::T),
        ]);

        let (sides, player_teams) = resolve_stable_teams(&[r1, r2, r3]);
        assert_eq!(
            sides,
            vec![
                (TeamId::A, TeamId::B),
                (TeamId::B, TeamId::A),
                (TeamId::A, TeamId::B),
            ]
        );
        assert_eq!(player_teams.get("101"), Some(&TeamId::A));
        assert_eq!(player_teams.get("102"), Some(&TeamId::A));
        assert_eq!(player_teams.get("201"), Some(&TeamId::B));
        assert_eq!(player_teams.get("202"), Some(&TeamId::B));
        assert_eq!(player_teams.get("203"), Some(&TeamId::B));
    }

    #[test]
    fn caps_lethal_overkill_and_ignores_team_and_world_damage() {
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
            ..Default::default()
        };

        let normalized = normalize_round_damages(
            &[&fall_dmg, &team_dmg, &rifle_hit, &awp_overkill],
            1000,
            64.0,
        );
        assert_eq!(normalized.len(), 2);
        assert_eq!(normalized[0].dmg_health, 27);
        assert_eq!(normalized[0].weapon, "m4a1_silencer");
        assert_eq!(normalized[1].dmg_health, 38); // capped to remaining HP, not 440 or 100!
        assert_eq!(normalized[1].weapon, "awp");
        assert!((normalized[1].time_seconds - (164.0 / 64.0)).abs() < 1e-6);
    }

    #[test]
    fn builds_full_normalized_match_filtering_warmup_and_knife_rounds() {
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

        let freeze_snapshots = vec![
            PlayerState {
                tick: 2500,
                steamid: Some(1001),
                name: Some("Alpha".into()),
                side: Some("counter-terrorist"),
                equipment_value: 4300,
                ..Default::default()
            },
            PlayerState {
                tick: 2500,
                steamid: Some(2001),
                name: Some("Bravo".into()),
                side: Some("terrorist"),
                equipment_value: 4100,
                ..Default::default()
            },
            // Halftime side swap at tick 6500
            PlayerState {
                tick: 6500,
                steamid: Some(1001),
                name: Some("Alpha".into()),
                side: Some("terrorist"),
                equipment_value: 24500,
                ..Default::default()
            },
            PlayerState {
                tick: 6500,
                steamid: Some(2001),
                name: Some("Bravo".into()),
                side: Some("counter-terrorist"),
                equipment_value: 26200,
                ..Default::default()
            },
        ];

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
            &raw_rounds,
            &raw_players,
            &[warmup_kill, r1_kill],
            &[],
            &raw_blinds,
            &raw_bombs,
            &freeze_snapshots,
        )
        .expect("should normalize cleanly");

        assert_eq!(parsed.map_name, "de_mirage");
        assert_eq!(parsed.team_a_name, "NAVI");
        assert_eq!(parsed.team_b_name, "FaZe");
        assert_eq!(parsed.team_a_starting_side, Side::Ct);
        assert_eq!(parsed.rounds.len(), 2);

        // Round 1 checks
        let r1 = &parsed.rounds[0];
        assert_eq!(r1.round_number, 1);
        assert_eq!(r1.ct_team, TeamId::A);
        assert_eq!(r1.t_team, TeamId::B);
        assert_eq!(r1.winner, TeamId::A);
        assert_eq!(r1.winner_side, Side::Ct);
        assert_eq!(r1.end_reason, RoundEndReason::BombDefused);
        assert_eq!(r1.ct_equip_value, 4300);
        assert_eq!(r1.t_equip_value, 4100);
        assert_eq!(r1.kills.len(), 1); // warmup kill excluded!
        assert!(r1.kills[0].penetrated);
        assert!(r1.kills[0].thru_smoke);
        assert_eq!(r1.flashes.len(), 1);
        assert_eq!(r1.bomb_events.len(), 2);
        assert_eq!(r1.bomb_events[0].event_type, BombEventType::Planted);
        assert_eq!(r1.bomb_events[1].event_type, BombEventType::Defused);

        // Round 2 checks (after swap: Team A is T and wins by explosion!)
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
        let meta = MatchMetadata {
            filename: "knife_only.dem".into(),
            map_name: "de_inferno".into(),
            tickrate: 64.0,
            playback_time_seconds: None,
            file_size_bytes: 1024,
            parse_time_ms: 5,
        };
        let err = build_parsed_match(meta, &knife_only, &[], &[], &[], &[], &[], &[]).unwrap_err();
        assert!(matches!(err, ParseError::NoCompetitiveRounds));
    }
}
