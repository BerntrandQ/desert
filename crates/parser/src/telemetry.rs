//! Fast parallel property-filtered entity pass for freeze-end economy,
//! per-shot horizontal velocity (counter-strafing), spotted rising edges (TTD),
//! and ~4 Hz 2D replay position/status snapshots.

use std::collections::{HashMap, HashSet};

use awpy::{Context, Entity, EntityContainer, EntityId, Parser};
use cs2_core::{
    REPLAY_FLAG_ALIVE, REPLAY_FLAG_DEFUSING, REPLAY_FLAG_FLASHED, REPLAY_FLAG_SCOPED, Side,
};

use crate::rounds::{CompetitiveRound, find_round_index, parse_side};

const PLAYER_PAWN_CLASS: &str = "CCSPlayerPawn";
const PLAYER_CONTROLLER_CLASS: &str = "CCSPlayerController";

/// Dotted field-path prefix for a pawn's networked world position (matching `awpy-3.7.0`).
const ORIGIN_PATH: &str = "CBodyComponent.m_skeletonInstance.m_vecOrigin";

/// `m_fFlags` bit set while the player is standing on the ground (`FL_ONGROUND`).
const FL_ONGROUND: u64 = 1;

/// Minimum `m_flFlashDuration` (seconds) to mark a player as flashed (filters float noise).
const FLASH_MIN_DURATION: f32 = 0.1;

/// Average CS2 server `m_bSpottedByMask` radar-poll latency (~6 ticks at 64 Hz ≈ 94 ms).
/// Source 2 updates spotted bitmasks on a throttled server interval and requires torso LOS,
/// lagging first-pixel visual appearance compared to per-tick 3D hitbox raycasts.
const SPOTTED_MASK_LATENCY_SECONDS: f64 = 0.095;

/// Freeze-end player state snapshot used for team buy values and per-round side tracking.
#[derive(Debug, Clone)]
pub(crate) struct FreezeSnapshot {
    pub tick: i32,
    pub steam_id: Option<u64>,
    pub name: Option<String>,
    pub side: Side,
    pub equipment_value: u32,
}

/// Shooter kinematics sampled on the exact tick a `weapon_fire` event occurred.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct ShotKinematics {
    /// Horizontal 2D speed (`sqrt(vx^2 + vy^2)`) in Hammer units/sec.
    pub velocity_2d: Option<f32>,
    /// Whether `FL_ONGROUND` was set on the shooter's pawn.
    pub on_ground: Option<bool>,
}

/// Raw rising-edge enemy spotting event extracted from `m_entitySpottedState.m_bSpottedByMask`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct RawSpottedEvent {
    pub tick: i32,
    pub spotter_steam_id: u64,
    pub spotted_steam_id: u64,
}

/// Sampled player world position and tactical state for 2D round replay.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct RawReplaySample {
    pub tick: i32,
    pub steam_id: u64,
    pub side: Side,
    pub x: i32,
    pub y: i32,
    pub z: i32,
    pub yaw_deg: i32,
    pub hp: i32,
    pub flags: i32,
}

/// Combined entity-derived telemetry extracted in one parallel property-filtered pass.
#[derive(Debug, Default)]
pub(crate) struct TickTelemetry {
    pub freeze_snapshots: Vec<FreezeSnapshot>,
    pub shot_kinematics: HashMap<(i32, u64), ShotKinematics>,
    pub spotted_events: Vec<RawSpottedEvent>,
    pub replay_samples: Vec<RawReplaySample>,
}

/// Pre-resolved packed field keys for `CCSPlayerPawn` and `CCSPlayerController`.
struct TelemetryKeys {
    pawn_class_id: i32,
    pawn_team: Option<u64>,
    pawn_controller: Option<u64>,
    pawn_original_controller: Option<u64>,
    pawn_equip: Option<u64>,
    pawn_vel_x: Option<u64>,
    pawn_vel_y: Option<u64>,
    pawn_flags: Option<u64>,
    pawn_health: Option<u64>,
    pawn_spotted_mask: [Option<u64>; 2],
    pawn_cell: [Option<u64>; 3],
    pawn_offset: [Option<u64>; 3],
    pawn_angles: Option<u64>,
    pawn_defusing: Option<u64>,
    pawn_scoped: Option<u64>,
    pawn_flash_duration: Option<u64>,
    ctrl_steamid: Option<u64>,
    ctrl_name: Option<u64>,
    ctrl_team: Option<u64>,
    ctrl_player_pawn: Option<u64>,
}

impl TelemetryKeys {
    fn resolve(ctx: &Context) -> Self {
        let pawn_ser = ctx.serializers().get(PLAYER_PAWN_CLASS);
        let ctrl_ser = ctx.serializers().get(PLAYER_CONTROLLER_CLASS);
        let pkey = |name: &str| pawn_ser.and_then(|s| s.resolve_field_key(name));
        let ckey = |name: &str| ctrl_ser.and_then(|s| s.resolve_field_key(name));

        // CS2 Source 2 demos expose `m_bSpottedByMask` directly on `CCSPlayerPawn`
        // (`m_bSpottedByMask.0` / `.1`), while older or nested schemas may prefix
        // `m_entitySpottedState.`. Try all known paths and fall back to scanning the
        // serializer's field table by `var_name`.
        let mut mask0 = pkey("m_bSpottedByMask.0")
            .or_else(|| pkey("m_entitySpottedState.m_bSpottedByMask.0"))
            .or_else(|| pkey("m_bSpottedByMask"))
            .or_else(|| pkey("m_entitySpottedState.m_bSpottedByMask"));
        let mut mask1 = pkey("m_bSpottedByMask.1")
            .or_else(|| pkey("m_entitySpottedState.m_bSpottedByMask.1"));

        if mask0.is_none() {
            if let Some(ser) = pawn_ser {
                for field in &ser.fields {
                    if field.var_name == "m_bSpottedByMask" {
                        let base = match field.send_node.as_deref().filter(|n| !n.is_empty()) {
                            Some(node) => format!("{node}.m_bSpottedByMask"),
                            None => "m_bSpottedByMask".to_string(),
                        };
                        mask0 = ser
                            .resolve_field_key(&format!("{base}.0"))
                            .or_else(|| ser.resolve_field_key(&base));
                        mask1 = ser.resolve_field_key(&format!("{base}.1"));
                        if mask0.is_some() {
                            break;
                        }
                    }
                }
            }
        }

        let origin_key = |axis: &str| pkey(&format!("{ORIGIN_PATH}.{axis}"));

        Self {
            pawn_class_id: ctx.class_info().id_of(PLAYER_PAWN_CLASS).unwrap_or(-1),
            pawn_team: pkey("m_iTeamNum"),
            pawn_controller: pkey("m_hController"),
            pawn_original_controller: pkey("m_hOriginalController"),
            pawn_equip: pkey("m_unCurrentEquipmentValue"),
            pawn_vel_x: pkey("m_vecVelocity.m_vecX"),
            pawn_vel_y: pkey("m_vecVelocity.m_vecY"),
            pawn_flags: pkey("m_fFlags"),
            pawn_health: pkey("m_iHealth"),
            pawn_spotted_mask: [mask0, mask1],
            pawn_cell: [
                origin_key("m_cellX"),
                origin_key("m_cellY"),
                origin_key("m_cellZ"),
            ],
            pawn_offset: [
                origin_key("m_vecX"),
                origin_key("m_vecY"),
                origin_key("m_vecZ"),
            ],
            pawn_angles: pkey("m_angEyeAngles"),
            pawn_defusing: pkey("m_bIsDefusing"),
            pawn_scoped: pkey("m_bIsScoped"),
            pawn_flash_duration: pkey("m_flFlashDuration"),
            ctrl_steamid: ckey("m_steamID"),
            ctrl_name: ckey("m_iszPlayerName"),
            ctrl_team: ckey("m_iTeamNum"),
            ctrl_player_pawn: ckey("m_hPlayerPawn"),
        }
    }

    #[inline]
    fn has_velocity(&self) -> bool {
        self.pawn_vel_x.is_some() && self.pawn_vel_y.is_some()
    }

    #[inline]
    fn has_spotted_mask(&self) -> bool {
        self.pawn_spotted_mask[0].is_some() || self.pawn_spotted_mask[1].is_some()
    }

    #[inline]
    fn read_spotted_mask(&self, pawn: &Entity) -> u64 {
        if self.pawn_spotted_mask[1].is_none() {
            return pawn.get_u64(self.pawn_spotted_mask[0]).unwrap_or(0);
        }
        let low = u64::from(pawn.get_u32(self.pawn_spotted_mask[0]));
        let high = u64::from(pawn.get_u32(self.pawn_spotted_mask[1]));
        low | (high << 32)
    }

    /// Decode networked cell + in-cell offset into integer Hammer world `(x, y, z)`.
    #[inline]
    fn read_world_pos(&self, pawn: &Entity) -> Option<(i32, i32, i32)> {
        if !self.pawn_offset[0].is_some_and(|key| pawn.fields.contains_key(&key)) {
            return None;
        }
        let coord = |axis: usize| {
            let cell = i32::try_from(pawn.get_i64(self.pawn_cell[axis])).ok()?;
            let world = awpy::cell_to_world(cell, pawn.get_f32(self.pawn_offset[axis]));
            world.is_finite().then(|| world.round() as i32)
        };
        Some((coord(0)?, coord(1)?, coord(2)?))
    }

    fn resolve_controller<'a>(
        &self,
        pawn: &Entity,
        entities: &'a EntityContainer,
        owners: &mut Option<HashMap<EntityId, &'a Entity>>,
    ) -> Option<&'a Entity> {
        let direct = |key| {
            pawn.get_handle(key)
                .and_then(|h| entities.get_by_handle(h))
                .filter(|e| e.class_name.as_ref() == PLAYER_CONTROLLER_CLASS)
        };
        let owned_pawn = |ctrl: &Entity| {
            ctrl.get_handle(self.ctrl_player_pawn)
                .and_then(|h| entities.get_by_handle(h))
        };

        direct(self.pawn_controller)
            .or_else(|| {
                direct(self.pawn_original_controller).filter(|ctrl| {
                    ctrl.active && owned_pawn(ctrl).is_some_and(|e| e.id() == pawn.id())
                })
            })
            .or_else(|| {
                owners
                    .get_or_insert_with(|| {
                        entities
                            .iter()
                            .filter(|(_, e)| {
                                e.active && e.class_name.as_ref() == PLAYER_CONTROLLER_CLASS
                            })
                            .filter_map(|(_, ctrl)| Some((owned_pawn(ctrl)?.id(), ctrl)))
                            .collect()
                    })
                    .get(&pawn.id())
                    .copied()
            })
    }
}

/// Yield every player slot index (0..64) whose bit transitioned `0 -> 1` from `prev` to `cur`.
#[inline]
pub(crate) fn rising_spotted_slots(prev: u64, cur: u64) -> impl Iterator<Item = u32> {
    let mut rising = cur & !prev;
    std::iter::from_fn(move || {
        if rising == 0 {
            return None;
        }
        let bit = rising.trailing_zeros();
        rising &= rising - 1;
        Some(bit)
    })
}

/// Convert a numeric CS2 team ID (`2` = T, `3` = CT) into a [`Side`].
#[inline]
fn side_from_team_num(team: i64) -> Option<Side> {
    match team {
        3 => Some(Side::Ct),
        2 => Some(Side::T),
        _ => None,
    }
}

/// Return `true` if `tick` should emit an 8 Hz 2D replay frame for `round`.
#[inline]
pub(crate) fn is_replay_sample_tick(
    round: &CompetitiveRound,
    tick: i32,
    sample_step: i32,
    post_round_ticks: i32,
) -> bool {
    let stop_tick = round
        .window_end_tick
        .min(round.end_tick.saturating_add(post_round_ticks));
    if tick == round.freeze_end_tick || tick == round.end_tick {
        return true;
    }
    if tick >= stop_tick {
        return false;
    }
    let offset = tick.saturating_sub(round.freeze_end_tick);
    offset >= 0 && offset % sample_step == 0
}

/// Extract freeze-end equipment snapshots, shooter velocities at `weapon_fire` ticks,
/// enemy spotted rising edges, and 8 Hz (+ exact kill/bomb key-tick) 2D replay player
/// samples in a single parallel property-filtered entity pass.
///
/// Only `CCSPlayerPawn` and `CCSPlayerController` scalar fields are decoded; all weapon
/// classes, grenade entities, and unrelated pawn properties are skipped by wire length
/// via `awpy`'s `PropertyFilter`.
pub(crate) fn extract_tick_telemetry(
    parser: &Parser,
    comp_rounds: &[CompetitiveRound],
    shot_ticks: &HashSet<i32>,
    key_ticks: &HashSet<i32>,
    tickrate: f64,
) -> TickTelemetry {
    let freeze_ticks: HashSet<i32> = comp_rounds.iter().map(|r| r.freeze_end_tick).collect();
    let safe_tickrate = if tickrate.is_finite() && tickrate > 0.0 {
        tickrate
    } else {
        64.0
    };
    let sample_step = (safe_tickrate / 8.0).round().max(1.0) as i32;
    let post_round_ticks = (3.0 * safe_tickrate) as i32;
    let spot_latency_ticks = (SPOTTED_MASK_LATENCY_SECONDS * safe_tickrate).round() as i32;

    let class_filter: HashSet<&str> = HashSet::from([PLAYER_PAWN_CLASS, PLAYER_CONTROLLER_CLASS]);
    let property_plan = vec![
        (
            PLAYER_PAWN_CLASS,
            vec![
                "m_iTeamNum".to_string(),
                "m_hController".to_string(),
                "m_hOriginalController".to_string(),
                "m_unCurrentEquipmentValue".to_string(),
                "m_vecVelocity.m_vecX".to_string(),
                "m_vecVelocity.m_vecY".to_string(),
                "m_fFlags".to_string(),
                "m_iHealth".to_string(),
                "m_bSpottedByMask.0".to_string(),
                "m_bSpottedByMask.1".to_string(),
                "m_bSpottedByMask".to_string(),
                "m_entitySpottedState.m_bSpottedByMask.0".to_string(),
                "m_entitySpottedState.m_bSpottedByMask.1".to_string(),
                "m_entitySpottedState.m_bSpottedByMask".to_string(),
                format!("{ORIGIN_PATH}.m_cellX"),
                format!("{ORIGIN_PATH}.m_cellY"),
                format!("{ORIGIN_PATH}.m_cellZ"),
                format!("{ORIGIN_PATH}.m_vecX"),
                format!("{ORIGIN_PATH}.m_vecY"),
                format!("{ORIGIN_PATH}.m_vecZ"),
                "m_angEyeAngles".to_string(),
                "m_bIsDefusing".to_string(),
                "m_bIsScoped".to_string(),
                "m_flFlashDuration".to_string(),
            ],
        ),
        (
            PLAYER_CONTROLLER_CLASS,
            vec![
                "m_steamID".to_string(),
                "m_iszPlayerName".to_string(),
                "m_iTeamNum".to_string(),
                "m_hPlayerPawn".to_string(),
            ],
        ),
    ];

    let properties = parser
        .tick_property_filter(property_plan)
        .ok()
        .flatten();

    let segments = parser.map_segments(true, |segment| {
        let mut part = TickTelemetry::default();
        let mut keys: Option<TelemetryKeys> = None;
        let mut prev_spotted: HashMap<EntityId, u64> = HashMap::with_capacity(16);
        let mut seeded = false;

        let (start, end_tick) = match segment {
            Some((s, e)) => (s, e),
            None => (None, i32::MAX),
        };

        parser.decode_segment_with_properties(
            start,
            end_tick,
            &class_filter,
            properties.as_ref(),
            |ctx| {
                let tick = ctx.tick();
                let k = keys.get_or_insert_with(|| TelemetryKeys::resolve(ctx));
                let entities = ctx.entities();
                let live_round_idx = find_round_index(comp_rounds, tick);

                // Seed spotted masks on the cold first tick of each segment so keyframe
                // restarts never emit spurious rising-edge visibility events.
                if !seeded {
                    seeded = true;
                    if k.has_spotted_mask() {
                        for (_, pawn) in entities.iter() {
                            if pawn.active && pawn.class_id == k.pawn_class_id {
                                prev_spotted.insert(pawn.id(), k.read_spotted_mask(pawn));
                            }
                        }
                    }
                } else if k.has_spotted_mask() {
                    let mut owners: Option<HashMap<EntityId, &Entity>> = None;

                    for &idx in entities.updated_indices() {
                        let Some(pawn) = entities.get(idx) else {
                            continue;
                        };
                        if !pawn.active || pawn.class_id != k.pawn_class_id {
                            continue;
                        }
                        let cur_mask = k.read_spotted_mask(pawn);
                        let prev_mask = prev_spotted.insert(pawn.id(), cur_mask);

                        let Some(round_idx) = live_round_idx else {
                            continue;
                        };
                        let Some(prev_mask) = prev_mask else {
                            continue;
                        };
                        if (cur_mask & !prev_mask) == 0 {
                            continue;
                        }
                        if pawn.get_i64(k.pawn_health) <= 0 {
                            continue;
                        }
                        let Some(victim_side) = side_from_team_num(pawn.get_i64(k.pawn_team))
                        else {
                            continue;
                        };
                        let Some(victim_ctrl) = k.resolve_controller(pawn, entities, &mut owners)
                        else {
                            continue;
                        };
                        let Some(victim_steam_id) =
                            victim_ctrl.get_u64(k.ctrl_steamid).filter(|&id| id > 0)
                        else {
                            continue;
                        };

                        let est_visual_tick = tick
                            .saturating_sub(spot_latency_ticks)
                            .max(comp_rounds[round_idx].freeze_end_tick);

                        for slot in rising_spotted_slots(prev_mask, cur_mask) {
                            let Some(spotter_ctrl) = entities.get(slot as i32 + 1).filter(|e| {
                                e.active && e.class_name.as_ref() == PLAYER_CONTROLLER_CLASS
                            }) else {
                                continue;
                            };
                            let Some(spotter_side) =
                                side_from_team_num(spotter_ctrl.get_i64(k.ctrl_team))
                            else {
                                continue;
                            };
                            if spotter_side == victim_side {
                                continue;
                            }
                            let Some(spotter_steam_id) =
                                spotter_ctrl.get_u64(k.ctrl_steamid).filter(|&id| id > 0)
                            else {
                                continue;
                            };
                            if spotter_steam_id == victim_steam_id {
                                continue;
                            }
                            part.spotted_events.push(RawSpottedEvent {
                                tick: est_visual_tick,
                                spotter_steam_id,
                                spotted_steam_id: victim_steam_id,
                            });
                        }
                    }
                }

                let is_freeze = freeze_ticks.contains(&tick);
                let is_shot = shot_ticks.contains(&tick);
                let is_replay = live_round_idx.is_some_and(|idx| {
                    key_ticks.contains(&tick)
                        || is_replay_sample_tick(
                            &comp_rounds[idx],
                            tick,
                            sample_step,
                            post_round_ticks,
                        )
                });
                if !is_freeze && !is_shot && !is_replay {
                    return;
                }

                let mut owners: Option<HashMap<EntityId, &Entity>> = None;
                for (_, pawn) in entities.iter() {
                    if !pawn.active || pawn.class_id != k.pawn_class_id {
                        continue;
                    }
                    let pawn_team = pawn.get_i64(k.pawn_team);
                    if pawn_team <= 0 {
                        continue;
                    }

                    let ctrl = k.resolve_controller(pawn, entities, &mut owners);
                    let steam_id = ctrl
                        .and_then(|c| c.get_u64(k.ctrl_steamid))
                        .filter(|&id| id > 0);
                    let side = if is_freeze || is_replay {
                        let ctrl_side = ctrl
                            .map(|c| c.get_i64(k.ctrl_team))
                            .filter(|&t| t > 0)
                            .and_then(side_from_team_num);
                        ctrl_side
                            .or_else(|| side_from_team_num(pawn_team))
                            .or_else(|| parse_side(awpy::team_name(pawn_team)))
                    } else {
                        None
                    };

                    if is_freeze {
                        if let Some(side) = side {
                            let equip =
                                i32::try_from(pawn.get_i64(k.pawn_equip)).unwrap_or_default().max(0)
                                    as u32;
                            part.freeze_snapshots.push(FreezeSnapshot {
                                tick,
                                steam_id,
                                name: ctrl.and_then(|c| c.get_string(k.ctrl_name)),
                                side,
                                equipment_value: equip,
                            });
                        }
                    }

                    if is_shot {
                        if let Some(sid) = steam_id {
                            let velocity_2d = if k.has_velocity() {
                                let vx = pawn.get_f32(k.pawn_vel_x);
                                let vy = pawn.get_f32(k.pawn_vel_y);
                                let speed = vx.hypot(vy);
                                speed.is_finite().then_some(speed)
                            } else {
                                None
                            };
                            let on_ground = pawn
                                .get_u64(k.pawn_flags)
                                .map(|flags| (flags & FL_ONGROUND) != 0);
                            part.shot_kinematics.insert(
                                (tick, sid),
                                ShotKinematics {
                                    velocity_2d,
                                    on_ground,
                                },
                            );
                        }
                    }

                    if is_replay {
                        if let (Some(sid), Some(side), Some((x, y, z))) =
                            (steam_id, side, k.read_world_pos(pawn))
                        {
                            let hp = i32::try_from(pawn.get_i64(k.pawn_health))
                                .unwrap_or_default()
                                .clamp(0, 100);
                            let raw_yaw = pawn.get_qangle(k.pawn_angles)[1];
                            let yaw_deg = if raw_yaw.is_finite() {
                                raw_yaw.round() as i32
                            } else {
                                0
                            };
                            let mut flags = 0;
                            if hp > 0 {
                                flags |= REPLAY_FLAG_ALIVE;
                                if pawn.get_bool(k.pawn_defusing) {
                                    flags |= REPLAY_FLAG_DEFUSING;
                                }
                                if pawn.get_bool(k.pawn_scoped) {
                                    flags |= REPLAY_FLAG_SCOPED;
                                }
                                if pawn.get_f32(k.pawn_flash_duration) > FLASH_MIN_DURATION {
                                    flags |= REPLAY_FLAG_FLASHED;
                                }
                            }
                            part.replay_samples.push(RawReplaySample {
                                tick,
                                steam_id: sid,
                                side,
                                x,
                                y,
                                z,
                                yaw_deg,
                                hp,
                                flags,
                            });
                        }
                    }
                }
            },
        )?;

        Ok(part)
    });

    let Ok(parts) = segments else {
        return TickTelemetry::default();
    };

    if parts.len() == 1 {
        return parts.into_iter().next().unwrap_or_default();
    }

    let total_freezes: usize = parts.iter().map(|p| p.freeze_snapshots.len()).sum();
    let total_shots: usize = parts.iter().map(|p| p.shot_kinematics.len()).sum();
    let total_spotted: usize = parts.iter().map(|p| p.spotted_events.len()).sum();
    let total_replay: usize = parts.iter().map(|p| p.replay_samples.len()).sum();

    let mut merged = TickTelemetry {
        freeze_snapshots: Vec::with_capacity(total_freezes),
        shot_kinematics: HashMap::with_capacity(total_shots),
        spotted_events: Vec::with_capacity(total_spotted),
        replay_samples: Vec::with_capacity(total_replay),
    };

    for mut part in parts {
        merged.freeze_snapshots.append(&mut part.freeze_snapshots);
        merged.shot_kinematics.extend(part.shot_kinematics);
        merged.spotted_events.append(&mut part.spotted_events);
        merged.replay_samples.append(&mut part.replay_samples);
    }

    merged
}
