//! Fast parallel property-filtered entity pass for freeze-end economy,
//! per-shot horizontal velocity (counter-strafing), and spotted rising edges (TTD).

use std::collections::{HashMap, HashSet};

use awpy::{Context, Entity, EntityContainer, EntityId, Parser};
use cs2_core::Side;

use crate::rounds::{CompetitiveRound, find_round_index, parse_side};

const PLAYER_PAWN_CLASS: &str = "CCSPlayerPawn";
const PLAYER_CONTROLLER_CLASS: &str = "CCSPlayerController";

/// `m_fFlags` bit set while the player is standing on the ground (`FL_ONGROUND`).
const FL_ONGROUND: u64 = 1;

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

/// Combined entity-derived telemetry extracted in one parallel property-filtered pass.
#[derive(Debug, Default)]
pub(crate) struct TickTelemetry {
    pub freeze_snapshots: Vec<FreezeSnapshot>,
    pub shot_kinematics: HashMap<(i32, u64), ShotKinematics>,
    pub spotted_events: Vec<RawSpottedEvent>,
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

/// Extract freeze-end equipment snapshots, shooter velocities at `weapon_fire` ticks,
/// and enemy spotted rising edges in a single parallel property-filtered entity pass.
///
/// Only `CCSPlayerPawn` (10 scalar fields) and `CCSPlayerController` (4 scalar fields) are
/// decoded; all weapon classes, grenade entities, and ~90% of pawn properties are skipped
/// by wire length via `awpy`'s `PropertyFilter`.
pub(crate) fn extract_tick_telemetry(
    parser: &Parser,
    comp_rounds: &[CompetitiveRound],
    shot_ticks: &HashSet<i32>,
) -> TickTelemetry {
    let freeze_ticks: HashSet<i32> = comp_rounds.iter().map(|r| r.freeze_end_tick).collect();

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
                    let in_live_round = find_round_index(comp_rounds, tick).is_some();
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

                        if !in_live_round {
                            continue;
                        }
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
                                tick,
                                spotter_steam_id,
                                spotted_steam_id: victim_steam_id,
                            });
                        }
                    }
                }

                let is_freeze = freeze_ticks.contains(&tick);
                let is_shot = shot_ticks.contains(&tick);
                if !is_freeze && !is_shot {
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

                    if is_freeze {
                        let ctrl_side = ctrl
                            .map(|c| c.get_i64(k.ctrl_team))
                            .filter(|&t| t > 0)
                            .and_then(side_from_team_num);
                        let side = ctrl_side
                            .or_else(|| side_from_team_num(pawn_team))
                            .or_else(|| {
                                parse_side(awpy::team_name(pawn_team))
                            });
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

    let mut merged = TickTelemetry {
        freeze_snapshots: Vec::with_capacity(total_freezes),
        shot_kinematics: HashMap::with_capacity(total_shots),
        spotted_events: Vec::with_capacity(total_spotted),
    };

    for mut part in parts {
        merged.freeze_snapshots.append(&mut part.freeze_snapshots);
        merged.shot_kinematics.extend(part.shot_kinematics);
        merged.spotted_events.append(&mut part.spotted_events);
    }

    merged
}
