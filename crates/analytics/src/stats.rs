//! Core CS2 match analytics and Round Swing simulation engine.

use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};

use cs2_core::{
    BiggestSwingRound, BombEventType, Clutches, MatchAnalysis, MatchHighlights, MatchInfo,
    MultiKills, ParsedBombEvent, ParsedKill, ParsedMatch, ParsedRound, PlayerHighlight,
    PlayerRoundSwing, PlayerStats, RoundAnalysis, RoundEndReason, RoundSwingEvent, Side, TeamId,
    TeamSummary, WinProbPoint,
};

use crate::rating::{compute_rating, round2, round4, MultiKillsRef, RatingInput};
use crate::win_prob::{classify_buy_type, compute_econ_diff_ratio, ct_win_prob};

/// Standard HLTV trade window in seconds.
const TRADE_WINDOW_SECONDS: f64 = 5.0;

/// Fraction of positive kill swing awarded to the killer when an assister is present.
const KILLER_ASSISTED_SWING_SHARE: f64 = 0.80;

/// Fraction of positive kill swing awarded to an enemy assister / flash assister.
const ASSISTER_SWING_SHARE: f64 = 0.20;

/// Side-specific accumulator used to compute CT and T ratings cleanly.
#[derive(Debug, Default, Clone)]
struct SideAccum {
    rounds: u32,
    kills: u32,
    deaths: u32,
    damage: u32,
    kast_rounds: u32,
    multi_kills: MultiKills,
    swing_sum: f64,
}

/// Full per-player match accumulator.
#[derive(Debug, Clone)]
struct PlayerAccum {
    steam_id: String,
    name: String,
    team: TeamId,
    rounds_played: u32,
    kills: u32,
    deaths: u32,
    assists: u32,
    flash_assists: u32,
    headshots: u32,
    damage: u32,
    utility_damage: u32,
    enemies_flashed: u32,
    kast_rounds: u32,
    opening_kills: u32,
    opening_deaths: u32,
    trade_kills: u32,
    traded_deaths: u32,
    multi_kills: MultiKills,
    clutches: Clutches,
    swing_sum: f64,
    ct: SideAccum,
    t: SideAccum,
    round_swings: Vec<PlayerRoundSwing>,
}

impl PlayerAccum {
    fn new(steam_id: String, name: String, team: TeamId) -> Self {
        Self {
            steam_id,
            name,
            team,
            rounds_played: 0,
            kills: 0,
            deaths: 0,
            assists: 0,
            flash_assists: 0,
            headshots: 0,
            damage: 0,
            utility_damage: 0,
            enemies_flashed: 0,
            kast_rounds: 0,
            opening_kills: 0,
            opening_deaths: 0,
            trade_kills: 0,
            traded_deaths: 0,
            multi_kills: MultiKills::default(),
            clutches: Clutches::default(),
            swing_sum: 0.0,
            ct: SideAccum::default(),
            t: SideAccum::default(),
            round_swings: Vec::new(),
        }
    }

    fn side_mut(&mut self, side: Side) -> &mut SideAccum {
        match side {
            Side::Ct => &mut self.ct,
            Side::T => &mut self.t,
        }
    }
}

/// Per-player temporary state within a single round.
#[derive(Debug, Default, Clone)]
struct RoundPlayerState {
    kills: u32,
    died: bool,
    had_assist: bool,
    was_traded: bool,
    damage: u32,
    swing: f64,
    got_opening: bool,
    planted_bomb: bool,
    defused_bomb: bool,
    clutch_won_vs: Option<u8>,
}

/// Chronological round event used to merge kills and bomb state transitions.
enum ChronoEvent<'a> {
    Kill(&'a ParsedKill),
    Bomb(&'a ParsedBombEvent),
}

impl<'a> ChronoEvent<'a> {
    fn sort_key(&self) -> (i32, i64, u8) {
        match self {
            ChronoEvent::Kill(k) => (k.tick, (k.time_seconds * 1000.0).round() as i64, 0),
            ChronoEvent::Bomb(b) => (b.tick, (b.time_seconds * 1000.0).round() as i64, 1),
        }
    }
}

/// Tracked death for 5-second trade detection.
struct RecentDeath {
    time_seconds: f64,
    victim_id: String,
    killer_id: String,
    victim_side: Side,
    traded: bool,
}

/// Returns `true` if the weapon name corresponds to CS2 utility / grenade damage.
pub fn is_utility_weapon(weapon: &str) -> bool {
    let w = weapon.to_ascii_lowercase();
    w.contains("hegrenade")
        || w.contains("inferno")
        || w.contains("molotov")
        || w.contains("incgrenade")
        || w.contains("flashbang")
        || w.contains("smokegrenade")
        || w.contains("decoy")
}

/// Analyzes a normalized [`ParsedMatch`] into full CS2 telemetry, Round Swing
/// timelines, HLTV-style ratings, and match highlights.
pub fn analyze_match(parsed: &ParsedMatch) -> MatchAnalysis {
    let mut player_map: HashMap<String, PlayerAccum> = HashMap::new();
    for p in &parsed.players {
        player_map
            .entry(p.steam_id.clone())
            .or_insert_with(|| PlayerAccum::new(p.steam_id.clone(), p.name.clone(), p.team));
    }

    // Ensure any player referenced in round events also exists in `player_map`
    // (guards against partial rosters in messy real demos).
    for round in &parsed.rounds {
        ensure_round_players_registered(round, &mut player_map);
    }

    let first_half_cutoff = detect_first_half_cutoff(&parsed.rounds);

    let mut score_a: u32 = 0;
    let mut score_b: u32 = 0;
    let mut first_half_a: u32 = 0;
    let mut second_half_a: u32 = 0;
    let mut first_half_b: u32 = 0;
    let mut second_half_b: u32 = 0;

    let mut analyzed_rounds = Vec::with_capacity(parsed.rounds.len());
    let mut best_single_round: Option<BiggestSwingRound> = None;

    for round in &parsed.rounds {
        match round.winner {
            TeamId::A => {
                score_a += 1;
                if round.round_number <= first_half_cutoff {
                    first_half_a += 1;
                } else {
                    second_half_a += 1;
                }
            }
            TeamId::B => {
                score_b += 1;
                if round.round_number <= first_half_cutoff {
                    first_half_b += 1;
                } else {
                    second_half_b += 1;
                }
            }
        }

        let (round_analysis, round_highlight) =
            analyze_round(round, score_a, score_b, &mut player_map);
        analyzed_rounds.push(round_analysis);

        if let Some(cand) = round_highlight {
            let replace = match &best_single_round {
                None => true,
                Some(prev) => cand.swing_percent > prev.swing_percent,
            };
            if replace {
                best_single_round = Some(cand);
            }
        }
    }

    let mut players: Vec<PlayerStats> = player_map
        .into_values()
        .map(finalize_player_stats)
        .collect();

    // Sort by composite rating descending, then round swing, kills, name.
    players.sort_by(|a, b| {
        cmp_f64_desc(a.rating, b.rating)
            .then_with(|| cmp_f64_desc(a.round_swing_percent, b.round_swing_percent))
            .then_with(|| b.kills.cmp(&a.kills))
            .then_with(|| a.name.cmp(&b.name))
    });

    let highlights = build_highlights(&players, best_single_round);

    let match_info = MatchInfo {
        filename: parsed.filename.clone(),
        map_name: parsed.map_name.clone(),
        tickrate: parsed.tickrate,
        total_rounds: parsed.rounds.len() as u32,
        duration_seconds: round2(parsed.duration_seconds),
        parse_time_ms: parsed.parse_time_ms,
        file_size_bytes: parsed.file_size_bytes,
        is_sample: false,
        team_a: TeamSummary {
            name: parsed.team_a_name.clone(),
            score: score_a,
            first_half_score: first_half_a,
            second_half_score: second_half_a,
            starting_side: parsed.team_a_starting_side,
        },
        team_b: TeamSummary {
            name: parsed.team_b_name.clone(),
            score: score_b,
            first_half_score: first_half_b,
            second_half_score: second_half_b,
            starting_side: parsed.team_a_starting_side.opposite(),
        },
    };

    MatchAnalysis {
        match_info,
        players,
        rounds: analyzed_rounds,
        highlights,
    }
}

fn detect_first_half_cutoff(rounds: &[ParsedRound]) -> u32 {
    if let Some(first) = rounds.first() {
        for pair in rounds.windows(2) {
            if pair[1].ct_team != first.ct_team {
                return pair[0].round_number;
            }
        }
    }
    12
}

fn team_for_side(round: &ParsedRound, side: Side) -> TeamId {
    match side {
        Side::Ct => round.ct_team,
        Side::T => round.t_team,
    }
}

fn side_for_team(round: &ParsedRound, team: TeamId) -> Side {
    if team == round.ct_team {
        Side::Ct
    } else {
        Side::T
    }
}

fn ensure_round_players_registered(
    round: &ParsedRound,
    players: &mut HashMap<String, PlayerAccum>,
) {
    let mut register = |steam_id: &str, side: Side| {
        if steam_id.is_empty() {
            return;
        }
        players.entry(steam_id.to_string()).or_insert_with(|| {
            let short_id = if steam_id.len() > 6 {
                &steam_id[steam_id.len() - 6..]
            } else {
                steam_id
            };
            PlayerAccum::new(
                steam_id.to_string(),
                format!("Player_{}", short_id),
                team_for_side(round, side),
            )
        });
    };

    for k in &round.kills {
        register(&k.victim_steam_id, k.victim_side);
        if let (Some(att), Some(side)) = (&k.attacker_steam_id, k.attacker_side) {
            register(att, side);
        }
        if let (Some(assister), Some(side)) = (&k.assister_steam_id, k.attacker_side) {
            register(assister, side);
        }
    }
    for d in &round.damages {
        register(&d.victim_steam_id, d.victim_side);
        if let (Some(att), Some(side)) = (&d.attacker_steam_id, d.attacker_side) {
            register(att, side);
        }
    }
    for f in &round.flashes {
        register(&f.attacker_steam_id, f.attacker_side);
        register(&f.victim_steam_id, f.victim_side);
    }
    for b in &round.bomb_events {
        if let Some(pid) = &b.player_steam_id {
            let side = match b.event_type {
                BombEventType::Planted | BombEventType::Exploded => Side::T,
                BombEventType::Defused => Side::Ct,
            };
            register(pid, side);
        }
    }
}

fn analyze_round(
    round: &ParsedRound,
    score_a: u32,
    score_b: u32,
    players: &mut HashMap<String, PlayerAccum>,
) -> (RoundAnalysis, Option<BiggestSwingRound>) {
    // Build initial alive rosters for CT and T sides.
    let mut ct_alive: HashSet<String> = HashSet::new();
    let mut t_alive: HashSet<String> = HashSet::new();
    let mut round_state: HashMap<String, RoundPlayerState> = HashMap::new();
    let mut name_lookup: HashMap<String, String> = HashMap::new();

    for (steam_id, acc) in players.iter() {
        name_lookup.insert(steam_id.clone(), acc.name.clone());
        let side = side_for_team(round, acc.team);
        match side {
            Side::Ct => {
                ct_alive.insert(steam_id.clone());
            }
            Side::T => {
                t_alive.insert(steam_id.clone());
            }
        }
        round_state.insert(steam_id.clone(), RoundPlayerState::default());
    }

    let econ_ratio = compute_econ_diff_ratio(round.ct_equip_value, round.t_equip_value);
    let mut bomb_planted = false;
    let mut bomb_defused = false;
    let mut current_ct_prob = ct_win_prob(
        ct_alive.len().min(5) as u8,
        t_alive.len().min(5) as u8,
        false,
        econ_ratio,
    );

    let mut win_prob_timeline = vec![WinProbPoint {
        time_seconds: 0.0,
        ct_win_prob: round4(current_ct_prob),
        label: "Round Start".to_string(),
    }];
    let mut swing_events: Vec<RoundSwingEvent> = Vec::new();

    // Merge kills and bomb events in strict chronological order.
    let mut chrono: Vec<ChronoEvent<'_>> =
        Vec::with_capacity(round.kills.len() + round.bomb_events.len());
    for k in &round.kills {
        chrono.push(ChronoEvent::Kill(k));
    }
    for b in &round.bomb_events {
        chrono.push(ChronoEvent::Bomb(b));
    }
    chrono.sort_by_key(|e| e.sort_key());

    let mut opening_recorded = false;
    let mut recent_deaths: Vec<RecentDeath> = Vec::new();
    let mut ct_clutch: Option<(String, u8)> = None;
    let mut t_clutch: Option<(String, u8)> = None;

    // Check if a round started in a 1vX state (rare, e.g. DC/small test roster).
    check_clutch_trigger(&ct_alive, &t_alive, &mut ct_clutch, &mut t_clutch);

    for ev in chrono {
        match ev {
            ChronoEvent::Kill(kill) => {
                // Skip duplicate death if victim already removed.
                let victim_was_alive = match kill.victim_side {
                    Side::Ct => ct_alive.contains(&kill.victim_steam_id),
                    Side::T => t_alive.contains(&kill.victim_steam_id),
                };
                if !victim_was_alive {
                    continue;
                }

                let ct_before = ct_alive.len().min(5) as u8;
                let t_before = t_alive.len().min(5) as u8;
                let p_before = current_ct_prob;

                // Remove victim from alive pool.
                match kill.victim_side {
                    Side::Ct => {
                        ct_alive.remove(&kill.victim_steam_id);
                    }
                    Side::T => {
                        t_alive.remove(&kill.victim_steam_id);
                    }
                }

                let p_after = ct_win_prob(
                    ct_alive.len().min(5) as u8,
                    t_alive.len().min(5) as u8,
                    bomb_planted,
                    econ_ratio,
                );
                current_ct_prob = p_after;

                // Raw win-probability delta in percentage points from CT perspective.
                let ct_delta_pct = (p_after - p_before) * 100.0;

                let attacker_id = kill.attacker_steam_id.as_deref().filter(|s| !s.is_empty());
                let is_suicide = attacker_id.is_none() || attacker_id == Some(kill.victim_steam_id.as_str());
                let is_teamkill = !is_suicide && kill.attacker_side == Some(kill.victim_side);
                let is_enemy_kill = !is_suicide && !is_teamkill;

                // Mark victim death.
                if let Some(st) = round_state.get_mut(&kill.victim_steam_id) {
                    st.died = true;
                }
                if let Some(acc) = players.get_mut(&kill.victim_steam_id) {
                    acc.deaths += 1;
                    acc.side_mut(kill.victim_side).deaths += 1;
                }

                let mut is_opening = false;
                let mut is_trade = false;
                let actor_swing_pct: f64;
                let target_swing_pct: f64;

                if is_enemy_kill {
                    let att_id = attacker_id.unwrap();
                    let att_side = kill.attacker_side.unwrap_or_else(|| kill.victim_side.opposite());

                    // Positive win-probability gain for attacker's team.
                    let team_gain_pct = match att_side {
                        Side::Ct => ct_delta_pct,
                        Side::T => -ct_delta_pct,
                    }
                    .max(0.0);

                    // Valid teammate assister check.
                    let valid_assister = kill.assister_steam_id.as_deref().filter(|aid| {
                        !aid.is_empty()
                            && *aid != att_id
                            && *aid != kill.victim_steam_id.as_str()
                            && players
                                .get(*aid)
                                .map(|p| side_for_team(round, p.team) == att_side)
                                .unwrap_or(true)
                    });

                    if let Some(assister_id) = valid_assister {
                        actor_swing_pct = team_gain_pct * KILLER_ASSISTED_SWING_SHARE;
                        let assister_swing = team_gain_pct * ASSISTER_SWING_SHARE;
                        if let Some(st) = round_state.get_mut(assister_id) {
                            st.swing += assister_swing;
                            st.had_assist = true;
                        }
                        if let Some(acc) = players.get_mut(assister_id) {
                            acc.assists += 1;
                            if kill.assisted_flash {
                                acc.flash_assists += 1;
                            }
                        }
                    } else {
                        actor_swing_pct = team_gain_pct;
                    }
                    target_swing_pct = -team_gain_pct;

                    // Opening kill / death detection (first enemy kill of the round).
                    if !opening_recorded {
                        opening_recorded = true;
                        is_opening = true;
                        if let Some(acc) = players.get_mut(att_id) {
                            acc.opening_kills += 1;
                        }
                        if let Some(acc) = players.get_mut(&kill.victim_steam_id) {
                            acc.opening_deaths += 1;
                        }
                        if let Some(st) = round_state.get_mut(att_id) {
                            st.got_opening = true;
                        }
                    }

                    // Trade kill / traded death detection within 5.0 seconds.
                    for prev in &mut recent_deaths {
                        let dt = kill.time_seconds - prev.time_seconds;
                        if prev.killer_id == kill.victim_steam_id
                            && prev.victim_side == att_side
                            && (0.0..=TRADE_WINDOW_SECONDS).contains(&dt)
                        {
                            is_trade = true;
                            if !prev.traded {
                                prev.traded = true;
                                if let Some(st) = round_state.get_mut(&prev.victim_id) {
                                    st.was_traded = true;
                                }
                                if let Some(acc) = players.get_mut(&prev.victim_id) {
                                    acc.traded_deaths += 1;
                                }
                            }
                        }
                    }
                    if is_trade {
                        if let Some(acc) = players.get_mut(att_id) {
                            acc.trade_kills += 1;
                        }
                    }

                    // Credit attacker kill & swing.
                    if let Some(st) = round_state.get_mut(att_id) {
                        st.kills += 1;
                        st.swing += actor_swing_pct;
                    }
                    if let Some(acc) = players.get_mut(att_id) {
                        acc.kills += 1;
                        if kill.headshot {
                            acc.headshots += 1;
                        }
                        acc.side_mut(att_side).kills += 1;
                    }
                    if let Some(st) = round_state.get_mut(&kill.victim_steam_id) {
                        st.swing += target_swing_pct;
                    }

                    recent_deaths.push(RecentDeath {
                        time_seconds: kill.time_seconds,
                        victim_id: kill.victim_steam_id.clone(),
                        killer_id: att_id.to_string(),
                        victim_side: kill.victim_side,
                        traded: false,
                    });
                } else if is_teamkill {
                    // Teamkill harms own team's win probability: assign negative swing to attacker.
                    let own_team_delta = match kill.victim_side {
                        Side::Ct => ct_delta_pct,
                        Side::T => -ct_delta_pct,
                    }
                    .min(0.0);
                    actor_swing_pct = own_team_delta;
                    target_swing_pct = 0.0;
                    if let Some(att_id) = attacker_id {
                        if let Some(st) = round_state.get_mut(att_id) {
                            st.swing += actor_swing_pct;
                        }
                    }
                } else {
                    // Suicide harms own team's win probability: assign negative swing to victim.
                    let own_team_delta = match kill.victim_side {
                        Side::Ct => ct_delta_pct,
                        Side::T => -ct_delta_pct,
                    }
                    .min(0.0);
                    actor_swing_pct = 0.0;
                    target_swing_pct = own_team_delta;
                    if let Some(st) = round_state.get_mut(&kill.victim_steam_id) {
                        st.swing += target_swing_pct;
                    }
                }

                let actor_name = attacker_id
                    .and_then(|id| name_lookup.get(id))
                    .cloned();
                let target_name = name_lookup.get(&kill.victim_steam_id).cloned();

                let label = match (&actor_name, &target_name) {
                    (Some(a), Some(v)) if is_enemy_kill => {
                        format!("{} killed {} ({})", a, v, kill.weapon)
                    }
                    (Some(a), Some(v)) if is_teamkill => {
                        format!("{} teamkilled {}", a, v)
                    }
                    (_, Some(v)) => format!("{} died", v),
                    _ => "Kill".to_string(),
                };

                win_prob_timeline.push(WinProbPoint {
                    time_seconds: round2(kill.time_seconds),
                    ct_win_prob: round4(p_after),
                    label,
                });

                swing_events.push(RoundSwingEvent {
                    time_seconds: round2(kill.time_seconds),
                    event_type: if is_teamkill {
                        "teamkill".to_string()
                    } else if is_suicide {
                        "suicide".to_string()
                    } else {
                        "kill".to_string()
                    },
                    actor_steam_id: attacker_id.map(str::to_string),
                    actor_name,
                    actor_side: kill.attacker_side,
                    target_steam_id: Some(kill.victim_steam_id.clone()),
                    target_name,
                    target_side: Some(kill.victim_side),
                    weapon: Some(kill.weapon.clone()),
                    headshot: kill.headshot,
                    is_opening,
                    is_trade,
                    ct_alive_before: ct_before,
                    t_alive_before: t_before,
                    ct_win_prob_before: round4(p_before),
                    ct_win_prob_after: round4(p_after),
                    actor_swing_percent: round2(actor_swing_pct),
                    target_swing_percent: round2(target_swing_pct),
                });

                // Check for 1vX clutch initiation after the alive state changes.
                check_clutch_trigger(&ct_alive, &t_alive, &mut ct_clutch, &mut t_clutch);
            }
            ChronoEvent::Bomb(bomb) => {
                let ct_before = ct_alive.len().min(5) as u8;
                let t_before = t_alive.len().min(5) as u8;
                let p_before = current_ct_prob;

                match bomb.event_type {
                    BombEventType::Planted => {
                        if bomb_planted {
                            continue;
                        }
                        bomb_planted = true;
                        let p_after = ct_win_prob(ct_before, t_before, true, econ_ratio);
                        current_ct_prob = p_after;

                        let t_gain_pct = ((p_before - p_after) * 100.0).max(0.0);
                        if let Some(pid) = bomb.player_steam_id.as_deref() {
                            if let Some(st) = round_state.get_mut(pid) {
                                st.swing += t_gain_pct;
                                st.planted_bomb = true;
                            }
                        }

                        let actor_name = bomb
                            .player_steam_id
                            .as_deref()
                            .and_then(|id| name_lookup.get(id))
                            .cloned();
                        let label = match (&actor_name, &bomb.site) {
                            (Some(n), Some(site)) => format!("{} planted C4 ({})", n, site),
                            (Some(n), None) => format!("{} planted C4", n),
                            (None, Some(site)) => format!("Bomb Planted ({})", site),
                            (None, None) => "Bomb Planted".to_string(),
                        };

                        win_prob_timeline.push(WinProbPoint {
                            time_seconds: round2(bomb.time_seconds),
                            ct_win_prob: round4(p_after),
                            label,
                        });
                        swing_events.push(RoundSwingEvent {
                            time_seconds: round2(bomb.time_seconds),
                            event_type: "bomb_planted".to_string(),
                            actor_steam_id: bomb.player_steam_id.clone(),
                            actor_name,
                            actor_side: Some(Side::T),
                            target_steam_id: None,
                            target_name: None,
                            target_side: None,
                            weapon: Some("c4".to_string()),
                            headshot: false,
                            is_opening: false,
                            is_trade: false,
                            ct_alive_before: ct_before,
                            t_alive_before: t_before,
                            ct_win_prob_before: round4(p_before),
                            ct_win_prob_after: round4(p_after),
                            actor_swing_percent: round2(t_gain_pct),
                            target_swing_percent: 0.0,
                        });
                    }
                    BombEventType::Defused => {
                        bomb_defused = true;
                        let p_after = 1.0;
                        current_ct_prob = p_after;

                        let ct_gain_pct = ((p_after - p_before) * 100.0).max(0.0);
                        if let Some(pid) = bomb.player_steam_id.as_deref() {
                            if let Some(st) = round_state.get_mut(pid) {
                                st.swing += ct_gain_pct;
                                st.defused_bomb = true;
                            }
                        }

                        let actor_name = bomb
                            .player_steam_id
                            .as_deref()
                            .and_then(|id| name_lookup.get(id))
                            .cloned();
                        let label = match &actor_name {
                            Some(n) => format!("{} defused C4", n),
                            None => "Bomb Defused".to_string(),
                        };

                        win_prob_timeline.push(WinProbPoint {
                            time_seconds: round2(bomb.time_seconds),
                            ct_win_prob: 1.0,
                            label,
                        });
                        swing_events.push(RoundSwingEvent {
                            time_seconds: round2(bomb.time_seconds),
                            event_type: "bomb_defused".to_string(),
                            actor_steam_id: bomb.player_steam_id.clone(),
                            actor_name,
                            actor_side: Some(Side::Ct),
                            target_steam_id: None,
                            target_name: None,
                            target_side: None,
                            weapon: Some("defuser".to_string()),
                            headshot: false,
                            is_opening: false,
                            is_trade: false,
                            ct_alive_before: ct_before,
                            t_alive_before: t_before,
                            ct_win_prob_before: round4(p_before),
                            ct_win_prob_after: 1.0,
                            actor_swing_percent: round2(ct_gain_pct),
                            target_swing_percent: 0.0,
                        });
                    }
                    BombEventType::Exploded => {
                        let p_after = 0.0;
                        current_ct_prob = p_after;

                        win_prob_timeline.push(WinProbPoint {
                            time_seconds: round2(bomb.time_seconds),
                            ct_win_prob: 0.0,
                            label: "Bomb Exploded".to_string(),
                        });
                        swing_events.push(RoundSwingEvent {
                            time_seconds: round2(bomb.time_seconds),
                            event_type: "bomb_exploded".to_string(),
                            actor_steam_id: bomb.player_steam_id.clone(),
                            actor_name: bomb
                                .player_steam_id
                                .as_deref()
                                .and_then(|id| name_lookup.get(id))
                                .cloned(),
                            actor_side: Some(Side::T),
                            target_steam_id: None,
                            target_name: None,
                            target_side: None,
                            weapon: Some("c4".to_string()),
                            headshot: false,
                            is_opening: false,
                            is_trade: false,
                            ct_alive_before: ct_before,
                            t_alive_before: t_before,
                            ct_win_prob_before: round4(p_before),
                            ct_win_prob_after: 0.0,
                            actor_swing_percent: 0.0,
                            target_swing_percent: 0.0,
                        });
                    }
                }
            }
        }
    }

    // Resolve round end onto the win probability timeline.
    let final_ct_prob = match round.winner_side {
        Side::Ct => 1.0,
        Side::T => 0.0,
    };

    // If CTs won by running out the clock while Ts were still alive, share the
    // remaining win-probability gain among surviving CTs who held the sites.
    if round.end_reason == RoundEndReason::TimeRanOut
        && round.winner_side == Side::Ct
        && current_ct_prob < 1.0
        && !ct_alive.is_empty()
    {
        let remaining_pct = (1.0 - current_ct_prob) * 100.0;
        let per_survivor = remaining_pct / ct_alive.len() as f64;
        for pid in &ct_alive {
            if let Some(st) = round_state.get_mut(pid) {
                st.swing += per_survivor;
            }
        }
    }

    let last_time = win_prob_timeline
        .last()
        .map(|p| p.time_seconds)
        .unwrap_or(0.0);
    let last_prob = win_prob_timeline
        .last()
        .map(|p| p.ct_win_prob)
        .unwrap_or(current_ct_prob);
    if (last_prob - final_ct_prob).abs() > 1e-4 || win_prob_timeline.len() == 1 {
        let end_label = match (round.winner_side, round.end_reason) {
            (Side::Ct, RoundEndReason::TimeRanOut) => "Time Ran Out (CT Win)",
            (Side::Ct, RoundEndReason::BombDefused) => "Bomb Defused (CT Win)",
            (Side::T, RoundEndReason::BombExploded) => "Bomb Exploded (T Win)",
            (Side::Ct, _) => "CT Win",
            (Side::T, _) => "T Win",
        };
        win_prob_timeline.push(WinProbPoint {
            time_seconds: round2(round.duration_seconds.max(last_time)),
            ct_win_prob: final_ct_prob,
            label: end_label.to_string(),
        });
    }

    // Aggregate enemy damage (capped to each victim's 100 HP pool per round) & utility damage.
    let mut victim_hp: HashMap<String, i32> = HashMap::new();
    let mut sorted_damages: Vec<_> = round.damages.iter().collect();
    sorted_damages.sort_by_key(|d| d.tick);

    for dmg in sorted_damages {
        let Some(att_id) = dmg.attacker_steam_id.as_deref().filter(|s| !s.is_empty()) else {
            continue;
        };
        if att_id == dmg.victim_steam_id || dmg.attacker_side == Some(dmg.victim_side) {
            continue;
        }
        if dmg.dmg_health <= 0 {
            continue;
        }
        let hp = victim_hp.entry(dmg.victim_steam_id.clone()).or_insert(100);
        let effective = dmg.dmg_health.min(*hp).max(0);
        *hp -= effective;
        if effective == 0 {
            continue;
        }
        let eff_u32 = effective as u32;
        if let Some(st) = round_state.get_mut(att_id) {
            st.damage += eff_u32;
        }
        if let Some(acc) = players.get_mut(att_id) {
            acc.damage += eff_u32;
            let side = dmg.attacker_side.unwrap_or_else(|| side_for_team(round, acc.team));
            acc.side_mut(side).damage += eff_u32;
            if is_utility_weapon(&dmg.weapon) {
                acc.utility_damage += eff_u32;
            }
        }
    }

    // Aggregate enemy flashbang blinds (>= 1.0s).
    for flash in &round.flashes {
        if flash.attacker_side != flash.victim_side
            && flash.attacker_steam_id != flash.victim_steam_id
            && flash.blind_duration >= 1.0
        {
            if let Some(acc) = players.get_mut(&flash.attacker_steam_id) {
                acc.enemies_flashed += 1;
            }
        }
    }

    // Resolve clutches for CT and T sides.
    resolve_clutch(ct_clutch, Side::Ct, round.winner_side, players, &mut round_state);
    resolve_clutch(t_clutch, Side::T, round.winner_side, players, &mut round_state);

    // Commit per-round KAST, multi-kills, swings, and identify Round MVP & top single-round swing.
    let mut mvp: Option<(String, String, f64, u32, u32)> = None;
    let mut round_best_swing: Option<BiggestSwingRound> = None;

    for (steam_id, st) in &round_state {
        let Some(acc) = players.get_mut(steam_id) else {
            continue;
        };
        let side = side_for_team(round, acc.team);
        let survived = !st.died;
        let kast = st.kills > 0 || st.had_assist || survived || st.was_traded;

        acc.rounds_played += 1;
        acc.swing_sum += st.swing;
        if kast {
            acc.kast_rounds += 1;
        }

        record_multi_kill(&mut acc.multi_kills, st.kills);

        {
            let side_acc = acc.side_mut(side);
            side_acc.rounds += 1;
            side_acc.swing_sum += st.swing;
            if kast {
                side_acc.kast_rounds += 1;
            }
            record_multi_kill(&mut side_acc.multi_kills, st.kills);
        }

        acc.round_swings.push(PlayerRoundSwing {
            round: round.round_number,
            swing_percent: round2(st.swing),
            kills: st.kills,
            died: st.died,
            damage: st.damage,
            side,
        });

        // Round MVP: highest round swing on the winning team.
        if acc.team == round.winner {
            let is_better = match &mvp {
                None => true,
                Some((_, _, best_sw, best_k, best_d)) => {
                    st.swing > *best_sw + 1e-9
                        || ((st.swing - *best_sw).abs() <= 1e-9
                            && (st.kills, st.damage) > (*best_k, *best_d))
                }
            };
            if is_better {
                mvp = Some((
                    steam_id.clone(),
                    acc.name.clone(),
                    st.swing,
                    st.kills,
                    st.damage,
                ));
            }
        }

        // Track candidate for match-wide BiggestSwingRound.
        if st.swing > 0.0 {
            let candidate_swing = round2(st.swing);
            let replace = match &round_best_swing {
                None => true,
                Some(prev) => candidate_swing > prev.swing_percent,
            };
            if replace {
                round_best_swing = Some(BiggestSwingRound {
                    round_number: round.round_number,
                    player_name: acc.name.clone(),
                    steam_id: steam_id.clone(),
                    swing_percent: candidate_swing,
                    summary: format_round_swing_summary(st, side),
                });
            }
        }
    }

    let (mvp_steam_id, mvp_name, mvp_swing_percent) = match mvp {
        Some((id, name, swing, _, _)) => (Some(id), Some(name), round2(swing)),
        None => (None, None, 0.0),
    };

    let analysis = RoundAnalysis {
        round_number: round.round_number,
        winner: round.winner,
        winner_side: round.winner_side,
        end_reason: round.end_reason.as_str().to_string(),
        score_a,
        score_b,
        ct_team: round.ct_team,
        t_team: round.t_team,
        ct_equip_value: round.ct_equip_value,
        t_equip_value: round.t_equip_value,
        buy_type_ct: classify_buy_type(round.round_number, round.ct_equip_value).to_string(),
        buy_type_t: classify_buy_type(round.round_number, round.t_equip_value).to_string(),
        bomb_planted,
        bomb_defused,
        mvp_steam_id,
        mvp_name,
        mvp_swing_percent,
        win_prob_timeline,
        events: swing_events,
    };

    (analysis, round_best_swing)
}

fn check_clutch_trigger(
    ct_alive: &HashSet<String>,
    t_alive: &HashSet<String>,
    ct_clutch: &mut Option<(String, u8)>,
    t_clutch: &mut Option<(String, u8)>,
) {
    if ct_clutch.is_none() && ct_alive.len() == 1 && !t_alive.is_empty() {
        if let Some(only_ct) = ct_alive.iter().next() {
            *ct_clutch = Some((only_ct.clone(), t_alive.len().min(5) as u8));
        }
    }
    if t_clutch.is_none() && t_alive.len() == 1 && !ct_alive.is_empty() {
        if let Some(only_t) = t_alive.iter().next() {
            *t_clutch = Some((only_t.clone(), ct_alive.len().min(5) as u8));
        }
    }
}

fn resolve_clutch(
    clutch: Option<(String, u8)>,
    side: Side,
    winner_side: Side,
    players: &mut HashMap<String, PlayerAccum>,
    round_state: &mut HashMap<String, RoundPlayerState>,
) {
    let Some((pid, opp_count)) = clutch else {
        return;
    };
    let Some(acc) = players.get_mut(&pid) else {
        return;
    };
    acc.clutches.attempts += 1;
    if winner_side == side {
        match opp_count {
            1 => acc.clutches.v1 += 1,
            2 => acc.clutches.v2 += 1,
            3 => acc.clutches.v3 += 1,
            4 => acc.clutches.v4 += 1,
            _ => acc.clutches.v5 += 1,
        }
        if let Some(st) = round_state.get_mut(&pid) {
            st.clutch_won_vs = Some(opp_count);
        }
    }
}

fn record_multi_kill(mk: &mut MultiKills, kills_in_round: u32) {
    match kills_in_round {
        0 | 1 => {}
        2 => mk.k2 += 1,
        3 => mk.k3 += 1,
        4 => mk.k4 += 1,
        _ => mk.k5 += 1,
    }
}

fn format_round_swing_summary(st: &RoundPlayerState, side: Side) -> String {
    let mut parts: Vec<String> = Vec::new();
    match st.kills {
        0 => {}
        1 => parts.push("1K".to_string()),
        2 => parts.push("2K".to_string()),
        3 => parts.push("3K".to_string()),
        4 => parts.push("4K".to_string()),
        _ => parts.push("Ace (5K)".to_string()),
    }
    if let Some(n) = st.clutch_won_vs {
        parts.push(format!("1v{} clutch", n));
    } else if st.got_opening {
        parts.push("opening kill".to_string());
    }
    if st.defused_bomb {
        parts.push("bomb defuse".to_string());
    } else if st.planted_bomb {
        parts.push("bomb plant".to_string());
    }
    if parts.is_empty() {
        return match side {
            Side::Ct => "CT hold".to_string(),
            Side::T => "T impact".to_string(),
        };
    }
    parts.join(" · ")
}

fn finalize_player_stats(acc: PlayerAccum) -> PlayerStats {
    let rounds = acc.rounds_played;
    let rounds_f = rounds as f64;

    let hs_percent = if acc.kills > 0 {
        round2((acc.headshots as f64 / acc.kills as f64) * 100.0)
    } else {
        0.0
    };
    let adr = if rounds > 0 {
        round2(acc.damage as f64 / rounds_f)
    } else {
        0.0
    };
    let kast_percent = if rounds > 0 {
        round2((acc.kast_rounds as f64 / rounds_f) * 100.0)
    } else {
        0.0
    };
    let kpr = if rounds > 0 {
        round2(acc.kills as f64 / rounds_f)
    } else {
        0.0
    };
    let dpr = if rounds > 0 {
        round2(acc.deaths as f64 / rounds_f)
    } else {
        0.0
    };
    let kd_ratio = if acc.deaths > 0 {
        round2(acc.kills as f64 / acc.deaths as f64)
    } else {
        round2(acc.kills as f64)
    };
    let kd_diff = acc.kills as i32 - acc.deaths as i32;

    let avg_swing = if rounds > 0 {
        acc.swing_sum / rounds_f
    } else {
        0.0
    };
    let ct_avg_swing = if acc.ct.rounds > 0 {
        acc.ct.swing_sum / acc.ct.rounds as f64
    } else {
        0.0
    };
    let t_avg_swing = if acc.t.rounds > 0 {
        acc.t.swing_sum / acc.t.rounds as f64
    } else {
        0.0
    };

    let (rating, rating_breakdown) = compute_rating(RatingInput {
        rounds_played: rounds,
        kills: acc.kills,
        deaths: acc.deaths,
        damage: acc.damage,
        kast_rounds: acc.kast_rounds,
        multi_kills: MultiKillsRef::from(&acc.multi_kills),
        round_swing_percent: avg_swing,
    });

    let (ct_rating, _) = compute_rating(RatingInput {
        rounds_played: acc.ct.rounds,
        kills: acc.ct.kills,
        deaths: acc.ct.deaths,
        damage: acc.ct.damage,
        kast_rounds: acc.ct.kast_rounds,
        multi_kills: MultiKillsRef::from(&acc.ct.multi_kills),
        round_swing_percent: ct_avg_swing,
    });

    let (t_rating, _) = compute_rating(RatingInput {
        rounds_played: acc.t.rounds,
        kills: acc.t.kills,
        deaths: acc.t.deaths,
        damage: acc.t.damage,
        kast_rounds: acc.t.kast_rounds,
        multi_kills: MultiKillsRef::from(&acc.t.multi_kills),
        round_swing_percent: t_avg_swing,
    });

    let clutch_wins = acc.clutches.v1
        + acc.clutches.v2
        + acc.clutches.v3
        + acc.clutches.v4
        + acc.clutches.v5;

    PlayerStats {
        steam_id: acc.steam_id,
        name: acc.name,
        team: acc.team,
        kills: acc.kills,
        deaths: acc.deaths,
        assists: acc.assists,
        flash_assists: acc.flash_assists,
        headshots: acc.headshots,
        hs_percent,
        damage: acc.damage,
        adr,
        utility_damage: acc.utility_damage,
        enemies_flashed: acc.enemies_flashed,
        kast_percent,
        kpr,
        dpr,
        kd_ratio,
        kd_diff,
        rating,
        rating_breakdown,
        round_swing_percent: round2(avg_swing),
        ct_round_swing_percent: round2(ct_avg_swing),
        t_round_swing_percent: round2(t_avg_swing),
        opening_kills: acc.opening_kills,
        opening_deaths: acc.opening_deaths,
        trade_kills: acc.trade_kills,
        traded_deaths: acc.traded_deaths,
        multi_kills: acc.multi_kills,
        clutches: acc.clutches,
        clutch_wins,
        ct_rating,
        t_rating,
        round_swings: acc.round_swings,
    }
}

fn to_highlight(p: &PlayerStats) -> PlayerHighlight {
    PlayerHighlight {
        steam_id: p.steam_id.clone(),
        name: p.name.clone(),
        team: p.team,
        rating: p.rating,
        round_swing_percent: p.round_swing_percent,
        adr: p.adr,
    }
}

fn empty_highlight() -> PlayerHighlight {
    PlayerHighlight {
        steam_id: String::new(),
        name: String::new(),
        team: TeamId::A,
        rating: 0.0,
        round_swing_percent: 0.0,
        adr: 0.0,
    }
}

fn build_highlights(
    players: &[PlayerStats],
    biggest_swing_round: Option<BiggestSwingRound>,
) -> MatchHighlights {
    let match_mvp = players
        .iter()
        .max_by(|a, b| {
            cmp_f64_asc(a.rating, b.rating)
                .then_with(|| cmp_f64_asc(a.round_swing_percent, b.round_swing_percent))
        })
        .map(to_highlight)
        .unwrap_or_else(empty_highlight);

    let highest_swing_player = players
        .iter()
        .max_by(|a, b| {
            cmp_f64_asc(a.round_swing_percent, b.round_swing_percent)
                .then_with(|| cmp_f64_asc(a.rating, b.rating))
        })
        .map(to_highlight)
        .unwrap_or_else(empty_highlight);

    let highest_adr_player = players
        .iter()
        .max_by(|a, b| {
            cmp_f64_asc(a.adr, b.adr).then_with(|| cmp_f64_asc(a.rating, b.rating))
        })
        .map(to_highlight)
        .unwrap_or_else(empty_highlight);

    MatchHighlights {
        match_mvp,
        highest_swing_player,
        highest_adr_player,
        biggest_swing_round,
    }
}

fn cmp_f64_asc(a: f64, b: f64) -> Ordering {
    a.partial_cmp(&b).unwrap_or(Ordering::Equal)
}

fn cmp_f64_desc(a: f64, b: f64) -> Ordering {
    b.partial_cmp(&a).unwrap_or(Ordering::Equal)
}
