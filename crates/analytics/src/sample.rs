//! Realistic 24-round MR12 CS2 sample match generator (`de_mirage`, 13-11).
//!
//! Used by [`crate::analyze_sample_match`] so the web UI immediately showcases
//! real engine output from [`crate::analyze_match`] before a user uploads their
//! own `.dem` file.

use cs2_core::{
    BombEventType, ParsedBombEvent, ParsedDamage, ParsedFlash, ParsedKill, ParsedMatch,
    ParsedPlayer, ParsedRound, RoundEndReason, Side, TeamId,
};

// Stable SteamID64s for the 10 players.
// Team A ("Apex Esports", starting CT): indices 0..5
const KESTREL: &str = "76561198100000001"; // AWPer / star carry
const VEX: &str = "76561198100000002"; // Entry / star rifler
const MIRA: &str = "76561198100000003"; // Site anchor / clutch
const K0DA: &str = "76561198100000004"; // Support / flasher
const BRAM: &str = "76561198100000005"; // IGL / lurker

// Team B ("Nova Five", starting T): indices 5..10
const SOREN: &str = "76561198200000001"; // Star T-side entry / rifler
const NYX: &str = "76561198200000002"; // AWPer / secondary star
const TARIKX: &str = "76561198200000003"; // Rifler / trader
const ELIX: &str = "76561198200000004"; // Support / planter
const DUSK: &str = "76561198200000005"; // Anchor / IGL

const TICKRATE: f64 = 64.0;

struct RoundBuilder {
    round_number: u32,
    ct_team: TeamId,
    t_team: TeamId,
    winner: TeamId,
    winner_side: Side,
    end_reason: RoundEndReason,
    freeze_end_tick: i32,
    duration_seconds: f64,
    ct_equip_value: u32,
    t_equip_value: u32,
    kills: Vec<ParsedKill>,
    damages: Vec<ParsedDamage>,
    flashes: Vec<ParsedFlash>,
    bomb_events: Vec<ParsedBombEvent>,
}

impl RoundBuilder {
    #[allow(clippy::too_many_arguments)]
    fn new(
        round_number: u32,
        winner: TeamId,
        end_reason: RoundEndReason,
        duration_seconds: f64,
        ct_equip_value: u32,
        t_equip_value: u32,
        base_tick: i32,
    ) -> Self {
        let (ct_team, t_team) = if round_number <= 12 {
            (TeamId::A, TeamId::B)
        } else {
            (TeamId::B, TeamId::A)
        };
        let winner_side = if winner == ct_team { Side::Ct } else { Side::T };
        Self {
            round_number,
            ct_team,
            t_team,
            winner,
            winner_side,
            end_reason,
            freeze_end_tick: base_tick,
            duration_seconds,
            ct_equip_value,
            t_equip_value,
            kills: Vec::new(),
            damages: Vec::new(),
            flashes: Vec::new(),
            bomb_events: Vec::new(),
        }
    }

    fn side_of(&self, steam_id: &str) -> Side {
        let team = if steam_id.starts_with("765611981") {
            TeamId::A
        } else {
            TeamId::B
        };
        if team == self.ct_team {
            Side::Ct
        } else {
            Side::T
        }
    }

    fn tick_at(&self, time_seconds: f64) -> i32 {
        self.freeze_end_tick + (time_seconds * TICKRATE).round() as i32
    }

    /// Adds a kill along with realistic corresponding damage (plus optional assist chip damage).
    #[allow(clippy::too_many_arguments)]
    fn kill(
        &mut self,
        time: f64,
        attacker: &str,
        victim: &str,
        weapon: &str,
        headshot: bool,
        assister: Option<&str>,
        assisted_flash: bool,
    ) -> &mut Self {
        let att_side = self.side_of(attacker);
        let vic_side = self.side_of(victim);
        let tick = self.tick_at(time);

        // If an assister helped via damage (non-flash), record realistic chip damage.
        if let Some(aid) = assister {
            if !assisted_flash {
                self.damages.push(ParsedDamage {
                    tick: tick - 24,
                    time_seconds: (time - 0.38).max(0.1),
                    attacker_steam_id: Some(aid.to_string()),
                    victim_steam_id: victim.to_string(),
                    attacker_side: Some(att_side),
                    victim_side: vic_side,
                    dmg_health: 42,
                    weapon: if att_side == Side::Ct {
                        "m4a1_silencer".to_string()
                    } else {
                        "ak47".to_string()
                    },
                });
                self.damages.push(ParsedDamage {
                    tick,
                    time_seconds: time,
                    attacker_steam_id: Some(attacker.to_string()),
                    victim_steam_id: victim.to_string(),
                    attacker_side: Some(att_side),
                    victim_side: vic_side,
                    dmg_health: 58,
                    weapon: weapon.to_string(),
                });
            } else {
                // Flash assist: attacker dealt full lethal damage, assister blinded victim.
                self.flashes.push(ParsedFlash {
                    tick: tick - 45,
                    time_seconds: (time - 0.7).max(0.1),
                    attacker_steam_id: aid.to_string(),
                    victim_steam_id: victim.to_string(),
                    attacker_side: att_side,
                    victim_side: vic_side,
                    blind_duration: 2.35,
                });
                self.damages.push(ParsedDamage {
                    tick,
                    time_seconds: time,
                    attacker_steam_id: Some(attacker.to_string()),
                    victim_steam_id: victim.to_string(),
                    attacker_side: Some(att_side),
                    victim_side: vic_side,
                    dmg_health: 100,
                    weapon: weapon.to_string(),
                });
            }
        } else {
            self.damages.push(ParsedDamage {
                tick,
                time_seconds: time,
                attacker_steam_id: Some(attacker.to_string()),
                victim_steam_id: victim.to_string(),
                attacker_side: Some(att_side),
                victim_side: vic_side,
                dmg_health: 100,
                weapon: weapon.to_string(),
            });
        }

        self.kills.push(ParsedKill {
            tick,
            time_seconds: time,
            attacker_steam_id: Some(attacker.to_string()),
            victim_steam_id: victim.to_string(),
            assister_steam_id: assister.map(str::to_string),
            attacker_side: Some(att_side),
            victim_side: vic_side,
            weapon: weapon.to_string(),
            headshot,
            assisted_flash,
            penetrated: false,
            thru_smoke: false,
        });
        self
    }

    fn util_dmg(
        &mut self,
        time: f64,
        attacker: &str,
        victim: &str,
        weapon: &str,
        dmg: i32,
    ) -> &mut Self {
        self.damages.push(ParsedDamage {
            tick: self.tick_at(time),
            time_seconds: time,
            attacker_steam_id: Some(attacker.to_string()),
            victim_steam_id: victim.to_string(),
            attacker_side: Some(self.side_of(attacker)),
            victim_side: self.side_of(victim),
            dmg_health: dmg,
            weapon: weapon.to_string(),
        });
        self
    }

    fn flash(&mut self, time: f64, attacker: &str, victim: &str, duration: f64) -> &mut Self {
        self.flashes.push(ParsedFlash {
            tick: self.tick_at(time),
            time_seconds: time,
            attacker_steam_id: attacker.to_string(),
            victim_steam_id: victim.to_string(),
            attacker_side: self.side_of(attacker),
            victim_side: self.side_of(victim),
            blind_duration: duration,
        });
        self
    }

    fn plant(&mut self, time: f64, planter: &str, site: &str) -> &mut Self {
        self.bomb_events.push(ParsedBombEvent {
            tick: self.tick_at(time),
            time_seconds: time,
            event_type: BombEventType::Planted,
            player_steam_id: Some(planter.to_string()),
            site: Some(site.to_string()),
        });
        self
    }

    fn defuse(&mut self, time: f64, defuser: &str, site: &str) -> &mut Self {
        self.bomb_events.push(ParsedBombEvent {
            tick: self.tick_at(time),
            time_seconds: time,
            event_type: BombEventType::Defused,
            player_steam_id: Some(defuser.to_string()),
            site: Some(site.to_string()),
        });
        self
    }

    fn explode(&mut self, time: f64, site: &str) -> &mut Self {
        self.bomb_events.push(ParsedBombEvent {
            tick: self.tick_at(time),
            time_seconds: time,
            event_type: BombEventType::Exploded,
            player_steam_id: None,
            site: Some(site.to_string()),
        });
        self
    }

    fn build(self) -> ParsedRound {
        let end_tick = self.tick_at(self.duration_seconds);
        ParsedRound {
            round_number: self.round_number,
            ct_team: self.ct_team,
            t_team: self.t_team,
            winner: self.winner,
            winner_side: self.winner_side,
            end_reason: self.end_reason,
            freeze_end_tick: self.freeze_end_tick,
            end_tick,
            duration_seconds: self.duration_seconds,
            ct_equip_value: self.ct_equip_value,
            t_equip_value: self.t_equip_value,
            kills: self.kills,
            damages: self.damages,
            flashes: self.flashes,
            bomb_events: self.bomb_events,
        }
    }
}

/// Generates a vivid, realistic 24-round MR12 CS2 match on `de_mirage` (13-11).
pub fn generate_sample_match() -> ParsedMatch {
    let players = vec![
        ParsedPlayer {
            steam_id: KESTREL.to_string(),
            name: "kestrel".to_string(),
            team: TeamId::A,
        },
        ParsedPlayer {
            steam_id: VEX.to_string(),
            name: "Vex".to_string(),
            team: TeamId::A,
        },
        ParsedPlayer {
            steam_id: MIRA.to_string(),
            name: "mira".to_string(),
            team: TeamId::A,
        },
        ParsedPlayer {
            steam_id: K0DA.to_string(),
            name: "k0da".to_string(),
            team: TeamId::A,
        },
        ParsedPlayer {
            steam_id: BRAM.to_string(),
            name: "Bram".to_string(),
            team: TeamId::A,
        },
        ParsedPlayer {
            steam_id: SOREN.to_string(),
            name: "soren".to_string(),
            team: TeamId::B,
        },
        ParsedPlayer {
            steam_id: NYX.to_string(),
            name: "Nyx".to_string(),
            team: TeamId::B,
        },
        ParsedPlayer {
            steam_id: TARIKX.to_string(),
            name: "tarikx".to_string(),
            team: TeamId::B,
        },
        ParsedPlayer {
            steam_id: ELIX.to_string(),
            name: "elix".to_string(),
            team: TeamId::B,
        },
        ParsedPlayer {
            steam_id: DUSK.to_string(),
            name: "dusk".to_string(),
            team: TeamId::B,
        },
    ];

    let mut rounds = Vec::with_capacity(24);
    let mut tick_cursor: i32 = 12_800;

    macro_rules! push_round {
        ($rb:expr) => {{
            let built = $rb.build();
            tick_cursor = built.end_tick + 1_280; // ~20s freeze/intermission between rounds
            rounds.push(built);
        }};
    }

    // =========================================================================
    // FIRST HALF: Team A (Apex Esports) = CT | Team B (Nova Five) = T
    // =========================================================================

    // R1 (Pistol): Apex 1-0 — kestrel 3K USP hold on A site
    {
        let mut r = RoundBuilder::new(1, TeamId::A, RoundEndReason::Elimination, 48.0, 4300, 4100, tick_cursor);
        r.flash(18.0, K0DA, SOREN, 1.9)
            .kill(20.5, KESTREL, SOREN, "usp_silencer", true, Some(K0DA), true)
            .kill(23.0, TARIKX, BRAM, "glock", true, None, false)
            .kill(25.2, VEX, TARIKX, "usp_silencer", true, None, false) // trade
            .kill(31.4, KESTREL, ELIX, "usp_silencer", true, None, false)
            .kill(36.8, NYX, K0DA, "glock", false, None, false)
            .kill(40.2, KESTREL, NYX, "usp_silencer", true, Some(VEX), false)
            .kill(46.5, MIRA, DUSK, "usp_silencer", true, None, false);
        push_round!(r);
    }

    // R2 (Anti-eco): Apex 2-0 — Vex MP9 3K spraydown on B apartments
    {
        let mut r = RoundBuilder::new(2, TeamId::A, RoundEndReason::Elimination, 39.0, 19200, 3800, tick_cursor);
        r.util_dmg(16.2, MIRA, ELIX, "hegrenade", 44)
            .util_dmg(16.2, MIRA, DUSK, "hegrenade", 36)
            .kill(18.8, VEX, ELIX, "mp9", true, Some(MIRA), false)
            .kill(20.1, VEX, DUSK, "mp9", false, None, false)
            .kill(22.4, SOREN, MIRA, "deagle", true, None, false)
            .kill(24.0, VEX, SOREN, "mp9", true, None, false) // trade
            .kill(31.5, K0DA, TARIKX, "famas", false, Some(BRAM), false)
            .kill(37.2, KESTREL, NYX, "m4a1_silencer", true, None, false);
        push_round!(r);
    }

    // R3 (First full buy): Apex 2-1 — soren AK 3K entry A, elix plants A
    {
        let mut r = RoundBuilder::new(3, TeamId::B, RoundEndReason::BombExploded, 82.0, 24500, 21800, tick_cursor);
        r.flash(27.0, ELIX, K0DA, 2.2)
            .util_dmg(28.5, TARIKX, VEX, "inferno", 34)
            .kill(30.4, SOREN, K0DA, "ak47", true, Some(ELIX), true)
            .kill(33.1, SOREN, VEX, "ak47", true, None, false)
            .kill(35.8, KESTREL, TARIKX, "awp", false, None, false)
            .plant(41.0, ELIX, "A")
            .kill(52.5, NYX, BRAM, "awp", false, None, false)
            .kill(58.0, MIRA, ELIX, "m4a1_silencer", true, None, false)
            .kill(61.5, SOREN, MIRA, "ak47", false, None, false) // trade
            .explode(81.0, "A");
        push_round!(r);
    }

    // R4 (CT force vs T full): Apex 2-2 — Nyx AWP 2K mid control
    {
        let mut r = RoundBuilder::new(4, TeamId::B, RoundEndReason::Elimination, 54.0, 13400, 23600, tick_cursor);
        r.kill(19.0, NYX, BRAM, "awp", false, None, false)
            .kill(26.5, VEX, DUSK, "deagle", true, Some(K0DA), false)
            .kill(29.8, TARIKX, VEX, "ak47", true, None, false) // trade
            .kill(36.0, NYX, KESTREL, "awp", false, None, false)
            .kill(44.2, SOREN, K0DA, "ak47", true, Some(ELIX), false)
            .kill(52.1, ELIX, MIRA, "galilar", false, None, false);
        push_round!(r);
    }

    // R5 (CT eco vs T full): Apex 2-3 — clean B exec, tarikx 2K
    {
        let mut r = RoundBuilder::new(5, TeamId::B, RoundEndReason::BombExploded, 78.0, 4100, 25200, tick_cursor);
        r.flash(24.0, DUSK, MIRA, 1.8)
            .kill(26.2, TARIKX, MIRA, "ak47", true, Some(DUSK), true)
            .kill(29.0, KESTREL, SOREN, "deagle", true, None, false)
            .kill(31.5, NYX, KESTREL, "awp", false, None, false) // trade
            .plant(37.0, ELIX, "B")
            .kill(46.0, TARIKX, BRAM, "ak47", false, None, false)
            .kill(53.2, DUSK, K0DA, "ak47", true, None, false)
            .explode(77.0, "B");
        push_round!(r);
    }

    // R6 (Full buy): Apex 3-3 — mira 1v2 post-plant clutch on B + defuse!
    {
        let mut r = RoundBuilder::new(6, TeamId::A, RoundEndReason::BombDefused, 79.0, 26800, 24400, tick_cursor);
        r.util_dmg(22.0, K0DA, SOREN, "hegrenade", 48)
            .kill(25.4, SOREN, VEX, "ak47", true, None, false)
            .kill(28.0, KESTREL, SOREN, "awp", false, Some(K0DA), false) // trade
            .kill(34.5, TARIKX, BRAM, "ak47", true, None, false)
            .kill(38.0, K0DA, TARIKX, "m4a1_silencer", false, None, false) // trade
            .plant(43.0, ELIX, "B")
            .kill(49.5, NYX, KESTREL, "awp", false, None, false)
            .kill(54.0, ELIX, K0DA, "ak47", false, None, false)
            // mira now 1v3 -> actually DUSK died earlier? Wait: let's have DUSK killed at 40s so mira is 1v2!
            .kill(40.2, MIRA, DUSK, "m4a1_silencer", true, None, false)
            // After 54.0s, alive are: CT = [MIRA], T = [NYX, ELIX] -> 1v2 clutch!
            .kill(61.8, MIRA, ELIX, "m4a1_silencer", true, None, false)
            .kill(67.4, MIRA, NYX, "m4a1_silencer", true, None, false)
            .defuse(76.5, MIRA, "B");
        push_round!(r);
    }

    // R7 (Full buy): Apex 4-3 — kestrel AWP 2K + k0da flash assist + HE util
    {
        let mut r = RoundBuilder::new(7, TeamId::A, RoundEndReason::Elimination, 62.0, 27100, 22900, tick_cursor);
        r.util_dmg(18.5, K0DA, TARIKX, "hegrenade", 52)
            .util_dmg(24.0, BRAM, ELIX, "inferno", 38)
            .kill(26.5, KESTREL, NYX, "awp", false, Some(K0DA), true)
            .kill(33.2, VEX, TARIKX, "m4a4", true, Some(K0DA), false)
            .kill(38.0, SOREN, BRAM, "ak47", true, None, false)
            .kill(41.5, KESTREL, SOREN, "awp", false, None, false) // trade
            .kill(51.0, MIRA, ELIX, "m4a1_silencer", false, Some(BRAM), false)
            .kill(60.2, VEX, DUSK, "m4a4", true, None, false);
        push_round!(r);
    }

    // R8 (CT full vs T eco): Apex 5-3 — Vex 2K + Bram 2K
    {
        let mut r = RoundBuilder::new(8, TeamId::A, RoundEndReason::Elimination, 44.0, 27900, 5200, tick_cursor);
        r.flash(19.0, K0DA, DUSK, 2.1)
            .kill(21.4, BRAM, DUSK, "m4a1_silencer", true, Some(K0DA), true)
            .kill(25.0, VEX, ELIX, "m4a4", true, None, false)
            .kill(28.5, SOREN, K0DA, "deagle", true, None, false)
            .kill(31.2, VEX, SOREN, "m4a4", false, None, false) // trade
            .kill(37.8, BRAM, TARIKX, "m4a1_silencer", true, None, false)
            .kill(42.5, KESTREL, NYX, "awp", false, None, false);
        push_round!(r);
    }

    // R9 (Full buy): Apex 5-4 — soren 4K Mid-to-B split!
    {
        let mut r = RoundBuilder::new(9, TeamId::B, RoundEndReason::BombExploded, 85.0, 26400, 23800, tick_cursor);
        r.flash(26.0, ELIX, VEX, 2.0)
            .kill(28.4, SOREN, VEX, "ak47", true, Some(ELIX), true)
            .kill(33.0, KESTREL, TARIKX, "awp", false, None, false)
            .kill(36.2, SOREN, KESTREL, "ak47", true, None, false) // trade
            .kill(41.5, SOREN, K0DA, "ak47", true, Some(DUSK), false)
            .plant(45.0, ELIX, "B")
            .kill(54.0, MIRA, DUSK, "m4a1_silencer", true, None, false)
            .kill(57.2, SOREN, MIRA, "ak47", true, None, false) // trade, 4K!
            .explode(85.0, "B");
        push_round!(r);
    }

    // R10 (CT force vs T full): Apex 6-4 — Force buy upset! kestrel Deagle 2K + Vex 2K + k0da defuse
    {
        let mut r = RoundBuilder::new(10, TeamId::A, RoundEndReason::BombDefused, 74.0, 14200, 24900, tick_cursor);
        r.kill(21.0, KESTREL, SOREN, "deagle", true, None, false)
            .kill(24.5, TARIKX, BRAM, "ak47", false, None, false)
            .kill(27.8, KESTREL, TARIKX, "deagle", true, None, false) // trade
            .kill(35.0, NYX, KESTREL, "awp", false, None, false)
            .plant(41.0, ELIX, "A")
            .flash(50.5, K0DA, NYX, 2.4)
            .kill(52.2, VEX, NYX, "ak47", true, Some(K0DA), true)
            .kill(56.0, VEX, ELIX, "ak47", true, None, false)
            .kill(61.5, MIRA, DUSK, "mp9", false, Some(VEX), false)
            .defuse(71.5, K0DA, "A");
        push_round!(r);
    }

    // R11 (CT full vs T force): Apex 7-4 — TimeRanOut! CTs stall with utility
    {
        let mut r = RoundBuilder::new(11, TeamId::A, RoundEndReason::TimeRanOut, 115.0, 26200, 13100, tick_cursor);
        r.util_dmg(44.0, MIRA, SOREN, "inferno", 46)
            .util_dmg(72.0, BRAM, TARIKX, "hegrenade", 54)
            .kill(52.0, KESTREL, SOREN, "awp", false, Some(MIRA), false)
            .kill(68.0, TARIKX, K0DA, "mac10", false, None, false)
            .kill(75.5, VEX, TARIKX, "m4a4", true, Some(BRAM), false)
            .kill(96.0, MIRA, ELIX, "m4a1_silencer", true, None, false);
        // Nyx & dusk left alive unable to plant before 115.0s!
        push_round!(r);
    }

    // R12 (Full buy): Apex 7-5 — Nyx 1v1 clutch closes out first half
    {
        let mut r = RoundBuilder::new(12, TeamId::B, RoundEndReason::Elimination, 71.0, 27400, 23500, tick_cursor);
        r.kill(22.0, VEX, ELIX, "m4a4", true, None, false)
            .kill(25.0, SOREN, VEX, "ak47", true, None, false) // trade
            .kill(31.5, KESTREL, DUSK, "awp", false, None, false)
            .kill(39.0, TARIKX, BRAM, "ak47", false, Some(SOREN), false)
            .kill(44.0, K0DA, TARIKX, "m4a1_silencer", true, None, false)
            .kill(49.5, NYX, KESTREL, "awp", false, None, false)
            .kill(54.2, MIRA, SOREN, "m4a1_silencer", true, None, false)
            .kill(59.0, NYX, K0DA, "awp", false, None, false)
            // Now 1v1: MIRA vs NYX
            .kill(68.4, NYX, MIRA, "awp", false, None, false);
        push_round!(r);
    }

    // =========================================================================
    // HALFTIME SWAP! SECOND HALF: Team B (Nova Five) = CT | Team A (Apex) = T
    // =========================================================================

    // R13 (2nd Pistol): Apex 7-6 — tarikx USP 3K retake on A, dusk defuses
    {
        let mut r = RoundBuilder::new(13, TeamId::B, RoundEndReason::BombDefused, 72.0, 4350, 4150, tick_cursor);
        r.kill(20.0, VEX, ELIX, "glock", true, None, false)
            .kill(24.5, KESTREL, SOREN, "glock", true, Some(K0DA), false)
            .plant(31.0, BRAM, "A")
            .flash(40.0, DUSK, VEX, 2.0)
            .kill(42.2, TARIKX, VEX, "usp_silencer", true, Some(DUSK), true)
            .kill(46.0, TARIKX, K0DA, "usp_silencer", true, None, false)
            .kill(50.5, NYX, BRAM, "usp_silencer", true, None, false)
            .kill(54.8, KESTREL, NYX, "glock", true, None, false)
            .kill(58.5, TARIKX, KESTREL, "usp_silencer", true, None, false)
            .kill(61.2, DUSK, MIRA, "usp_silencer", false, Some(TARIKX), false)
            .defuse(70.5, DUSK, "A");
        push_round!(r);
    }

    // R14 (CT full vs T eco): Apex 7-7 — soren MP9 2K + elix 2K
    {
        let mut r = RoundBuilder::new(14, TeamId::B, RoundEndReason::Elimination, 41.0, 19800, 3900, tick_cursor);
        r.util_dmg(18.0, DUSK, K0DA, "hegrenade", 42)
            .kill(20.5, SOREN, K0DA, "mp9", true, Some(DUSK), false)
            .kill(23.0, SOREN, BRAM, "mp9", false, None, false)
            .kill(27.5, VEX, TARIKX, "deagle", true, None, false)
            .kill(30.2, ELIX, VEX, "famas", true, None, false) // trade
            .kill(35.0, ELIX, MIRA, "famas", false, None, false)
            .kill(39.4, NYX, KESTREL, "m4a1_silencer", true, None, false);
        push_round!(r);
    }

    // R15 (Full buy): Apex 8-7 — Vex AK 3K entry A ramp + Bram plants A
    {
        let mut r = RoundBuilder::new(15, TeamId::A, RoundEndReason::BombExploded, 83.0, 24600, 22400, tick_cursor);
        r.flash(25.0, K0DA, TARIKX, 2.3)
            .kill(27.2, VEX, TARIKX, "ak47", true, Some(K0DA), true)
            .kill(30.5, VEX, DUSK, "ak47", true, None, false)
            .kill(34.0, NYX, K0DA, "awp", false, None, false)
            .kill(37.4, VEX, NYX, "ak47", true, None, false) // trade, 3K!
            .plant(43.0, BRAM, "A")
            .kill(55.0, SOREN, VEX, "m4a4", true, None, false)
            .kill(58.0, MIRA, SOREN, "ak47", true, None, false) // trade
            .explode(83.0, "A");
        push_round!(r);
    }

    // R16 (CT force vs T full): Apex 9-7 — kestrel AWP 3K picks across Mid/Connector
    {
        let mut r = RoundBuilder::new(16, TeamId::A, RoundEndReason::Elimination, 52.0, 12800, 24100, tick_cursor);
        r.kill(18.5, KESTREL, NYX, "awp", false, None, false)
            .kill(25.0, KESTREL, SOREN, "awp", false, Some(K0DA), true)
            .kill(31.2, ELIX, BRAM, "fiveseven", true, None, false)
            .kill(33.8, VEX, ELIX, "ak47", true, None, false) // trade
            .kill(42.0, KESTREL, TARIKX, "awp", false, None, false)
            .kill(50.2, MIRA, DUSK, "ak47", true, None, false);
        push_round!(r);
    }

    // R17 (CT eco vs T full): Apex 10-7 — mira 2K B apps, k0da plants B
    {
        let mut r = RoundBuilder::new(17, TeamId::A, RoundEndReason::BombExploded, 76.0, 4400, 25600, tick_cursor);
        r.util_dmg(21.0, BRAM, DUSK, "inferno", 35)
            .kill(24.0, MIRA, DUSK, "ak47", true, Some(BRAM), false)
            .kill(27.5, MIRA, ELIX, "ak47", false, None, false)
            .kill(31.0, SOREN, VEX, "deagle", true, None, false)
            .plant(36.0, K0DA, "B")
            .kill(47.0, KESTREL, SOREN, "awp", false, None, false)
            .kill(52.5, K0DA, TARIKX, "galilar", true, None, false)
            .explode(76.0, "B");
        push_round!(r);
    }

    // R18 (Full buy): Apex 10-8 — soren M4A4 2K + Nyx AWP 2K retake, tarikx defuses
    {
        let mut r = RoundBuilder::new(18, TeamId::B, RoundEndReason::BombDefused, 77.0, 26900, 24800, tick_cursor);
        r.util_dmg(24.0, ELIX, VEX, "hegrenade", 46)
            .kill(28.0, VEX, DUSK, "ak47", true, None, false)
            .kill(31.5, SOREN, VEX, "m4a4", true, Some(ELIX), false) // trade
            .plant(39.0, BRAM, "A")
            .kill(47.0, NYX, KESTREL, "awp", false, None, false)
            .kill(51.5, MIRA, ELIX, "ak47", true, None, false)
            .kill(54.2, SOREN, MIRA, "m4a4", false, None, false) // trade
            .kill(59.0, NYX, BRAM, "awp", false, None, false)
            .kill(63.4, TARIKX, K0DA, "m4a1_silencer", true, None, false)
            .defuse(74.0, TARIKX, "A");
        push_round!(r);
    }

    // R19 (Full buy): Apex 10-9 — Nyx AWP 3K holding Window/Connector
    {
        let mut r = RoundBuilder::new(19, TeamId::B, RoundEndReason::Elimination, 58.0, 26200, 23100, tick_cursor);
        r.kill(20.0, NYX, BRAM, "awp", false, None, false)
            .kill(26.5, NYX, K0DA, "awp", false, Some(ELIX), true)
            .kill(32.0, KESTREL, SOREN, "awp", false, None, false)
            .kill(39.5, TARIKX, VEX, "m4a1_silencer", true, None, false)
            .kill(48.0, NYX, KESTREL, "awp", false, None, false)
            .kill(56.0, DUSK, MIRA, "m4a1_silencer", false, Some(TARIKX), false);
        push_round!(r);
    }

    // R20 (CT full vs T force): Apex 10-10 — TimeRanOut! dusk & elix anchor B
    {
        let mut r = RoundBuilder::new(20, TeamId::B, RoundEndReason::TimeRanOut, 115.0, 27400, 14600, tick_cursor);
        r.util_dmg(41.0, ELIX, MIRA, "inferno", 44)
            .util_dmg(66.0, DUSK, BRAM, "hegrenade", 52)
            .kill(48.0, DUSK, MIRA, "m4a1_silencer", true, Some(ELIX), false)
            .kill(61.5, VEX, TARIKX, "galilar", true, None, false)
            .kill(64.8, SOREN, VEX, "m4a4", true, None, false) // trade
            .kill(78.0, ELIX, BRAM, "m4a1_silencer", false, Some(DUSK), false)
            .kill(92.0, NYX, K0DA, "awp", false, None, false);
        // kestrel saves rifle as clock hits 115.0s
        push_round!(r);
    }

    // R21 (Full buy): Apex 11-10 — MARQUEE MOMENT: kestrel 1v3 post-plant clutch (3K) on A!
    {
        let mut r = RoundBuilder::new(21, TeamId::A, RoundEndReason::BombExploded, 84.0, 26800, 23900, tick_cursor);
        r.kill(24.0, SOREN, VEX, "m4a4", true, None, false)
            .kill(28.5, KESTREL, SOREN, "awp", false, None, false) // trade (1st)
            .kill(33.0, NYX, K0DA, "awp", false, None, false)
            .kill(36.2, MIRA, DUSK, "ak47", true, None, false)
            .kill(39.0, TARIKX, MIRA, "m4a1_silencer", true, None, false) // trade
            .plant(44.0, BRAM, "A")
            .kill(46.5, ELIX, BRAM, "m4a1_silencer", false, None, false)
            // Now alive: T = [KESTREL], CT = [NYX, TARIKX, ELIX] -> 1v3 clutch!
            .kill(53.0, KESTREL, ELIX, "awp", false, None, false)
            .kill(59.4, KESTREL, TARIKX, "awp", false, None, false)
            .kill(66.8, KESTREL, NYX, "p250", true, None, false) // 4K + 1v3 clutch!
            .explode(84.0, "A");
        push_round!(r);
    }

    // R22 (CT force vs T full): Apex 11-11 — soren force-buy 3K stunner!
    {
        let mut r = RoundBuilder::new(22, TeamId::B, RoundEndReason::Elimination, 59.0, 13900, 24700, tick_cursor);
        r.flash(22.0, ELIX, KESTREL, 2.1)
            .kill(24.2, SOREN, KESTREL, "fiveseven", true, Some(ELIX), true)
            .kill(29.0, SOREN, VEX, "ak47", true, None, false)
            .kill(33.5, MIRA, ELIX, "ak47", true, None, false)
            .kill(37.0, SOREN, BRAM, "ak47", true, None, false) // 3K!
            .kill(46.5, TARIKX, K0DA, "mp9", false, None, false)
            .kill(56.8, DUSK, MIRA, "famas", true, Some(NYX), false);
        push_round!(r);
    }

    // R23 (Full buy): Apex 12-11 — Match point! Vex opening + mira trade + Bram plants B
    {
        let mut r = RoundBuilder::new(23, TeamId::A, RoundEndReason::BombExploded, 82.0, 25800, 22600, tick_cursor);
        r.flash(24.0, K0DA, DUSK, 2.2)
            .kill(26.4, VEX, DUSK, "ak47", true, Some(K0DA), true)
            .kill(31.0, SOREN, VEX, "m4a4", false, None, false)
            .kill(33.6, MIRA, SOREN, "ak47", true, None, false) // trade
            .kill(37.5, KESTREL, NYX, "awp", false, None, false)
            .plant(42.0, BRAM, "B")
            .kill(54.0, TARIKX, K0DA, "m4a1_silencer", true, None, false)
            .kill(57.2, BRAM, TARIKX, "ak47", true, None, false) // trade
            .kill(64.5, MIRA, ELIX, "ak47", false, Some(KESTREL), false)
            .explode(82.0, "B");
        push_round!(r);
    }

    // R24 (Regulation finale): Apex 13-11 — thrilling 5v5 -> bomb planted B -> kestrel 2K + Vex closes!
    {
        let mut r = RoundBuilder::new(24, TeamId::A, RoundEndReason::Elimination, 68.0, 26400, 24900, tick_cursor);
        r.util_dmg(20.0, K0DA, ELIX, "hegrenade", 45)
            .kill(23.5, SOREN, BRAM, "m4a4", true, None, false)
            .kill(26.2, VEX, SOREN, "ak47", true, None, false) // trade
            .kill(32.0, NYX, K0DA, "awp", false, None, false)
            .kill(35.8, KESTREL, NYX, "awp", false, None, false) // trade
            .plant(42.0, MIRA, "B")
            .kill(49.5, TARIKX, MIRA, "m4a1_silencer", true, None, false)
            .kill(53.0, KESTREL, ELIX, "awp", false, Some(K0DA), false)
            .kill(58.5, DUSK, KESTREL, "m4a1_silencer", false, None, false)
            .kill(61.4, VEX, DUSK, "ak47", true, None, false) // trade
            .kill(66.2, VEX, TARIKX, "ak47", true, None, false); // 3K to seal 13-11!
        push_round!(r);
    }
    let _ = tick_cursor;

    let total_duration: f64 = rounds.iter().map(|r| r.duration_seconds).sum::<f64>() + 24.0 * 18.0;

    ParsedMatch {
        filename: "apex-vs-nova-de_mirage-mr12.dem".to_string(),
        map_name: "de_mirage".to_string(),
        tickrate: TICKRATE,
        duration_seconds: total_duration,
        file_size_bytes: 94_820_352, // ~90.4 MB realistic CS2 MR12 demo size
        parse_time_ms: 0,
        team_a_name: "Apex Esports".to_string(),
        team_b_name: "Nova Five".to_string(),
        team_a_starting_side: Side::Ct,
        players,
        rounds,
    }
}
