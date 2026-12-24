//! Realistic 24-round MR12 CS2 sample match generator (`de_mirage`, 13-11).
//!
//! Used by [`crate::analyze_sample_match`] so the web UI immediately showcases
//! real engine output from [`crate::analyze_match`] before a user uploads their
//! own `.dem` file.

use std::collections::HashMap;

use cs2_core::{
    BombEventType, Hitgroup, ParsedBombEvent, ParsedDamage, ParsedFlash, ParsedKill, ParsedMatch,
    ParsedPlayer, ParsedRound, ParsedShot, ParsedSpottedEvent, ReplayBombAction, ReplayFrame,
    ReplayKill, ReplayPlayer, ReplayUtility, RoundEndReason, RoundReplay, Side, TeamId,
    REPLAY_FLAG_ALIVE, REPLAY_FLAG_DEFUSING, REPLAY_FLAG_FLASHED, REPLAY_FLAG_HAS_BOMB,
    REPLAY_FLAG_SCOPED,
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

const ALL_PLAYERS: [&str; 10] = [
    KESTREL, VEX, MIRA, K0DA, BRAM, SOREN, NYX, TARIKX, ELIX, DUSK,
];

fn player_name(steam_id: &str) -> &'static str {
    match steam_id {
        KESTREL => "kestrel",
        VEX => "Vex",
        MIRA => "mira",
        K0DA => "k0da",
        BRAM => "Bram",
        SOREN => "soren",
        NYX => "Nyx",
        TARIKX => "tarikx",
        ELIX => "elix",
        DUSK => "dusk",
        _ => "Player",
    }
}

const TICKRATE: f64 = 64.0;

/// Deterministic aim-profile parameters for realistic role-differentiated telemetry.
#[derive(Clone, Copy)]
struct AimProfile {
    /// Base spotted-to-first-damage latency (ms).
    base_ttd_ms: f64,
    /// Target counter-strafe rate in `[0, 100]`.
    counter_strafe_pct: u32,
    /// Probability (out of 100) that a non-AWP burst opens on target.
    first_bullet_hit_pct: u32,
    /// Typical missed spray/probe shots per non-AWP kill engagement.
    extra_missed_shots: u32,
    /// Whether this player primarily AWPs on gun rounds.
    is_awper: bool,
}

fn aim_profile(steam_id: &str) -> AimProfile {
    match steam_id {
        KESTREL => AimProfile {
            base_ttd_ms: 472.0,
            counter_strafe_pct: 90,
            first_bullet_hit_pct: 66,
            extra_missed_shots: 4,
            is_awper: true,
        },
        VEX => AimProfile {
            base_ttd_ms: 494.0,
            counter_strafe_pct: 86,
            first_bullet_hit_pct: 62,
            extra_missed_shots: 6,
            is_awper: false,
        },
        MIRA => AimProfile {
            base_ttd_ms: 525.0,
            counter_strafe_pct: 88,
            first_bullet_hit_pct: 58,
            extra_missed_shots: 6,
            is_awper: false,
        },
        K0DA => AimProfile {
            base_ttd_ms: 576.0,
            counter_strafe_pct: 79,
            first_bullet_hit_pct: 50,
            extra_missed_shots: 8,
            is_awper: false,
        },
        BRAM => AimProfile {
            base_ttd_ms: 598.0,
            counter_strafe_pct: 81,
            first_bullet_hit_pct: 52,
            extra_missed_shots: 7,
            is_awper: false,
        },
        SOREN => AimProfile {
            base_ttd_ms: 482.0,
            counter_strafe_pct: 87,
            first_bullet_hit_pct: 64,
            extra_missed_shots: 6,
            is_awper: false,
        },
        NYX => AimProfile {
            base_ttd_ms: 498.0,
            counter_strafe_pct: 89,
            first_bullet_hit_pct: 64,
            extra_missed_shots: 4,
            is_awper: true,
        },
        TARIKX => AimProfile {
            base_ttd_ms: 538.0,
            counter_strafe_pct: 83,
            first_bullet_hit_pct: 56,
            extra_missed_shots: 7,
            is_awper: false,
        },
        ELIX => AimProfile {
            base_ttd_ms: 588.0,
            counter_strafe_pct: 77,
            first_bullet_hit_pct: 48,
            extra_missed_shots: 8,
            is_awper: false,
        },
        _ => AimProfile {
            base_ttd_ms: 612.0,
            counter_strafe_pct: 80,
            first_bullet_hit_pct: 50,
            extra_missed_shots: 8,
            is_awper: false,
        },
    }
}

/// Deterministic pseudo-random u32 mixer for reproducible sample telemetry.
#[inline]
fn det_hash(round: u32, salt: u32, steam_id: &str) -> u32 {
    let mut h: u32 = round
        .wrapping_mul(0x9E37_79B1)
        .wrapping_add(salt.wrapping_mul(0x85EB_CA77));
    for b in steam_id.as_bytes() {
        h = h.wrapping_mul(0x0100_0193) ^ u32::from(*b);
    }
    h ^= h >> 16;
    h = h.wrapping_mul(0x7FEB_352D);
    h ^ (h >> 15)
}

fn weapon_fire_interval_ticks(weapon: &str) -> i32 {
    match weapon {
        "awp" => 96,
        "deagle" => 16,
        "usp_silencer" | "glock" | "p250" | "fiveseven" => 11,
        "mp9" | "mac10" => 5,
        _ => 6, // AK-47 / M4A4 / M4A1-S / FAMAS / Galil (~600-666 RPM)
    }
}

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
    shots: Vec<ParsedShot>,
    spotted_events: Vec<ParsedSpottedEvent>,
    flashes: Vec<ParsedFlash>,
    bomb_events: Vec<ParsedBombEvent>,
    duel_seq: u32,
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
            kills: Vec::with_capacity(10),
            damages: Vec::with_capacity(32),
            shots: Vec::with_capacity(128),
            spotted_events: Vec::with_capacity(20),
            flashes: Vec::with_capacity(4),
            bomb_events: Vec::with_capacity(3),
            duel_seq: 0,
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

    fn time_at(&self, tick: i32) -> f64 {
        f64::from(tick.saturating_sub(self.freeze_end_tick).max(0)) / TICKRATE
    }

    fn push_shot(&mut self, tick: i32, shooter: &str, weapon: &str, salt: u32) {
        let profile = aim_profile(shooter);
        let roll = det_hash(self.round_number, salt, shooter) % 100;
        let is_smg_or_pistol_run = matches!(weapon, "mp9" | "mac10" | "glock");
        let cs_threshold = if is_smg_or_pistol_run {
            profile.counter_strafe_pct.saturating_sub(14)
        } else {
            profile.counter_strafe_pct
        };
        let (velocity_2d, on_ground) = if roll < cs_threshold {
            // Clean counter-strafe: 4..48 u/s on ground.
            let v = 4.0 + f32::from((roll % 45) as u16);
            (Some(v), Some(true))
        } else if roll < 97 {
            // Moving shot while peeking or wide-swinging: 105..205 u/s.
            let v = 105.0 + f32::from(((roll * 7) % 100) as u16);
            (Some(v), Some(true))
        } else {
            // Occasional jump/fall shot.
            (Some(140.0), Some(false))
        };

        self.shots.push(ParsedShot {
            tick,
            time_seconds: self.time_at(tick),
            player_steam_id: shooter.to_string(),
            player_side: self.side_of(shooter),
            weapon: weapon.to_string(),
            velocity_2d,
            on_ground,
        });
    }

    fn push_spotted(&mut self, first_hit_tick: i32, spotter: &str, spotted: &str, salt: u32) {
        let profile = aim_profile(spotter);
        let h = det_hash(self.round_number, salt.wrapping_add(17), spotter);
        // Deterministic ±65ms spread around player's base TTD.
        let jitter_ms = (h % 131) as f64 - 65.0;
        let ttd_ms = (profile.base_ttd_ms + jitter_ms).clamp(320.0, 760.0);
        let ttd_ticks = ((ttd_ms / 1000.0) * TICKRATE).round() as i32;
        let spot_tick = first_hit_tick
            .saturating_sub(ttd_ticks)
            .max(self.freeze_end_tick);
        self.spotted_events.push(ParsedSpottedEvent {
            tick: spot_tick,
            time_seconds: self.time_at(spot_tick),
            spotter_steam_id: spotter.to_string(),
            spotted_steam_id: spotted.to_string(),
        });
    }

    /// Adds a kill along with realistic multi-hit damages (with hitgroups),
    /// matching weapon shots (with velocities), and enemy spotting rising edges.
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
        self.duel_seq += 1;
        let duel = self.duel_seq;
        let att_side = self.side_of(attacker);
        let vic_side = self.side_of(victim);
        let kill_tick = self.tick_at(time);
        let cadence = weapon_fire_interval_ticks(weapon);
        let profile = aim_profile(attacker);
        let h = det_hash(self.round_number, duel * 31, attacker);

        let killer_total_dmg = if let Some(aid) = assister {
            if !assisted_flash {
                // Damage assist: 2 realistic rifle hits totaling 42 HP before the kill.
                let assist_weapon = if att_side == Side::Ct {
                    "m4a1_silencer"
                } else {
                    "ak47"
                };
                let t1 = (kill_tick - 34).max(self.freeze_end_tick + 8);
                let t2 = (kill_tick - 26).max(t1 + 6);
                let hg1 = if h.is_multiple_of(3) {
                    Hitgroup::Stomach
                } else {
                    Hitgroup::Chest
                };
                let hg2 = if h.is_multiple_of(4) {
                    Hitgroup::LeftArm
                } else {
                    Hitgroup::Chest
                };
                self.push_spotted(t1, aid, victim, duel * 97 + 1);
                self.push_shot(t1, aid, assist_weapon, duel * 97 + 2);
                self.push_shot(t2, aid, assist_weapon, duel * 97 + 3);
                // 2 missed follow-up shots by the assister.
                self.push_shot(t2 + 6, aid, assist_weapon, duel * 97 + 4);
                self.push_shot(t2 + 12, aid, assist_weapon, duel * 97 + 5);
                for &(t, d, hg) in &[(t1, 22, hg1), (t2, 20, hg2)] {
                    self.damages.push(ParsedDamage {
                        tick: t,
                        time_seconds: self.time_at(t),
                        attacker_steam_id: Some(aid.to_string()),
                        victim_steam_id: victim.to_string(),
                        attacker_side: Some(att_side),
                        victim_side: vic_side,
                        dmg_health: d,
                        weapon: assist_weapon.to_string(),
                        hitgroup: hg,
                    });
                }
                58
            } else {
                // Flash assist: attacker dealt full lethal damage, assister blinded victim.
                self.flashes.push(ParsedFlash {
                    tick: (kill_tick - 45).max(self.freeze_end_tick),
                    time_seconds: (time - 0.7).max(0.1),
                    attacker_steam_id: aid.to_string(),
                    victim_steam_id: victim.to_string(),
                    attacker_side: att_side,
                    victim_side: vic_side,
                    blind_duration: 2.35,
                });
                100
            }
        } else {
            100
        };

        // Construct realistic hit breakdown summing to `killer_total_dmg` ending at `kill_tick`.
        let hits: Vec<(i32, i32, Hitgroup)> = if weapon == "awp" {
            let hg = if headshot {
                Hitgroup::Head
            } else if h.is_multiple_of(5) {
                Hitgroup::Stomach
            } else {
                Hitgroup::Chest
            };
            vec![(kill_tick, killer_total_dmg, hg)]
        } else if headshot {
            // Mix of crisp 1-taps (~45%) and 2–3 bullet head-finish bursts (~55%).
            if h % 100 < 45 {
                vec![(kill_tick, killer_total_dmg, Hitgroup::Head)]
            } else if h % 100 < 80 {
                let tag = (killer_total_dmg / 3).max(16);
                let finish = killer_total_dmg - tag;
                let prev_hg = match (h >> 3) % 3 {
                    0 => Hitgroup::Chest,
                    1 => Hitgroup::Stomach,
                    _ => Hitgroup::RightArm,
                };
                vec![
                    (kill_tick - cadence * 2, tag, prev_hg),
                    (kill_tick, finish, Hitgroup::Head),
                ]
            } else {
                let d1 = (killer_total_dmg / 4).max(14);
                let d2 = (killer_total_dmg / 4).max(14);
                let finish = killer_total_dmg - d1 - d2;
                vec![
                    (kill_tick - cadence * 4, d1, Hitgroup::Chest),
                    (kill_tick - cadence * 2, d2, Hitgroup::Stomach),
                    (kill_tick, finish, Hitgroup::Head),
                ]
            }
        } else if killer_total_dmg <= 60 {
            // Assisted non-HS kill: 2–3 body hits.
            let d1 = 27;
            let d2 = killer_total_dmg - d1;
            let hg1 = match h % 4 {
                0 => Hitgroup::Chest,
                1 => Hitgroup::Stomach,
                2 => Hitgroup::LeftArm,
                _ => Hitgroup::RightLeg,
            };
            let hg2 = if (h >> 2).is_multiple_of(3) {
                Hitgroup::Stomach
            } else {
                Hitgroup::Chest
            };
            vec![
                (kill_tick - cadence * 2, d1, hg1),
                (kill_tick, d2, hg2),
            ]
        } else {
            // Full-HP non-HS kill: 3–4 bullet spray over ~220–420ms.
            let body_hgs = [
                Hitgroup::Chest,
                Hitgroup::Stomach,
                Hitgroup::Chest,
                Hitgroup::LeftArm,
                Hitgroup::RightArm,
                Hitgroup::LeftLeg,
                Hitgroup::RightLeg,
            ];
            let hg1 = body_hgs[(h as usize) % body_hgs.len()];
            let hg2 = body_hgs[((h >> 3) as usize) % 4];
            let hg3 = body_hgs[((h >> 5) as usize) % 3];
            let hg4 = if (h >> 7).is_multiple_of(3) {
                Hitgroup::Stomach
            } else {
                Hitgroup::Chest
            };
            if h.is_multiple_of(2) {
                vec![
                    (kill_tick - cadence * 5, 25, hg1),
                    (kill_tick - cadence * 3, 25, hg2),
                    (kill_tick - cadence, 25, hg3),
                    (kill_tick, 25, hg4),
                ]
            } else {
                vec![
                    (kill_tick - cadence * 4, 32, hg1),
                    (kill_tick - cadence * 2, 34, hg2),
                    (kill_tick, 34, hg4),
                ]
            }
        };

        let first_hit_tick = hits[0].0.max(self.freeze_end_tick + 4);
        self.push_spotted(first_hit_tick, attacker, victim, duel * 53);

        // If this burst did NOT connect on bullet #1, emit 1 leading missed shot
        // one fire-interval before `first_hit_tick`.
        let opening_missed = (h % 100) >= profile.first_bullet_hit_pct;
        if opening_missed && weapon != "awp" {
            let lead_tick = (first_hit_tick - cadence).max(self.freeze_end_tick + 1);
            self.push_shot(lead_tick, attacker, weapon, duel * 71 + 1);
        }

        for (i, &(raw_t, dmg_val, hg)) in hits.iter().enumerate() {
            let t = raw_t.max(self.freeze_end_tick + 2);
            self.push_shot(t, attacker, weapon, duel * 71 + 10 + i as u32);
            self.damages.push(ParsedDamage {
                tick: t,
                time_seconds: self.time_at(t),
                attacker_steam_id: Some(attacker.to_string()),
                victim_steam_id: victim.to_string(),
                attacker_side: Some(att_side),
                victim_side: vic_side,
                dmg_health: dmg_val,
                weapon: weapon.to_string(),
                hitgroup: hg,
            });
        }

        // Emit realistic missed bullets inside/after the spray (and occasional missed
        // prior AWP flick) so shot accuracy and damage-per-shot mirror real CS2 matches.
        if weapon == "awp" {
            if h % 100 < 50 {
                let prior_tick = (kill_tick - 180).max(self.freeze_end_tick + 12);
                self.push_shot(prior_tick, attacker, weapon, duel * 71 + 40);
            }
        } else {
            let extra = profile.extra_missed_shots + (h % 3);
            let mut offset = 1i32;
            let mut placed = 0u32;
            while placed < extra && offset < 20 {
                let miss_tick = first_hit_tick + offset * cadence;
                offset += 1;
                if !hits.iter().any(|&(ht, _, _)| (ht - miss_tick).abs() <= 1) {
                    self.push_shot(miss_tick, attacker, weapon, duel * 71 + 50 + placed);
                    placed += 1;
                }
            }
        }

        self.kills.push(ParsedKill {
            tick: kill_tick,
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
            hitgroup: Hitgroup::Generic,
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

    fn build(mut self) -> ParsedRound {
        let end_tick = self.tick_at(self.duration_seconds);

        // Emit realistic missed return-fire / suppressive bursts in ~45% of rounds
        // so players who lost duels or spammed smokes have lifelike shot totals.
        for (p_idx, &pid) in ALL_PLAYERS.iter().enumerate() {
            let profile = aim_profile(pid);
            let h = det_hash(self.round_number, 500 + p_idx as u32, pid);
            if h % 100 >= 45 {
                continue;
            }
            let side = self.side_of(pid);
            let weapon = if self.round_number == 1 || self.round_number == 13 {
                if side == Side::Ct {
                    "usp_silencer"
                } else {
                    "glock"
                }
            } else if profile.is_awper
                && ((side == Side::Ct && self.ct_equip_value >= 18_500)
                    || (side == Side::T && self.t_equip_value >= 18_500))
            {
                "awp"
            } else if side == Side::Ct {
                "m4a1_silencer"
            } else {
                "ak47"
            };

            let death_tick = self
                .kills
                .iter()
                .find(|k| k.victim_steam_id == pid)
                .map(|k| k.tick);
            let limit_tick = death_tick.unwrap_or(end_tick);
            let cadence = weapon_fire_interval_ticks(weapon);

            let burst_shots = if weapon == "awp" {
                1
            } else {
                4 + (h % 4)
            };
            let start_t = (self.freeze_end_tick + 768 + ((h % 700) as i32))
                .min(limit_tick.saturating_sub(cadence * (burst_shots as i32 + 1)));
            if start_t > self.freeze_end_tick + 32 && start_t < limit_tick {
                for s in 0..burst_shots {
                    let t = start_t + (s as i32) * cadence;
                    if t < limit_tick {
                        self.push_shot(t, pid, weapon, 800 + p_idx as u32 * 13 + s);
                    }
                }
            }
        }

        self.shots.sort_by_key(|s| s.tick);
        self.damages.sort_by_key(|d| d.tick);
        self.spotted_events.sort_by_key(|e| e.tick);
        self.kills
            .sort_by(|a, b| a.tick.cmp(&b.tick).then_with(|| a.time_seconds.total_cmp(&b.time_seconds)));
        self.bomb_events
            .sort_by(|a, b| a.tick.cmp(&b.tick).then_with(|| a.time_seconds.total_cmp(&b.time_seconds)));

        let replay = self.build_round_replay();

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
            shots: self.shots,
            spotted_events: self.spotted_events,
            flashes: self.flashes,
            bomb_events: self.bomb_events,
            replay: Some(replay),
        }
    }

    /// Synthesizes a tactically authentic 2 Hz `de_mirage` 2D [`RoundReplay`]
    /// synchronized with this round's kills, damages, flashes, and bomb events.
    fn build_round_replay(&self) -> RoundReplay {
        let mut players: Vec<ReplayPlayer> = ALL_PLAYERS
            .iter()
            .map(|&sid| ReplayPlayer {
                steam_id: sid.to_string(),
                name: player_name(sid).to_string(),
                side: self.side_of(sid),
            })
            .collect();
        players.sort_by(|a, b| {
            let side_rank = |s: Side| match s {
                Side::Ct => 0u8,
                Side::T => 1u8,
            };
            side_rank(a.side)
                .cmp(&side_rank(b.side))
                .then_with(|| a.name.to_ascii_lowercase().cmp(&b.name.to_ascii_lowercase()))
                .then_with(|| a.steam_id.cmp(&b.steam_id))
        });

        let idx_by_id: HashMap<&str, usize> = players
            .iter()
            .enumerate()
            .map(|(i, p)| (p.steam_id.as_str(), i))
            .collect();

        let tactic = round_tactic(self.round_number, &self.bomb_events);
        let plant_ev = self
            .bomb_events
            .iter()
            .find(|b| b.event_type == BombEventType::Planted);
        let defuse_ev = self
            .bomb_events
            .iter()
            .find(|b| b.event_type == BombEventType::Defused);
        let explode_ev = self
            .bomb_events
            .iter()
            .find(|b| b.event_type == BombEventType::Exploded);

        let plant_site = plant_ev
            .and_then(|b| b.site.as_deref())
            .unwrap_or(match tactic {
                MirageTactic::AExec | MirageTactic::MidToASplit => "A",
                MirageTactic::BExec | MirageTactic::MidToBSplit => "B",
            });
        let site_jitter = ((self.round_number as i32 * 37) % 90) - 45;
        let bomb_pos = if plant_site == "B" {
            Pt::new(
                M_B_SITE.x + f64::from(site_jitter),
                M_B_SITE.y + f64::from((site_jitter * 3) % 50),
                M_B_SITE.z,
            )
        } else {
            Pt::new(
                M_A_SITE.x + f64::from(site_jitter),
                M_A_SITE.y + f64::from((site_jitter * 3) % 50),
                M_A_SITE.z,
            )
        };

        // Determine bomb carrier: the round's planter if planted, otherwise the T support/IGL.
        let default_t_carrier = if self.t_team == TeamId::B { ELIX } else { BRAM };
        let carrier_id: &str = plant_ev
            .and_then(|b| b.player_steam_id.as_deref())
            .unwrap_or(default_t_carrier);
        let carrier_idx = idx_by_id[carrier_id];
        let defuser_idx = defuse_ev
            .and_then(|b| b.player_steam_id.as_deref())
            .and_then(|id| idx_by_id.get(id).copied());

        // Per-player death timestamps, earliest combat timestamp, and AWP usage flag.
        let mut death_time: [Option<f64>; 10] = [None; 10];
        let mut first_combat_t: [f64; 10] = [999.0; 10];
        let mut uses_awp: [bool; 10] = [false; 10];
        for (idx, p) in players.iter().enumerate() {
            let prof = aim_profile(&p.steam_id);
            let side_equip = if p.side == Side::Ct {
                self.ct_equip_value
            } else {
                self.t_equip_value
            };
            if prof.is_awper && side_equip >= 18_500 {
                uses_awp[idx] = true;
            }
        }
        for k in &self.kills {
            if let Some(&v_idx) = idx_by_id.get(k.victim_steam_id.as_str()) {
                death_time[v_idx].get_or_insert(k.time_seconds);
                first_combat_t[v_idx] = first_combat_t[v_idx].min(k.time_seconds);
            }
            if let Some(a_idx) = k
                .attacker_steam_id
                .as_deref()
                .and_then(|id| idx_by_id.get(id).copied())
            {
                first_combat_t[a_idx] = first_combat_t[a_idx].min(k.time_seconds);
                if k.weapon == "awp" {
                    uses_awp[a_idx] = true;
                }
            }
        }

        // Partition players by side and assign tactical role slots so early engagements
        // occur between players occupying the active Mirage zones.
        let mut ct_indices: Vec<usize> = players
            .iter()
            .enumerate()
            .filter(|(_, p)| p.side == Side::Ct)
            .map(|(i, _)| i)
            .collect();
        let mut t_indices: Vec<usize> = players
            .iter()
            .enumerate()
            .filter(|(_, p)| p.side == Side::T)
            .map(|(i, _)| i)
            .collect();

        // Sort CTs by earliest combat so front-line site/mid defenders get primary fight lanes;
        // late rotators/defusers get opposite-site anchor + clean rotation paths.
        ct_indices.sort_by(|&a, &b| {
            first_combat_t[a]
                .total_cmp(&first_combat_t[b])
                .then_with(|| a.cmp(&b))
        });
        // Sort Ts so carrier gets slot 2 (planter), others ordered by earliest combat.
        t_indices.sort_by(|&a, &b| {
            first_combat_t[a]
                .total_cmp(&first_combat_t[b])
                .then_with(|| a.cmp(&b))
        });
        if let Some(pos) = t_indices.iter().position(|&idx| idx == carrier_idx) {
            t_indices.remove(pos);
            let insert_at = 2.min(t_indices.len());
            t_indices.insert(insert_at, carrier_idx);
        }

        let exec_t = plant_ev
            .map(|b| (b.time_seconds - 11.0).clamp(16.0, 34.0))
            .unwrap_or_else(|| {
                let earliest_kill = self
                    .kills
                    .first()
                    .map(|k| k.time_seconds)
                    .unwrap_or(24.0);
                (earliest_kill - 4.0).clamp(14.0, 34.0)
            });
        let plant_t = plant_ev.map(|b| b.time_seconds);
        let defuse_t = defuse_ev.map(|b| b.time_seconds);
        let is_time_ran_out = self.end_reason == RoundEndReason::TimeRanOut;

        // Build piecewise-linear Mirage corridor paths for all 10 players.
        let mut paths: Vec<Vec<(f64, Pt)>> = vec![Vec::new(); players.len()];
        let mut hold_targets: Vec<Pt> = vec![M_MID_BOXES; players.len()];

        for (slot, &p_idx) in ct_indices.iter().enumerate() {
            let jitter = player_jitter(self.round_number, p_idx);
            let (mut wp, hold) = build_ct_path(
                tactic,
                slot,
                exec_t,
                plant_t,
                self.duration_seconds,
                bomb_pos,
                jitter,
            );
            if Some(p_idx) == defuser_idx {
                if let Some(dt) = defuse_t {
                    let arrive_t = (dt - 5.0).max(plant_t.unwrap_or(exec_t) + 2.0);
                    wp.retain(|&(t, _)| t < arrive_t - 4.0);
                    let approach = if plant_site == "B" {
                        M_MARKET_DOOR
                    } else {
                        M_CT_TICKET
                    };
                    wp.push(((arrive_t - 2.5).max(1.0), approach));
                    wp.push((arrive_t, bomb_pos));
                    wp.push((dt, bomb_pos));
                }
            }
            sanitize_waypoints(&mut wp);
            paths[p_idx] = wp;
            hold_targets[p_idx] = hold;
        }

        for (slot, &p_idx) in t_indices.iter().enumerate() {
            let jitter = player_jitter(self.round_number, p_idx);
            let is_planter = p_idx == carrier_idx && plant_t.is_some();
            let (mut wp, hold) = build_t_path(
                tactic,
                slot,
                exec_t,
                plant_t,
                self.duration_seconds,
                bomb_pos,
                is_planter,
                is_time_ran_out,
                jitter,
            );
            sanitize_waypoints(&mut wp);
            paths[p_idx] = wp;
            hold_targets[p_idx] = hold;
        }

        // Precompute per-player damage timeline sorted by time for exact HP snapshots.
        let mut dmg_by_victim: Vec<Vec<(f64, i32)>> = vec![Vec::new(); players.len()];
        for d in &self.damages {
            if let Some(&v_idx) = idx_by_id.get(d.victim_steam_id.as_str()) {
                dmg_by_victim[v_idx].push((d.time_seconds, d.dmg_health));
            }
        }

        // Precompute per-player flash windows for REPLAY_FLAG_FLASHED.
        let mut flash_windows: Vec<Vec<(f64, f64)>> = vec![Vec::new(); players.len()];
        for f in &self.flashes {
            if let Some(&v_idx) = idx_by_id.get(f.victim_steam_id.as_str()) {
                flash_windows[v_idx].push((f.time_seconds, f.time_seconds + f.blind_duration));
            }
        }

        // Precompute indexed kills for aim synchronization and ReplayKill emission.
        let mut kill_refs: Vec<(f64, Option<usize>, usize, &ParsedKill)> =
            Vec::with_capacity(self.kills.len());
        for k in &self.kills {
            let Some(&v_idx) = idx_by_id.get(k.victim_steam_id.as_str()) else {
                continue;
            };
            let a_idx = k
                .attacker_steam_id
                .as_deref()
                .and_then(|id| idx_by_id.get(id).copied());
            kill_refs.push((k.time_seconds, a_idx, v_idx, k));
        }

        // Build synchronized ReplayKill markers at exact kill timestamps.
        let mut replay_kills: Vec<ReplayKill> = Vec::with_capacity(kill_refs.len());
        for &(kt, a_idx, v_idx, k) in &kill_refs {
            let (v_pos, _, _) = eval_path(&paths[v_idx], kt);
            let (ax, ay) = if let Some(ai) = a_idx {
                let (a_pos, _, _) = eval_path(&paths[ai], kt);
                (Some(a_pos.x.round() as i32), Some(a_pos.y.round() as i32))
            } else {
                (None, None)
            };
            replay_kills.push(ReplayKill {
                t: round2_sample(kt),
                attacker_idx: a_idx,
                victim_idx: v_idx,
                ax,
                ay,
                vx: v_pos.x.round() as i32,
                vy: v_pos.y.round() as i32,
                weapon: k.weapon.clone(),
                headshot: k.headshot,
            });
        }

        // Build ReplayBombAction timeline (drop if non-plant carrier dies, plant, defuse, explode).
        let mut replay_bomb_events: Vec<ReplayBombAction> = Vec::with_capacity(4);
        if plant_ev.is_none() {
            if let Some(dt) = death_time[carrier_idx] {
                let (dp, _, _) = eval_path(&paths[carrier_idx], dt);
                replay_bomb_events.push(ReplayBombAction {
                    t: round2_sample(dt),
                    kind: "drop".to_string(),
                    player_idx: Some(carrier_idx),
                    x: Some(dp.x.round() as i32),
                    y: Some(dp.y.round() as i32),
                    z: Some(dp.z.round() as i32),
                    site: None,
                });
            }
        }
        if let Some(pe) = plant_ev {
            replay_bomb_events.push(ReplayBombAction {
                t: round2_sample(pe.time_seconds),
                kind: "plant".to_string(),
                player_idx: Some(carrier_idx),
                x: Some(bomb_pos.x.round() as i32),
                y: Some(bomb_pos.y.round() as i32),
                z: Some(bomb_pos.z.round() as i32),
                site: pe.site.clone().or_else(|| Some(plant_site.to_string())),
            });
        }
        if let Some(de) = defuse_ev {
            replay_bomb_events.push(ReplayBombAction {
                t: round2_sample(de.time_seconds),
                kind: "defuse".to_string(),
                player_idx: defuser_idx,
                x: Some(bomb_pos.x.round() as i32),
                y: Some(bomb_pos.y.round() as i32),
                z: Some(bomb_pos.z.round() as i32),
                site: de.site.clone().or_else(|| Some(plant_site.to_string())),
            });
        }
        if let Some(ee) = explode_ev {
            replay_bomb_events.push(ReplayBombAction {
                t: round2_sample(ee.time_seconds),
                kind: "explode".to_string(),
                player_idx: None,
                x: Some(bomb_pos.x.round() as i32),
                y: Some(bomb_pos.y.round() as i32),
                z: Some(bomb_pos.z.round() as i32),
                site: ee.site.clone().or_else(|| Some(plant_site.to_string())),
            });
        }

        // Build tactical + combat-synchronized utilities (smokes, molotovs, HEs, flashes).
        let utilities = build_round_utilities(
            tactic,
            exec_t,
            self.duration_seconds,
            self.ct_equip_value,
            self.t_equip_value,
            &self.damages,
            &self.flashes,
            &idx_by_id,
            &paths,
        );

        // Sample frames at 2 Hz (0.5s step) from 0.0 to duration_seconds.
        // Emit every alive player plus a single dead-transition entry on the first frame
        // at or after death so alive->dead transitions are explicit while keeping JSON < 800 KB.
        let step = 0.5;
        let num_steps = (self.duration_seconds / step).floor() as usize;
        let mut sample_times: Vec<f64> = Vec::with_capacity(num_steps + 2);
        for s in 0..=num_steps {
            sample_times.push(round2_sample(s as f64 * step));
        }
        let end_t = round2_sample(self.duration_seconds);
        if sample_times
            .last()
            .is_none_or(|&last| (end_t - last).abs() > 0.05)
        {
            sample_times.push(end_t);
        }

        let mut death_emitted: [bool; 10] = [false; 10];
        let mut frames: Vec<ReplayFrame> = Vec::with_capacity(sample_times.len());

        for t in sample_times {
            let mut p_tuples: Vec<[i32; 7]> = Vec::with_capacity(players.len());
            // Evaluate all player positions at `t` once so aim yaw can target opponents accurately.
            let mut evals: [(Pt, f64, f64); 10] = [(Pt::new(0.0, 0.0, 0.0), 0.0, 0.0); 10];
            for idx in 0..players.len() {
                let sample_t = death_time[idx].map_or(t, |dt| t.min(dt));
                evals[idx] = eval_path(&paths[idx], sample_t);
            }

            for idx in 0..players.len() {
                let is_dead = death_time[idx].is_some_and(|dt| t >= dt);
                if is_dead {
                    if !death_emitted[idx] {
                        death_emitted[idx] = true;
                        let (pos, move_yaw, _) = evals[idx];
                        p_tuples.push([
                            idx as i32,
                            pos.x.round() as i32,
                            pos.y.round() as i32,
                            pos.z.round() as i32,
                            normalize_yaw(move_yaw),
                            0,
                            0,
                        ]);
                    }
                    continue;
                }

                let (pos, move_yaw, speed) = evals[idx];
                let taken: i32 = dmg_by_victim[idx]
                    .iter()
                    .take_while(|&&(dt, _)| dt <= t)
                    .map(|&(_, dmg)| dmg)
                    .sum();
                let hp = (100 - taken).clamp(1, 100);

                // Compute realistic aim yaw: track engagement target near kills, bomb while defusing,
                // movement heading while running, or tactical hold angle while stationary.
                let is_defusing = Some(idx) == defuser_idx
                    && defuse_t.is_some_and(|dt| t >= dt - 5.0 && t <= dt);
                let yaw = if is_defusing {
                    angle_deg(pos, bomb_pos)
                } else if let Some(target_idx) = active_duel_target(idx, t, &kill_refs) {
                    angle_deg(pos, evals[target_idx].0)
                } else if speed > 45.0 {
                    move_yaw
                } else {
                    angle_deg(pos, hold_targets[idx])
                };

                let mut flags = REPLAY_FLAG_ALIVE;
                let has_bomb = idx == carrier_idx
                    && plant_t.is_none_or(|pt| t < pt)
                    && death_time[idx].is_none_or(|dt| t < dt);
                if has_bomb {
                    flags |= REPLAY_FLAG_HAS_BOMB;
                }
                if is_defusing {
                    flags |= REPLAY_FLAG_DEFUSING;
                }
                if uses_awp[idx] && t >= 10.0 && speed < 55.0 && !is_defusing {
                    flags |= REPLAY_FLAG_SCOPED;
                }
                if flash_windows[idx]
                    .iter()
                    .any(|&(s, e)| t >= s && t <= e)
                {
                    flags |= REPLAY_FLAG_FLASHED;
                }

                p_tuples.push([
                    idx as i32,
                    pos.x.round() as i32,
                    pos.y.round() as i32,
                    pos.z.round() as i32,
                    normalize_yaw(yaw),
                    hp,
                    flags,
                ]);
            }

            frames.push(ReplayFrame { t, p: p_tuples });
        }

        // Losslessly elide redundant 0.5s midpoint frames where every player moves strictly
        // linearly (<= 4 Hammer units / <= 4 deg error) with identical HP & flags, capping
        // inter-frame gap at 1.0s so 60fps interpolation is visually identical and JSON < 800 KB.
        compact_linear_frames(&mut frames, 1.05);

        RoundReplay {
            duration_seconds: end_t,
            players,
            frames,
            bomb_events: replay_bomb_events,
            utilities,
            kills: replay_kills,
        }
    }
}

fn compact_linear_frames(frames: &mut Vec<ReplayFrame>, max_gap_s: f64) {
    if frames.len() <= 2 {
        return;
    }
    let mut kept: Vec<ReplayFrame> = Vec::with_capacity(frames.len());
    kept.push(frames[0].clone());

    for i in 1..(frames.len() - 1) {
        let prev = kept.last().unwrap();
        let curr = &frames[i];
        let next = &frames[i + 1];

        let gap = next.t - prev.t;
        let can_elide = gap <= max_gap_s
            && prev.p.len() == curr.p.len()
            && curr.p.len() == next.p.len()
            && {
                let frac = ((curr.t - prev.t) / gap.max(1e-6)).clamp(0.0, 1.0);
                prev.p
                    .iter()
                    .zip(curr.p.iter())
                    .zip(next.p.iter())
                    .all(|((a, m), b)| {
                        // Exact match required on player_idx, hp, and flags.
                        if a[0] != m[0]
                            || b[0] != m[0]
                            || a[5] != m[5]
                            || b[5] != m[5]
                            || a[6] != m[6]
                            || b[6] != m[6]
                        {
                            return false;
                        }
                        let ex = f64::from(a[1]) + f64::from(b[1] - a[1]) * frac;
                        let ey = f64::from(a[2]) + f64::from(b[2] - a[2]) * frac;
                        if (ex - f64::from(m[1])).abs() > 4.0 || (ey - f64::from(m[2])).abs() > 4.0 {
                            return false;
                        }
                        let mut dyaw = b[4] - a[4];
                        if dyaw > 180 {
                            dyaw -= 360;
                        } else if dyaw < -180 {
                            dyaw += 360;
                        }
                        let eyaw = normalize_yaw(f64::from(a[4]) + f64::from(dyaw) * frac);
                        let mut yaw_err = (eyaw - m[4]).abs();
                        if yaw_err > 180 {
                            yaw_err = 360 - yaw_err;
                        }
                        yaw_err <= 4
                    })
            };

        if !can_elide {
            kept.push(curr.clone());
        }
    }

    kept.push(frames.last().unwrap().clone());
    *frames = kept;
}

// ============================================================================
// de_mirage 2D Tactical Replay Geometry & Path Helpers
// (Map transform: pos_x = -3230, pos_y = 1713, scale = 5.0)
// ============================================================================

#[derive(Clone, Copy, Debug)]
struct Pt {
    x: f64,
    y: f64,
    z: f64,
}

impl Pt {
    const fn new(x: f64, y: f64, z: f64) -> Self {
        Self { x, y, z }
    }

    fn offset(self, dx: f64, dy: f64) -> Self {
        Self {
            x: self.x + dx,
            y: self.y + dy,
            z: self.z,
        }
    }
}

// Canonical de_mirage Hammer world coordinates.
const M_T_SPAWN: Pt = Pt::new(1220.0, -140.0, -168.0);
const M_CT_SPAWN: Pt = Pt::new(-1680.0, -1820.0, -168.0);
const M_T_RAMP_LOBBY: Pt = Pt::new(460.0, -1220.0, -168.0);
const M_A_RAMP: Pt = Pt::new(-420.0, -1340.0, -168.0);
const M_TETRIS: Pt = Pt::new(-360.0, -1640.0, -168.0);
const M_T_PALACE_HALL: Pt = Pt::new(560.0, -1960.0, -104.0);
const M_PALACE: Pt = Pt::new(-120.0, -2140.0, -104.0);
const M_A_SITE: Pt = Pt::new(-480.0, -1980.0, -168.0);
const M_A_TRIPLE: Pt = Pt::new(-820.0, -2140.0, -168.0);
const M_A_FIREBOX: Pt = Pt::new(-260.0, -2220.0, -168.0);
const M_CT_TICKET: Pt = Pt::new(-1280.0, -2100.0, -168.0);
const M_STAIRS: Pt = Pt::new(-840.0, -1520.0, -120.0);
const M_JUNGLE_STAIRS: Pt = Pt::new(-950.0, -1580.0, -144.0);
const M_CONNECTOR: Pt = Pt::new(-680.0, -1020.0, -168.0);
const M_TOP_MID: Pt = Pt::new(420.0, -450.0, -168.0);
const M_MID_BOXES: Pt = Pt::new(-200.0, -520.0, -168.0);
const M_MID_WINDOW: Pt = Pt::new(-1120.0, -680.0, -96.0);
const M_CAT_SHORT: Pt = Pt::new(-920.0, -160.0, -168.0);
const M_B_SHORT: Pt = Pt::new(-1520.0, 120.0, -168.0);
const M_T_APPS_ENTRY: Pt = Pt::new(260.0, 440.0, -104.0);
const M_B_APPS: Pt = Pt::new(-900.0, 620.0, -104.0);
const M_B_VAN: Pt = Pt::new(-1580.0, 640.0, -168.0);
const M_B_SITE: Pt = Pt::new(-2060.0, 480.0, -168.0);
const M_B_BENCH: Pt = Pt::new(-2300.0, 600.0, -168.0);
const M_MARKET_DOOR: Pt = Pt::new(-1920.0, -120.0, -168.0);
const M_MARKET: Pt = Pt::new(-2020.0, -560.0, -168.0);
const M_CT_MARKET_LANE: Pt = Pt::new(-1840.0, -1220.0, -168.0);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MirageTactic {
    AExec,
    BExec,
    MidToASplit,
    MidToBSplit,
}

fn round_tactic(round_number: u32, bomb_events: &[ParsedBombEvent]) -> MirageTactic {
    if let Some(site) = bomb_events
        .iter()
        .find(|b| b.event_type == BombEventType::Planted)
        .and_then(|b| b.site.as_deref())
    {
        return match (site, round_number) {
            ("A", _) => MirageTactic::AExec,
            ("B", 6 | 9 | 23 | 24) => MirageTactic::MidToBSplit,
            ("B", _) => MirageTactic::BExec,
            _ => MirageTactic::AExec,
        };
    }
    match round_number {
        1 | 8 => MirageTactic::AExec,
        2 | 14 | 20 => MirageTactic::BExec,
        4 | 7 | 11 | 12 | 16 | 19 | 22 => MirageTactic::MidToASplit,
        _ => MirageTactic::MidToBSplit,
    }
}

#[inline]
fn round2_sample(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

#[inline]
fn player_jitter(round_number: u32, player_idx: usize) -> (f64, f64) {
    let h = det_hash(round_number, 911 + player_idx as u32 * 19, "mirage_pos");
    let dx = ((h % 71) as f64) - 35.0;
    let dy = (((h >> 8) % 71) as f64) - 35.0;
    (dx, dy)
}

#[inline]
fn angle_deg(from: Pt, to: Pt) -> f64 {
    let dx = to.x - from.x;
    let dy = to.y - from.y;
    if dx.abs() < 1e-3 && dy.abs() < 1e-3 {
        0.0
    } else {
        dy.atan2(dx).to_degrees()
    }
}

#[inline]
fn normalize_yaw(deg: f64) -> i32 {
    let mut a = deg.round() as i32 % 360;
    if a > 180 {
        a -= 360;
    } else if a < -180 {
        a += 360;
    }
    a
}

fn sanitize_waypoints(wp: &mut Vec<(f64, Pt)>) {
    wp.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut cleaned: Vec<(f64, Pt)> = Vec::with_capacity(wp.len());
    for (t, pt) in wp.drain(..) {
        if let Some(last) = cleaned.last_mut() {
            if (t - last.0).abs() < 0.2 {
                last.1 = pt;
                continue;
            }
        }
        cleaned.push((t, pt));
    }
    *wp = cleaned;
}

fn eval_path(wp: &[(f64, Pt)], t: f64) -> (Pt, f64, f64) {
    if wp.is_empty() {
        return (M_MID_BOXES, 0.0, 0.0);
    }
    if t <= wp[0].0 || wp.len() == 1 {
        let yaw = if wp.len() > 1 {
            angle_deg(wp[0].1, wp[1].1)
        } else {
            0.0
        };
        return (wp[0].1, yaw, 0.0);
    }
    let last = wp.len() - 1;
    if t >= wp[last].0 {
        let yaw = angle_deg(wp[last - 1].1, wp[last].1);
        return (wp[last].1, yaw, 0.0);
    }
    for w in wp.windows(2) {
        let (t0, p0) = w[0];
        let (t1, p1) = w[1];
        if t >= t0 && t <= t1 {
            let dt = (t1 - t0).max(1e-3);
            let frac = ((t - t0) / dt).clamp(0.0, 1.0);
            let pos = Pt::new(
                p0.x + (p1.x - p0.x) * frac,
                p0.y + (p1.y - p0.y) * frac,
                p0.z + (p1.z - p0.z) * frac,
            );
            let dist = (p1.x - p0.x).hypot(p1.y - p0.y);
            let speed = dist / dt;
            let yaw = if dist > 5.0 {
                angle_deg(p0, p1)
            } else {
                0.0
            };
            return (pos, yaw, speed);
        }
    }
    (wp[last].1, 0.0, 0.0)
}

fn active_duel_target(
    player_idx: usize,
    t: f64,
    kill_refs: &[(f64, Option<usize>, usize, &ParsedKill)],
) -> Option<usize> {
    let mut best: Option<(f64, usize)> = None;
    for &(kt, a_idx, v_idx, _) in kill_refs {
        if a_idx == Some(player_idx) && t >= kt - 2.5 && t <= kt + 1.0 {
            let dist = (kt - t).abs();
            if best.is_none_or(|(bd, _)| dist < bd) {
                best = Some((dist, v_idx));
            }
        } else if v_idx == player_idx && t >= kt - 1.5 && t <= kt {
            if let Some(ai) = a_idx {
                let dist = (kt - t).abs() + 0.5;
                if best.is_none_or(|(bd, _)| dist < bd) {
                    best = Some((dist, ai));
                }
            }
        }
    }
    best.map(|(_, idx)| idx)
}

fn build_ct_path(
    tactic: MirageTactic,
    slot: usize,
    exec_t: f64,
    plant_t: Option<f64>,
    duration: f64,
    bomb_pos: Pt,
    (jx, jy): (f64, f64),
) -> (Vec<(f64, Pt)>, Pt) {
    let spawn = M_CT_SPAWN.offset(jx * 1.4, jy * 1.4);
    let rot_t = plant_t.unwrap_or(exec_t + 6.0);
    let retake_t = (rot_t + 12.0).min(duration - 3.0).max(rot_t + 4.0);

    match tactic {
        MirageTactic::AExec | MirageTactic::MidToASplit => match slot {
            // Slot 0: Primary A Site / Stairs anchor
            0 => (
                vec![
                    (0.0, spawn),
                    (6.5, M_CT_TICKET.offset(jx * 0.5, jy * 0.5)),
                    (12.0, M_A_TRIPLE.offset(jx, jy)),
                    (exec_t + 2.0, M_A_SITE.offset(jx * 0.8, jy * 0.8)),
                    (retake_t, M_STAIRS.offset(jx * 0.6, jy * 0.6)),
                ],
                M_A_RAMP,
            ),
            // Slot 1: Connector / Stairs rotator
            1 => (
                vec![
                    (0.0, spawn),
                    (7.0, M_JUNGLE_STAIRS.offset(jx * 0.6, jy * 0.6)),
                    (13.0, M_CONNECTOR.offset(jx * 0.7, jy * 0.7)),
                    (exec_t + 3.0, M_STAIRS.offset(jx * 0.6, jy * 0.6)),
                    (retake_t, M_A_TRIPLE.offset(jx * 0.6, jy * 0.6)),
                ],
                if tactic == MirageTactic::MidToASplit {
                    M_MID_BOXES
                } else {
                    M_A_RAMP
                },
            ),
            // Slot 2: Mid Window AWPer -> Jungle -> A retake
            2 => (
                vec![
                    (0.0, spawn),
                    (6.0, M_JUNGLE_STAIRS.offset(jx * 0.4, jy * 0.4)),
                    (11.5, M_MID_WINDOW.offset(jx * 0.5, jy * 0.5)),
                    (rot_t, M_JUNGLE_STAIRS.offset(jx * 0.5, jy * 0.5)),
                    (retake_t, M_CT_TICKET.offset(jx * 0.6, jy * 0.6)),
                    ((retake_t + 8.0).min(duration), bomb_pos.offset(-120.0, -40.0)),
                ],
                M_TOP_MID,
            ),
            // Slot 3: Ticket / Firebox A support
            3 => (
                vec![
                    (0.0, spawn),
                    (6.5, M_CT_TICKET.offset(jx * 0.6, jy * 0.6)),
                    (13.0, M_A_FIREBOX.offset(jx * 0.5, jy * 0.5)),
                    (exec_t + 4.0, M_CT_TICKET.offset(jx * 0.4, jy * 0.4)),
                    (retake_t, bomb_pos.offset(-140.0, 60.0)),
                ],
                M_PALACE,
            ),
            // Slot 4: B Anchor who rotates cleanly via Market -> CT Spawn -> Ticket -> A Site
            _ => (
                vec![
                    (0.0, spawn),
                    (6.0, M_CT_MARKET_LANE.offset(jx * 0.5, jy * 0.5)),
                    (11.0, M_MARKET.offset(jx * 0.5, jy * 0.5)),
                    (15.5, M_B_SITE.offset(jx * 0.7, jy * 0.7)),
                    ((rot_t - 4.0).max(18.0), M_B_SITE.offset(jx * 0.7, jy * 0.7)),
                    (rot_t + 1.0, M_MARKET.offset(jx * 0.4, jy * 0.4)),
                    (rot_t + 6.5, M_CT_SPAWN.offset(jx * 0.4, jy * 0.4)),
                    (rot_t + 11.0, M_CT_TICKET.offset(jx * 0.5, jy * 0.5)),
                    ((rot_t + 17.0).min(duration), bomb_pos.offset(-90.0, -80.0)),
                ],
                M_A_SITE,
            ),
        },
        MirageTactic::BExec | MirageTactic::MidToBSplit => match slot {
            // Slot 0: Primary B Site / Van anchor
            0 => (
                vec![
                    (0.0, spawn),
                    (5.5, M_CT_MARKET_LANE.offset(jx * 0.5, jy * 0.5)),
                    (10.0, M_MARKET.offset(jx * 0.5, jy * 0.5)),
                    (14.5, M_B_VAN.offset(jx * 0.6, jy * 0.6)),
                    (exec_t + 3.0, M_B_SITE.offset(jx * 0.7, jy * 0.7)),
                    (retake_t, M_B_BENCH.offset(jx * 0.5, jy * 0.5)),
                ],
                M_B_APPS,
            ),
            // Slot 1: B Short / Cat anchor
            1 => (
                vec![
                    (0.0, spawn),
                    (6.5, M_CT_MARKET_LANE.offset(jx * 0.4, jy * 0.4)),
                    (11.5, M_MARKET_DOOR.offset(jx * 0.5, jy * 0.5)),
                    (15.0, M_B_SHORT.offset(jx * 0.7, jy * 0.7)),
                    (exec_t + 1.0, M_CAT_SHORT.offset(jx * 0.6, jy * 0.6)),
                    (retake_t, M_B_SHORT.offset(jx * 0.5, jy * 0.5)),
                ],
                if tactic == MirageTactic::MidToBSplit {
                    M_MID_BOXES
                } else {
                    M_B_APPS
                },
            ),
            // Slot 2: Mid Window AWPer -> Market -> B retake
            2 => (
                vec![
                    (0.0, spawn),
                    (6.0, M_JUNGLE_STAIRS.offset(jx * 0.4, jy * 0.4)),
                    (11.0, M_MID_WINDOW.offset(jx * 0.5, jy * 0.5)),
                    (rot_t - 2.0, M_MARKET.offset(jx * 0.5, jy * 0.5)),
                    (retake_t, M_MARKET_DOOR.offset(jx * 0.5, jy * 0.5)),
                    ((retake_t + 7.0).min(duration), bomb_pos.offset(110.0, -90.0)),
                ],
                M_B_SITE,
            ),
            // Slot 3: Connector -> Cat -> B Short retake
            3 => (
                vec![
                    (0.0, spawn),
                    (7.0, M_JUNGLE_STAIRS.offset(jx * 0.5, jy * 0.5)),
                    (13.0, M_CONNECTOR.offset(jx * 0.6, jy * 0.6)),
                    ((rot_t - 3.0).max(17.0), M_MID_WINDOW.offset(jx * 0.5, jy * 0.5)),
                    (rot_t + 4.0, M_CAT_SHORT.offset(jx * 0.5, jy * 0.5)),
                    (retake_t, M_B_SHORT.offset(jx * 0.5, jy * 0.5)),
                    ((retake_t + 7.0).min(duration), bomb_pos.offset(140.0, -40.0)),
                ],
                M_B_SITE,
            ),
            // Slot 4: A Anchor -> CT Spawn -> Market -> B retake
            _ => (
                vec![
                    (0.0, spawn),
                    (6.5, M_CT_TICKET.offset(jx * 0.5, jy * 0.5)),
                    (12.5, M_A_TRIPLE.offset(jx * 0.6, jy * 0.6)),
                    ((rot_t - 4.0).max(18.0), M_CT_TICKET.offset(jx * 0.5, jy * 0.5)),
                    (rot_t + 2.0, M_CT_SPAWN.offset(jx * 0.4, jy * 0.4)),
                    (rot_t + 7.5, M_CT_MARKET_LANE.offset(jx * 0.4, jy * 0.4)),
                    (rot_t + 12.0, M_MARKET.offset(jx * 0.5, jy * 0.5)),
                    ((rot_t + 17.0).min(duration), M_MARKET_DOOR.offset(jx * 0.5, jy * 0.5)),
                ],
                M_B_SITE,
            ),
        },
    }
}

#[allow(clippy::too_many_arguments)]
fn build_t_path(
    tactic: MirageTactic,
    slot: usize,
    exec_t: f64,
    plant_t: Option<f64>,
    duration: f64,
    bomb_pos: Pt,
    is_planter: bool,
    is_time_ran_out: bool,
    (jx, jy): (f64, f64),
) -> (Vec<(f64, Pt)>, Pt) {
    let spawn = M_T_SPAWN.offset(jx * 1.4, jy * 1.4);
    let post_t = plant_t.map(|pt| pt + 5.0).unwrap_or(exec_t + 14.0);

    let (mut wp, hold) = match tactic {
        MirageTactic::AExec => match slot {
            // Slot 0: Ramp Entry
            0 => (
                vec![
                    (0.0, spawn),
                    (8.0, M_T_RAMP_LOBBY.offset(jx * 0.6, jy * 0.6)),
                    (exec_t - 3.0, M_A_RAMP.offset(jx * 0.6, jy * 0.6)),
                    (exec_t + 2.5, M_TETRIS.offset(jx * 0.6, jy * 0.6)),
                    (exec_t + 8.0, M_A_SITE.offset(jx * 0.9, jy * 0.9)),
                    (post_t, M_A_TRIPLE.offset(jx * 0.6, jy * 0.6)),
                ],
                M_CT_TICKET,
            ),
            // Slot 1: Second Entry (Ramp -> Site -> Firebox)
            1 => (
                vec![
                    (0.0, spawn),
                    (8.5, M_T_RAMP_LOBBY.offset(jx * 0.7, jy * 0.7)),
                    (exec_t - 1.5, M_A_RAMP.offset(jx * 0.7, jy * 0.7)),
                    (exec_t + 4.5, M_TETRIS.offset(jx * 0.7, jy * 0.7)),
                    (post_t, M_A_FIREBOX.offset(jx * 0.6, jy * 0.6)),
                ],
                M_STAIRS,
            ),
            // Slot 2: Bomb Carrier / Planter (Ramp -> Site)
            2 => (
                vec![
                    (0.0, spawn),
                    (9.0, M_T_RAMP_LOBBY.offset(jx * 0.5, jy * 0.5)),
                    (exec_t, M_A_RAMP.offset(jx * 0.5, jy * 0.5)),
                    (exec_t + 5.5, M_TETRIS.offset(jx * 0.5, jy * 0.5)),
                    (post_t, M_A_SITE.offset(jx * 0.5, jy * 0.5)),
                ],
                M_CT_TICKET,
            ),
            // Slot 3: Palace Lurker / Flank
            3 => (
                vec![
                    (0.0, spawn),
                    (9.0, M_T_PALACE_HALL.offset(jx * 0.5, jy * 0.5)),
                    (exec_t - 1.0, M_PALACE.offset(jx * 0.6, jy * 0.6)),
                    (exec_t + 6.0, M_A_FIREBOX.offset(jx * 0.7, jy * 0.7)),
                    (post_t + 4.0, M_PALACE.offset(jx * 0.5, jy * 0.5)),
                ],
                M_JUNGLE_STAIRS,
            ),
            // Slot 4: Mid -> Connector / Late Ramp support
            _ => (
                vec![
                    (0.0, spawn),
                    (8.0, M_TOP_MID.offset(jx * 0.6, jy * 0.6)),
                    (exec_t - 2.0, M_MID_BOXES.offset(jx * 0.6, jy * 0.6)),
                    (exec_t + 6.0, M_CONNECTOR.offset(jx * 0.6, jy * 0.6)),
                    (post_t + 4.0, M_STAIRS.offset(jx * 0.6, jy * 0.6)),
                ],
                M_JUNGLE_STAIRS,
            ),
        },
        MirageTactic::BExec => match slot {
            // Slot 0: B Apps Entry
            0 => (
                vec![
                    (0.0, spawn),
                    (8.0, M_T_APPS_ENTRY.offset(jx * 0.6, jy * 0.6)),
                    (exec_t - 3.0, M_B_APPS.offset(jx * 0.6, jy * 0.6)),
                    (exec_t + 2.5, M_B_VAN.offset(jx * 0.6, jy * 0.6)),
                    (exec_t + 8.0, M_B_SITE.offset(jx * 0.8, jy * 0.8)),
                    (post_t, M_B_BENCH.offset(jx * 0.6, jy * 0.6)),
                ],
                M_MARKET_DOOR,
            ),
            // Slot 1: B Apps 2nd Entry
            1 => (
                vec![
                    (0.0, spawn),
                    (8.5, M_T_APPS_ENTRY.offset(jx * 0.7, jy * 0.7)),
                    (exec_t - 1.5, M_B_APPS.offset(jx * 0.7, jy * 0.7)),
                    (exec_t + 4.5, M_B_VAN.offset(jx * 0.6, jy * 0.6)),
                    (post_t, M_B_SITE.offset(jx * 0.9, jy * 0.9)),
                ],
                M_B_SHORT,
            ),
            // Slot 2: B Bomb Carrier / Planter
            2 => (
                vec![
                    (0.0, spawn),
                    (9.0, M_T_APPS_ENTRY.offset(jx * 0.5, jy * 0.5)),
                    (exec_t, M_B_APPS.offset(jx * 0.5, jy * 0.5)),
                    (exec_t + 5.5, M_B_VAN.offset(jx * 0.5, jy * 0.5)),
                    (post_t, M_B_SITE.offset(jx * 0.5, jy * 0.5)),
                ],
                M_MARKET_DOOR,
            ),
            // Slot 3: B Apps Trade / Post-plant Apps hold
            3 => (
                vec![
                    (0.0, spawn),
                    (9.5, M_T_APPS_ENTRY.offset(jx * 0.6, jy * 0.6)),
                    (exec_t + 1.0, M_B_APPS.offset(jx * 0.6, jy * 0.6)),
                    (exec_t + 7.5, M_B_VAN.offset(jx * 0.5, jy * 0.5)),
                    (post_t + 5.0, M_B_APPS.offset(-260.0 + jx * 0.4, jy * 0.4)),
                ],
                M_B_SITE,
            ),
            // Slot 4: Mid -> Cat -> B Short lurk/pinch
            _ => (
                vec![
                    (0.0, spawn),
                    (8.0, M_TOP_MID.offset(jx * 0.6, jy * 0.6)),
                    (exec_t - 1.0, M_MID_BOXES.offset(jx * 0.6, jy * 0.6)),
                    (exec_t + 6.0, M_CAT_SHORT.offset(jx * 0.6, jy * 0.6)),
                    (post_t + 4.0, M_B_SHORT.offset(jx * 0.6, jy * 0.6)),
                ],
                M_MARKET_DOOR,
            ),
        },
        MirageTactic::MidToASplit => match slot {
            // Slot 0: Top Mid -> Connector Entry
            0 => (
                vec![
                    (0.0, spawn),
                    (7.5, M_TOP_MID.offset(jx * 0.6, jy * 0.6)),
                    (exec_t - 3.0, M_MID_BOXES.offset(jx * 0.6, jy * 0.6)),
                    (exec_t + 3.0, M_CONNECTOR.offset(jx * 0.6, jy * 0.6)),
                    (exec_t + 9.0, M_STAIRS.offset(jx * 0.6, jy * 0.6)),
                    (post_t + 3.0, M_A_SITE.offset(jx * 0.7, jy * 0.7)),
                ],
                M_JUNGLE_STAIRS,
            ),
            // Slot 1: Mid -> Connector Trader
            1 => (
                vec![
                    (0.0, spawn),
                    (8.0, M_TOP_MID.offset(jx * 0.7, jy * 0.7)),
                    (exec_t - 1.5, M_MID_BOXES.offset(jx * 0.7, jy * 0.7)),
                    (exec_t + 5.0, M_CONNECTOR.offset(jx * 0.7, jy * 0.7)),
                    (post_t + 4.0, M_JUNGLE_STAIRS.offset(jx * 0.6, jy * 0.6)),
                ],
                M_MID_WINDOW,
            ),
            // Slot 2: Ramp / Carrier
            2 => (
                vec![
                    (0.0, spawn),
                    (9.0, M_T_RAMP_LOBBY.offset(jx * 0.5, jy * 0.5)),
                    (exec_t, M_A_RAMP.offset(jx * 0.5, jy * 0.5)),
                    (exec_t + 6.0, M_TETRIS.offset(jx * 0.5, jy * 0.5)),
                    (post_t, M_A_SITE.offset(jx * 0.5, jy * 0.5)),
                ],
                M_CT_TICKET,
            ),
            // Slot 3: Mid -> Cat / Window Pressure
            3 => (
                vec![
                    (0.0, spawn),
                    (8.5, M_TOP_MID.offset(jx * 0.6, jy * 0.6)),
                    (exec_t, M_MID_BOXES.offset(jx * 0.6, jy * 0.6)),
                    (exec_t + 7.0, M_CAT_SHORT.offset(jx * 0.6, jy * 0.6)),
                    (post_t + 5.0, M_CONNECTOR.offset(jx * 0.5, jy * 0.5)),
                ],
                M_MID_WINDOW,
            ),
            // Slot 4: Palace Lurk
            _ => (
                vec![
                    (0.0, spawn),
                    (9.0, M_T_PALACE_HALL.offset(jx * 0.5, jy * 0.5)),
                    (exec_t + 1.0, M_PALACE.offset(jx * 0.6, jy * 0.6)),
                    (post_t + 4.0, M_A_FIREBOX.offset(jx * 0.6, jy * 0.6)),
                ],
                M_A_TRIPLE,
            ),
        },
        MirageTactic::MidToBSplit => match slot {
            // Slot 0: Top Mid -> Cat -> B Short Entry
            0 => (
                vec![
                    (0.0, spawn),
                    (7.5, M_TOP_MID.offset(jx * 0.6, jy * 0.6)),
                    (exec_t - 3.0, M_MID_BOXES.offset(jx * 0.6, jy * 0.6)),
                    (exec_t + 2.5, M_CAT_SHORT.offset(jx * 0.6, jy * 0.6)),
                    (exec_t + 8.0, M_B_SHORT.offset(jx * 0.6, jy * 0.6)),
                    (post_t + 2.0, M_B_SITE.offset(jx * 0.8, jy * 0.8)),
                ],
                M_MARKET_DOOR,
            ),
            // Slot 1: Mid -> Cat Trader
            1 => (
                vec![
                    (0.0, spawn),
                    (8.5, M_TOP_MID.offset(jx * 0.7, jy * 0.7)),
                    (exec_t - 1.5, M_MID_BOXES.offset(jx * 0.7, jy * 0.7)),
                    (exec_t + 4.5, M_CAT_SHORT.offset(jx * 0.7, jy * 0.7)),
                    (post_t + 3.0, M_B_SHORT.offset(jx * 0.6, jy * 0.6)),
                ],
                M_MID_WINDOW,
            ),
            // Slot 2: B Apps Bomb Carrier / Planter
            2 => (
                vec![
                    (0.0, spawn),
                    (9.0, M_T_APPS_ENTRY.offset(jx * 0.5, jy * 0.5)),
                    (exec_t, M_B_APPS.offset(jx * 0.5, jy * 0.5)),
                    (exec_t + 5.5, M_B_VAN.offset(jx * 0.5, jy * 0.5)),
                    (post_t, M_B_SITE.offset(jx * 0.5, jy * 0.5)),
                ],
                M_MARKET_DOOR,
            ),
            // Slot 3: B Apps Entry Support
            3 => (
                vec![
                    (0.0, spawn),
                    (8.5, M_T_APPS_ENTRY.offset(jx * 0.6, jy * 0.6)),
                    (exec_t - 1.0, M_B_APPS.offset(jx * 0.6, jy * 0.6)),
                    (exec_t + 5.0, M_B_VAN.offset(jx * 0.6, jy * 0.6)),
                    (post_t + 3.0, M_B_BENCH.offset(jx * 0.6, jy * 0.6)),
                ],
                M_MARKET_DOOR,
            ),
            // Slot 4: Mid Lurk -> Connector / Short Watch
            _ => (
                vec![
                    (0.0, spawn),
                    (8.5, M_TOP_MID.offset(jx * 0.5, jy * 0.5)),
                    (exec_t + 1.0, M_MID_BOXES.offset(jx * 0.5, jy * 0.5)),
                    (exec_t + 8.0, M_CAT_SHORT.offset(jx * 0.5, jy * 0.5)),
                    (post_t + 5.0, M_B_SHORT.offset(jx * 0.5, jy * 0.5)),
                ],
                M_MARKET,
            ),
        },
    };

    // Pin exact plant timing & post-plant cover for the bomb planter.
    if is_planter {
        if let Some(pt) = plant_t {
            let start_plant_t = (pt - 3.2).max(12.0);
            wp.retain(|&(t, _)| t < start_plant_t - 2.0);
            wp.push((start_plant_t, bomb_pos));
            wp.push((pt, bomb_pos));
            let cover = if matches!(tactic, MirageTactic::AExec | MirageTactic::MidToASplit) {
                M_A_FIREBOX.offset(jx * 0.4, jy * 0.4)
            } else {
                M_B_BENCH.offset(jx * 0.4, jy * 0.4)
            };
            wp.push(((pt + 5.0).min(duration), cover));
        }
    }

    // On TimeRanOut rounds, surviving Ts pull back to save weapons in the last 20 seconds.
    if is_time_ran_out && duration >= 90.0 {
        let save_spot = if matches!(tactic, MirageTactic::BExec | MirageTactic::MidToBSplit) {
            M_T_APPS_ENTRY.offset(jx, jy)
        } else {
            M_T_RAMP_LOBBY.offset(jx, jy)
        };
        wp.push((duration - 18.0, save_spot));
        wp.push((duration, M_T_SPAWN.offset(jx * 1.2, jy * 1.2)));
    }

    (wp, hold)
}

#[allow(clippy::too_many_arguments)]
fn build_round_utilities(
    tactic: MirageTactic,
    exec_t: f64,
    duration: f64,
    ct_equip: u32,
    t_equip: u32,
    damages: &[ParsedDamage],
    flashes: &[ParsedFlash],
    idx_by_id: &HashMap<&str, usize>,
    paths: &[Vec<(f64, Pt)>],
) -> Vec<ReplayUtility> {
    let mut utils: Vec<ReplayUtility> = Vec::with_capacity(8);

    // 1. Tactical signature smokes & molotovs for each Mirage playbook (2–4 per round).
    let t_smoke_start = (exec_t - 4.0).clamp(11.0, duration - 4.0);
    let ct_util_start = (exec_t - 2.0).clamp(13.0, duration - 3.0);
    let push_util = |list: &mut Vec<ReplayUtility>, kind: &str, start: f64, len: f64, pt: Pt| {
        if start >= duration - 0.5 {
            return;
        }
        list.push(ReplayUtility {
            kind: kind.to_string(),
            start_t: round2_sample(start),
            end_t: round2_sample((start + len).min(duration)),
            x: pt.x.round() as i32,
            y: pt.y.round() as i32,
            z: pt.z.round() as i32,
        });
    };

    match tactic {
        MirageTactic::AExec => {
            // Classic Mirage A-exec smokes: Stairs, Jungle, CT Ticket.
            push_util(&mut utils, "smoke", t_smoke_start, 18.0, M_STAIRS);
            push_util(&mut utils, "smoke", t_smoke_start + 0.8, 18.0, M_CT_TICKET.offset(80.0, 40.0));
            if t_equip >= 10_000 {
                push_util(&mut utils, "smoke", t_smoke_start + 1.4, 18.0, M_JUNGLE_STAIRS.offset(-70.0, 0.0));
            }
            if ct_equip >= 12_000 {
                push_util(&mut utils, "molotov", ct_util_start, 7.0, M_A_RAMP.offset(20.0, -40.0));
            }
        }
        MirageTactic::BExec => {
            // Classic Mirage B-exec utility: Market Window smoke, Market Door smoke, Van molotov.
            push_util(&mut utils, "smoke", t_smoke_start, 18.0, M_MARKET.offset(20.0, 70.0));
            if t_equip >= 10_000 {
                push_util(&mut utils, "smoke", t_smoke_start + 1.0, 18.0, M_MARKET_DOOR);
                push_util(&mut utils, "molotov", t_smoke_start + 2.0, 7.0, M_B_VAN.offset(-80.0, -20.0));
            }
            if ct_equip >= 12_000 {
                push_util(&mut utils, "molotov", ct_util_start, 7.0, M_B_APPS.offset(-260.0, 0.0));
            }
        }
        MirageTactic::MidToASplit => {
            // Top-mid / Window smoke + Connector molotov + Jungle smoke.
            push_util(&mut utils, "smoke", (t_smoke_start - 3.0).max(8.5), 18.0, M_MID_WINDOW);
            if t_equip >= 10_000 {
                push_util(&mut utils, "molotov", t_smoke_start + 1.5, 7.0, M_CONNECTOR);
                push_util(&mut utils, "smoke", t_smoke_start + 4.5, 18.0, M_JUNGLE_STAIRS);
            }
        }
        MirageTactic::MidToBSplit => {
            // Mid Window smoke + Connector smoke + Market Window smoke on B pinch.
            push_util(&mut utils, "smoke", (t_smoke_start - 3.0).max(8.5), 18.0, M_MID_WINDOW);
            push_util(&mut utils, "smoke", t_smoke_start + 1.0, 18.0, M_CONNECTOR.offset(0.0, 40.0));
            if t_equip >= 10_000 && duration > 38.0 {
                push_util(&mut utils, "smoke", t_smoke_start + 5.5, 18.0, M_MARKET.offset(20.0, 70.0));
            }
        }
    }

    // 2. Synchronize HE grenades and molotovs from actual round damage events.
    for d in damages {
        let (kind, len) = match d.weapon.as_str() {
            "hegrenade" => ("he", 1.2),
            "inferno" | "molotov" | "incgrenade" => ("molotov", 7.0),
            _ => continue,
        };
        let dup = utils
            .iter()
            .any(|u| u.kind == kind && (u.start_t - d.time_seconds).abs() < 1.5);
        if dup {
            continue;
        }
        if let Some(&v_idx) = idx_by_id.get(d.victim_steam_id.as_str()) {
            let (pos, _, _) = eval_path(&paths[v_idx], d.time_seconds);
            push_util(&mut utils, kind, d.time_seconds, len, pos);
        }
    }

    // 3. Synchronize flashbang pops from actual round flash events.
    for f in flashes {
        let dup = utils
            .iter()
            .any(|u| u.kind == "flash" && (u.start_t - f.time_seconds).abs() < 1.0);
        if dup {
            continue;
        }
        if let Some(&v_idx) = idx_by_id.get(f.victim_steam_id.as_str()) {
            let (pos, _, _) = eval_path(&paths[v_idx], f.time_seconds);
            push_util(&mut utils, "flash", f.time_seconds, 1.0, pos.offset(40.0, 30.0));
        }
    }

    utils.sort_by(|a, b| a.start_t.total_cmp(&b.start_t));
    utils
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
