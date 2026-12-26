//! Shared normalized IR types and API response contracts for CS2 demo analysis.

use serde::{Deserialize, Serialize};
use std::fmt;

// ============================================================================
// Normalized Parser IR Types (produced by `cs2-parser`, consumed by `cs2-analytics`)
// ============================================================================

/// Stable team identity across halftime and overtime side switches.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum TeamId {
    A,
    B,
}

impl TeamId {
    pub fn as_str(self) -> &'static str {
        match self {
            TeamId::A => "A",
            TeamId::B => "B",
        }
    }

    pub fn opposite(self) -> Self {
        match self {
            TeamId::A => TeamId::B,
            TeamId::B => TeamId::A,
        }
    }
}

impl fmt::Display for TeamId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// In-game side during a given round.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Side {
    #[serde(rename = "CT")]
    Ct,
    #[serde(rename = "T")]
    T,
}

impl Side {
    pub fn as_str(self) -> &'static str {
        match self {
            Side::Ct => "CT",
            Side::T => "T",
        }
    }

    pub fn opposite(self) -> Self {
        match self {
            Side::Ct => Side::T,
            Side::T => Side::Ct,
        }
    }
}

impl fmt::Display for Side {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Normalized competitive round-end reason.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum RoundEndReason {
    Elimination,
    BombExploded,
    BombDefused,
    TimeRanOut,
    Unknown,
}

impl RoundEndReason {
    pub fn as_str(self) -> &'static str {
        match self {
            RoundEndReason::Elimination => "Elimination",
            RoundEndReason::BombExploded => "BombExploded",
            RoundEndReason::BombDefused => "BombDefused",
            RoundEndReason::TimeRanOut => "TimeRanOut",
            RoundEndReason::Unknown => "Unknown",
        }
    }
}

impl fmt::Display for RoundEndReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Normalized player roster entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ParsedPlayer {
    pub steam_id: String,
    pub name: String,
    pub team: TeamId,
}

/// Normalized kill event within a competitive round.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ParsedKill {
    pub tick: i32,
    /// Seconds elapsed since round freeze-time ended.
    pub time_seconds: f64,
    pub attacker_steam_id: Option<String>,
    pub victim_steam_id: String,
    pub assister_steam_id: Option<String>,
    pub attacker_side: Option<Side>,
    pub victim_side: Side,
    pub weapon: String,
    pub headshot: bool,
    pub assisted_flash: bool,
    pub penetrated: bool,
    pub thru_smoke: bool,
}

/// Normalized CS2 hitgroup (`HitGroup_t`) for enemy damage events.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum Hitgroup {
    #[default]
    Generic,
    Head,
    Chest,
    Stomach,
    LeftArm,
    RightArm,
    LeftLeg,
    RightLeg,
    Neck,
}

impl Hitgroup {
    /// Returns `true` if the hit landed on the head or neck hitbox.
    pub fn is_head(self) -> bool {
        matches!(self, Hitgroup::Head | Hitgroup::Neck)
    }

    /// Returns `true` if the hit landed on either arm.
    pub fn is_arm(self) -> bool {
        matches!(self, Hitgroup::LeftArm | Hitgroup::RightArm)
    }

    /// Returns `true` if the hit landed on either leg.
    pub fn is_leg(self) -> bool {
        matches!(self, Hitgroup::LeftLeg | Hitgroup::RightLeg)
    }
}

/// Normalized enemy damage event within a competitive round.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ParsedDamage {
    pub tick: i32,
    /// Seconds elapsed since round freeze-time ended.
    pub time_seconds: f64,
    pub attacker_steam_id: Option<String>,
    pub victim_steam_id: String,
    pub attacker_side: Option<Side>,
    pub victim_side: Side,
    /// Effective health damage dealt (capped to the victim's remaining HP).
    pub dmg_health: i32,
    pub weapon: String,
    pub hitgroup: Hitgroup,
}

/// Normalized weapon fire event within a competitive round for aim telemetry.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ParsedShot {
    pub tick: i32,
    /// Seconds elapsed since round freeze-time ended.
    pub time_seconds: f64,
    pub player_steam_id: String,
    pub player_side: Side,
    pub weapon: String,
    /// Shooter's horizontal 2D movement speed (`sqrt(vx^2 + vy^2)`) in Hammer units/sec
    /// at the shot tick, extracted from `CCSPlayerPawn.m_vecVelocity` when available.
    pub velocity_2d: Option<f32>,
    /// Whether the shooter was standing on the ground (`FL_ONGROUND`) at the shot tick.
    pub on_ground: Option<bool>,
}

/// Rising-edge enemy spotting event (`m_entitySpottedState.m_bSpottedByMask`)
/// recording when `spotter_steam_id` newly spots `spotted_steam_id` while both
/// are alive on opposing sides.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ParsedSpottedEvent {
    pub tick: i32,
    /// Seconds elapsed since round freeze-time ended.
    pub time_seconds: f64,
    pub spotter_steam_id: String,
    pub spotted_steam_id: String,
}

/// Normalized flashbang blind event within a competitive round.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ParsedFlash {
    pub tick: i32,
    /// Seconds elapsed since round freeze-time ended.
    pub time_seconds: f64,
    pub attacker_steam_id: String,
    pub victim_steam_id: String,
    pub attacker_side: Side,
    pub victim_side: Side,
    pub blind_duration: f64,
}

/// Type of major bomb state transition in a round.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum BombEventType {
    Planted,
    Defused,
    Exploded,
}

/// Normalized bomb lifecycle event within a competitive round.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ParsedBombEvent {
    pub tick: i32,
    /// Seconds elapsed since round freeze-time ended.
    pub time_seconds: f64,
    pub event_type: BombEventType,
    pub player_steam_id: Option<String>,
    pub site: Option<String>,
}

/// Normalized competitive round with all combat, aim, flash, bomb, and economy data.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ParsedRound {
    pub round_number: u32,
    pub ct_team: TeamId,
    pub t_team: TeamId,
    pub winner: TeamId,
    pub winner_side: Side,
    pub end_reason: RoundEndReason,
    pub freeze_end_tick: i32,
    pub end_tick: i32,
    pub duration_seconds: f64,
    pub ct_equip_value: u32,
    pub t_equip_value: u32,
    pub kills: Vec<ParsedKill>,
    pub damages: Vec<ParsedDamage>,
    pub shots: Vec<ParsedShot>,
    pub spotted_events: Vec<ParsedSpottedEvent>,
    pub flashes: Vec<ParsedFlash>,
    pub bomb_events: Vec<ParsedBombEvent>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replay: Option<RoundReplay>,
}

/// Complete normalized match extracted from a CS2 Source 2 demo file.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ParsedMatch {
    pub filename: String,
    pub map_name: String,
    /// Internal demo tickrate retained for accurate tick-to-seconds/ms conversions.
    pub tickrate: f64,
    pub duration_seconds: f64,
    pub file_size_bytes: u64,
    pub parse_time_ms: u64,
    pub team_a_name: String,
    pub team_b_name: String,
    pub team_a_starting_side: Side,
    pub players: Vec<ParsedPlayer>,
    pub rounds: Vec<ParsedRound>,
}

// ============================================================================
// API Output Types (shared JSON contract with `@analytics-opt` and `@frontend-ui`)
// ============================================================================

/// Complete analyzed match payload returned by the backend API.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MatchAnalysis {
    pub match_info: MatchInfo,
    pub players: Vec<PlayerStats>,
    pub aim_stats: Vec<PlayerAimStats>,
    pub rounds: Vec<RoundAnalysis>,
}

/// High-level match metadata and team scorelines.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MatchInfo {
    pub filename: String,
    pub map_name: String,
    pub total_rounds: u32,
    pub duration_seconds: f64,
    pub parse_time_ms: u64,
    pub file_size_bytes: u64,
    pub is_sample: bool,
    pub team_a: TeamSummary,
    pub team_b: TeamSummary,
}

/// Summary scoreline and starting side for one team.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TeamSummary {
    pub name: String,
    pub score: u32,
    pub first_half_score: u32,
    pub second_half_score: u32,
    pub starting_side: Side,
}

/// Per-player aggregated match statistics, HLTV-style rating, and round swing metrics.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlayerStats {
    pub steam_id: String,
    pub name: String,
    pub team: TeamId,
    pub kills: u32,
    pub deaths: u32,
    pub assists: u32,
    pub flash_assists: u32,
    pub headshots: u32,
    pub hs_percent: f64,
    pub damage: u32,
    pub adr: f64,
    pub utility_damage: u32,
    pub enemies_flashed: u32,
    pub kast_percent: f64,
    pub kpr: f64,
    pub dpr: f64,
    pub kd_ratio: f64,
    pub kd_diff: i32,
    pub rating: f64,
    pub rating_breakdown: RatingBreakdown,
    pub round_swing_percent: f64,
    pub ct_round_swing_percent: f64,
    pub t_round_swing_percent: f64,
    pub opening_kills: u32,
    pub opening_deaths: u32,
    pub trade_kills: u32,
    pub traded_deaths: u32,
    pub multi_kills: MultiKills,
    pub clutches: Clutches,
    pub clutch_wins: u32,
    pub ct_rating: f64,
    pub t_rating: f64,
    /// Full CT-side statistics computed strictly over rounds played as Counter-Terrorist.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ct_stats: Option<SidePlayerStats>,
    /// Full T-side statistics computed strictly over rounds played as Terrorist.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub t_stats: Option<SidePlayerStats>,
    pub round_swings: Vec<PlayerRoundSwing>,
}

/// Side-filtered (CT-only or T-only) player statistics over rounds played on that side.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SidePlayerStats {
    pub rounds_played: u32,
    pub kills: u32,
    pub deaths: u32,
    pub assists: u32,
    pub flash_assists: u32,
    pub headshots: u32,
    pub hs_percent: f64,
    pub damage: u32,
    pub adr: f64,
    pub utility_damage: u32,
    pub enemies_flashed: u32,
    pub kast_percent: f64,
    pub kpr: f64,
    pub dpr: f64,
    pub kd_ratio: f64,
    pub kd_diff: i32,
    pub rating: f64,
    pub rating_breakdown: RatingBreakdown,
    pub round_swing_percent: f64,
    pub opening_kills: u32,
    pub opening_deaths: u32,
    pub trade_kills: u32,
    pub traded_deaths: u32,
    pub multi_kills: MultiKills,
    pub clutches: Clutches,
    pub clutch_wins: u32,
}

/// Sub-ratings contributing to a player's composite rating.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RatingBreakdown {
    pub kills_rating: f64,
    pub damage_rating: f64,
    pub survival_rating: f64,
    pub kast_rating: f64,
    pub multi_kill_rating: f64,
    pub round_swing_rating: f64,
}

/// Multi-kill round counts (2K through 5K / Ace).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MultiKills {
    pub k2: u32,
    pub k3: u32,
    pub k4: u32,
    pub k5: u32,
}

/// 1vX clutch win counts and total clutch attempts.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Clutches {
    pub v1: u32,
    pub v2: u32,
    pub v3: u32,
    pub v4: u32,
    pub v5: u32,
    pub attempts: u32,
}

/// Per-round impact summary for a single player.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlayerRoundSwing {
    pub round: u32,
    pub swing_percent: f64,
    pub kills: u32,
    pub died: bool,
    pub damage: u32,
    pub side: Side,
}

/// Per-round win-probability timeline, economy context, and impact events.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RoundAnalysis {
    pub round_number: u32,
    pub winner: TeamId,
    pub winner_side: Side,
    pub end_reason: String,
    pub score_a: u32,
    pub score_b: u32,
    pub ct_team: TeamId,
    pub t_team: TeamId,
    pub ct_equip_value: u32,
    pub t_equip_value: u32,
    pub buy_type_ct: String,
    pub buy_type_t: String,
    pub bomb_planted: bool,
    pub bomb_defused: bool,
    pub mvp_steam_id: Option<String>,
    pub mvp_name: Option<String>,
    pub mvp_swing_percent: f64,
    pub win_prob_timeline: Vec<WinProbPoint>,
    pub events: Vec<RoundSwingEvent>,
    /// Compact 2D positional & tactical replay timeline for this round.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replay: Option<RoundReplay>,
}

/// Bitmask flags packed into each [`ReplayFrame`] player tuple (`p[i][6]`).
pub const REPLAY_FLAG_ALIVE: i32 = 1 << 0;
pub const REPLAY_FLAG_HAS_BOMB: i32 = 1 << 1;
pub const REPLAY_FLAG_DEFUSING: i32 = 1 << 2;
pub const REPLAY_FLAG_SCOPED: i32 = 1 << 3;
pub const REPLAY_FLAG_FLASHED: i32 = 1 << 4;

/// Compact per-round 2D tactical replay payload rendered in the Rounds tab.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RoundReplay {
    /// Total replay timeline duration in seconds (freeze-end to round end).
    pub duration_seconds: f64,
    /// Ordered roster of players participating in this round (indexed `0..N`).
    pub players: Vec<ReplayPlayer>,
    /// Chronological position/status frames sampled at ~4 Hz.
    pub frames: Vec<ReplayFrame>,
    /// Bomb actions (pickup, drop, plant, defuse, explode) with world positions.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub bomb_events: Vec<ReplayBombAction>,
    /// Utility detonations & active windows (smokes, molotovs, HEs, flashes).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub utilities: Vec<ReplayUtility>,
    /// Spatial kill markers (attacker -> victim coordinates) for tracers & death icons.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub kills: Vec<ReplayKill>,
}

/// Static per-round player identity referenced by index inside [`ReplayFrame`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReplayPlayer {
    pub steam_id: String,
    pub name: String,
    pub side: Side,
}

/// Single sampled timestamp of player positions & status during a round.
///
/// Each element of `p` is a compact 7-tuple:
/// `[player_idx, x, y, z, yaw_deg, hp, flags]`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReplayFrame {
    /// Seconds elapsed since freeze-time ended.
    pub t: f64,
    /// Compact player states `[player_idx, x, y, z, yaw_deg, hp, flags]`.
    pub p: Vec<[i32; 7]>,
}

/// Bomb state transition rendered on the 2D radar.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReplayBombAction {
    pub t: f64,
    /// One of `"pickup"`, `"drop"`, `"plant"`, `"defuse"`, `"explode"`.
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub player_idx: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub x: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub y: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub z: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub site: Option<String>,
}

/// Tactical utility effect rendered on the 2D radar.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReplayUtility {
    /// One of `"smoke"`, `"molotov"`, `"he"`, `"flash"`.
    pub kind: String,
    pub start_t: f64,
    pub end_t: f64,
    pub x: i32,
    pub y: i32,
    pub z: i32,
}

/// Spatial kill marker connecting attacker and victim positions on the 2D radar.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReplayKill {
    pub t: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attacker_idx: Option<usize>,
    pub victim_idx: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ax: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ay: Option<i32>,
    pub vx: i32,
    pub vy: i32,
    pub weapon: String,
    pub headshot: bool,
}

/// Single point on a round's CT win-probability timeline.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WinProbPoint {
    pub time_seconds: f64,
    pub ct_win_prob: f64,
    pub label: String,
}

/// A round event annotated with before/after win probability and swing impact.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RoundSwingEvent {
    pub time_seconds: f64,
    pub event_type: String,
    pub actor_steam_id: Option<String>,
    pub actor_name: Option<String>,
    pub actor_side: Option<Side>,
    pub target_steam_id: Option<String>,
    pub target_name: Option<String>,
    pub target_side: Option<Side>,
    pub weapon: Option<String>,
    pub headshot: bool,
    pub is_opening: bool,
    pub is_trade: bool,
    pub ct_alive_before: u8,
    pub t_alive_before: u8,
    pub ct_win_prob_before: f64,
    pub ct_win_prob_after: f64,
    pub actor_swing_percent: f64,
    pub target_swing_percent: f64,
}

/// Per-player aim & mechanical accuracy telemetry aggregated across competitive rounds.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlayerAimStats {
    pub steam_id: String,
    pub name: String,
    pub team: TeamId,
    /// Total firearm shots fired during live competitive play (excludes knives & utility).
    pub shots_fired: u32,
    /// Firearm shots that landed enemy damage (unique firing ticks with enemy hit).
    pub shots_hit: u32,
    /// Overall shot accuracy percentage (`shots_hit / shots_fired * 100`).
    pub accuracy_percent: f64,
    /// Enemy-spotted combat shot accuracy percentage (excludes smoke spam, wallbang
    /// probes, and empty-angle prefires). `None` when spotting telemetry is unavailable.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spotted_accuracy_percent: Option<f64>,
    /// Total landed firearm hits on the head or neck hitgroup.
    pub head_hits: u32,
    /// Head accuracy percentage (`head_hits / total_body_hits * 100`).
    pub head_accuracy_percent: f64,
    /// Headshot kill percentage (`headshot_kills / total_kills * 100`).
    pub headshot_kill_percent: f64,
    /// Average Time to Damage in milliseconds (spotted-to-first-damage in an engagement,
    /// with extreme outliers filtered out). `None` when no qualifying engagements occurred.
    pub avg_time_to_damage_ms: Option<f64>,
    /// Average Time to Kill in milliseconds (spotted-to-fatal-kill in an engagement,
    /// with extreme outliers filtered out). `None` when no qualifying kills occurred.
    pub avg_time_to_kill_ms: Option<f64>,
    /// Percentage of firearm shots fired while properly counter-strafed (low horizontal speed
    /// within CS2's accurate movement threshold). `None` when velocity data is unavailable.
    pub counter_strafe_percent: Option<f64>,
    /// Percentage of engagement-opening / burst-opening shots that connect with an enemy.
    pub first_bullet_accuracy_percent: f64,
    /// Average effective enemy firearm damage dealt per shot fired.
    pub avg_damage_per_shot: f64,
    /// Landed firearm hit counts broken down by body region.
    pub hitgroups: HitgroupBreakdown,
}

/// Landed firearm hit counts broken down by body region.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HitgroupBreakdown {
    pub head: u32,
    pub chest: u32,
    pub stomach: u32,
    pub arms: u32,
    pub legs: u32,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn api_types_serialize_with_exact_camel_case_contract() {
        let analysis = MatchAnalysis {
            match_info: MatchInfo {
                filename: "mirage.dem".into(),
                map_name: "de_mirage".into(),
                total_rounds: 24,
                duration_seconds: 2150.5,
                parse_time_ms: 420,
                file_size_bytes: 120_000_000,
                is_sample: false,
                team_a: TeamSummary {
                    name: "Team A".into(),
                    score: 13,
                    first_half_score: 7,
                    second_half_score: 6,
                    starting_side: Side::Ct,
                },
                team_b: TeamSummary {
                    name: "Team B".into(),
                    score: 11,
                    first_half_score: 5,
                    second_half_score: 6,
                    starting_side: Side::T,
                },
            },
            players: vec![PlayerStats {
                steam_id: "76561198000000001".into(),
                name: "s1mple".into(),
                team: TeamId::A,
                kills: 25,
                deaths: 14,
                assists: 4,
                flash_assists: 2,
                headshots: 13,
                hs_percent: 52.0,
                damage: 2400,
                adr: 100.0,
                utility_damage: 180,
                enemies_flashed: 9,
                kast_percent: 79.2,
                kpr: 1.04,
                dpr: 0.58,
                kd_ratio: 1.79,
                kd_diff: 11,
                rating: 1.42,
                rating_breakdown: RatingBreakdown {
                    kills_rating: 1.35,
                    damage_rating: 1.40,
                    survival_rating: 1.25,
                    kast_rating: 1.30,
                    multi_kill_rating: 1.45,
                    round_swing_rating: 1.50,
                },
                round_swing_percent: 4.8,
                ct_round_swing_percent: 5.2,
                t_round_swing_percent: 4.4,
                opening_kills: 5,
                opening_deaths: 2,
                trade_kills: 3,
                traded_deaths: 2,
                multi_kills: MultiKills {
                    k2: 4,
                    k3: 2,
                    k4: 0,
                    k5: 0,
                },
                clutches: Clutches {
                    v1: 1,
                    v2: 1,
                    v3: 0,
                    v4: 0,
                    v5: 0,
                    attempts: 3,
                },
                clutch_wins: 2,
                ct_rating: 1.48,
                t_rating: 1.36,
                ct_stats: Some(SidePlayerStats {
                    rounds_played: 12,
                    kills: 14,
                    deaths: 7,
                    assists: 2,
                    flash_assists: 1,
                    headshots: 7,
                    hs_percent: 50.0,
                    damage: 1320,
                    adr: 110.0,
                    utility_damage: 100,
                    enemies_flashed: 5,
                    kast_percent: 83.33,
                    kpr: 1.17,
                    dpr: 0.58,
                    kd_ratio: 2.0,
                    kd_diff: 7,
                    rating: 1.48,
                    rating_breakdown: RatingBreakdown {
                        kills_rating: 1.45,
                        damage_rating: 1.50,
                        survival_rating: 1.30,
                        kast_rating: 1.35,
                        multi_kill_rating: 1.50,
                        round_swing_rating: 1.55,
                    },
                    round_swing_percent: 5.2,
                    opening_kills: 3,
                    opening_deaths: 1,
                    trade_kills: 2,
                    traded_deaths: 1,
                    multi_kills: MultiKills {
                        k2: 2,
                        k3: 1,
                        k4: 0,
                        k5: 0,
                    },
                    clutches: Clutches {
                        v1: 1,
                        v2: 0,
                        v3: 0,
                        v4: 0,
                        v5: 0,
                        attempts: 1,
                    },
                    clutch_wins: 1,
                }),
                t_stats: Some(SidePlayerStats {
                    rounds_played: 12,
                    kills: 11,
                    deaths: 7,
                    assists: 2,
                    flash_assists: 1,
                    headshots: 6,
                    hs_percent: 54.55,
                    damage: 1080,
                    adr: 90.0,
                    utility_damage: 80,
                    enemies_flashed: 4,
                    kast_percent: 75.0,
                    kpr: 0.92,
                    dpr: 0.58,
                    kd_ratio: 1.57,
                    kd_diff: 4,
                    rating: 1.36,
                    rating_breakdown: RatingBreakdown {
                        kills_rating: 1.25,
                        damage_rating: 1.30,
                        survival_rating: 1.20,
                        kast_rating: 1.25,
                        multi_kill_rating: 1.40,
                        round_swing_rating: 1.45,
                    },
                    round_swing_percent: 4.4,
                    opening_kills: 2,
                    opening_deaths: 1,
                    trade_kills: 1,
                    traded_deaths: 1,
                    multi_kills: MultiKills {
                        k2: 2,
                        k3: 1,
                        k4: 0,
                        k5: 0,
                    },
                    clutches: Clutches {
                        v1: 0,
                        v2: 1,
                        v3: 0,
                        v4: 0,
                        v5: 0,
                        attempts: 2,
                    },
                    clutch_wins: 1,
                }),
                round_swings: vec![PlayerRoundSwing {
                    round: 1,
                    swing_percent: 18.5,
                    kills: 2,
                    died: false,
                    damage: 190,
                    side: Side::Ct,
                }],
            }],
            aim_stats: vec![PlayerAimStats {
                steam_id: "76561198000000001".into(),
                name: "s1mple".into(),
                team: TeamId::A,
                shots_fired: 320,
                shots_hit: 96,
                accuracy_percent: 30.0,
                spotted_accuracy_percent: Some(38.4),
                head_hits: 31,
                head_accuracy_percent: 32.3,
                headshot_kill_percent: 52.0,
                avg_time_to_damage_ms: Some(512.4),
                avg_time_to_kill_ms: Some(718.5),
                counter_strafe_percent: Some(84.5),
                first_bullet_accuracy_percent: 38.2,
                avg_damage_per_shot: 6.9,
                hitgroups: HitgroupBreakdown {
                    head: 31,
                    chest: 34,
                    stomach: 18,
                    arms: 9,
                    legs: 4,
                },
            }],
            rounds: vec![RoundAnalysis {
                round_number: 1,
                winner: TeamId::A,
                winner_side: Side::Ct,
                end_reason: "Elimination".into(),
                score_a: 1,
                score_b: 0,
                ct_team: TeamId::A,
                t_team: TeamId::B,
                ct_equip_value: 4300,
                t_equip_value: 4100,
                buy_type_ct: "Pistol".into(),
                buy_type_t: "Pistol".into(),
                bomb_planted: false,
                bomb_defused: false,
                mvp_steam_id: Some("76561198000000001".into()),
                mvp_name: Some("s1mple".into()),
                mvp_swing_percent: 18.5,
                win_prob_timeline: vec![WinProbPoint {
                    time_seconds: 0.0,
                    ct_win_prob: 0.5,
                    label: "Round Start".into(),
                }],
                events: vec![RoundSwingEvent {
                    time_seconds: 12.4,
                    event_type: "kill".into(),
                    actor_steam_id: Some("76561198000000001".into()),
                    actor_name: Some("s1mple".into()),
                    actor_side: Some(Side::Ct),
                    target_steam_id: Some("76561198000000002".into()),
                    target_name: Some("zywoo".into()),
                    target_side: Some(Side::T),
                    weapon: Some("usp_silencer".into()),
                    headshot: true,
                    is_opening: true,
                    is_trade: false,
                    ct_alive_before: 5,
                    t_alive_before: 5,
                    ct_win_prob_before: 0.50,
                    ct_win_prob_after: 0.68,
                    actor_swing_percent: 18.0,
                    target_swing_percent: -18.0,
                }],
                replay: Some(RoundReplay {
                    duration_seconds: 24.5,
                    players: vec![ReplayPlayer {
                        steam_id: "76561198000000001".into(),
                        name: "s1mple".into(),
                        side: Side::Ct,
                    }],
                    frames: vec![ReplayFrame {
                        t: 0.0,
                        p: vec![[0, -1200, 420, -168, 90, 100, REPLAY_FLAG_ALIVE]],
                    }],
                    bomb_events: vec![],
                    utilities: vec![],
                    kills: vec![],
                }),
            }],
        };

        let mut value = serde_json::to_value(&analysis).expect("serialize MatchAnalysis");
        assert!(value["matchInfo"].get("tickrate").is_none());
        assert!(value.get("highlights").is_none());
        assert_eq!(value["matchInfo"]["teamA"]["startingSide"], "CT");
        assert_eq!(value["matchInfo"]["teamB"]["startingSide"], "T");
        assert_eq!(value["players"][0]["team"], "A");
        assert_eq!(value["players"][0]["roundSwingPercent"], 4.8);
        assert_eq!(value["players"][0]["ratingBreakdown"]["roundSwingRating"], 1.5);
        assert_eq!(value["players"][0]["ctStats"]["roundsPlayed"], 12);
        assert_eq!(value["players"][0]["ctStats"]["adr"], 110.0);
        assert_eq!(value["players"][0]["tStats"]["kills"], 11);
        assert_eq!(value["aimStats"][0]["steamId"], "76561198000000001");
        assert_eq!(value["aimStats"][0]["shotsFired"], 320);
        assert_eq!(value["aimStats"][0]["shotsHit"], 96);
        assert_eq!(value["aimStats"][0]["accuracyPercent"], 30.0);
        assert_eq!(value["aimStats"][0]["spottedAccuracyPercent"], 38.4);
        assert_eq!(value["aimStats"][0]["headHits"], 31);
        assert_eq!(value["aimStats"][0]["headAccuracyPercent"], 32.3);
        assert_eq!(value["aimStats"][0]["headshotKillPercent"], 52.0);
        assert_eq!(value["aimStats"][0]["avgTimeToDamageMs"], 512.4);
        assert_eq!(value["aimStats"][0]["avgTimeToKillMs"], 718.5);
        assert_eq!(value["aimStats"][0]["counterStrafePercent"], 84.5);
        assert_eq!(value["aimStats"][0]["firstBulletAccuracyPercent"], 38.2);
        assert_eq!(value["aimStats"][0]["avgDamagePerShot"], 6.9);
        assert_eq!(value["aimStats"][0]["hitgroups"]["head"], 31);
        assert_eq!(value["aimStats"][0]["hitgroups"]["chest"], 34);
        assert_eq!(value["aimStats"][0]["hitgroups"]["stomach"], 18);
        assert_eq!(value["aimStats"][0]["hitgroups"]["arms"], 9);
        assert_eq!(value["aimStats"][0]["hitgroups"]["legs"], 4);
        assert_eq!(value["rounds"][0]["winner"], "A");
        assert_eq!(value["rounds"][0]["winnerSide"], "CT");
        assert_eq!(value["rounds"][0]["buyTypeCt"], "Pistol");
        assert_eq!(value["rounds"][0]["buyTypeT"], "Pistol");
        assert_eq!(value["rounds"][0]["events"][0]["ctWinProbAfter"], 0.68);

        let roundtrip: MatchAnalysis =
            serde_json::from_value(value.clone()).expect("deserialize MatchAnalysis");
        assert_eq!(roundtrip, analysis);

        // Legacy stored JSON without ctStats/tStats or spottedAccuracyPercent must deserialize cleanly with None.
        let p_obj = value["players"][0].as_object_mut().unwrap();
        p_obj.remove("ctStats");
        p_obj.remove("tStats");
        let aim_obj = value["aimStats"][0].as_object_mut().unwrap();
        aim_obj.remove("spottedAccuracyPercent");
        let legacy: MatchAnalysis =
            serde_json::from_value(value).expect("deserialize legacy MatchAnalysis");
        assert!(legacy.players[0].ct_stats.is_none());
        assert!(legacy.players[0].t_stats.is_none());
        assert!(legacy.aim_stats[0].spotted_accuracy_percent.is_none());

        // When spotted_accuracy_percent is None, serialization omits spottedAccuracyPercent.
        let legacy_val = serde_json::to_value(&legacy).expect("serialize legacy MatchAnalysis");
        assert!(legacy_val["aimStats"][0].get("spottedAccuracyPercent").is_none());
    }
}
