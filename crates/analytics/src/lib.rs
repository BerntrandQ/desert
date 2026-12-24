//! CS2 statistical analytics, Aim Stats, and Round Swing engine (`cs2-analytics`).
//!
//! Computes empirically calibrated win-probability timelines, HLTV Rating 3.0
//! inspired Round Swing and 6-factor composite ratings, KAST%, opening duels,
//! 5-second trades, multi-kills, 1vX clutches, utility/flash telemetry, and
//! per-player Aim Stats (Time to Damage, Time to Kill, Counter-Strafe %,
//! First-Bullet Accuracy %, and Hitgroup Breakdown) from a normalized
//! [`cs2_core::ParsedMatch`].

pub mod aim;
pub mod rating;
pub mod sample;
pub mod stats;
pub mod win_prob;

pub use aim::{is_firearm_weapon, is_utility_weapon};
pub use cs2_core::*;
pub use rating::{compute_rating, MultiKillsRef, RatingInput};
pub use sample::generate_sample_match;
pub use stats::analyze_match;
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

    #[allow(clippy::too_many_arguments)]
    fn mk_dmg(
        tick: i32,
        time_seconds: f64,
        attacker: &str,
        victim: &str,
        attacker_side: Side,
        victim_side: Side,
        dmg_health: i32,
        weapon: &str,
        hitgroup: Hitgroup,
    ) -> ParsedDamage {
        ParsedDamage {
            tick,
            time_seconds,
            attacker_steam_id: Some(attacker.to_string()),
            victim_steam_id: victim.to_string(),
            attacker_side: Some(attacker_side),
            victim_side,
            dmg_health,
            weapon: weapon.to_string(),
            hitgroup,
        }
    }

    fn mk_shot(
        tick: i32,
        time_seconds: f64,
        player: &str,
        side: Side,
        weapon: &str,
        velocity_2d: Option<f32>,
        on_ground: Option<bool>,
    ) -> ParsedShot {
        ParsedShot {
            tick,
            time_seconds,
            player_steam_id: player.to_string(),
            player_side: side,
            weapon: weapon.to_string(),
            velocity_2d,
            on_ground,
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
            shots: vec![],
            spotted_events: vec![],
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
            replay: None,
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
        assert!(kill_ev.actor_swing_percent > 10.0);
        assert!(kill_ev.target_swing_percent < -10.0);

        let plant_ev = r1.events.iter().find(|e| e.event_type == "bomb_planted").unwrap();
        assert!(plant_ev.actor_swing_percent > 3.0);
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
        assert!(b1.round_swing_percent < -12.0);

        // a3 defused the bomb -> strictly higher swing than non-defusing CT teammate a4,
        // and total swing across all 10 players is strictly zero-sum.
        let a3 = analysis.players.iter().find(|p| p.steam_id == "a3").unwrap();
        let a4 = analysis.players.iter().find(|p| p.steam_id == "a4").unwrap();
        assert!(a3.round_swing_percent > a4.round_swing_percent);
        let sum_swing: f64 = analysis.players.iter().map(|p| p.round_swing_percent).sum();
        assert!(sum_swing.abs() <= 0.1, "expected zero-sum round swing, got {}", sum_swing);
    }

    #[test]
    fn kast_trades_clutches_and_teamkills_are_tracked_accurately() {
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
            shots: vec![],
            spotted_events: vec![],
            flashes: vec![],
            bomb_events: vec![],
            replay: None,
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

        let a1 = find("a1");
        assert_eq!(a1.traded_deaths, 1);
        assert_eq!(a1.opening_deaths, 1);
        assert_eq!(a1.kast_percent, 100.0);

        let a2 = find("a2");
        assert_eq!(a2.trade_kills, 1);
        assert_eq!(a2.kast_percent, 100.0);

        let a3 = find("a3");
        assert_eq!(a3.assists, 1);
        assert_eq!(a3.flash_assists, 1);
        assert_eq!(a3.kast_percent, 100.0);

        let a4 = find("a4");
        assert_eq!(a4.kast_percent, 0.0);

        let a5 = find("a5");
        assert_eq!(a5.clutches.attempts, 1);
        assert_eq!(a5.clutches.v4, 1);
        assert_eq!(a5.clutch_wins, 1);
        assert_eq!(a5.multi_kills.k3, 1);
        assert_eq!(a5.kast_percent, 100.0);

        let b2 = find("b2");
        assert_eq!(b2.multi_kills.k3, 1);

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
    fn post_round_kills_and_edge_cases_never_drop_valid_kills() {
        // Tests all 3 kill-counting audit fixes:
        // 1. Post-round kill after bomb defuse AND after end_tick still counts as a kill/death,
        //    while locking win-prob at 1.0 and giving 0.0 swing (and not triggering fake clutches).
        // 2. Side-mismatch kill (victim registered on Team B/T but kill says victim_side = Ct)
        //    is NOT dropped.
        // 3. Attacker missing from parsed.players with attacker_side = None is registered and credited.
        let round = ParsedRound {
            round_number: 1,
            ct_team: TeamId::A,
            t_team: TeamId::B,
            winner: TeamId::A,
            winner_side: Side::Ct,
            end_reason: RoundEndReason::BombDefused,
            freeze_end_tick: 1000,
            end_tick: 4000,
            duration_seconds: 46.88,
            ct_equip_value: 25000,
            t_equip_value: 25000,
            kills: vec![
                // Normal in-round kill
                mk_kill(2000, 15.6, Some("a1"), "b1", Some(Side::Ct), Side::T, None, false),
                // Attacker "sub1" not in roster & attacker_side = None
                mk_kill(2400, 21.9, Some("sub1"), "b2", None, Side::T, None, false),
                // Side-mismatch kill: b3 is Team B (T), but kill reports victim_side = Ct
                mk_kill(2800, 28.1, Some("a1"), "b3", Some(Side::T), Side::Ct, None, false),
                // Duplicate death of b1 -> must still be deduplicated!
                mk_kill(2900, 29.7, Some("a2"), "b1", Some(Side::Ct), Side::T, None, false),
                // Post-round exit kill AFTER bomb defused & AFTER end_tick (tick 4200 > 4000)!
                mk_kill(4200, 50.0, Some("b4"), "a2", Some(Side::T), Side::Ct, None, false),
            ],
            damages: vec![],
            shots: vec![],
            spotted_events: vec![],
            flashes: vec![],
            bomb_events: vec![
                ParsedBombEvent {
                    tick: 3000,
                    time_seconds: 31.25,
                    event_type: BombEventType::Planted,
                    player_steam_id: Some("b4".to_string()),
                    site: Some("A".to_string()),
                },
                ParsedBombEvent {
                    tick: 4000,
                    time_seconds: 46.88,
                    event_type: BombEventType::Defused,
                    player_steam_id: Some("a1".to_string()),
                    site: Some("A".to_string()),
                },
            ],
            replay: None,
        };

        let parsed = ParsedMatch {
            filename: "edge_kills.dem".into(),
            map_name: "de_mirage".into(),
            tickrate: 64.0,
            duration_seconds: 50.0,
            file_size_bytes: 1000,
            parse_time_ms: 1,
            team_a_name: "A".into(),
            team_b_name: "B".into(),
            team_a_starting_side: Side::Ct,
            players: ten_players(),
            rounds: vec![round],
        };

        let analysis = analyze_match(&parsed);
        let find = |id: &str| analysis.players.iter().find(|p| p.steam_id == id).unwrap();

        // a1 got b1 AND side-mismatched b3 -> 2 kills!
        assert_eq!(find("a1").kills, 2);
        // sub1 (absent from parsed.players, attacker_side=None) was registered and credited 1 kill!
        assert_eq!(find("sub1").kills, 1);
        // Duplicate kill on b1 was NOT double-counted for a2!
        assert_eq!(find("a2").kills, 0);
        // Post-round kill by b4 on a2 WAS counted in K/D!
        assert_eq!(find("b4").kills, 1);
        assert_eq!(find("a2").deaths, 1);

        // Post-round kill event must NOT corrupt win-prob (stays 1.0) and must have 0.0 swing.
        let r1 = &analysis.rounds[0];
        let post_ev = r1
            .events
            .iter()
            .find(|e| e.event_type == "kill" && e.actor_steam_id.as_deref() == Some("b4"))
            .expect("post-round kill event present");
        assert_eq!(post_ev.ct_win_prob_before, 1.0);
        assert_eq!(post_ev.ct_win_prob_after, 1.0);
        assert_eq!(post_ev.actor_swing_percent, 0.0);
        assert_eq!(post_ev.target_swing_percent, 0.0);
        assert_eq!(r1.win_prob_timeline.last().unwrap().ct_win_prob, 1.0);
    }

    #[test]
    fn aim_stats_computes_ttd_ttk_accuracy_counter_strafe_first_bullet_and_hitgroups() {
        // 64 tick => 16 ticks = 250ms, 32 ticks = 500ms, 6 ticks = 93.75ms.
        let round = ParsedRound {
            round_number: 1,
            ct_team: TeamId::A,
            t_team: TeamId::B,
            winner: TeamId::A,
            winner_side: Side::Ct,
            end_reason: RoundEndReason::Elimination,
            freeze_end_tick: 1000,
            end_tick: 4000,
            duration_seconds: 46.88,
            ct_equip_value: 25000,
            t_equip_value: 25000,
            spotted_events: vec![
                // a1 spots b1 at tick 1968 -> first hit at tick 2000 (32 ticks = 500.0ms TTD)
                ParsedSpottedEvent {
                    tick: 1968,
                    time_seconds: 15.125,
                    spotter_steam_id: "a1".into(),
                    spotted_steam_id: "b1".into(),
                },
                // Stale spot of b2 4 seconds earlier (should be filtered > 2500ms!)
                ParsedSpottedEvent {
                    tick: 2100,
                    time_seconds: 17.1875,
                    spotter_steam_id: "a1".into(),
                    spotted_steam_id: "b2".into(),
                },
                // Fresh spot of b3 at tick 2776 -> first hit at tick 2800 (24 ticks = 375.0ms TTD)
                ParsedSpottedEvent {
                    tick: 2776,
                    time_seconds: 27.75,
                    spotter_steam_id: "a1".into(),
                    spotted_steam_id: "b3".into(),
                },
            ],
            shots: vec![
                // Burst 1 on b1: opening shot at 2000 hits Chest (counter-strafed: 12 u/s)
                mk_shot(2000, 15.625, "a1", Side::Ct, "ak47", Some(12.0), Some(true)),
                // Follow-up shot at 2006 misses (moving: 160 u/s -> NOT counter-strafed)
                mk_shot(2006, 15.719, "a1", Side::Ct, "ak47", Some(160.0), Some(true)),
                // Follow-up shot at 2016 kills b1 with Headshot (TTK = 16 ticks = 250.0ms; counter-strafed: 20 u/s)
                mk_shot(2016, 15.875, "a1", Side::Ct, "ak47", Some(20.0), Some(true)),
                // Burst 2 on b2 (after >450ms pause): opening shot at 2500 misses (jumping -> NOT counter-strafed)
                mk_shot(2500, 23.4375, "a1", Side::Ct, "ak47", Some(30.0), Some(false)),
                // Follow-up shot at 2506 hits Stomach (counter-strafed: 15 u/s)
                mk_shot(2506, 23.531, "a1", Side::Ct, "ak47", Some(15.0), Some(true)),
                // Burst 3 on b3: opening 1-tap headshot at 2800 (TTK = 0.0ms; counter-strafed: 5 u/s)
                mk_shot(2800, 28.125, "a1", Side::Ct, "ak47", Some(5.0), Some(true)),
                // Non-firearm knife swing must be ignored!
                mk_shot(2900, 29.6875, "a1", Side::Ct, "knife", Some(240.0), Some(true)),
            ],
            damages: vec![
                // Duel 1 on b1: Chest (27) + Head (73) = 100
                mk_dmg(2000, 15.625, "a1", "b1", Side::Ct, Side::T, 27, "ak47", Hitgroup::Chest),
                mk_dmg(2016, 15.875, "a1", "b1", Side::Ct, Side::T, 73, "ak47", Hitgroup::Head),
                // Duel 2 on b2: Stomach (34)
                mk_dmg(2506, 23.531, "a1", "b2", Side::Ct, Side::T, 34, "ak47", Hitgroup::Stomach),
                // Duel 3 on b3: 1-tap Neck/Head (100)
                mk_dmg(2800, 28.125, "a1", "b3", Side::Ct, Side::T, 100, "ak47", Hitgroup::Neck),
                // Utility grenade damage must NOT count as firearm hit or firearm damage/shot!
                mk_dmg(2850, 28.9, "a1", "b4", Side::Ct, Side::T, 45, "hegrenade", Hitgroup::Generic),
            ],
            kills: vec![
                mk_kill(2016, 15.875, Some("a1"), "b1", Some(Side::Ct), Side::T, None, false),
                mk_kill(2800, 28.125, Some("a1"), "b3", Some(Side::Ct), Side::T, None, false),
            ],
            flashes: vec![],
            bomb_events: vec![],
            replay: None,
        };

        let parsed = ParsedMatch {
            filename: "aim_test.dem".into(),
            map_name: "de_mirage".into(),
            tickrate: 64.0,
            duration_seconds: 46.88,
            file_size_bytes: 1000,
            parse_time_ms: 1,
            team_a_name: "A".into(),
            team_b_name: "B".into(),
            team_a_starting_side: Side::Ct,
            players: ten_players(),
            rounds: vec![round],
        };

        let analysis = analyze_match(&parsed);
        let a1 = analysis
            .aim_stats
            .iter()
            .find(|p| p.steam_id == "a1")
            .unwrap();

        // 6 firearm shots fired (knife excluded), 4 unique hit ticks (2000, 2016, 2506, 2800).
        assert_eq!(a1.shots_fired, 6);
        assert_eq!(a1.shots_hit, 4);
        assert_eq!(a1.accuracy_percent, 66.67);
        // Hitgroups: Head(1) + Neck(1) = 2 head, 1 chest, 1 stomach -> 2/4 = 50.0% head accuracy.
        assert_eq!(a1.head_hits, 2);
        assert_eq!(a1.hitgroups.head, 2);
        assert_eq!(a1.hitgroups.chest, 1);
        assert_eq!(a1.hitgroups.stomach, 1);
        assert_eq!(a1.hitgroups.arms, 0);
        assert_eq!(a1.hitgroups.legs, 0);
        assert_eq!(a1.head_accuracy_percent, 50.0);
        assert_eq!(a1.headshot_kill_percent, 100.0);
        // TTD: 500.0ms (b1) and 375.0ms (b3), stale 6.3s spot on b2 filtered -> median 437.5ms!
        assert_eq!(a1.avg_time_to_damage_ms, Some(437.5));
        // TTK (spotted -> kill): 750.0ms (b1: 500ms TTD + 250ms spray) and 375.0ms (b3 1-tap) -> median 562.5ms!
        assert_eq!(a1.avg_time_to_kill_ms, Some(562.5));
        // Counter-strafe: 4 of 6 firearm shots (2000, 2016, 2506, 2800; 2006 moving, 2500 jumping) -> 66.67%
        assert_eq!(a1.counter_strafe_percent, Some(66.67));
        // First-bullet accuracy: 3 bursts (2000 hit, 2500 miss, 2800 hit) -> 2/3 = 66.67%
        assert_eq!(a1.first_bullet_accuracy_percent, 66.67);
        // Firearm damage = 27 + 73 + 34 + 100 = 234 over 6 shots = 39.0 dmg/shot (HE 45 excluded)
        assert_eq!(a1.avg_damage_per_shot, 39.0);

        // Player with 0 shots / 0 kills has clean None optional metrics.
        let b5 = analysis
            .aim_stats
            .iter()
            .find(|p| p.steam_id == "b5")
            .unwrap();
        assert_eq!(b5.shots_fired, 0);
        assert_eq!(b5.avg_time_to_damage_ms, None);
        assert_eq!(b5.avg_time_to_kill_ms, None);
        assert_eq!(b5.counter_strafe_percent, None);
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
        assert_eq!(analysis.aim_stats.len(), 10);
        assert_eq!(analysis.rounds.len(), 24);

        // Verify average composite rating across all 10 players is calibrated near 1.00,
        // and total Round Swing across all 10 players obeys zero-sum conservation.
        let avg_rating: f64 =
            analysis.players.iter().map(|p| p.rating).sum::<f64>() / analysis.players.len() as f64;
        assert!(
            (0.95..=1.10).contains(&avg_rating),
            "expected average rating in [0.95, 1.10], got {:.3}",
            avg_rating
        );
        let sum_swing: f64 = analysis.players.iter().map(|p| p.round_swing_percent).sum();
        assert!(
            sum_swing.abs() <= 0.15,
            "expected zero-sum match round swing, got {:.3}%",
            sum_swing
        );

        // Verify all floats across players and aim_stats are finite, aligned, and realistic.
        for (p, aim) in analysis.players.iter().zip(analysis.aim_stats.iter()) {
            assert_eq!(p.steam_id, aim.steam_id);
            assert!(p.rating.is_finite() && p.rating > 0.0);
            assert!(p.ct_rating.is_finite() && p.ct_rating > 0.0);
            assert!(p.t_rating.is_finite() && p.t_rating > 0.0);
            assert!(p.adr.is_finite() && p.adr > 0.0);
            assert!(p.kast_percent.is_finite() && (0.0..=100.0).contains(&p.kast_percent));
            assert!(p.round_swing_percent.is_finite());
            assert_eq!(p.round_swings.len(), 24);

            // Realistic CS2 Aim Stats checks for every sample player.
            assert!(aim.shots_fired >= 40, "{} shots_fired={}", aim.name, aim.shots_fired);
            assert!(aim.shots_hit > 0 && aim.shots_hit <= aim.shots_fired);
            assert!(
                (10.0..=75.0).contains(&aim.accuracy_percent),
                "{} accuracy_percent={}",
                aim.name,
                aim.accuracy_percent
            );
            assert_eq!(aim.headshot_kill_percent, p.hs_percent);
            let ttd = aim.avg_time_to_damage_ms.expect("sample TTD present");
            assert!(
                (380.0..=720.0).contains(&ttd),
                "{} avg_time_to_damage_ms={}",
                aim.name,
                ttd
            );
            let ttk = aim.avg_time_to_kill_ms.expect("sample TTK present");
            assert!(
                (380.0..=1100.0).contains(&ttk),
                "{} avg_time_to_kill_ms={}",
                aim.name,
                ttk
            );
            assert!(
                ttk >= ttd - 40.0,
                "{} expected TTK ({}) >= TTD ({})",
                aim.name,
                ttk,
                ttd
            );
            let cs_pct = aim.counter_strafe_percent.expect("sample counter-strafe present");
            assert!(
                (65.0..=96.0).contains(&cs_pct),
                "{} counter_strafe_percent={}",
                aim.name,
                cs_pct
            );
            assert!(
                (10.0..=85.0).contains(&aim.first_bullet_accuracy_percent),
                "{} first_bullet_accuracy_percent={}",
                aim.name,
                aim.first_bullet_accuracy_percent
            );
            assert!(aim.avg_damage_per_shot > 2.0);
            let hg_sum = aim.hitgroups.head
                + aim.hitgroups.chest
                + aim.hitgroups.stomach
                + aim.hitgroups.arms
                + aim.hitgroups.legs;
            assert!(hg_sum > 0, "{} hitgroups empty", aim.name);
        }

        let total_clutches: u32 = analysis.players.iter().map(|p| p.clutch_wins).sum();
        assert!(
            total_clutches >= 3,
            "expected >= 3 clutch wins in sample match, got {}",
            total_clutches
        );
        let total_mk: u32 = analysis
            .players
            .iter()
            .map(|p| p.multi_kills.k2 + p.multi_kills.k3 + p.multi_kills.k4 + p.multi_kills.k5)
            .sum();
        assert!(
            total_mk >= 15,
            "expected >= 15 multi-kill rounds, got {}",
            total_mk
        );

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

        // Verify JSON serialization produces valid JSON with no NaN/highlights/tickrate.
        let json = serde_json::to_string(&analysis).expect("serialize sample MatchAnalysis");
        assert!(!json.contains("NaN"));
        assert!(!json.contains("\"highlights\""));
        assert!(!json.contains("\"tickrate\""));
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
        assert!(analysis.aim_stats.is_empty());
        assert!(analysis.rounds.is_empty());
        let json = serde_json::to_string(&analysis).expect("serialize empty analysis");
        assert!(!json.contains("NaN"));
    }

    #[test]
    fn aim_stats_deduplicates_collateral_ticks_and_requires_spotted_telemetry() {
        // No spotted_events in this round -> TTD and TTK cleanly return None (no bogus 0ms burst fallback).
        // 1 AWP shot at tick 2000 collaterals BOTH b1 and b2 on the same tick (1 shot fired, 1 shot hit, <= 100%).
        let round = ParsedRound {
            round_number: 1,
            ct_team: TeamId::A,
            t_team: TeamId::B,
            winner: TeamId::A,
            winner_side: Side::Ct,
            end_reason: RoundEndReason::Elimination,
            freeze_end_tick: 1000,
            end_tick: 3000,
            duration_seconds: 31.25,
            ct_equip_value: 25000,
            t_equip_value: 25000,
            spotted_events: vec![],
            shots: vec![
                mk_shot(2000, 15.625, "a1", Side::Ct, "awp", None, None),
                mk_shot(2500, 23.4375, "a2", Side::Ct, "ak47", None, None),
                mk_shot(2508, 23.5625, "a2", Side::Ct, "ak47", None, None),
            ],
            damages: vec![
                mk_dmg(2000, 15.625, "a1", "b1", Side::Ct, Side::T, 100, "awp", Hitgroup::Chest),
                mk_dmg(2000, 15.625, "a1", "b2", Side::Ct, Side::T, 100, "awp", Hitgroup::Stomach),
                mk_dmg(2508, 23.5625, "a2", "b3", Side::Ct, Side::T, 100, "ak47", Hitgroup::Head),
            ],
            kills: vec![
                mk_kill(2000, 15.625, Some("a1"), "b1", Some(Side::Ct), Side::T, None, false),
                mk_kill(2000, 15.625, Some("a1"), "b2", Some(Side::Ct), Side::T, None, false),
                mk_kill(2508, 23.5625, Some("a2"), "b3", Some(Side::Ct), Side::T, None, false),
            ],
            flashes: vec![],
            bomb_events: vec![],
            replay: None,
        };

        let parsed = ParsedMatch {
            filename: "collateral.dem".into(),
            map_name: "de_mirage".into(),
            tickrate: 64.0,
            duration_seconds: 31.25,
            file_size_bytes: 512,
            parse_time_ms: 1,
            team_a_name: "A".into(),
            team_b_name: "B".into(),
            team_a_starting_side: Side::Ct,
            players: ten_players(),
            rounds: vec![round],
        };

        let analysis = analyze_match(&parsed);
        let a1 = analysis.aim_stats.iter().find(|p| p.steam_id == "a1").unwrap();
        assert_eq!(a1.shots_fired, 1);
        assert_eq!(a1.shots_hit, 1); // Collateral on same tick deduplicated to 1 shot hit!
        assert_eq!(a1.accuracy_percent, 100.0);
        assert_eq!(a1.hitgroups.chest, 1);
        assert_eq!(a1.hitgroups.stomach, 1);
        assert_eq!(a1.counter_strafe_percent, None); // Velocity absent -> None
        assert_eq!(a1.avg_time_to_damage_ms, None);
        assert_eq!(a1.avg_time_to_kill_ms, None);

        let a2 = analysis.aim_stats.iter().find(|p| p.steam_id == "a2").unwrap();
        assert_eq!(a2.shots_fired, 2);
        assert_eq!(a2.shots_hit, 1);
        assert_eq!(a2.first_bullet_accuracy_percent, 0.0);
        assert_eq!(a2.avg_time_to_damage_ms, None);
        assert_eq!(a2.avg_time_to_kill_ms, None);
    }

    #[test]
    fn post_round_kill_after_time_ran_out_preserves_ct_survivor_swing_and_counts_kill() {
        let round = ParsedRound {
            round_number: 1,
            ct_team: TeamId::A,
            t_team: TeamId::B,
            winner: TeamId::A,
            winner_side: Side::Ct,
            end_reason: RoundEndReason::TimeRanOut,
            freeze_end_tick: 1000,
            end_tick: 8360, // 115.0s
            duration_seconds: 115.0,
            ct_equip_value: 25000,
            t_equip_value: 25000,
            kills: vec![
                // T kills a saving CT 2 seconds AFTER time ran out (tick 8488 > 8360)!
                mk_kill(8488, 117.0, Some("b1"), "a1", Some(Side::T), Side::Ct, None, false),
            ],
            damages: vec![],
            shots: vec![],
            spotted_events: vec![],
            flashes: vec![],
            bomb_events: vec![],
            replay: None,
        };

        let parsed = ParsedMatch {
            filename: "time_ran_out.dem".into(),
            map_name: "de_mirage".into(),
            tickrate: 64.0,
            duration_seconds: 117.0,
            file_size_bytes: 512,
            parse_time_ms: 1,
            team_a_name: "A".into(),
            team_b_name: "B".into(),
            team_a_starting_side: Side::Ct,
            players: ten_players(),
            rounds: vec![round],
        };

        let analysis = analyze_match(&parsed);
        let find = |id: &str| analysis.players.iter().find(|p| p.steam_id == id).unwrap();

        // Post-round kill counts on scoreboard (K/D), NOT opening kill, and awards 0 kill swing
        // (b1 receives the exact same losing-team TimeRanOut debit as teammate b2 who got 0 kills).
        let kill_ev = &analysis.rounds[0].events[0];
        assert_eq!(kill_ev.actor_swing_percent, 0.0);
        assert_eq!(kill_ev.target_swing_percent, 0.0);

        let b1 = find("b1");
        let b2 = find("b2");
        assert_eq!(b1.kills, 1);
        assert_eq!(b1.opening_kills, 0);
        assert_eq!(b1.round_swing_percent, b2.round_swing_percent);
        assert!(b1.round_swing_percent < -5.0);

        // a1 survived until TimeRanOut (still receives CT survivor swing) and records death.
        let a1 = find("a1");
        assert_eq!(a1.deaths, 1);
        assert!(a1.round_swing_percent > 5.0);

        // Strict zero-sum across all 10 players.
        let total_swing: f64 = analysis.players.iter().map(|p| p.round_swing_percent).sum();
        assert!(total_swing.abs() <= 0.1, "expected zero-sum swing, got {}", total_swing);
    }

    #[test]
    fn hltv_3_0_assist_threshold_and_team_swing_conservation() {
        // CT (Team A) wins 5v5 equal-buy round (p_start = 0.525 -> target team swing = +47.50% / -47.50%).
        // - a2 deals 32 dmg to b1 (below HLTV 40-dmg threshold) and later dies -> NO KAST assist!
        // - a3 deals 45 dmg to b2 (meets HLTV 40-dmg threshold) and later dies -> YES KAST assist!
        // - a4 gets a flash-only assist (0 dmg) on b3 and later dies -> flash_assists == 1, NO KAST!
        // - b4 gets a kill on a2 in a LOST round -> damped direct swing (< 10%).
        let round = ParsedRound {
            round_number: 1,
            ct_team: TeamId::A,
            t_team: TeamId::B,
            winner: TeamId::A,
            winner_side: Side::Ct,
            end_reason: RoundEndReason::Elimination,
            freeze_end_tick: 1000,
            end_tick: 5000,
            duration_seconds: 50.0,
            ct_equip_value: 25000,
            t_equip_value: 25000,
            damages: vec![
                mk_dmg(1400, 10.0, "a2", "b1", Side::Ct, Side::T, 32, "m4a1", Hitgroup::Chest),
                mk_dmg(1420, 10.3, "a1", "b1", Side::Ct, Side::T, 68, "m4a1", Hitgroup::Head),
                mk_dmg(1600, 14.0, "a3", "b2", Side::Ct, Side::T, 45, "m4a1", Hitgroup::Chest),
                mk_dmg(1620, 14.3, "a1", "b2", Side::Ct, Side::T, 55, "m4a1", Hitgroup::Head),
                mk_dmg(1800, 18.0, "a1", "b3", Side::Ct, Side::T, 100, "m4a1", Hitgroup::Head),
                mk_dmg(2200, 24.0, "b4", "a2", Side::T, Side::Ct, 100, "ak47", Hitgroup::Head),
                mk_dmg(2500, 29.0, "b4", "a3", Side::T, Side::Ct, 100, "ak47", Hitgroup::Head),
                mk_dmg(2800, 34.0, "b5", "a4", Side::T, Side::Ct, 100, "ak47", Hitgroup::Head),
                mk_dmg(3500, 44.0, "a1", "b4", Side::Ct, Side::T, 100, "m4a1", Hitgroup::Head),
                mk_dmg(3700, 47.0, "a1", "b5", Side::Ct, Side::T, 100, "m4a1", Hitgroup::Head),
            ],
            kills: vec![
                mk_kill(1420, 10.3, Some("a1"), "b1", Some(Side::Ct), Side::T, Some("a2"), false),
                mk_kill(1620, 14.3, Some("a1"), "b2", Some(Side::Ct), Side::T, Some("a3"), false),
                mk_kill(1800, 18.0, Some("a1"), "b3", Some(Side::Ct), Side::T, Some("a4"), true),
                mk_kill(2200, 24.0, Some("b4"), "a2", Some(Side::T), Side::Ct, None, false),
                mk_kill(2500, 29.0, Some("b4"), "a3", Some(Side::T), Side::Ct, None, false),
                mk_kill(2800, 34.0, Some("b5"), "a4", Some(Side::T), Side::Ct, None, false),
                mk_kill(3500, 44.0, Some("a1"), "b4", Some(Side::Ct), Side::T, None, false),
                mk_kill(3700, 47.0, Some("a1"), "b5", Some(Side::Ct), Side::T, None, false),
            ],
            shots: vec![],
            spotted_events: vec![],
            flashes: vec![],
            bomb_events: vec![],
            replay: None,
        };

        let parsed = ParsedMatch {
            filename: "hltv_assist_conservation.dem".into(),
            map_name: "de_dust2".into(),
            tickrate: 64.0,
            duration_seconds: 50.0,
            file_size_bytes: 512,
            parse_time_ms: 1,
            team_a_name: "FURIA".into(),
            team_b_name: "NAVI".into(),
            team_a_starting_side: Side::Ct,
            players: ten_players(),
            rounds: vec![round],
        };

        let analysis = analyze_match(&parsed);
        let find = |id: &str| analysis.players.iter().find(|p| p.steam_id == id).unwrap();

        // 32-dmg assist does NOT count under HLTV 3.0's 40-damage threshold.
        assert_eq!(find("a2").assists, 0);
        assert_eq!(find("a2").kast_percent, 0.0);

        // 45-dmg assist counts for both assists and KAST.
        assert_eq!(find("a3").assists, 1);
        assert_eq!(find("a3").kast_percent, 100.0);

        // Flash-only assist counts as flash_assist but NOT as KAST.
        assert_eq!(find("a4").assists, 1);
        assert_eq!(find("a4").flash_assists, 1);
        assert_eq!(find("a4").kast_percent, 0.0);

        // Every event's swing value matches its exact win-probability shift 1:1.
        for ev in &analysis.rounds[0].events {
            let prob_delta_pct = ((ev.ct_win_prob_after - ev.ct_win_prob_before) * 100.0).abs();
            assert!(
                (ev.actor_swing_percent.abs() - prob_delta_pct).abs() <= 0.05,
                "event swing {:.2}% did not match win-prob delta {:.2}%",
                ev.actor_swing_percent,
                prob_delta_pct
            );
        }

        // Lost-round player b4's accumulated swing stays damped despite getting 2 kills.
        assert!(find("b4").round_swing_percent < 10.0);

        // Exact team conservation: CT sum == +(1 - p_start) * 100%, T sum == -(1 - p_start) * 100%, total == 0.00%.
        let expected_team_swing = (1.0 - ct_win_prob(5, 5, false, 0.0)) * 100.0;
        let ct_sum: f64 = analysis
            .players
            .iter()
            .filter(|p| p.team == TeamId::A)
            .map(|p| p.round_swing_percent)
            .sum();
        let t_sum: f64 = analysis
            .players
            .iter()
            .filter(|p| p.team == TeamId::B)
            .map(|p| p.round_swing_percent)
            .sum();
        assert!(
            (ct_sum - expected_team_swing).abs() <= 0.1,
            "expected CT sum ~+{:.2}%, got {}",
            expected_team_swing,
            ct_sum
        );
        assert!(
            (t_sum + expected_team_swing).abs() <= 0.1,
            "expected T sum ~-{:.2}%, got {}",
            expected_team_swing,
            t_sum
        );
        assert!((ct_sum + t_sum).abs() <= 0.1, "expected zero-sum, got {}", ct_sum + t_sum);
    }

    #[test]
    fn sample_match_replays_have_valid_mirage_coords_sync_and_compact_json() {
        let parsed = generate_sample_match();
        let analysis = analyze_sample_match();

        assert_eq!(analysis.rounds.len(), 24);
        assert_eq!(parsed.rounds.len(), 24);

        // de_mirage overview transform: pos_x = -3230, pos_y = 1713, scale = 5.0 (1024x1024).
        let is_valid_mirage_xy = |x: i32, y: i32| -> bool {
            let px = (f64::from(x) - (-3230.0)) / 5.0;
            let py = (1713.0 - f64::from(y)) / 5.0;
            (0.0..=1024.0).contains(&px) && (0.0..=1024.0).contains(&py)
        };

        let mut total_alive_to_dead_transitions = 0usize;
        let mut rounds_with_bomb_events = 0usize;

        for (parsed_round, analyzed_round) in parsed.rounds.iter().zip(analysis.rounds.iter()) {
            // stats.rs must pass ParsedRound.replay straight through onto RoundAnalysis.replay.
            assert_eq!(analyzed_round.replay, parsed_round.replay);

            let replay = analyzed_round
                .replay
                .as_ref()
                .expect("every sample round must include 2D replay payload");

            assert_eq!(replay.players.len(), 10);
            assert!(
                replay.frames.len() >= 40,
                "round {} expected 2 Hz frames, got {}",
                analyzed_round.round_number,
                replay.frames.len()
            );
            assert!(
                replay.utilities.len() >= 2,
                "round {} expected >= 2 utilities, got {}",
                analyzed_round.round_number,
                replay.utilities.len()
            );

            // Verify every frame's timestamp is monotonic, coordinates lie inside de_mirage,
            // and track alive -> dead transitions + C4 carrier flag.
            let mut prev_t = -1.0_f64;
            let mut saw_alive = [false; 10];
            let mut saw_dead = [false; 10];
            let mut saw_has_bomb = false;

            for frame in &replay.frames {
                assert!(
                    frame.t >= prev_t,
                    "round {} non-monotonic frame t={} < {}",
                    analyzed_round.round_number,
                    frame.t,
                    prev_t
                );
                prev_t = frame.t;
                assert!(!frame.p.is_empty());

                for tuple in &frame.p {
                    let idx = tuple[0] as usize;
                    let (x, y, _z, yaw, hp, flags) =
                        (tuple[1], tuple[2], tuple[3], tuple[4], tuple[5], tuple[6]);
                    assert!(idx < 10);
                    assert!(
                        is_valid_mirage_xy(x, y),
                        "round {} invalid mirage frame coord ({}, {})",
                        analyzed_round.round_number,
                        x,
                        y
                    );
                    assert!((-180..=180).contains(&yaw), "yaw out of range: {}", yaw);
                    assert!((0..=100).contains(&hp), "hp out of range: {}", hp);

                    if (flags & REPLAY_FLAG_ALIVE) != 0 {
                        saw_alive[idx] = true;
                        assert!(hp >= 1, "alive player must have hp >= 1");
                    } else {
                        saw_dead[idx] = true;
                        assert_eq!(hp, 0, "dead player must have hp == 0");
                    }
                    if (flags & REPLAY_FLAG_HAS_BOMB) != 0 {
                        assert_eq!(replay.players[idx].side, Side::T);
                        saw_has_bomb = true;
                    }
                }
            }

            assert!(
                saw_alive.iter().all(|&a| a),
                "round {} every player must start alive",
                analyzed_round.round_number
            );
            assert!(
                saw_has_bomb,
                "round {} must track C4 carrier with REPLAY_FLAG_HAS_BOMB",
                analyzed_round.round_number
            );

            // Synchronized kills: every ParsedKill appears in replay.kills with valid Mirage coords,
            // matching weapon & headshot, and triggers an alive -> dead transition in frames.
            assert_eq!(
                replay.kills.len(),
                parsed_round.kills.len(),
                "round {} kill count mismatch",
                analyzed_round.round_number
            );
            for (rk, pk) in replay.kills.iter().zip(parsed_round.kills.iter()) {
                assert_eq!(rk.weapon, pk.weapon);
                assert_eq!(rk.headshot, pk.headshot);
                assert_eq!(replay.players[rk.victim_idx].steam_id, pk.victim_steam_id);
                assert!(
                    saw_alive[rk.victim_idx] && saw_dead[rk.victim_idx],
                    "round {} victim {} must transition alive -> dead in frames",
                    analyzed_round.round_number,
                    replay.players[rk.victim_idx].name
                );
                total_alive_to_dead_transitions += 1;

                assert!(
                    is_valid_mirage_xy(rk.vx, rk.vy),
                    "round {} invalid kill victim coord ({}, {})",
                    analyzed_round.round_number,
                    rk.vx,
                    rk.vy
                );
                if let (Some(ai), Some(ax), Some(ay)) = (rk.attacker_idx, rk.ax, rk.ay) {
                    assert_eq!(
                        Some(replay.players[ai].steam_id.as_str()),
                        pk.attacker_steam_id.as_deref()
                    );
                    assert!(
                        is_valid_mirage_xy(ax, ay),
                        "round {} invalid kill attacker coord ({}, {})",
                        analyzed_round.round_number,
                        ax,
                        ay
                    );
                }
            }

            // Synchronized bomb events: planted/defused/exploded rounds match replay.bomb_events.
            if analyzed_round.bomb_planted {
                rounds_with_bomb_events += 1;
                let plant = replay
                    .bomb_events
                    .iter()
                    .find(|b| b.kind == "plant")
                    .expect("planted round must emit replay plant event");
                assert!(is_valid_mirage_xy(plant.x.unwrap(), plant.y.unwrap()));
            }
            if analyzed_round.bomb_defused {
                assert!(
                    replay.bomb_events.iter().any(|b| b.kind == "defuse"),
                    "defused round {} must emit replay defuse event",
                    analyzed_round.round_number
                );
            }
            for u in &replay.utilities {
                assert!(
                    matches!(u.kind.as_str(), "smoke" | "molotov" | "he" | "flash"),
                    "unexpected utility kind {}",
                    u.kind
                );
                assert!(u.end_t >= u.start_t);
                assert!(is_valid_mirage_xy(u.x, u.y));
            }
        }

        assert!(total_alive_to_dead_transitions >= 120);
        assert!(rounds_with_bomb_events >= 10);

        // Verify /api/sample raw JSON payload stays compact (< 800 KB).
        let json = serde_json::to_string(&analysis).expect("serialize sample MatchAnalysis");
        assert!(
            json.len() < 800 * 1024,
            "sample MatchAnalysis JSON too large: {} bytes (limit 819200)",
            json.len()
        );
    }
}
