//! CS2 statistical analytics & Round Swing engine (`cs2-analytics`).
//!
//! Computes empirically calibrated win-probability timelines, HLTV Rating 3.0
//! inspired Round Swing and 6-factor composite ratings, KAST%, opening duels,
//! 5-second trades, multi-kills, 1vX clutches, utility/flash telemetry, and
//! match highlights from a normalized [`cs2_core::ParsedMatch`].

pub mod rating;
pub mod sample;
pub mod stats;
pub mod win_prob;

pub use cs2_core::*;
pub use rating::{compute_rating, MultiKillsRef, RatingInput};
pub use sample::generate_sample_match;
pub use stats::{analyze_match, is_utility_weapon};
pub use win_prob::{classify_buy_type, compute_econ_diff_ratio, ct_win_prob};

/// Runs the realistic 24-round `de_mirage` sample match through [`analyze_match`]
/// and flags `match_info.is_sample = true`.
pub fn analyze_sample_match() -> MatchAnalysis {
    let parsed = generate_sample_match();
    let mut analysis = analyze_match(&parsed);
    analysis.match_info.is_sample = true;
    analysis
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_player(id: &str, name: &str, team: TeamId) -> ParsedPlayer {
        ParsedPlayer {
            steam_id: id.to_string(),
            name: name.to_string(),
            team,
        }
    }

    fn ten_players() -> Vec<ParsedPlayer> {
        vec![
            mk_player("a1", "Alpha1", TeamId::A),
            mk_player("a2", "Alpha2", TeamId::A),
            mk_player("a3", "Alpha3", TeamId::A),
            mk_player("a4", "Alpha4", TeamId::A),
            mk_player("a5", "Alpha5", TeamId::A),
            mk_player("b1", "Bravo1", TeamId::B),
            mk_player("b2", "Bravo2", TeamId::B),
            mk_player("b3", "Bravo3", TeamId::B),
            mk_player("b4", "Bravo4", TeamId::B),
            mk_player("b5", "Bravo5", TeamId::B),
        ]
    }

    #[allow(clippy::too_many_arguments)]
    fn mk_kill(
        tick: i32,
        time_seconds: f64,
        attacker: Option<&str>,
        victim: &str,
        attacker_side: Option<Side>,
        victim_side: Side,
        assister: Option<&str>,
        assisted_flash: bool,
    ) -> ParsedKill {
        ParsedKill {
            tick,
            time_seconds,
            attacker_steam_id: attacker.map(str::to_string),
            victim_steam_id: victim.to_string(),
            assister_steam_id: assister.map(str::to_string),
            attacker_side,
            victim_side,
            weapon: "ak47".to_string(),
            headshot: true,
            assisted_flash,
            penetrated: false,
            thru_smoke: false,
        }
    }

    #[test]
    fn round_swing_positive_on_kills_plants_defuses_and_negative_on_deaths() {
        let round = ParsedRound {
            round_number: 1,
            ct_team: TeamId::A,
            t_team: TeamId::B,
            winner: TeamId::A,
            winner_side: Side::Ct,
            end_reason: RoundEndReason::BombDefused,
            freeze_end_tick: 1000,
            end_tick: 5000,
            duration_seconds: 62.5,
            ct_equip_value: 25000,
            t_equip_value: 25000,
            kills: vec![
                // a1 kills b1 (opening kill -> positive swing for a1, negative for b1)
                mk_kill(1640, 10.0, Some("a1"), "b1", Some(Side::Ct), Side::T, None, false),
                // b2 kills a2 (positive for b2, negative for a2)
                mk_kill(2280, 20.0, Some("b2"), "a2", Some(Side::T), Side::Ct, None, false),
                // a1 kills b2, b3, b4, b5 after plant
                mk_kill(3200, 34.0, Some("a1"), "b2", Some(Side::Ct), Side::T, None, false),
                mk_kill(3400, 37.0, Some("a1"), "b3", Some(Side::Ct), Side::T, None, false),
                mk_kill(3600, 40.0, Some("a1"), "b4", Some(Side::Ct), Side::T, None, false),
                mk_kill(3800, 43.0, Some("a1"), "b5", Some(Side::Ct), Side::T, None, false),
            ],
            damages: vec![],
            flashes: vec![],
            bomb_events: vec![
                ParsedBombEvent {
                    tick: 2800,
                    time_seconds: 28.0,
                    event_type: BombEventType::Planted,
                    player_steam_id: Some("b3".to_string()),
                    site: Some("A".to_string()),
                },
                ParsedBombEvent {
                    tick: 4600,
                    time_seconds: 56.0,
                    event_type: BombEventType::Defused,
                    player_steam_id: Some("a3".to_string()),
                    site: Some("A".to_string()),
                },
            ],
        };

        let parsed = ParsedMatch {
            filename: "test.dem".into(),
            map_name: "de_mirage".into(),
            tickrate: 64.0,
            duration_seconds: 62.5,
            file_size_bytes: 1000,
            parse_time_ms: 5,
            team_a_name: "A".into(),
            team_b_name: "B".into(),
            team_a_starting_side: Side::Ct,
            players: ten_players(),
            rounds: vec![round],
        };

        let analysis = analyze_match(&parsed);
        let r1 = &analysis.rounds[0];

        assert!(r1.bomb_planted);
        assert!(r1.bomb_defused);
        assert_eq!(r1.win_prob_timeline.first().unwrap().time_seconds, 0.0);
        assert_eq!(r1.win_prob_timeline.last().unwrap().ct_win_prob, 1.0);

        let kill_ev = &r1.events[0];
        assert_eq!(kill_ev.event_type, "kill");
        assert!(kill_ev.is_opening);
        assert!(kill_ev.actor_swing_percent > 15.0);
        assert!(kill_ev.target_swing_percent < -15.0);

        let plant_ev = r1.events.iter().find(|e| e.event_type == "bomb_planted").unwrap();
        assert!(plant_ev.actor_swing_percent > 10.0);
        assert!(plant_ev.ct_win_prob_after < plant_ev.ct_win_prob_before);

        let defuse_ev = r1.events.iter().find(|e| e.event_type == "bomb_defused").unwrap();
        assert!(defuse_ev.actor_swing_percent > 0.0);
        assert_eq!(defuse_ev.ct_win_prob_after, 1.0);

        // a1 got a 5K (Ace)
        let a1 = analysis.players.iter().find(|p| p.steam_id == "a1").unwrap();
        assert_eq!(a1.multi_kills.k5, 1);
        assert_eq!(a1.opening_kills, 1);
        assert!(a1.round_swing_percent > 40.0);

        // b1 died first with no contribution -> negative swing
        let b1 = analysis.players.iter().find(|p| p.steam_id == "b1").unwrap();
        assert_eq!(b1.opening_deaths, 1);
        assert!(b1.round_swing_percent < -15.0);

        // a3 defused the bomb -> positive swing
        let a3 = analysis.players.iter().find(|p| p.steam_id == "a3").unwrap();
        assert!(a3.round_swing_percent > 0.0);
    }

    #[test]
    fn kast_trades_clutches_and_teamkills_are_tracked_accurately() {
        // Round 1: b1 kills a1 at 15.0s; a2 trades b1 at 18.5s (within 5.0s window!).
        // Then b2 kills a2, a3, a4 -> a5 is left in a 1v4 clutch!
        // Wait: make b2 kill a2 (25s), a3 (27s), a4 (29s); b3 teamkills b4 (31s - no positive swing!).
        // Wait: a5 is 1v4 when a4 dies at 29s, then kills b2, b3, b5 -> wins 1v4 clutch!
        let round = ParsedRound {
            round_number: 1,
            ct_team: TeamId::A,
            t_team: TeamId::B,
            winner: TeamId::A,
            winner_side: Side::Ct,
            end_reason: RoundEndReason::Elimination,
            freeze_end_tick: 1000,
            end_tick: 5000,
            duration_seconds: 55.0,
            ct_equip_value: 25000,
            t_equip_value: 25000,
            kills: vec![
                // 15.0s: b1 kills a1 (opening kill)
                mk_kill(1960, 15.0, Some("b1"), "a1", Some(Side::T), Side::Ct, None, false),
                // 18.5s: a2 kills b1 (trade kill within 3.5s! a1 gets traded_death + KAST!)
                mk_kill(2184, 18.5, Some("a2"), "b1", Some(Side::Ct), Side::T, Some("a3"), true),
                // 25.0s: b2 kills a2 (outside 5s window from b1's death -> NOT a trade)
                mk_kill(2600, 25.0, Some("b2"), "a2", Some(Side::T), Side::Ct, None, false),
                // 27.0s: b2 kills a3
                mk_kill(2728, 27.0, Some("b2"), "a3", Some(Side::T), Side::Ct, None, false),
                // 29.0s: b2 kills a4 -> a5 is now last CT alive vs 4 Ts (b2, b3, b4, b5) => 1v4!
                mk_kill(2856, 29.0, Some("b2"), "a4", Some(Side::T), Side::Ct, None, false),
                // 31.0s: b3 teamkills b4 -> must receive NEGATIVE swing and 0 kills!
                mk_kill(2984, 31.0, Some("b3"), "b4", Some(Side::T), Side::T, None, false),
                // a5 cleans up b2, b3, b5 (3K + 1v4 clutch win)
                mk_kill(3300, 36.0, Some("a5"), "b2", Some(Side::Ct), Side::T, None, false),
                mk_kill(3500, 39.0, Some("a5"), "b3", Some(Side::Ct), Side::T, None, false),
                mk_kill(3800, 44.0, Some("a5"), "b5", Some(Side::Ct), Side::T, None, false),
            ],
            damages: vec![],
            flashes: vec![],
            bomb_events: vec![],
        };

        let parsed = ParsedMatch {
            filename: "trade_clutch.dem".into(),
            map_name: "de_inferno".into(),
            tickrate: 64.0,
            duration_seconds: 55.0,
            file_size_bytes: 500,
            parse_time_ms: 2,
            team_a_name: "A".into(),
            team_b_name: "B".into(),
            team_a_starting_side: Side::Ct,
            players: ten_players(),
            rounds: vec![round],
        };

        let analysis = analyze_match(&parsed);
        let find = |id: &str| analysis.players.iter().find(|p| p.steam_id == id).unwrap();

        // a1 was traded within 3.5s -> traded_deaths = 1, KAST = 100%!
        let a1 = find("a1");
        assert_eq!(a1.traded_deaths, 1);
        assert_eq!(a1.opening_deaths, 1);
        assert_eq!(a1.kast_percent, 100.0);

        // a2 got trade kill -> trade_kills = 1, KAST = 100%
        let a2 = find("a2");
        assert_eq!(a2.trade_kills, 1);
        assert_eq!(a2.kast_percent, 100.0);

        // a3 got flash assist -> assists = 1, flash_assists = 1, KAST = 100%
        let a3 = find("a3");
        assert_eq!(a3.assists, 1);
        assert_eq!(a3.flash_assists, 1);
        assert_eq!(a3.kast_percent, 100.0);

        // a4 died with no kill, no assist, not traded -> KAST = 0%
        let a4 = find("a4");
        assert_eq!(a4.kast_percent, 0.0);

        // a5 won 1v4 clutch + 3K
        let a5 = find("a5");
        assert_eq!(a5.clutches.attempts, 1);
        assert_eq!(a5.clutches.v4, 1);
        assert_eq!(a5.clutch_wins, 1);
        assert_eq!(a5.multi_kills.k3, 1);
        assert_eq!(a5.kast_percent, 100.0);

        // b2 got 3K (a2, a3, a4)
        let b2 = find("b2");
        assert_eq!(b2.multi_kills.k3, 1);

        // b3 teamkilled b4 -> 0 kills credited, teamkill event has negative actor swing
        let b3 = find("b3");
        assert_eq!(b3.kills, 0);
        let tk_ev = analysis.rounds[0]
            .events
            .iter()
            .find(|e| e.event_type == "teamkill")
            .unwrap();
        assert!(tk_ev.actor_swing_percent < 0.0);
        assert_eq!(tk_ev.target_swing_percent, 0.0);
    }

    #[test]
    fn sample_match_is_calibrated_finite_and_serializable() {
        let analysis = analyze_sample_match();

        assert!(analysis.match_info.is_sample);
        assert_eq!(analysis.match_info.map_name, "de_mirage");
        assert_eq!(analysis.match_info.total_rounds, 24);
        assert_eq!(analysis.match_info.team_a.score, 13);
        assert_eq!(analysis.match_info.team_b.score, 11);
        assert_eq!(analysis.match_info.team_a.first_half_score, 7);
        assert_eq!(analysis.match_info.team_a.second_half_score, 6);
        assert_eq!(analysis.match_info.team_b.first_half_score, 5);
        assert_eq!(analysis.match_info.team_b.second_half_score, 6);
        assert_eq!(analysis.players.len(), 10);
        assert_eq!(analysis.rounds.len(), 24);

        // Verify average composite rating across all 10 players is calibrated near 1.00.
        let avg_rating: f64 =
            analysis.players.iter().map(|p| p.rating).sum::<f64>() / analysis.players.len() as f64;
        assert!(
            (0.95..=1.10).contains(&avg_rating),
            "expected average rating in [0.95, 1.10], got {:.3}",
            avg_rating
        );

        // Verify all floats across players and rounds are finite and sensible.
        for p in &analysis.players {
            assert!(p.rating.is_finite() && p.rating > 0.0);
            assert!(p.ct_rating.is_finite() && p.ct_rating > 0.0);
            assert!(p.t_rating.is_finite() && p.t_rating > 0.0);
            assert!(p.adr.is_finite() && p.adr > 0.0);
            assert!(p.kast_percent.is_finite() && (0.0..=100.0).contains(&p.kast_percent));
            assert!(p.round_swing_percent.is_finite());
            assert_eq!(p.round_swings.len(), 24);
        }

        // Verify rich highlights and varied CS2 stats exist in the sample match.
        assert!(!analysis.highlights.match_mvp.steam_id.is_empty());
        let bsr = analysis
            .highlights
            .biggest_swing_round
            .as_ref()
            .expect("biggest_swing_round present");
        assert!(bsr.swing_percent > 30.0, "expected standout single-round swing, got {}", bsr.swing_percent);

        let total_clutches: u32 = analysis.players.iter().map(|p| p.clutch_wins).sum();
        assert!(total_clutches >= 3, "expected >= 3 clutch wins in sample match, got {}", total_clutches);
        let total_mk: u32 = analysis
            .players
            .iter()
            .map(|p| p.multi_kills.k2 + p.multi_kills.k3 + p.multi_kills.k4 + p.multi_kills.k5)
            .sum();
        assert!(total_mk >= 15, "expected >= 15 multi-kill rounds, got {}", total_mk);

        // Verify all 4 buy types appear across the 24 rounds.
        let mut buy_types = std::collections::HashSet::new();
        for r in &analysis.rounds {
            buy_types.insert(r.buy_type_ct.as_str());
            buy_types.insert(r.buy_type_t.as_str());
        }
        assert!(buy_types.contains("pistol"));
        assert!(buy_types.contains("eco"));
        assert!(buy_types.contains("force"));
        assert!(buy_types.contains("full"));

        // Verify JSON serialization produces valid JSON with no NaN/null surprises.
        let json = serde_json::to_string(&analysis).expect("serialize sample MatchAnalysis");
        assert!(!json.contains("NaN"));
        let roundtrip: MatchAnalysis =
            serde_json::from_str(&json).expect("deserialize sample MatchAnalysis");
        assert_eq!(roundtrip, analysis);
    }

    #[test]
    fn empty_match_handles_zero_rounds_gracefully() {
        let empty = ParsedMatch {
            filename: "empty.dem".into(),
            map_name: "de_mirage".into(),
            tickrate: 64.0,
            duration_seconds: 0.0,
            file_size_bytes: 0,
            parse_time_ms: 0,
            team_a_name: "Team A".into(),
            team_b_name: "Team B".into(),
            team_a_starting_side: Side::Ct,
            players: vec![],
            rounds: vec![],
        };
        let analysis = analyze_match(&empty);
        assert_eq!(analysis.match_info.total_rounds, 0);
        assert!(analysis.players.is_empty());
        assert!(analysis.rounds.is_empty());
        assert!(analysis.highlights.biggest_swing_round.is_none());
        let json = serde_json::to_string(&analysis).expect("serialize empty analysis");
        assert!(!json.contains("NaN"));
    }
}
