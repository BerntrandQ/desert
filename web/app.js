// ============================================================================
// Desert — CS2 Demo Analyzer Frontend (ES2022 Vanilla JS)
// Zero build step, delegated events, dirty-tracked tab rendering, live SSE.
// ============================================================================

const THEME_STORAGE_KEY = 'desert-theme';
const ROUND_DURATION_SECONDS = 115.0;
const C4_TIMER_SECONDS = 40.0;

// ============================================================================
// 1. Column Specifications, Hitgroups & Plain-English Metric Tooltips
// ============================================================================

const SCOREBOARD_COLUMNS = [
  {
    key: 'name',
    label: 'Player',
    align: 'left',
    defaultDir: 'asc',
    tip: '',
  },
  {
    key: 'rating',
    label: 'Rating',
    defaultDir: 'desc',
    tip: 'Overall match rating where 1.00 is average. Combines kills, damage, survival, KAST, multi-kills, and round swing.',
  },
  {
    key: 'swing',
    label: 'Round Swing',
    defaultDir: 'desc',
    tip: 'Average shift in your team’s round win probability caused by your kills, deaths, and bomb plays.',
  },
  {
    key: 'kills',
    label: 'K–D',
    defaultDir: 'desc',
    tip: 'Total kills and deaths recorded across the match.',
  },
  {
    key: 'kdDiff',
    label: '+/-',
    defaultDir: 'desc',
    tip: 'Kill-to-death differential (kills minus deaths).',
  },
  {
    key: 'adr',
    label: 'ADR',
    defaultDir: 'desc',
    tip: 'Average Damage per Round dealt to opponents.',
  },
  {
    key: 'kastPercent',
    label: 'KAST',
    defaultDir: 'desc',
    tip: 'Percentage of rounds where the player earned a Kill, Assist, Survived, or was Traded.',
  },
  {
    key: 'hsPercent',
    label: 'HS%',
    defaultDir: 'desc',
    tip: 'Percentage of total kills finished with a headshot.',
  },
  {
    key: 'openingDiff',
    label: 'FK:FD',
    defaultDir: 'desc',
    tip: 'Opening duels: First Kills vs. First Deaths of each round.',
  },
  {
    key: 'multiKills',
    label: '2K+',
    defaultDir: 'desc',
    tip: 'Total rounds with two or more kills (2K, 3K, 4K, or Ace).',
  },
  {
    key: 'clutchWins',
    label: 'Clutches',
    defaultDir: 'desc',
    tip: 'Number of 1vX clutch situations won.',
  },
];

const AIM_COLUMNS = [
  {
    key: 'name',
    label: 'Player',
    align: 'left',
    defaultDir: 'asc',
    tip: '',
  },
  {
    key: 'avgTimeToDamageMs',
    label: 'Time to Damage',
    defaultDir: 'asc',
    tip: 'Trimmed average time (ms) from spotting an enemy to landing your first hit (excludes extreme outliers). Lower is faster.',
  },
  {
    key: 'avgTimeToKillMs',
    label: 'Time to Kill',
    defaultDir: 'asc',
    tip: 'Trimmed average time (ms) from spotting an enemy to landing the fatal kill (excludes extreme outliers). Lower is faster.',
  },
  {
    key: 'headAccuracyPercent',
    label: 'Head Acc.',
    defaultDir: 'desc',
    tip: 'Percentage of landed firearm hits that connected with the head or neck.',
  },
  {
    key: 'accuracyPercent',
    label: 'Accuracy',
    defaultDir: 'desc',
    tip: 'Enemy-spotted combat firearm accuracy (excludes smoke spam and post-round shots; falls back to all live shots if spot telemetry is unavailable).',
  },
  {
    key: 'headshotKillPercent',
    label: 'HS Kill %',
    defaultDir: 'desc',
    tip: 'Percentage of kills finished with a headshot.',
  },
  {
    key: 'counterStrafePercent',
    label: 'Counter-Strafe',
    defaultDir: 'desc',
    tip: 'Percentage of rifle and sniper shots in combat fired at accurate low movement speed (excludes run-and-gun SMGs, pistols, and shotguns).',
  },
  {
    key: 'firstBulletAccuracyPercent',
    label: '1st Bullet',
    defaultDir: 'desc',
    tip: 'Percentage of combat burst-opening shots that hit an enemy (excludes smoke spam and blind prefires).',
  },
  {
    key: 'avgDamagePerShot',
    label: 'DMG / Shot',
    defaultDir: 'desc',
    tip: 'Average effective health damage dealt per combat firearm shot (excludes smoke spam and post-round shots).',
  },
  {
    key: 'hitgroupHead',
    label: 'Hitgroup Breakdown',
    defaultDir: 'desc',
    tip: 'Distribution of landed firearm hits across Head, Chest, Stomach, Arms, and Legs. Hover any bar for exact percentages and hit counts.',
  },
];

const HITGROUP_ZONES = [
  { key: 'head', label: 'Head', cls: 'hg-head' },
  { key: 'chest', label: 'Chest', cls: 'hg-chest' },
  { key: 'stomach', label: 'Stomach', cls: 'hg-stomach' },
  { key: 'arms', label: 'Arms', cls: 'hg-arms' },
  { key: 'legs', label: 'Legs', cls: 'hg-legs' },
];

const MAP_DISPLAY_NAMES = {
  de_mirage: 'Mirage',
  de_inferno: 'Inferno',
  de_dust2: 'Dust II',
  de_nuke: 'Nuke',
  de_overpass: 'Overpass',
  de_ancient: 'Ancient',
  de_anubis: 'Anubis',
  de_vertigo: 'Vertigo',
  de_train: 'Train',
  de_cache: 'Cache',
  de_cbble: 'Cobblestone',
  cs_office: 'Office',
  cs_italy: 'Italy',
};

// ============================================================================
// 2. Application State & O(1) Lookup Caches
// ============================================================================

const state = {
  analysis: null,
  currentMatchId: null, // ID of loaded saved match, or null for sample / transient
  activeTab: 'scoreboard', // 'scoreboard' | 'aim' | 'rounds'

  // Scoreboard controls
  sideFilter: 'ALL', // 'ALL' | 'CT' | 'T'
  searchQuery: '',
  sortKey: 'rating',
  sortDir: 'desc',

  // Aim Stats controls
  aimSearchQuery: '',
  aimSortKey: 'avgTimeToDamageMs',
  aimSortDir: 'asc',

  // Rounds & overlays state
  selectedRound: 1,
  activePlayerId: null,
  matchesMenuOpen: false,
  autoUploadOpen: false,

  // Match library & server auto-watch state
  savedMatches: [],
  watchDirs: [],
  eventSource: null,
  toastMatchId: null,
  toastTimer: null,

  // Transient UI state
  isLoading: false,
  dragDepth: 0,

  // Dirty flags for lazy tab rendering (zero unnecessary re-renders)
  dirty: {
    scoreboard: true,
    aim: true,
    rounds: true,
  },

  // Pre-indexed O(1) lookup tables populated on match load
  playersById: new Map(),
  aimById: new Map(),
  roundsByNum: new Map(),
  normalizedAimList: [],
  matchAverages: null,

  // Cached interactive geometry for delegated hover handlers
  currentTimelineCoords: [],
  currentChartMetrics: null,
  currentDrawerSwings: [],
};

let replayViewer = null;

// ============================================================================
// 3. Cached DOM Registry
// ============================================================================

const dom = {};

function cacheDom() {
  const ids = [
    'parse-status-badge',
    'matches-menu-wrap',
    'matches-menu-btn',
    'matches-count-badge',
    'matches-dropdown',
    'matches-refresh-btn',
    'matches-list',
    'matches-sample-btn',
    'auto-upload-btn',
    'auto-watch-dot',
    'demo-file-input',
    'upload-demo-btn',
    'load-sample-btn',
    'theme-toggle-btn',
    'theme-icon-sun',
    'theme-icon-moon',
    'loading-bar',
    'loading-label',
    'error-banner',
    'error-message',
    'error-dismiss-btn',
    'sample-prompt-bar',
    'sample-autoupload-cta',
    'sample-upload-cta',
    'match-title',
    'match-map-code',
    'team-score-row',
    'match-meta-row',
    'primary-tabs',
    'tab-scoreboard',
    'tab-aim',
    'tab-rounds',
    'tab-rounds-count',
    'panel-scoreboard',
    'panel-aim',
    'panel-rounds',
    'scoreboard-context',
    'side-filter-group',
    'player-search-input',
    'scoreboard-thead',
    'scoreboard-tbody',
    'aim-context',
    'aim-search-input',
    'aim-thead',
    'aim-tbody',
    'prev-round-btn',
    'next-round-btn',
    'round-strip',
    'round-summary-bar',
    'win-prob-chart',
    'ledger-count',
    'event-ledger',
    'auto-upload-backdrop',
    'auto-upload-modal',
    'auto-upload-close-btn',
    'auto-watch-status',
    'cmd-auto-watch',
    'cmd-watch-dir',
    'cmd-desert-watch',
    'drawer-backdrop',
    'player-drawer',
    'drawer-close-btn',
    'drawer-player-name',
    'drawer-team-badge',
    'drawer-rating-pill',
    'drawer-swing-badge',
    'drawer-splits',
    'drawer-body',
    'drop-overlay',
    'live-toast',
    'live-toast-msg',
    'live-toast-view-btn',
    'live-toast-dismiss-btn',
    'floating-tooltip',
  ];

  for (const id of ids) {
    dom[id] = document.getElementById(id);
  }
}

// ============================================================================
// 4. Cached Formatters & Defensive Normalization Helpers
// ============================================================================

const intFmt = new Intl.NumberFormat('en-US', { maximumFractionDigits: 0 });

const ESC_MAP = {
  '&': '&amp;',
  '<': '&lt;',
  '>': '&gt;',
  '"': '&quot;',
  "'": '&#39;',
};

function esc(value) {
  return String(value ?? '').replace(/[&<>"']/g, (ch) => ESC_MAP[ch]);
}

function num(value, fallback = 0) {
  if (value === null || value === undefined || value === '') return fallback;
  const n = Number(value);
  return Number.isFinite(n) ? n : fallback;
}

function nullableNum(value) {
  if (value === null || value === undefined || value === '') return null;
  const n = Number(value);
  return Number.isFinite(n) ? n : null;
}

function normSide(side) {
  const s = String(side ?? '').trim().toUpperCase();
  return s === 'CT' ? 'CT' : s === 'T' ? 'T' : '';
}

function normProb(prob) {
  const p = num(prob, 0.5);
  const scaled = p > 1.001 ? p / 100 : p;
  return Math.max(0, Math.min(1, scaled));
}

function formatMapName(rawMap) {
  const code = String(rawMap ?? '').trim();
  if (!code) return { title: 'Unknown Map', code: '' };
  const lower = code.toLowerCase();
  if (MAP_DISPLAY_NAMES[lower]) {
    return { title: MAP_DISPLAY_NAMES[lower], code };
  }
  const stripped = code.replace(/^(de|cs|ar|dz)_/i, '');
  const title = stripped
    .split(/[_-]+/)
    .filter(Boolean)
    .map((part) => part.charAt(0).toUpperCase() + part.slice(1))
    .join(' ');
  return { title: title || code, code: title.toLowerCase() !== lower ? code : '' };
}

function fmtSigned(val, decimals = 2, suffix = '') {
  const n = num(val, 0);
  const fixed = Math.abs(n).toFixed(decimals);
  if (Math.abs(n) < 0.005) return `0.${'0'.repeat(decimals)}${suffix}`;
  return `${n > 0 ? '+' : '-'}${fixed}${suffix}`;
}

function fmtSignedInt(val) {
  const n = Math.round(num(val, 0));
  if (n === 0) return '0';
  return `${n > 0 ? '+' : ''}${n}`;
}

function fmtClock(seconds) {
  const s = Math.max(0, Math.round(num(seconds, 0)));
  const mins = Math.floor(s / 60);
  const rem = s % 60;
  return `${mins}:${String(rem).padStart(2, '0')}`;
}

function getRoundPlantTime(round) {
  const events = Array.isArray(round?.events) ? round.events : [];
  let earliest = null;
  for (const ev of events) {
    if (normEventType(ev.eventType) === 'bomb_planted') {
      const t = Math.max(0, num(ev.timeSeconds, 0));
      if (earliest === null || t < earliest) {
        earliest = t;
      }
    }
  }
  return earliest;
}

function fmtRoundCountdown(elapsedSec) {
  return fmtClock(Math.max(0, Math.ceil(ROUND_DURATION_SECONDS - Math.max(0, num(elapsedSec, 0)) - 1e-6)));
}

function fmtBombCountdown(elapsedSincePlant) {
  return fmtClock(Math.max(0, Math.ceil(C4_TIMER_SECONDS - Math.max(0, num(elapsedSincePlant, 0)) - 1e-6)));
}

function fmtChartClock(elapsedSec, plantTime) {
  const t = Math.max(0, num(elapsedSec, 0));
  if (plantTime !== null && plantTime !== undefined && t >= plantTime - 1e-6) {
    return `C4 ${fmtBombCountdown(t - plantTime)}`;
  }
  return fmtRoundCountdown(t);
}

function fmtDuration(seconds) {
  const s = Math.max(0, Math.round(num(seconds, 0)));
  const hrs = Math.floor(s / 3600);
  const mins = Math.floor((s % 3600) / 60);
  const rem = s % 60;
  if (hrs > 0) {
    return `${hrs}:${String(mins).padStart(2, '0')}:${String(rem).padStart(2, '0')}`;
  }
  return `${mins}:${String(rem).padStart(2, '0')}`;
}

function fmtBytes(bytes) {
  const b = num(bytes, 0);
  if (b <= 0) return '0 B';
  if (b < 1024) return `${b} B`;
  if (b < 1024 * 1024) return `${(b / 1024).toFixed(1)} KB`;
  return `${(b / (1024 * 1024)).toFixed(1)} MB`;
}

function fmtCurrency(val) {
  return `$${intFmt.format(Math.round(num(val, 0)))}`;
}

function fmtMs(val) {
  const n = nullableNum(val);
  if (n === null || n < 0) return '—';
  return `${Math.round(n)}<span class="aim-unit">ms</span>`;
}

function fmtPct(val, decimals = 1) {
  const n = nullableNum(val);
  if (n === null) return '—';
  return `${n.toFixed(decimals)}%`;
}

function fmtRelativeTime(unixSeconds) {
  const ts = num(unixSeconds, 0);
  if (ts <= 0) return '';
  // Accept both epoch seconds and milliseconds gracefully
  const tsMs = ts > 1e12 ? ts : ts * 1000;
  const diffSec = Math.max(0, Math.floor((Date.now() - tsMs) / 1000));
  if (diffSec < 45) return 'Just now';
  if (diffSec < 3600) return `${Math.floor(diffSec / 60)}m ago`;
  if (diffSec < 86400) return `${Math.floor(diffSec / 3600)}h ago`;
  const days = Math.floor(diffSec / 86400);
  if (days < 30) return `${days}d ago`;
  return new Date(tsMs).toLocaleDateString('en-US', { month: 'short', day: 'numeric' });
}

function ratingTier(rating) {
  const r = num(rating, 1.0);
  if (r >= 1.15) return 'high';
  if (r < 0.95) return 'low';
  return 'mid';
}

function swingClass(val) {
  const n = num(val, 0);
  if (n > 0.05) return 'pos';
  if (n < -0.05) return 'neg';
  return 'flat';
}

function msSpeedClass(val, fastThreshold, slowThreshold) {
  const n = nullableNum(val);
  if (n === null || n < 0) return '';
  if (n <= fastThreshold) return 'fast';
  if (n >= slowThreshold) return 'slow';
  return '';
}

function statPolarityClass(val, highThreshold, lowThreshold, neutralCls = '') {
  const n = nullableNum(val);
  if (n === null) return 'text-muted';
  if (n >= highThreshold) return 'stat-pos';
  if (n < lowThreshold) return 'stat-neg';
  return neutralCls;
}

function normEndReason(reason) {
  const raw = String(reason ?? '').toLowerCase().replace(/[^a-z]/g, '');
  if (raw.includes('defuse')) return { key: 'defuse', label: 'Bomb Defused' };
  if (raw.includes('explode') || raw.includes('targetbombed')) return { key: 'bomb', label: 'Bomb Exploded' };
  if (raw.includes('time') || raw.includes('saved')) return { key: 'time', label: 'Time Expired' };
  if (raw.includes('elim') || raw.includes('kill')) return { key: 'elim', label: 'Elimination' };
  return { key: 'elim', label: reason || 'Round Won' };
}

function normEventType(type) {
  const raw = String(type ?? '').toLowerCase().replace(/[^a-z]/g, '');
  if (raw.includes('plant')) return 'bomb_planted';
  if (raw.includes('defus')) return 'bomb_defused';
  if (raw.includes('explod')) return 'bomb_exploded';
  if (raw.includes('roundend')) return 'round_end';
  return 'kill';
}

function fmtBuyType(buyType) {
  const raw = String(buyType ?? '').trim().toLowerCase();
  if (!raw) return 'Buy';
  if (raw.includes('pistol')) return 'Pistol';
  if (raw.includes('eco')) return 'Eco';
  if (raw.includes('force') || raw.includes('half') || raw.includes('semi')) return 'Force';
  if (raw.includes('full')) return 'Full Buy';
  return raw.charAt(0).toUpperCase() + raw.slice(1);
}

function fmtWeapon(weapon) {
  if (!weapon) return '';
  return String(weapon)
    .replace(/^weapon_/i, '')
    .replace(/_/g, ' ')
    .trim();
}

function teamDisplayName(teamCode) {
  const info = state.analysis?.matchInfo;
  if (!info) return teamCode === 'A' ? 'Team A' : 'Team B';
  if (teamCode === 'A') return info.teamA?.name || 'Team A';
  if (teamCode === 'B') return info.teamB?.name || 'Team B';
  return String(teamCode ?? '');
}

function totalMultiKills(source) {
  const mk = source?.multiKills || {};
  return num(mk.k2) + num(mk.k3) + num(mk.k4) + num(mk.k5);
}

function getScoreboardView(player) {
  const side = state.sideFilter;

  if (side === 'CT' || side === 'T') {
    const sideStats = side === 'CT' ? player.ctStats : player.tStats;
    if (sideStats && typeof sideStats === 'object') {
      const roundsPlayed = Math.max(0, Math.round(num(sideStats.roundsPlayed, 0)));
      const noData = roundsPlayed === 0;
      const kills = num(sideStats.kills, 0);
      const deaths = num(sideStats.deaths, 0);
      const multiKills = sideStats.multiKills || {};
      const clutches = sideStats.clutches || {};
      return {
        hasSideStats: true,
        roundsPlayed,
        noData,
        rating: noData ? null : num(sideStats.rating, 1.0),
        swing: noData ? null : num(sideStats.roundSwingPercent, 0),
        kills,
        deaths,
        kdRatio: noData ? null : deaths > 0 ? kills / deaths : kills,
        kdDiff: Math.round(num(sideStats.kdDiff, kills - deaths)),
        adr: noData ? null : num(sideStats.adr, 0),
        kastPercent: noData ? null : num(sideStats.kastPercent, 0),
        hsPercent: noData ? null : num(sideStats.hsPercent, 0),
        openingKills: num(sideStats.openingKills, 0),
        openingDeaths: num(sideStats.openingDeaths, 0),
        multiKills,
        multiKillTotal: totalMultiKills(sideStats),
        clutches,
        clutchWins: num(sideStats.clutchWins, 0),
      };
    }

    // Legacy fallback for stored matches that predate ctStats / tStats
    const kills = num(player.kills, 0);
    const deaths = num(player.deaths, 0);
    const multiKills = player.multiKills || {};
    const clutches = player.clutches || {};
    return {
      hasSideStats: false,
      roundsPlayed: null,
      noData: false,
      rating: side === 'CT' ? num(player.ctRating, player.rating) : num(player.tRating, player.rating),
      swing:
        side === 'CT'
          ? num(player.ctRoundSwingPercent, player.roundSwingPercent)
          : num(player.tRoundSwingPercent, player.roundSwingPercent),
      kills,
      deaths,
      kdRatio: deaths > 0 ? kills / deaths : kills,
      kdDiff: Math.round(num(player.kdDiff, kills - deaths)),
      adr: num(player.adr, 0),
      kastPercent: num(player.kastPercent, 0),
      hsPercent: num(player.hsPercent, 0),
      openingKills: num(player.openingKills, 0),
      openingDeaths: num(player.openingDeaths, 0),
      multiKills,
      multiKillTotal: totalMultiKills(player),
      clutches,
      clutchWins: num(player.clutchWins, 0),
    };
  }

  // Full match ('ALL')
  const kills = num(player.kills, 0);
  const deaths = num(player.deaths, 0);
  const multiKills = player.multiKills || {};
  const clutches = player.clutches || {};
  const totalRounds =
    player.ctStats && player.tStats
      ? num(player.ctStats.roundsPlayed, 0) + num(player.tStats.roundsPlayed, 0)
      : num(state.analysis?.matchInfo?.totalRounds, state.analysis?.rounds?.length || 0);
  return {
    hasSideStats: false,
    roundsPlayed: totalRounds,
    noData: false,
    rating: num(player.rating, 1.0),
    swing: num(player.roundSwingPercent, 0),
    kills,
    deaths,
    kdRatio: deaths > 0 ? kills / deaths : kills,
    kdDiff: Math.round(num(player.kdDiff, kills - deaths)),
    adr: num(player.adr, 0),
    kastPercent: num(player.kastPercent, 0),
    hsPercent: num(player.hsPercent, 0),
    openingKills: num(player.openingKills, 0),
    openingDeaths: num(player.openingDeaths, 0),
    multiKills,
    multiKillTotal: totalMultiKills(player),
    clutches,
    clutchWins: num(player.clutchWins, 0),
  };
}

function outcomeIconSvg(reasonKey) {
  switch (reasonKey) {
    case 'defuse':
      return `<svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.1" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M12 22s8-4 8-10V5l-8-3-8 3v7c0 6 8 10 8 10z"></path><polyline points="9 12 11 14 15 10"></polyline></svg>`;
    case 'bomb':
      return `<svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.1" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><circle cx="11" cy="13" r="7"></circle><path d="M16 8l2-2"></path><path d="M18 3v2"></path><path d="M21 6h-2"></path></svg>`;
    case 'time':
      return `<svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.1" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><circle cx="12" cy="12" r="9"></circle><polyline points="12 7 12 12 15.5 14"></polyline></svg>`;
    default:
      return `<svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.1" stroke-linecap="round" aria-hidden="true"><circle cx="12" cy="12" r="6"></circle><line x1="12" y1="3" x2="12" y2="7"></line><line x1="12" y1="17" x2="12" y2="21"></line><line x1="3" y1="12" x2="7" y2="12"></line><line x1="17" y1="12" x2="21" y2="12"></line></svg>`;
  }
}

// ============================================================================
// 5. Aim Stats Normalizer (exact `PlayerAimStats` camelCase contract)
// ============================================================================

function normalizeAimEntry(raw, playerFallback) {
  const hg = raw.hitgroups || {};
  const head = num(hg.head, 0);
  const chest = num(hg.chest, 0);
  const stomach = num(hg.stomach, 0);
  const arms = num(hg.arms, 0);
  const legs = num(hg.legs, 0);
  const hgTotal = head + chest + stomach + arms + legs;
  const pctOf = (count) => (hgTotal > 0 ? (count / hgTotal) * 100 : 0);

  return {
    steamId: String(raw.steamId ?? playerFallback?.steamId ?? ''),
    name: raw.name || playerFallback?.name || 'Player',
    team: raw.team || playerFallback?.team || 'A',
    shotsFired: num(raw.shotsFired, 0),
    shotsHit: num(raw.shotsHit, 0),
    headHits: num(raw.headHits, head),
    accuracyPercent: nullableNum(raw.accuracyPercent),
    spottedAccuracyPercent: nullableNum(raw.spottedAccuracyPercent),
    headAccuracyPercent: nullableNum(raw.headAccuracyPercent),
    headshotKillPercent: nullableNum(raw.headshotKillPercent),
    avgTimeToDamageMs: nullableNum(raw.avgTimeToDamageMs),
    avgTimeToKillMs: nullableNum(raw.avgTimeToKillMs),
    counterStrafePercent: nullableNum(raw.counterStrafePercent),
    firstBulletAccuracyPercent: nullableNum(raw.firstBulletAccuracyPercent),
    avgDamagePerShot: nullableNum(raw.avgDamagePerShot),
    hitgroups: {
      head,
      chest,
      stomach,
      arms,
      legs,
      total: hgTotal,
      pct: {
        head: pctOf(head),
        chest: pctOf(chest),
        stomach: pctOf(stomach),
        arms: pctOf(arms),
        legs: pctOf(legs),
      },
    },
  };
}

// ============================================================================
// 6. Theme, Loading, Error, Toast & Shared Tooltip Controllers
// ============================================================================

function applyTheme(theme) {
  const mode = theme === 'dark' ? 'dark' : 'light';
  document.documentElement.setAttribute('data-theme', mode);
  try {
    localStorage.setItem(THEME_STORAGE_KEY, mode);
  } catch {
    // Ignore storage errors in restricted environments
  }

  const isDark = mode === 'dark';
  dom['theme-icon-sun'].classList.toggle('hidden', !isDark);
  dom['theme-icon-moon'].classList.toggle('hidden', isDark);
  dom['theme-toggle-btn'].setAttribute(
    'aria-label',
    isDark ? 'Switch to light mode' : 'Switch to dark mode'
  );
  dom['theme-toggle-btn'].setAttribute(
    'title',
    isDark ? 'Switch to Light Mode' : 'Switch to Dark Mode'
  );

  replayViewer?.refreshTheme();
}

function initTheme() {
  let saved = 'light';
  try {
    const stored = localStorage.getItem(THEME_STORAGE_KEY);
    if (stored === 'light' || stored === 'dark') saved = stored;
  } catch {
    // Default to approachable Light Mode
  }
  applyTheme(saved);
}

function setLoading(active, label = 'Parsing demo…') {
  state.isLoading = active;
  dom['loading-label'].textContent = label;
  dom['loading-bar'].classList.toggle('hidden', !active);
  dom['upload-demo-btn'].disabled = active;
  dom['load-sample-btn'].disabled = active;
  if (dom['sample-upload-cta']) dom['sample-upload-cta'].disabled = active;
}

function showError(message) {
  dom['error-message'].textContent = message || 'An unexpected error occurred.';
  dom['error-banner'].classList.remove('hidden');
}

function hideError() {
  dom['error-banner'].classList.add('hidden');
}

function showLiveToast(message, matchId = null) {
  if (state.toastTimer) {
    clearTimeout(state.toastTimer);
    state.toastTimer = null;
  }
  state.toastMatchId = matchId;
  dom['live-toast-msg'].textContent = message;
  dom['live-toast-view-btn'].classList.toggle('hidden', !matchId);
  dom['live-toast'].classList.remove('hidden');

  state.toastTimer = setTimeout(() => {
    hideLiveToast();
  }, 9000);
}

function hideLiveToast() {
  if (state.toastTimer) {
    clearTimeout(state.toastTimer);
    state.toastTimer = null;
  }
  state.toastMatchId = null;
  dom['live-toast'].classList.add('hidden');
}

function positionTooltip(clientX, clientY) {
  const tip = dom['floating-tooltip'];
  const pad = 14;
  const rect = tip.getBoundingClientRect();
  let left = clientX + pad;
  let top = clientY - rect.height - 10;

  if (left + rect.width > window.innerWidth - 10) {
    left = clientX - rect.width - pad;
  }
  if (left < 10) left = 10;
  if (top < 10) {
    top = clientY + 18;
  }

  tip.style.left = `${left}px`;
  tip.style.top = `${top}px`;
}

function showTooltip(html, clientX, clientY) {
  const tip = dom['floating-tooltip'];
  tip.innerHTML = html;
  tip.classList.add('visible');
  tip.setAttribute('aria-hidden', 'false');
  positionTooltip(clientX, clientY);
}

function moveTooltip(clientX, clientY) {
  const tip = dom['floating-tooltip'];
  if (tip.classList.contains('visible')) {
    positionTooltip(clientX, clientY);
  }
}

function hideTooltip() {
  const tip = dom['floating-tooltip'];
  tip.classList.remove('visible');
  tip.setAttribute('aria-hidden', 'true');
}

// ============================================================================
// 7. API Client, Match Library & Live SSE Subscription
// ============================================================================

async function fetchSampleMatch() {
  hideError();
  closeMatchesMenu();
  setLoading(true, 'Loading sample match…');
  try {
    const res = await fetch('/api/sample', {
      headers: { Accept: 'application/json' },
    });
    const payload = await res.json().catch(() => ({}));
    if (!res.ok) {
      throw new Error(payload.error || `Failed to load sample match (HTTP ${res.status})`);
    }
    loadMatchAnalysis(payload, null);
  } catch (err) {
    showError(err instanceof Error ? err.message : 'Unable to reach demo analyzer backend.');
    dom['parse-status-badge'].textContent = 'Offline';
  } finally {
    setLoading(false);
  }
}

async function analyzeDemoFile(file) {
  if (!file) return;
  hideError();
  closeMatchesMenu();

  if (!file.name.toLowerCase().endsWith('.dem')) {
    showError(`"${file.name}" is not a .dem file. Please upload a Counter-Strike 2 Source 2 demo (.dem).`);
    return;
  }
  if (file.size === 0) {
    showError(`"${file.name}" is empty (0 bytes).`);
    return;
  }

  setLoading(true, `Uploading & parsing ${file.name} (${fmtBytes(file.size)})…`);
  try {
    const form = new FormData();
    form.append('demo', file, file.name);

    const res = await fetch('/api/analyze', {
      method: 'POST',
      body: form,
    });

    const payload = await res.json().catch(() => ({}));
    if (!res.ok) {
      throw new Error(payload.error || `Failed to analyze demo (HTTP ${res.status})`);
    }
    const matchId = res.headers.get('X-Match-Id') || null;
    loadMatchAnalysis(payload, matchId);
    fetchSavedMatches();
  } catch (err) {
    showError(err instanceof Error ? err.message : 'Failed to parse demo file.');
  } finally {
    setLoading(false);
    dom['demo-file-input'].value = '';
  }
}

async function fetchSavedMatches() {
  try {
    const res = await fetch('/api/matches', {
      headers: { Accept: 'application/json' },
    });
    if (!res.ok) return;
    const payload = await res.json().catch(() => ({}));
    if (Array.isArray(payload.matches)) {
      state.savedMatches = payload.matches;
      renderMatchesList();
    }
  } catch {
    // Non-fatal if endpoint is not yet available
  }
}

async function loadSavedMatchById(matchId) {
  if (!matchId) return;
  hideError();
  closeMatchesMenu();
  setLoading(true, 'Loading match…');
  try {
    const res = await fetch(`/api/matches/${encodeURIComponent(matchId)}`, {
      headers: { Accept: 'application/json' },
    });
    const payload = await res.json().catch(() => ({}));
    if (!res.ok) {
      throw new Error(payload.error || `Failed to load match (HTTP ${res.status})`);
    }
    loadMatchAnalysis(payload, matchId);
  } catch (err) {
    showError(err instanceof Error ? err.message : 'Unable to load saved match.');
  } finally {
    setLoading(false);
  }
}

async function deleteSavedMatchById(matchId) {
  if (!matchId) return;
  try {
    const res = await fetch(`/api/matches/${encodeURIComponent(matchId)}`, {
      method: 'DELETE',
    });
    if (!res.ok && res.status !== 204) {
      throw new Error(`Failed to delete match (HTTP ${res.status})`);
    }
    state.savedMatches = state.savedMatches.filter((m) => m.id !== matchId);
    if (state.currentMatchId === matchId) {
      state.currentMatchId = null;
    }
    renderMatchesList();
  } catch (err) {
    showError(err instanceof Error ? err.message : 'Unable to remove match.');
  }
}

async function fetchServerHealth() {
  try {
    const res = await fetch('/api/health', {
      headers: { Accept: 'application/json' },
    });
    if (!res.ok) return;
    const payload = await res.json().catch(() => ({}));
    state.watchDirs = Array.isArray(payload.watchDirs) ? payload.watchDirs : [];
    renderWatchStatus();
  } catch {
    // Non-fatal
  }
}

function connectLiveEvents() {
  if (typeof EventSource === 'undefined') return;
  if (state.eventSource) {
    state.eventSource.close();
    state.eventSource = null;
  }

  try {
    const es = new EventSource('/api/events');
    state.eventSource = es;

    es.addEventListener('new_match', (evt) => {
      let summary = null;
      try {
        summary = JSON.parse(evt.data);
      } catch {
        return;
      }
      if (!summary || !summary.id) return;

      // Deduplicate and prepend into savedMatches
      state.savedMatches = [
        summary,
        ...state.savedMatches.filter((m) => m.id !== summary.id),
      ];
      renderMatchesList();

      const { title: mapTitle } = formatMapName(summary.mapName);
      const scoreText = `${num(summary.teamAScore)}–${num(summary.teamBScore)}`;
      const isViewingSample = Boolean(state.analysis?.matchInfo?.isSample);

      if (isViewingSample) {
        loadSavedMatchById(summary.id);
        showLiveToast(`New match loaded: ${mapTitle} (${scoreText})`, null);
      } else if (state.currentMatchId !== summary.id) {
        showLiveToast(`New match analyzed: ${mapTitle} (${scoreText})`, summary.id);
      }
    });

    es.onerror = () => {
      // EventSource automatically retries; keep failures silent so UX stays calm
    };
  } catch {
    // Gracefully skip if SSE is unavailable
  }
}

function computeMatchAverages(players) {
  const n = players.length;
  if (n === 0) {
    return {
      kpr: 0.64,
      adr: 69.5,
      survivalPct: 35.0,
      kastPct: 70.5,
      multiKills: 2.0,
      swingPct: 0.0,
      killsRating: 1.0,
      damageRating: 1.0,
      survivalRating: 1.0,
      kastRating: 1.0,
      multiKillRating: 1.0,
      roundSwingRating: 1.0,
    };
  }

  let sumKpr = 0;
  let sumAdr = 0;
  let sumSurv = 0;
  let sumKast = 0;
  let sumMk = 0;
  let sumSwing = 0;
  let sumKR = 0;
  let sumDR = 0;
  let sumSR = 0;
  let sumKastR = 0;
  let sumMkR = 0;
  let sumSwR = 0;

  for (const p of players) {
    const rb = p.ratingBreakdown || {};
    sumKpr += num(p.kpr, 0);
    sumAdr += num(p.adr, 0);
    sumSurv += Math.max(0, Math.min(1, 1 - num(p.dpr, 0))) * 100;
    sumKast += num(p.kastPercent, 0);
    sumMk += totalMultiKills(p);
    sumSwing += num(p.roundSwingPercent, 0);
    sumKR += num(rb.killsRating, 1.0);
    sumDR += num(rb.damageRating, 1.0);
    sumSR += num(rb.survivalRating, 1.0);
    sumKastR += num(rb.kastRating, 1.0);
    sumMkR += num(rb.multiKillRating, 1.0);
    sumSwR += num(rb.roundSwingRating, 1.0);
  }

  return {
    kpr: sumKpr / n,
    adr: sumAdr / n,
    survivalPct: sumSurv / n,
    kastPct: sumKast / n,
    multiKills: sumMk / n,
    swingPct: sumSwing / n,
    killsRating: sumKR / n,
    damageRating: sumDR / n,
    survivalRating: sumSR / n,
    kastRating: sumKastR / n,
    multiKillRating: sumMkR / n,
    roundSwingRating: sumSwR / n,
  };
}

function hydrateLookups(data) {
  state.playersById.clear();
  state.aimById.clear();
  state.roundsByNum.clear();

  for (const p of data.players) {
    state.playersById.set(String(p.steamId), p);
  }

  for (const r of data.rounds) {
    state.roundsByNum.set(r.roundNumber, r);
  }

  state.matchAverages = computeMatchAverages(data.players);

  const rawAim = Array.isArray(data.aimStats) ? data.aimStats : [];
  state.normalizedAimList = rawAim.map((entry) => {
    const fallback = state.playersById.get(String(entry.steamId));
    const norm = normalizeAimEntry(entry, fallback);
    state.aimById.set(norm.steamId, norm);
    return norm;
  });
}

function loadMatchAnalysis(data, matchId = null) {
  if (!data || !data.matchInfo || !Array.isArray(data.players) || !Array.isArray(data.rounds)) {
    showError('Received malformed MatchAnalysis response from server.');
    return;
  }

  state.analysis = data;
  state.currentMatchId = matchId;
  replayViewer?.pause();
  hydrateLookups(data);
  state.selectedRound = data.rounds.length > 0 ? data.rounds[0].roundNumber : 1;
  closePlayerDrawer();

  state.dirty.scoreboard = true;
  state.dirty.aim = true;
  state.dirty.rounds = true;

  renderHeaderAndChrome();
  renderMatchesList();
  renderActiveTabIfDirty();
}

// ============================================================================
// 8. Matches Dropdown & Auto-Upload Modal Controllers
// ============================================================================

function toggleMatchesMenu(forceState = null) {
  const next = forceState === null ? !state.matchesMenuOpen : Boolean(forceState);
  state.matchesMenuOpen = next;
  dom['matches-dropdown'].classList.toggle('hidden', !next);
  dom['matches-menu-btn'].setAttribute('aria-expanded', next ? 'true' : 'false');
  if (next) {
    fetchSavedMatches();
  }
}

function closeMatchesMenu() {
  if (state.matchesMenuOpen) toggleMatchesMenu(false);
}

function renderMatchesList() {
  const matches = state.savedMatches;
  const count = matches.length;

  dom['matches-count-badge'].textContent = String(count);
  dom['matches-count-badge'].classList.toggle('hidden', count === 0);

  if (count === 0) {
    dom['matches-list'].innerHTML = `
      <div class="matches-empty">
        No saved matches yet. Upload a <code>.dem</code> file or turn on Auto-Upload to build your library.
      </div>
    `;
    return;
  }

  dom['matches-list'].innerHTML = matches
    .map((m) => {
      const { title: mapTitle } = formatMapName(m.mapName);
      const isActive = state.currentMatchId && state.currentMatchId === m.id;
      const isAuto = String(m.source || '').toLowerCase() === 'auto';
      const relTime = fmtRelativeTime(m.uploadedAt);
      const teamsText = `${m.teamAName || 'Team A'} vs ${m.teamBName || 'Team B'}`;

      return `
        <div class="match-item ${isActive ? 'active' : ''}" role="listitem">
          <button class="match-item-main" type="button" data-match-id="${esc(m.id)}" title="${esc(m.filename || mapTitle)}">
            <div class="match-item-top">
              <span class="match-item-map">${esc(mapTitle)}</span>
              <span class="match-item-score">${num(m.teamAScore)}–${num(m.teamBScore)}</span>
            </div>
            <div class="match-item-sub">
              <span class="source-pill ${isAuto ? 'auto' : ''}">${isAuto ? 'Auto' : 'Upload'}</span>
              <span>${esc(teamsText)}</span>
              ${relTime ? `<span>· ${esc(relTime)}</span>` : ''}
            </div>
          </button>
          <button class="match-item-delete" type="button" data-delete-match-id="${esc(m.id)}" aria-label="Remove ${esc(mapTitle)} match" title="Remove from library">
            <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
              <polyline points="3 6 5 6 21 6"></polyline>
              <path d="M19 6l-1 14a2 2 0 0 1-2 2H8a2 2 0 0 1-2-2L5 6"></path>
              <path d="M10 11v6"></path>
              <path d="M14 11v6"></path>
            </svg>
          </button>
        </div>
      `;
    })
    .join('');
}

function renderWatchStatus() {
  const dirs = state.watchDirs;
  const active = dirs.length > 0;
  dom['auto-watch-dot'].classList.toggle('hidden', !active);

  const origin = window.location.origin || 'http://127.0.0.1:3000';
  dom['cmd-desert-watch'].textContent = `cargo run --release --bin desert-watch -- --server ${origin}`;

  const box = dom['auto-watch-status'];
  box.classList.toggle('active', active);

  if (active) {
    box.innerHTML = `
      <div class="watch-status-head">
        <span class="status-dot" aria-hidden="true"></span>
        <span>Server folder watching is active (${dirs.length} ${dirs.length === 1 ? 'folder' : 'folders'})</span>
      </div>
      <ul class="watch-dir-list">
        ${dirs.map((d) => `<li>${esc(d)}</li>`).join('')}
      </ul>
    `;
  } else {
    box.innerHTML = `
      <div class="watch-status-head">
        <span>Server folder watching is currently off</span>
      </div>
      <div class="watch-status-sub">
        Start the server with <code>--auto-watch</code> or run <code>desert-watch</code> on your gaming PC using the commands below.
      </div>
    `;
  }
}

function openAutoUploadModal() {
  closeMatchesMenu();
  state.autoUploadOpen = true;
  renderWatchStatus();
  fetchServerHealth();
  dom['auto-upload-backdrop'].classList.add('open');
  dom['auto-upload-backdrop'].setAttribute('aria-hidden', 'false');
  dom['auto-upload-modal'].classList.add('open');
  dom['auto-upload-modal'].setAttribute('aria-hidden', 'false');
  dom['auto-upload-close-btn'].focus();
}

function closeAutoUploadModal() {
  if (!state.autoUploadOpen) return;
  state.autoUploadOpen = false;
  dom['auto-upload-backdrop'].classList.remove('open');
  dom['auto-upload-backdrop'].setAttribute('aria-hidden', 'true');
  dom['auto-upload-modal'].classList.remove('open');
  dom['auto-upload-modal'].setAttribute('aria-hidden', 'true');
}

async function copyCommandText(targetId, buttonEl) {
  const codeEl = document.getElementById(targetId);
  if (!codeEl) return;
  const text = codeEl.textContent || '';

  try {
    if (navigator.clipboard?.writeText) {
      await navigator.clipboard.writeText(text);
    } else {
      const ta = document.createElement('textarea');
      ta.value = text;
      ta.style.position = 'fixed';
      ta.style.opacity = '0';
      document.body.appendChild(ta);
      ta.select();
      document.execCommand('copy');
      ta.remove();
    }
    const orig = buttonEl.textContent;
    buttonEl.textContent = 'Copied';
    setTimeout(() => {
      buttonEl.textContent = orig;
    }, 1500);
  } catch {
    showError('Could not copy command to clipboard.');
  }
}

// ============================================================================
// 9. Primary View Tab Controller (Lazy / Dirty-Tracked)
// ============================================================================

function setActiveTab(tabName) {
  if (!['scoreboard', 'aim', 'rounds'].includes(tabName)) return;
  if (state.activeTab === tabName) return;

  if (state.activeTab === 'rounds' && tabName !== 'rounds') {
    replayViewer?.pause();
  }

  state.activeTab = tabName;
  hideTooltip();

  const tabMap = [
    { key: 'scoreboard', btn: dom['tab-scoreboard'], panel: dom['panel-scoreboard'] },
    { key: 'aim', btn: dom['tab-aim'], panel: dom['panel-aim'] },
    { key: 'rounds', btn: dom['tab-rounds'], panel: dom['panel-rounds'] },
  ];

  for (const item of tabMap) {
    const active = item.key === tabName;
    item.btn.classList.toggle('active', active);
    item.btn.setAttribute('aria-selected', active ? 'true' : 'false');
    item.panel.classList.toggle('hidden', !active);
    item.panel.setAttribute('aria-hidden', active ? 'false' : 'true');
  }

  renderActiveTabIfDirty();
  if (tabName === 'rounds') {
    replayViewer?.resizeAndRender();
  }
}

function renderActiveTabIfDirty() {
  if (!state.analysis) return;

  if (state.activeTab === 'scoreboard' && state.dirty.scoreboard) {
    renderScoreboard();
    state.dirty.scoreboard = false;
  } else if (state.activeTab === 'aim' && state.dirty.aim) {
    renderAimStats();
    state.dirty.aim = false;
  } else if (state.activeTab === 'rounds' && state.dirty.rounds) {
    renderRoundStrip();
    renderSelectedRound();
    state.dirty.rounds = false;
  }
}

// ============================================================================
// 10. Match Header & Chrome Renderers
// ============================================================================

function renderHeaderAndChrome() {
  const info = state.analysis.matchInfo;
  const teamA = info.teamA || { name: 'Team A', score: 0, firstHalfScore: 0, secondHalfScore: 0, startingSide: 'CT' };
  const teamB = info.teamB || { name: 'Team B', score: 0, firstHalfScore: 0, secondHalfScore: 0, startingSide: 'T' };

  if (info.isSample) {
    dom['parse-status-badge'].textContent = 'Sample Match';
    dom['parse-status-badge'].title = 'Built-in sample competitive match';
    dom['sample-prompt-bar'].classList.remove('hidden');
  } else {
    const sizeStr = fmtBytes(info.fileSizeBytes);
    const ms = Math.round(num(info.parseTimeMs, 0));
    dom['parse-status-badge'].textContent = `Parsed ${sizeStr} in ${ms} ms`;
    dom['parse-status-badge'].title = `${info.filename || 'demo.dem'} — ${sizeStr} parsed in ${ms} ms`;
    dom['sample-prompt-bar'].classList.add('hidden');
  }

  const roundCount = state.analysis.rounds.length || num(info.totalRounds);
  dom['tab-rounds-count'].textContent = roundCount > 0 ? String(roundCount) : '';

  const { title: mapTitle, code: mapCode } = formatMapName(info.mapName);
  document.title = `${mapTitle} (${num(teamA.score)}–${num(teamB.score)}) · Desert`;

  dom['match-title'].innerHTML = `
    <span class="map-name">${esc(mapTitle)}</span>
    <span class="title-sep" aria-hidden="true">·</span>
    <span class="score-display">${num(teamA.score)} — ${num(teamB.score)}</span>
  `;

  if (mapCode) {
    dom['match-map-code'].textContent = mapCode;
    dom['match-map-code'].classList.remove('hidden');
  } else {
    dom['match-map-code'].classList.add('hidden');
  }

  const sideA = normSide(teamA.startingSide) || 'CT';
  const sideB = normSide(teamB.startingSide) || 'T';

  dom['team-score-row'].innerHTML = `
    <span class="team-summary">
      <span class="side-tag ${sideA.toLowerCase()}" title="Starting side">${sideA}</span>
      <span class="team-name">${esc(teamA.name)}</span>
      <span class="team-score-val">${num(teamA.score)}</span>
      <span class="team-halves">(${num(teamA.firstHalfScore)}–${num(teamA.secondHalfScore)})</span>
    </span>
    <span class="vs-divider">vs</span>
    <span class="team-summary">
      <span class="side-tag ${sideB.toLowerCase()}" title="Starting side">${sideB}</span>
      <span class="team-name">${esc(teamB.name)}</span>
      <span class="team-score-val">${num(teamB.score)}</span>
      <span class="team-halves">(${num(teamB.firstHalfScore)}–${num(teamB.secondHalfScore)})</span>
    </span>
  `;

  const metaParts = [
    `<span class="meta-item"><span class="meta-key">Rounds</span> <span class="meta-val">${num(info.totalRounds, roundCount)}</span></span>`,
    `<span class="meta-item"><span class="meta-key">Duration</span> <span class="meta-val">${fmtDuration(info.durationSeconds)}</span></span>`,
  ];
  if (info.filename) {
    metaParts.push(`<span class="meta-item"><span class="meta-key">File</span> <span class="meta-val">${esc(info.filename)}</span></span>`);
  }
  dom['match-meta-row'].innerHTML = metaParts.join('');
}

// ============================================================================
// 11. Scoreboard Renderer
// ============================================================================

const SCOREBOARD_SIDE_TIPS = {
  rating: (side) =>
    `${side}-side rating where 1.00 is average. Combines kills, damage, survival, KAST, multi-kills, and round swing on ${side} rounds.`,
  swing: (side) =>
    `Average shift in your team’s round win probability caused by your kills, deaths, and bomb plays on ${side} rounds.`,
  kills: (side) => `Total kills and deaths recorded on ${side} rounds.`,
  kdDiff: (side) => `Kill-to-death differential (kills minus deaths) on ${side} rounds.`,
  adr: (side) => `Average Damage per Round dealt to opponents on ${side} rounds.`,
  kastPercent: (side) =>
    `Percentage of ${side} rounds where the player earned a Kill, Assist, Survived, or was Traded.`,
  hsPercent: (side) => `Percentage of ${side}-side kills finished with a headshot.`,
  openingDiff: (side) => `Opening duels on ${side} rounds: First Kills vs. First Deaths.`,
  multiKills: (side) => `${side} rounds with two or more kills (2K, 3K, 4K, or Ace).`,
  clutchWins: (side) => `Number of 1vX clutch situations won on ${side} rounds.`,
};

function resolveScoreboardColumns(sideLabel, hasFullSideStats) {
  if (!sideLabel) return SCOREBOARD_COLUMNS;
  return SCOREBOARD_COLUMNS.map((col) => {
    if (!col.tip) return col;
    if (hasFullSideStats) {
      const tipBuilder = SCOREBOARD_SIDE_TIPS[col.key];
      return {
        ...col,
        tipTitle: `${col.label} (${sideLabel} side)`,
        tip: tipBuilder ? tipBuilder(sideLabel) : col.tip,
      };
    }
    // Legacy match JSON without ctStats / tStats: only Rating & Round Swing are side-filtered
    if (col.key === 'rating' || col.key === 'swing') {
      const tipBuilder = SCOREBOARD_SIDE_TIPS[col.key];
      return {
        ...col,
        label: `${sideLabel} ${col.label}`,
        tipTitle: `${sideLabel} ${col.label}`,
        tip: tipBuilder ? tipBuilder(sideLabel) : col.tip,
      };
    }
    return col;
  });
}

function getScoreboardSortValue(player, key) {
  if (key === 'name') {
    return String(player.name || '').toLowerCase();
  }
  const v = getScoreboardView(player);
  if (v.noData) return null;
  switch (key) {
    case 'rating':
      return v.rating;
    case 'swing':
      return v.swing;
    case 'kills':
      return v.kills * 1000 - v.deaths;
    case 'kdDiff':
      return v.kdDiff;
    case 'adr':
      return v.adr;
    case 'kastPercent':
      return v.kastPercent;
    case 'hsPercent':
      return v.hsPercent;
    case 'openingDiff':
      return v.openingKills - v.openingDeaths + v.openingKills * 0.01;
    case 'multiKills':
      return v.multiKillTotal;
    case 'clutchWins':
      return v.clutchWins;
    default:
      return v.rating;
  }
}

function sortScoreboardPlayers(list) {
  const mult = state.sortDir === 'asc' ? 1 : -1;
  return [...list].sort((a, b) => {
    const va = getScoreboardSortValue(a, state.sortKey);
    const vb = getScoreboardSortValue(b, state.sortKey);
    if (va === null && vb === null) {
      return String(a.name || '').localeCompare(String(b.name || ''));
    }
    if (va === null) return 1;
    if (vb === null) return -1;
    if (typeof va === 'string' && typeof vb === 'string') {
      return va.localeCompare(vb) * mult;
    }
    if (va !== vb) return (va - vb) * mult;
    const ra = getScoreboardView(a).rating;
    const rb = getScoreboardView(b).rating;
    if (ra === null && rb === null) {
      return String(a.name || '').localeCompare(String(b.name || ''));
    }
    if (ra === null) return 1;
    if (rb === null) return -1;
    if (rb !== ra) return rb - ra;
    return num(b.rating) - num(a.rating);
  });
}

function buildSortableHeaderHtml(columns, activeSortKey, activeSortDir) {
  return `
    <tr>
      ${columns
        .map((col) => {
          const isSorted = activeSortKey === col.key;
          const arrow = isSorted ? (activeSortDir === 'desc' ? '▼' : '▲') : '';
          const ariaSort = isSorted ? (activeSortDir === 'desc' ? 'descending' : 'ascending') : 'none';
          const tipTitle = col.tipTitle || col.label;
          const tipAttr = col.tip
            ? `data-tip-title="${esc(tipTitle)}" data-tip-body="${esc(col.tip)}"`
            : '';
          return `
            <th scope="col" aria-sort="${ariaSort}">
              <button
                class="sort-btn ${isSorted ? 'sorted' : ''} ${col.tip ? 'has-tip' : ''}"
                type="button"
                data-sort="${col.key}"
                ${tipAttr}
              >
                <span class="col-label">${esc(col.label)}</span>
                ${arrow ? `<span class="sort-arrow" aria-hidden="true">${arrow}</span>` : ''}
              </button>
            </th>
          `;
        })
        .join('')}
    </tr>
  `;
}

function buildTeamGroupRowHtml(teamCode, colSpan) {
  const info = state.analysis.matchInfo;
  const summary = teamCode === 'A' ? info.teamA : info.teamB;
  const startSide = normSide(summary?.startingSide) || (teamCode === 'A' ? 'CT' : 'T');
  const teamName = summary?.name || `Team ${teamCode}`;
  const score = num(summary?.score);
  const halfA = num(summary?.firstHalfScore);
  const halfB = num(summary?.secondHalfScore);

  return `
    <tr class="team-group-row">
      <td colspan="${colSpan}">
        <div class="team-group-inner">
          <span class="team-group-left">
            <span class="side-tag ${startSide.toLowerCase()}">Start ${startSide}</span>
            <span>${esc(teamName)}</span>
          </span>
          <span class="team-group-score">${score} <span class="team-halves">(${halfA}–${halfB})</span></span>
        </div>
      </td>
    </tr>
  `;
}

function renderScoreboard() {
  const players = state.analysis?.players || [];
  const sideLabel = state.sideFilter === 'CT' ? 'CT' : state.sideFilter === 'T' ? 'T' : '';
  const hasAnySideStats =
    sideLabel !== '' && players.some((p) => getScoreboardView(p).hasSideStats);

  dom['scoreboard-context'].textContent =
    state.sideFilter === 'ALL'
      ? 'Click any player for full Rating breakdown, aim profile & round swings'
      : hasAnySideStats
        ? `Showing ${sideLabel}-side stats only · Click any player for full match breakdown`
        : `Showing ${sideLabel}-side Rating & Round Swing splits (full-match combat columns · legacy match data)`;

  const headerColumns = resolveScoreboardColumns(sideLabel, hasAnySideStats);
  dom['scoreboard-thead'].innerHTML = buildSortableHeaderHtml(
    headerColumns,
    state.sortKey,
    state.sortDir
  );

  const query = state.searchQuery.trim().toLowerCase();
  const filtered = query
    ? players.filter((p) => String(p.name || '').toLowerCase().includes(query))
    : players;

  if (filtered.length === 0) {
    dom['scoreboard-tbody'].innerHTML = `
      <tr>
        <td colspan="${SCOREBOARD_COLUMNS.length}" class="empty-table-msg">
          No players match "${esc(state.searchQuery)}".
        </td>
      </tr>
    `;
    return;
  }

  const maxAbsSwing = Math.max(
    6,
    ...players.map((p) => {
      const sw = getScoreboardView(p).swing;
      return sw !== null ? Math.abs(sw) : 0;
    })
  );

  const renderRow = (p) => {
    const v = getScoreboardView(p);
    const noData = v.noData;

    const ratingHtml =
      noData || v.rating === null
        ? `<span class="rating-pill text-muted" title="${esc(`${sideLabel} side · 0 rounds`)}">—</span>`
        : `<span class="rating-pill ${ratingTier(v.rating)}"${
            v.hasSideStats
              ? ` title="${esc(`${sideLabel} side · ${v.roundsPlayed} ${v.roundsPlayed === 1 ? 'round' : 'rounds'}`)}"`
              : ''
          }>${v.rating.toFixed(2)}</span>`;

    let swingHtml;
    if (noData || v.swing === null) {
      swingHtml = `
        <div class="swing-cell">
          <span class="swing-val flat">—</span>
          <span class="diverge-track" aria-hidden="true">
            <span class="diverge-center"></span>
          </span>
        </div>
      `;
    } else {
      const sCls = swingClass(v.swing);
      const barPct = Math.min(50, (Math.abs(v.swing) / maxAbsSwing) * 50);
      swingHtml = `
        <div class="swing-cell">
          <span class="swing-val ${sCls}">${fmtSigned(v.swing, 2, '%')}</span>
          <span class="diverge-track" aria-hidden="true">
            <span class="diverge-center"></span>
            ${barPct > 0.4 ? `<span class="diverge-fill ${sCls === 'neg' ? 'neg' : 'pos'}" style="width:${barPct.toFixed(1)}%"></span>` : ''}
          </span>
        </div>
      `;
    }

    const kdCls = noData ? 'text-muted' : statPolarityClass(v.kdRatio, 1.2, 0.85, 'val-strong');
    const kdText = noData ? '0–0' : `${v.kills}–${v.deaths}`;

    const kdDiffCls = noData
      ? 'text-muted'
      : v.kdDiff > 0
        ? 'stat-pos'
        : v.kdDiff < 0
          ? 'stat-neg'
          : 'text-muted';
    const kdDiffText = noData ? '—' : fmtSignedInt(v.kdDiff);

    const adrCls = noData || v.adr === null ? 'text-muted' : statPolarityClass(v.adr, 85.0, 60.0, 'val-strong');
    const adrText = noData || v.adr === null ? '—' : v.adr.toFixed(1);

    const kastCls = noData || v.kastPercent === null ? 'text-muted' : statPolarityClass(v.kastPercent, 78.0, 60.0);
    const kastText = noData || v.kastPercent === null ? '—' : `${v.kastPercent.toFixed(1)}%`;

    const hsCls = noData || v.hsPercent === null ? 'text-muted' : v.hsPercent >= 55.0 ? 'stat-accent' : '';
    const hsText = noData || v.hsPercent === null ? '—' : `${Math.round(v.hsPercent)}%`;

    const openingCls = noData
      ? 'text-muted'
      : v.openingKills > v.openingDeaths
        ? 'stat-pos'
        : v.openingKills < v.openingDeaths
          ? 'stat-neg'
          : v.openingKills === 0
            ? 'text-muted'
            : '';
    const openingText = noData ? '—' : `${v.openingKills}:${v.openingDeaths}`;

    const mk = v.multiKills;
    const mkTotal = v.multiKillTotal;
    const mkCls = noData ? 'text-muted' : mkTotal >= 4 ? 'stat-pos' : mkTotal > 0 ? 'val-strong' : 'text-muted';
    const mkTitle = `2K: ${num(mk.k2)} · 3K: ${num(mk.k3)} · 4K: ${num(mk.k4)} · 5K: ${num(mk.k5)}`;

    const cl = v.clutches;
    const clWins = v.clutchWins;
    const clCls = !noData && clWins > 0 ? 'stat-pos' : 'text-muted';
    const clTitle = `1v1: ${num(cl.v1)} · 1v2: ${num(cl.v2)} · 1v3: ${num(cl.v3)} · 1v4: ${num(cl.v4)} · 1v5: ${num(cl.v5)} (${num(cl.attempts)} attempts)`;

    return `
      <tr class="player-row" tabindex="0" data-steam-id="${esc(p.steamId)}" aria-label="Inspect ${esc(p.name)}">
        <td>
          <div class="player-cell">
            <span class="player-name">${esc(p.name)}</span>
          </div>
        </td>
        <td>${ratingHtml}</td>
        <td>${swingHtml}</td>
        <td class="${kdCls}">${kdText}</td>
        <td class="${kdDiffCls}">${kdDiffText}</td>
        <td class="${adrCls}">${adrText}</td>
        <td class="${kastCls}">${kastText}</td>
        <td class="${hsCls}">${hsText}</td>
        <td class="${openingCls}">${openingText}</td>
        <td class="${mkCls}"${noData ? '' : ` title="${esc(mkTitle)}"`}>${!noData && mkTotal > 0 ? mkTotal : '—'}</td>
        <td class="${clCls}"${noData ? '' : ` title="${esc(clTitle)}"`}>${!noData && clWins > 0 ? clWins : '—'}</td>
      </tr>
    `;
  };

  const groups = [
    { code: 'A', players: sortScoreboardPlayers(filtered.filter((p) => p.team === 'A')) },
    { code: 'B', players: sortScoreboardPlayers(filtered.filter((p) => p.team === 'B')) },
  ].filter((g) => g.players.length > 0);

  dom['scoreboard-tbody'].innerHTML = groups
    .map(
      (g) =>
        buildTeamGroupRowHtml(g.code, SCOREBOARD_COLUMNS.length) +
        g.players.map(renderRow).join('')
    )
    .join('');
}

// ============================================================================
// 12. Aim Stats Tab Renderer
// ============================================================================

function getAimSortValue(entry, key) {
  switch (key) {
    case 'name':
      return String(entry.name || '').toLowerCase();
    case 'avgTimeToDamageMs':
      return entry.avgTimeToDamageMs !== null && entry.avgTimeToDamageMs >= 0
        ? entry.avgTimeToDamageMs
        : null;
    case 'avgTimeToKillMs':
      return entry.avgTimeToKillMs !== null && entry.avgTimeToKillMs >= 0
        ? entry.avgTimeToKillMs
        : null;
    case 'headAccuracyPercent':
      return entry.headAccuracyPercent;
    case 'accuracyPercent':
      return entry.spottedAccuracyPercent !== null
        ? entry.spottedAccuracyPercent
        : entry.accuracyPercent;
    case 'headshotKillPercent':
      return entry.headshotKillPercent;
    case 'counterStrafePercent':
      return entry.counterStrafePercent;
    case 'firstBulletAccuracyPercent':
      return entry.firstBulletAccuracyPercent;
    case 'avgDamagePerShot':
      return entry.avgDamagePerShot;
    case 'hitgroupHead':
      return entry.hitgroups.total > 0 ? entry.hitgroups.pct.head : null;
    default:
      return entry.avgTimeToDamageMs;
  }
}

function sortAimEntries(list) {
  const mult = state.aimSortDir === 'asc' ? 1 : -1;
  return [...list].sort((a, b) => {
    const va = getAimSortValue(a, state.aimSortKey);
    const vb = getAimSortValue(b, state.aimSortKey);

    if (va === null && vb === null) return a.name.localeCompare(b.name);
    if (va === null) return 1;
    if (vb === null) return -1;

    if (typeof va === 'string' && typeof vb === 'string') {
      return va.localeCompare(vb) * mult;
    }
    if (va !== vb) return (va - vb) * mult;
    return a.name.localeCompare(b.name);
  });
}

function buildHitgroupBarHtml(entry, barClass = 'hitgroup-bar') {
  const hg = entry.hitgroups;
  if (hg.total <= 0) {
    return `<span class="text-muted">No hits</span>`;
  }

  const segments = HITGROUP_ZONES.map((zone) => {
    const pct = hg.pct[zone.key];
    if (pct <= 0) return '';
    return `<span class="hitgroup-seg ${zone.cls}" style="width:${pct.toFixed(1)}%"></span>`;
  }).join('');

  return `
    <div class="hitgroup-cell">
      <div class="${barClass}" data-hg-steam-id="${esc(entry.steamId)}" aria-label="Hitgroup distribution for ${esc(entry.name)}">
        ${segments}
      </div>
      <span class="hitgroup-pct-label">${Math.round(hg.pct.head)}% Head</span>
    </div>
  `;
}

function buildHitgroupTooltipHtml(entry) {
  const hg = entry.hitgroups;
  const rows = HITGROUP_ZONES.map(
    (z) => `
      <div class="tt-hg-row">
        <span class="tt-hg-left"><span class="hg-dot ${z.cls}"></span>${z.label}</span>
        <span class="mono">${hg.pct[z.key].toFixed(1)}% <span class="text-muted">(${hg[z.key]})</span></span>
      </div>
    `
  ).join('');

  return `
    <div class="tt-head">
      <span>${esc(entry.name)} · Hit Zones</span>
      <span class="mono text-muted">${hg.total} hits</span>
    </div>
    <div class="tt-hg-grid">${rows}</div>
  `;
}

function renderAimStats() {
  const list = state.normalizedAimList;
  const hasFirstBullet = list.some((e) => e.firstBulletAccuracyPercent !== null);
  const columns = hasFirstBullet
    ? AIM_COLUMNS
    : AIM_COLUMNS.filter((c) => c.key !== 'firstBulletAccuracyPercent');

  dom['aim-thead'].innerHTML = buildSortableHeaderHtml(
    columns,
    state.aimSortKey,
    state.aimSortDir
  );

  if (list.length === 0) {
    dom['aim-tbody'].innerHTML = `
      <tr>
        <td colspan="${columns.length}" class="empty-table-msg">
          Aim telemetry was not recorded for this match.
        </td>
      </tr>
    `;
    return;
  }

  const query = state.aimSearchQuery.trim().toLowerCase();
  const filtered = query
    ? list.filter((e) => String(e.name || '').toLowerCase().includes(query))
    : list;

  if (filtered.length === 0) {
    dom['aim-tbody'].innerHTML = `
      <tr>
        <td colspan="${columns.length}" class="empty-table-msg">
          No players match "${esc(state.aimSearchQuery)}".
        </td>
      </tr>
    `;
    return;
  }

  const renderRow = (entry) => {
    const hasSpottedAcc = entry.spottedAccuracyPercent !== null;
    const displayAcc = hasSpottedAcc ? entry.spottedAccuracyPercent : entry.accuracyPercent;
    const ttdCls = msSpeedClass(entry.avgTimeToDamageMs, 510, 660);
    const ttkCls = msSpeedClass(entry.avgTimeToKillMs, 680, 920);
    const headAccCls = statPolarityClass(entry.headAccuracyPercent, 28.0, 15.0, 'val-strong');
    const accCls = hasSpottedAcc
      ? statPolarityClass(entry.spottedAccuracyPercent, 34.0, 20.0)
      : statPolarityClass(entry.accuracyPercent, 22.0, 12.0);
    const hsKillCls = entry.headshotKillPercent !== null && entry.headshotKillPercent >= 55.0 ? 'stat-accent' : '';
    const csCls = statPolarityClass(entry.counterStrafePercent, 85.0, 70.0);
    const fbCls = statPolarityClass(entry.firstBulletAccuracyPercent, 35.0, 18.0);
    const dpsCls = statPolarityClass(entry.avgDamagePerShot, 14.0, 7.0, 'val-strong');
    const allShotsAccText = entry.accuracyPercent !== null ? `${entry.accuracyPercent.toFixed(1)}%` : '—';
    const shotTitle = hasSpottedAcc
      ? `Spotted: ${entry.spottedAccuracyPercent.toFixed(1)}% · All shots: ${allShotsAccText} (${entry.shotsHit} hits / ${entry.shotsFired} shots)`
      : `${entry.shotsHit} hits / ${entry.shotsFired} shots fired`;
    const headTitle = `${entry.headHits} head hits / ${entry.hitgroups.total} total hits`;

    return `
      <tr class="player-row" tabindex="0" data-steam-id="${esc(entry.steamId)}" aria-label="Inspect ${esc(entry.name)}">
        <td>
          <div class="player-cell">
            <span class="player-name">${esc(entry.name)}</span>
          </div>
        </td>
        <td>
          <span class="aim-ms-pill ${ttdCls}">${fmtMs(entry.avgTimeToDamageMs)}</span>
        </td>
        <td>
          <span class="aim-ms-pill ${ttkCls}">${fmtMs(entry.avgTimeToKillMs)}</span>
        </td>
        <td class="${headAccCls}" title="${esc(headTitle)}">${fmtPct(entry.headAccuracyPercent, 1)}</td>
        <td class="${accCls}" title="${esc(shotTitle)}">${fmtPct(displayAcc, 1)}</td>
        <td class="${hsKillCls}">${fmtPct(entry.headshotKillPercent, 0)}</td>
        <td class="${csCls}">${fmtPct(entry.counterStrafePercent, 1)}</td>
        ${hasFirstBullet ? `<td class="${fbCls}">${fmtPct(entry.firstBulletAccuracyPercent, 1)}</td>` : ''}
        <td class="${dpsCls}">${entry.avgDamagePerShot !== null ? entry.avgDamagePerShot.toFixed(1) : '—'}</td>
        <td>${buildHitgroupBarHtml(entry)}</td>
      </tr>
    `;
  };

  const groups = [
    { code: 'A', entries: sortAimEntries(filtered.filter((e) => e.team === 'A')) },
    { code: 'B', entries: sortAimEntries(filtered.filter((e) => e.team === 'B')) },
  ].filter((g) => g.entries.length > 0);

  dom['aim-tbody'].innerHTML = groups
    .map(
      (g) =>
        buildTeamGroupRowHtml(g.code, columns.length) +
        g.entries.map(renderRow).join('')
    )
    .join('');
}

// ============================================================================
// 13. Rounds Tab — Round Strip, Win Probability SVG & Event Ledger
// ============================================================================

function getSelectedRoundObj() {
  return state.roundsByNum.get(state.selectedRound) || state.analysis?.rounds?.[0] || null;
}

function renderRoundStrip() {
  const rounds = state.analysis?.rounds || [];
  if (rounds.length === 0) {
    dom['round-strip'].innerHTML = '<span class="panel-hint">No competitive rounds found.</span>';
    return;
  }

  const parts = [];
  for (const r of rounds) {
    const side = normSide(r.winnerSide) || 'CT';
    const sideCls = side.toLowerCase();
    const reason = normEndReason(r.endReason);
    const isSelected = r.roundNumber === state.selectedRound;

    if (r.roundNumber === 13) {
      parts.push(`
        <div class="halftime-divider" aria-hidden="true" title="Halftime Side Swap">
          <span class="halftime-line"></span>
          <span>HT</span>
          <span class="halftime-line"></span>
        </div>
      `);
    } else if (r.roundNumber === 25) {
      parts.push(`
        <div class="halftime-divider" aria-hidden="true" title="Overtime">
          <span class="halftime-line"></span>
          <span>OT</span>
          <span class="halftime-line"></span>
        </div>
      `);
    }

    parts.push(`
      <button
        id="round-cell-${r.roundNumber}"
        class="round-cell ${sideCls} ${isSelected ? 'selected' : ''}"
        type="button"
        role="tab"
        aria-selected="${isSelected ? 'true' : 'false'}"
        aria-label="Round ${r.roundNumber}, ${side} win (${reason.label}), score ${num(r.scoreA)} to ${num(r.scoreB)}"
        data-round="${r.roundNumber}"
      >
        <span class="round-cell-num">R${r.roundNumber}</span>
        <span class="round-cell-icon">${outcomeIconSvg(reason.key)}</span>
        <span class="round-cell-bar"></span>
      </button>
    `);
  }

  dom['round-strip'].innerHTML = parts.join('');
}

function selectRound(roundNumber, switchToTab = false) {
  if (!state.roundsByNum.has(roundNumber)) return;

  const prevRound = state.selectedRound;
  state.selectedRound = roundNumber;

  if (switchToTab && state.activeTab !== 'rounds') {
    setActiveTab('rounds');
  }

  if (state.dirty.rounds) {
    renderRoundStrip();
    renderSelectedRound();
    state.dirty.rounds = false;
    return;
  }

  if (prevRound !== roundNumber) {
    const prevBtn = document.getElementById(`round-cell-${prevRound}`);
    if (prevBtn) {
      prevBtn.classList.remove('selected');
      prevBtn.setAttribute('aria-selected', 'false');
    }
    const nextBtn = document.getElementById(`round-cell-${roundNumber}`);
    if (nextBtn) {
      nextBtn.classList.add('selected');
      nextBtn.setAttribute('aria-selected', 'true');
      nextBtn.scrollIntoView({ behavior: 'smooth', block: 'nearest', inline: 'nearest' });
    }
  }

  renderSelectedRound();
}

function renderSelectedRound() {
  const rounds = state.analysis?.rounds || [];
  const r = getSelectedRoundObj();

  const idx = rounds.findIndex((item) => item.roundNumber === r?.roundNumber);
  dom['prev-round-btn'].disabled = idx <= 0;
  dom['next-round-btn'].disabled = idx < 0 || idx >= rounds.length - 1;

  if (!r) {
    dom['round-summary-bar'].innerHTML = '<span class="panel-hint">No round data available.</span>';
    dom['win-prob-chart'].innerHTML = '';
    dom['event-ledger'].innerHTML = '';
    dom['ledger-count'].textContent = '0 events';
    state.currentTimelineCoords = [];
    state.currentChartMetrics = null;
    replayViewer?.loadRound({
      mapName: state.analysis?.matchInfo?.mapName || '',
      round: null,
      ctTeamName: 'Counter-Terrorists',
      tTeamName: 'Terrorists',
    });
    return;
  }

  const winnerSide = normSide(r.winnerSide) || 'CT';
  const reason = normEndReason(r.endReason);
  const winnerTeamName = teamDisplayName(r.winner);
  const ctTeamName = teamDisplayName(r.ctTeam);
  const tTeamName = teamDisplayName(r.tTeam);

  const mvpSwing = num(r.mvpSwingPercent, 0);
  const mvpCls = swingClass(mvpSwing);

  dom['round-summary-bar'].innerHTML = `
    <div class="round-summary-left">
      <span class="round-heading">Round ${r.roundNumber}</span>
      <span class="round-score-chip">${num(r.scoreA)} — ${num(r.scoreB)}</span>
      <span class="side-tag ${winnerSide.toLowerCase()}">${winnerSide} Win</span>
      <span class="round-outcome-text">${esc(winnerTeamName)} · ${esc(reason.label)}</span>
    </div>

    <div class="round-summary-right">
      <div class="econ-pair" aria-label="Round economy">
        <span class="econ-side" title="${esc(ctTeamName)} CT equipment value">
          <span class="side-tag ct">CT</span>
          <span class="buy-badge">${esc(fmtBuyType(r.buyTypeCt))}</span>
          <span class="econ-val">${fmtCurrency(r.ctEquipValue)}</span>
        </span>
        <span class="econ-side" title="${esc(tTeamName)} T equipment value">
          <span class="side-tag t">T</span>
          <span class="buy-badge">${esc(fmtBuyType(r.buyTypeT))}</span>
          <span class="econ-val">${fmtCurrency(r.tEquipValue)}</span>
        </span>
      </div>

      ${
        r.mvpName
          ? `
        <button id="round-mvp-inspect-btn" class="round-mvp-btn" type="button" data-steam-id="${esc(r.mvpSteamId || '')}" title="Inspect Round MVP">
          <span class="section-label">Round MVP</span>
          <strong>${esc(r.mvpName)}</strong>
          <span class="mono ${mvpCls === 'pos' ? (winnerSide === 'T' ? 'text-t' : 'text-ct') : mvpCls === 'neg' ? 'text-neg' : 'text-muted'}">${fmtSigned(mvpSwing, 1, '%')}</span>
        </button>
      `
          : ''
      }
    </div>
  `;

  renderWinProbChart(r);
  renderEventLedger(r);
  replayViewer?.loadRound({
    mapName: state.analysis?.matchInfo?.mapName || '',
    round: r,
    ctTeamName,
    tTeamName,
  });
}

function updateWinProbPlayhead(tSec) {
  const line = document.getElementById('win-prob-playhead');
  const m = state.currentChartMetrics;
  if (!line || !m) return;

  if (tSec === null || tSec === undefined || !Number.isFinite(tSec)) {
    line.classList.add('hidden');
    return;
  }

  const clampedT = Math.max(0, Math.min(m.maxTime, tSec));
  const x = m.padLeft + (clampedT / m.maxTime) * m.plotW;
  line.setAttribute('x1', x.toFixed(1));
  line.setAttribute('x2', x.toFixed(1));
  line.classList.remove('hidden');
}

function renderWinProbChart(round) {
  const timeline = Array.isArray(round.winProbTimeline) ? round.winProbTimeline : [];
  if (timeline.length === 0) {
    state.currentTimelineCoords = [];
    state.currentChartMetrics = null;
    dom['win-prob-chart'].innerHTML =
      '<div class="empty-table-msg">No win-probability timeline points recorded for this round.</div>';
    return;
  }

  const points = timeline.map((pt, index) => ({
    index,
    t: Math.max(0, num(pt.timeSeconds, 0)),
    prob: normProb(pt.ctWinProb),
    label: pt.label || 'State update',
  }));

  const plantTime = getRoundPlantTime(round);
  const maxTime = Math.max(20, num(round.replay?.durationSeconds, 0), ...points.map((p) => p.t));
  const width = 620;
  const height = 256;
  const pad = { top: 18, right: 26, bottom: 30, left: 46 };
  const plotW = width - pad.left - pad.right;
  const plotH = height - pad.top - pad.bottom;

  state.currentChartMetrics = { padLeft: pad.left, plotW, padTop: pad.top, plotH, maxTime, plantTime };

  const xOf = (t) => pad.left + (t / maxTime) * plotW;
  const yOf = (p) => pad.top + (1 - p) * plotH;
  const midY = yOf(0.5);

  const coords = points.map((p) => ({ ...p, x: xOf(p.t), y: yOf(p.prob) }));
  state.currentTimelineCoords = coords;

  let lineD = `M ${coords[0].x.toFixed(1)} ${coords[0].y.toFixed(1)}`;
  for (let i = 1; i < coords.length; i++) {
    lineD += ` H ${coords[i].x.toFixed(1)} V ${coords[i].y.toFixed(1)}`;
  }

  const lastX = coords[coords.length - 1].x.toFixed(1);
  const firstX = coords[0].x.toFixed(1);
  const areaD = `${lineD} L ${lastX} ${midY.toFixed(1)} L ${firstX} ${midY.toFixed(1)} Z`;

  const xTickCount = 5;
  const xTicks = [];
  for (let i = 0; i <= xTickCount; i++) {
    const tVal = (maxTime * i) / xTickCount;
    xTicks.push({ x: xOf(tVal), label: fmtChartClock(tVal, plantTime) });
  }

  const clipCtId = `clip-ct-r${round.roundNumber}`;
  const clipTId = `clip-t-r${round.roundNumber}`;

  const yTicks = [
    { p: 1.0, label: '100%', cls: 'chart-axis-ct' },
    { p: 0.75, label: '75%', cls: '' },
    { p: 0.5, label: '50%', cls: '' },
    { p: 0.25, label: '25%', cls: '' },
    { p: 0.0, label: '0%', cls: 'chart-axis-t' },
  ];

  dom['win-prob-chart'].innerHTML = `
    <svg class="win-prob-svg" viewBox="0 0 ${width} ${height}" role="img" aria-label="CT and T win probability chart for round ${round.roundNumber}">
      <defs>
        <clipPath id="${clipCtId}">
          <rect x="${pad.left}" y="${pad.top}" width="${plotW}" height="${(midY - pad.top).toFixed(1)}"></rect>
        </clipPath>
        <clipPath id="${clipTId}">
          <rect x="${pad.left}" y="${midY.toFixed(1)}" width="${plotW}" height="${(pad.top + plotH - midY).toFixed(1)}"></rect>
        </clipPath>
      </defs>

      ${yTicks
        .map((tk) => {
          const y = yOf(tk.p).toFixed(1);
          const isMid = tk.p === 0.5;
          return `
            <line
              x1="${pad.left}" y1="${y}"
              x2="${width - pad.right}" y2="${y}"
              stroke="${isMid ? 'var(--border-strong)' : 'var(--border-subtle)'}"
              stroke-width="${isMid ? '1.2' : '1'}"
              ${isMid ? 'stroke-dasharray="4 4"' : ''}
            ></line>
            <text x="${pad.left - 8}" y="${(Number(y) + 3.5).toFixed(1)}" text-anchor="end" class="chart-axis-text ${tk.cls}">${tk.label}</text>
          `;
        })
        .join('')}

      <text x="${pad.left + 6}" y="${pad.top + 11}" class="chart-axis-text chart-axis-ct">CT</text>
      <text x="${pad.left + 6}" y="${pad.top + plotH - 5}" class="chart-axis-text chart-axis-t">T</text>

      <path d="${areaD}" fill="var(--ct-bar)" clip-path="url(#${clipCtId})"></path>
      <path d="${areaD}" fill="var(--t-bar)" clip-path="url(#${clipTId})"></path>

      <path d="${lineD}" fill="none" stroke="var(--text-primary)" stroke-width="2" stroke-linejoin="round" stroke-linecap="round"></path>

      <line x1="${pad.left}" y1="${pad.top + plotH}" x2="${width - pad.right}" y2="${pad.top + plotH}" stroke="var(--border)" stroke-width="1"></line>
      ${xTicks
        .map(
          (tk) => `
            <line x1="${tk.x.toFixed(1)}" y1="${pad.top + plotH}" x2="${tk.x.toFixed(1)}" y2="${pad.top + plotH + 4}" stroke="var(--border-strong)" stroke-width="1"></line>
            <text x="${tk.x.toFixed(1)}" y="${height - 8}" text-anchor="middle" class="chart-axis-text">${tk.label}</text>
          `
        )
        .join('')}

      <line
        id="win-prob-playhead"
        class="win-prob-playhead hidden"
        x1="${pad.left}"
        y1="${pad.top}"
        x2="${pad.left}"
        y2="${pad.top + plotH}"
      ></line>

      ${coords
        .map((pt, i) => {
          const isCtFav = pt.prob >= 0.5;
          const fill = isCtFav ? 'var(--ct)' : 'var(--t)';
          const isBomb = /plant|defus|explod/i.test(pt.label);
          const radius = isBomb ? 5.2 : 4.2;
          return `
            <g class="chart-node-group" data-pt-index="${i}" data-pt-time="${pt.t.toFixed(2)}">
              <circle cx="${pt.x.toFixed(1)}" cy="${pt.y.toFixed(1)}" r="12" fill="transparent" class="chart-hit"></circle>
              <circle
                cx="${pt.x.toFixed(1)}"
                cy="${pt.y.toFixed(1)}"
                r="${radius}"
                data-base-r="${radius}"
                fill="${fill}"
                stroke="var(--bg-surface)"
                stroke-width="2"
                class="chart-dot"
                tabindex="0"
                role="button"
                aria-label="${esc(fmtChartClock(pt.t, plantTime))}: ${esc(pt.label)}, CT ${Math.round(pt.prob * 100)}%"
              ></circle>
            </g>
          `;
        })
        .join('')}
    </svg>
  `;
}

function renderEventLedger(round) {
  const events = Array.isArray(round.events) ? round.events : [];
  dom['ledger-count'].textContent = `${events.length} event${events.length === 1 ? '' : 's'}`;

  if (events.length === 0) {
    dom['event-ledger'].innerHTML =
      '<li class="empty-table-msg">No impact events logged in this round.</li>';
    return;
  }

  const plantTime = getRoundPlantTime(round);
  let bombPlanted = false;

  dom['event-ledger'].innerHTML = events
    .map((ev, idx) => {
      const eType = normEventType(ev.eventType);
      if (eType === 'bomb_planted') bombPlanted = true;
      const isSuicide = String(ev.eventType ?? '').toLowerCase() === 'suicide';
      const defaultSide = eType === 'bomb_planted' || eType === 'bomb_exploded' ? 'T' : 'CT';
      const actorSide = normSide(ev.actorSide) || defaultSide;
      const targetSide = normSide(ev.targetSide) || (actorSide === 'CT' ? 'T' : 'CT');
      const probBeforePct = normProb(ev.ctWinProbBefore) * 100;
      const probAfterPct = normProb(ev.ctWinProbAfter) * 100;
      const probBeforeStr = probBeforePct.toFixed(1);
      const probAfterStr = probAfterPct.toFixed(1);
      const actorSwing = num(ev.actorSwingPercent, 0);
      const targetSwing = num(ev.targetSwingPercent, 0);
      const displaySwing = isSuicide && Math.abs(actorSwing) < 0.05 ? targetSwing : actorSwing;
      const sCls = swingClass(displaySwing);
      const swingColorCls =
        sCls === 'pos'
          ? actorSide === 'T'
            ? 'text-t'
            : 'text-ct'
          : sCls === 'neg'
            ? 'text-neg'
            : 'text-muted';
      const weapon = fmtWeapon(ev.weapon);

      const actorHtml = ev.actorName
        ? `<button class="actor-link ${actorSide.toLowerCase()}" type="button" data-steam-id="${esc(ev.actorSteamId || '')}">${esc(ev.actorName)}</button>`
        : `<span class="text-muted">Unknown</span>`;

      let actionHtml = '';
      if (eType === 'kill') {
        const targetHtml = ev.targetName
          ? `<button class="actor-link ${targetSide.toLowerCase()}" type="button" data-steam-id="${esc(ev.targetSteamId || '')}">${esc(ev.targetName)}</button>`
          : '';
        actionHtml = `
          ${actorHtml}
          <span class="ledger-weapon">${weapon ? `[${esc(weapon)}]` : 'eliminated'}</span>
          ${targetHtml}
          ${ev.headshot ? '<span class="event-tag hs">HS</span>' : ''}
          ${ev.isOpening ? '<span class="event-tag opening">Opening</span>' : ''}
          ${ev.isTrade ? '<span class="event-tag trade">Trade</span>' : ''}
        `;
      } else if (eType === 'bomb_planted') {
        actionHtml = `${actorHtml} <span class="event-tag bomb">Planted C4</span>`;
      } else if (eType === 'bomb_defused') {
        actionHtml = `${actorHtml} <span class="event-tag bomb">Defused C4</span>`;
      } else if (eType === 'bomb_exploded') {
        actionHtml = `<span class="event-tag bomb">C4 Exploded</span>`;
      } else {
        actionHtml = `${actorHtml} <span class="ledger-weapon">${esc(ev.eventType || 'Event')}</span>`;
      }

      const aliveText = `${num(ev.ctAliveBefore, 0)}v${num(ev.tAliveBefore, 0)}`;
      const tSec = Math.max(0, num(ev.timeSeconds, 0));
      const isPostPlant =
        plantTime !== null &&
        (bombPlanted ||
          eType === 'bomb_planted' ||
          eType === 'bomb_defused' ||
          eType === 'bomb_exploded' ||
          tSec > plantTime + 1e-6);

      let timeHtml;
      let aliveHtml;
      if (!isPostPlant) {
        const roundRem = Math.max(0, Math.ceil(ROUND_DURATION_SECONDS - tSec - 1e-6));
        const timeCls = roundRem <= 10 ? 'ledger-time urgent' : 'ledger-time';
        timeHtml = `<span class="${timeCls}" title="Round time remaining">${fmtRoundCountdown(tSec)}</span>`;
        aliveHtml = `<span class="ledger-alive" title="CT vs T alive before event">${aliveText}</span>`;
      } else {
        const elapsedSincePlant = Math.max(0, tSec - plantTime);
        const isExploded = eType === 'bomb_exploded';
        const isDefused = eType === 'bomb_defused';
        const bombRem = isExploded
          ? 0
          : Math.max(0, Math.ceil(C4_TIMER_SECONDS - elapsedSincePlant - 1e-6));
        const bombClock = isExploded ? '0:00' : fmtBombCountdown(elapsedSincePlant);
        const bombClasses = ['ledger-alive', 'bomb-timer'];
        if (bombRem <= 10 && !isDefused) bombClasses.push('bomb-urgent');
        if (isDefused) bombClasses.push('bomb-defused');
        if (isExploded) bombClasses.push('bomb-exploded');
        const bombTitle = isDefused
          ? `C4 Defused (${bombClock} left) · ${aliveText} alive`
          : isExploded
            ? `C4 Exploded (0:00) · ${aliveText} alive`
            : `C4 Timer: ${bombClock} left · ${aliveText} alive`;
        timeHtml = '<span class="ledger-time post-plant" aria-hidden="true"></span>';
        aliveHtml = `<span class="${bombClasses.join(' ')}" title="${esc(bombTitle)}">${bombClock}</span>`;
      }

      const swingTitle = ev.targetName
        ? `CT Win Chance: ${probBeforeStr}% → ${probAfterStr}% · ${ev.actorName || 'Actor'} (${actorSide}): ${fmtSigned(actorSwing, 1, '%')} · ${ev.targetName} (${targetSide}): ${fmtSigned(targetSwing, 1, '%')}`
        : `CT Win Chance: ${probBeforeStr}% → ${probAfterStr}% · ${actorSide} Swing: ${fmtSigned(displaySwing, 1, '%')}`;

      return `
        <li class="ledger-row" data-event-index="${idx}" data-event-time="${tSec.toFixed(2)}">
          ${timeHtml}
          ${aliveHtml}
          <div class="ledger-desc">${actionHtml}</div>
          <span class="ledger-prob" title="CT Win Probability shift">${probBeforeStr}% → ${probAfterStr}%</span>
          <span class="ledger-swing ${swingColorCls}" title="${esc(swingTitle)}">${fmtSigned(displaySwing, 1, '%')}</span>
        </li>
      `;
    })
    .join('');
}

function highlightLedgerByTime(tSec) {
  clearLedgerHighlight();
  const rows = dom['event-ledger'].querySelectorAll('.ledger-row');
  for (const row of rows) {
    if (Math.abs(Number(row.dataset.eventTime) - tSec) < 0.35) {
      row.classList.add('highlighted');
    }
  }
}

function clearLedgerHighlight() {
  dom['event-ledger'].querySelectorAll('.ledger-row.highlighted').forEach((el) => {
    el.classList.remove('highlighted');
  });
}

function highlightChartDotByTime(tSec) {
  clearChartDotHighlight();
  const groups = dom['win-prob-chart'].querySelectorAll('.chart-node-group');
  for (const g of groups) {
    if (Math.abs(Number(g.dataset.ptTime) - tSec) < 0.35) {
      const dot = g.querySelector('.chart-dot');
      if (dot) {
        dot.classList.add('active');
        dot.setAttribute('r', '6');
      }
    }
  }
}

function clearChartDotHighlight() {
  dom['win-prob-chart'].querySelectorAll('.chart-dot.active').forEach((dot) => {
    dot.classList.remove('active');
    dot.setAttribute('r', dot.dataset.baseR || '4.2');
  });
}

// ============================================================================
// 14. Player Deep-Dive Slide-Over Drawer
// ============================================================================

function openPlayerDrawer(steamId) {
  if (!state.analysis || !steamId) return;
  const player = state.playersById.get(String(steamId));
  if (!player) return;

  closeMatchesMenu();
  state.activePlayerId = player.steamId;
  renderPlayerDrawer(player);

  dom['drawer-backdrop'].classList.add('open');
  dom['drawer-backdrop'].setAttribute('aria-hidden', 'false');
  dom['player-drawer'].classList.add('open');
  dom['player-drawer'].setAttribute('aria-hidden', 'false');
  dom['drawer-close-btn'].focus();
}

function closePlayerDrawer() {
  state.activePlayerId = null;
  dom['drawer-backdrop'].classList.remove('open');
  dom['drawer-backdrop'].setAttribute('aria-hidden', 'true');
  dom['player-drawer'].classList.remove('open');
  dom['player-drawer'].setAttribute('aria-hidden', 'true');
  hideTooltip();
}

function buildDrawerAimSectionHtml(aim) {
  if (!aim) return '';
  const hg = aim.hitgroups;

  const barHtml =
    hg.total > 0
      ? `
      <div class="drawer-hitgroup-wrap">
        <div class="drawer-hitgroup-bar" data-hg-steam-id="${esc(aim.steamId)}">
          ${HITGROUP_ZONES.map((z) =>
            hg.pct[z.key] > 0
              ? `<span class="hitgroup-seg ${z.cls}" style="width:${hg.pct[z.key].toFixed(1)}%"></span>`
              : ''
          ).join('')}
        </div>
        <div class="drawer-hitgroup-meta">
          ${HITGROUP_ZONES.map(
            (z) => `
              <span class="hg-key">
                <span class="hg-dot ${z.cls}"></span>
                ${z.label} <strong class="mono">${Math.round(hg.pct[z.key])}%</strong>
              </span>
            `
          ).join('')}
        </div>
      </div>
    `
      : '';

  return `
    <section class="drawer-section">
      <div class="drawer-section-head">
        <h3 class="drawer-section-title">Aim Profile</h3>
        <span class="drawer-section-note mono">${aim.shotsHit} / ${aim.shotsFired} shots hit</span>
      </div>
      <div class="drawer-aim-strip">
        <div class="drawer-aim-cell">
          <span class="telemetry-kicker">Time to Damage</span>
          <span class="telemetry-val">${fmtMs(aim.avgTimeToDamageMs)}</span>
        </div>
        <div class="drawer-aim-cell">
          <span class="telemetry-kicker">Time to Kill</span>
          <span class="telemetry-val">${fmtMs(aim.avgTimeToKillMs)}</span>
        </div>
        <div class="drawer-aim-cell">
          <span class="telemetry-kicker">Head Accuracy</span>
          <span class="telemetry-val">${fmtPct(aim.headAccuracyPercent, 1)}</span>
        </div>
        <div class="drawer-aim-cell">
          <span class="telemetry-kicker">Counter-Strafe</span>
          <span class="telemetry-val">${fmtPct(aim.counterStrafePercent, 1)}</span>
        </div>
      </div>
      ${barHtml}
    </section>
  `;
}

function renderPlayerDrawer(p) {
  const overallRating = num(p.rating, 1.0);
  const overallSwing = num(p.roundSwingPercent, 0);
  const sCls = swingClass(overallSwing);

  const info = state.analysis?.matchInfo;
  const teamStartSide =
    normSide(p.team === 'A' ? info?.teamA?.startingSide : info?.teamB?.startingSide) ||
    (p.team === 'A' ? 'CT' : 'T');

  dom['drawer-player-name'].textContent = p.name || 'Player';
  dom['drawer-team-badge'].textContent = teamDisplayName(p.team);
  dom['drawer-team-badge'].className = `side-tag ${teamStartSide.toLowerCase()}`;

  dom['drawer-rating-pill'].textContent = overallRating.toFixed(2);
  dom['drawer-rating-pill'].className = `rating-pill ${ratingTier(overallRating)}`;

  dom['drawer-swing-badge'].textContent = `${fmtSigned(overallSwing, 2, '%')} Swing`;
  dom['drawer-swing-badge'].className = `mono swing-val ${sCls}`;

  const ctNoRounds = Boolean(p.ctStats && num(p.ctStats.roundsPlayed, 0) === 0);
  const tNoRounds = Boolean(p.tStats && num(p.tStats.roundsPlayed, 0) === 0);
  const ctSwingCls = ctNoRounds ? 'flat' : swingClass(p.ctRoundSwingPercent);
  const tSwingCls = tNoRounds ? 'flat' : swingClass(p.tRoundSwingPercent);

  dom['drawer-splits'].innerHTML = `
    <span class="split-chip">
      <span class="side-tag ct">CT</span>
      <span class="${ctNoRounds ? 'text-muted' : ''}">${ctNoRounds ? '—' : num(p.ctRating, overallRating).toFixed(2)}</span>
      <span class="${ctSwingCls === 'pos' ? 'text-pos' : ctSwingCls === 'neg' ? 'text-neg' : 'text-muted'}">${ctNoRounds ? '—' : fmtSigned(p.ctRoundSwingPercent, 2, '%')}</span>
    </span>
    <span class="split-chip">
      <span class="side-tag t">T</span>
      <span class="${tNoRounds ? 'text-muted' : ''}">${tNoRounds ? '—' : num(p.tRating, overallRating).toFixed(2)}</span>
      <span class="${tSwingCls === 'pos' ? 'text-pos' : tSwingCls === 'neg' ? 'text-neg' : 'text-muted'}">${tNoRounds ? '—' : fmtSigned(p.tRoundSwingPercent, 2, '%')}</span>
    </span>
  `;

  const rb = p.ratingBreakdown || {};
  const avg = state.matchAverages || computeMatchAverages(state.analysis?.players || []);
  const survPct = Math.max(0, Math.min(1, 1 - num(p.dpr, 0))) * 100;
  const mkTotal = totalMultiKills(p);
  const breakdownItems = [
    {
      label: 'Kills',
      val: num(rb.killsRating, avg.killsRating),
      avgVal: avg.killsRating,
      actualText: `${num(p.kpr).toFixed(2)} KPR`,
      avgText: `avg ${avg.kpr.toFixed(2)}`,
    },
    {
      label: 'Damage',
      val: num(rb.damageRating, avg.damageRating),
      avgVal: avg.damageRating,
      actualText: `${num(p.adr).toFixed(1)} ADR`,
      avgText: `avg ${avg.adr.toFixed(1)}`,
    },
    {
      label: 'Survival',
      val: num(rb.survivalRating, avg.survivalRating),
      avgVal: avg.survivalRating,
      actualText: `${Math.round(survPct)}%`,
      avgText: `avg ${Math.round(avg.survivalPct)}%`,
    },
    {
      label: 'KAST',
      val: num(rb.kastRating, avg.kastRating),
      avgVal: avg.kastRating,
      actualText: `${num(p.kastPercent).toFixed(1)}%`,
      avgText: `avg ${avg.kastPct.toFixed(1)}%`,
    },
    {
      label: 'Multi-Kill',
      val: num(rb.multiKillRating, avg.multiKillRating),
      avgVal: avg.multiKillRating,
      actualText: `${mkTotal}`,
      avgText: `avg ${avg.multiKills.toFixed(1)}`,
    },
    {
      label: 'Round Swing',
      val: num(rb.roundSwingRating, avg.roundSwingRating),
      avgVal: avg.roundSwingRating,
      actualText: fmtSigned(overallSwing, 2, '%'),
      avgText: `avg ${fmtSigned(avg.swingPct, 1, '%')}`,
    },
  ];

  const ratingBarsHtml = breakdownItems
    .map((item) => {
      const widthPct = Math.max(2, Math.min(100, (item.val / 2.0) * 100));
      const avgPct = Math.max(8, Math.min(92, (item.avgVal / 2.0) * 100));
      const delta = item.val - item.avgVal;
      const tier = delta >= 0.1 ? 'high' : delta <= -0.1 ? 'low' : 'mid';
      const tip = `${item.label}: ${item.actualText} (${item.avgText}) · Sub-rating ${item.val.toFixed(2)} vs ${item.avgVal.toFixed(2)} match avg`;
      return `
        <div class="rating-bar-row">
          <div class="rating-bar-meta">
            <span class="rating-bar-label">${esc(item.label)}</span>
            <span class="rating-bar-sub">${esc(item.avgText)}</span>
          </div>
          <div class="rating-bar-track" title="${esc(tip)}">
            <div class="rating-bar-baseline" style="left:${avgPct.toFixed(1)}%" aria-hidden="true"></div>
            <div class="rating-bar-fill ${tier}" style="width:${widthPct.toFixed(1)}%"></div>
          </div>
          <div class="rating-bar-val-group" title="${esc(tip)}">
            <span class="rating-bar-val ${tier === 'high' ? 'text-pos' : tier === 'low' ? 'text-neg' : ''}">${esc(item.actualText)}</span>
            <span class="rating-bar-rtg">${item.val.toFixed(2)} rtg</span>
          </div>
        </div>
      `;
    })
    .join('');

  const roundSwings = Array.isArray(p.roundSwings) ? p.roundSwings : [];
  state.currentDrawerSwings = roundSwings;
  const swingChartHtml = buildPlayerRoundSwingSvg(roundSwings);

  const aimEntry = state.aimById.get(String(p.steamId)) || null;
  const aimSectionHtml = buildDrawerAimSectionHtml(aimEntry);

  const openingTotal = num(p.openingKills) + num(p.openingDeaths);
  const openingWinPct = openingTotal > 0 ? Math.round((num(p.openingKills) / openingTotal) * 100) : 0;
  const kdRatioCls = statPolarityClass(p.kdRatio, 1.2, 0.85);
  const adrCls = statPolarityClass(p.adr, 85.0, 60.0);
  const kastCls = statPolarityClass(p.kastPercent, 78.0, 60.0);
  const openCls = num(p.openingKills) > num(p.openingDeaths) ? 'stat-pos' : num(p.openingKills) < num(p.openingDeaths) ? 'stat-neg' : '';
  const mk = p.multiKills || {};
  const cl = p.clutches || {};

  dom['drawer-body'].innerHTML = `
    <section class="drawer-section">
      <div class="drawer-section-head">
        <h3 class="drawer-section-title">Rating Breakdown</h3>
        <span class="drawer-section-note mono">Marker = match avg</span>
      </div>
      <div class="rating-bars">${ratingBarsHtml}</div>
    </section>

    ${aimSectionHtml}

    <section class="drawer-section">
      <div class="drawer-section-head">
        <h3 class="drawer-section-title">Per-Round Swing</h3>
        <span class="drawer-section-note">Click any bar to jump to that round</span>
      </div>
      <div id="drawer-swing-chart-wrap" class="svg-chart-wrap">${swingChartHtml}</div>
    </section>

    <section class="drawer-section">
      <div class="drawer-section-head">
        <h3 class="drawer-section-title">Combat &amp; Utility</h3>
        <span class="drawer-section-note mono">${num(p.kills)}K / ${num(p.deaths)}D / ${num(p.assists)}A</span>
      </div>
      <div class="telemetry-grid">
        <div class="telemetry-cell">
          <span class="telemetry-kicker">K/D Ratio</span>
          <span class="telemetry-val ${kdRatioCls}">${num(p.kdRatio).toFixed(2)}</span>
          <span class="telemetry-sub">KPR ${num(p.kpr).toFixed(2)} · DPR ${num(p.dpr).toFixed(2)}</span>
        </div>
        <div class="telemetry-cell">
          <span class="telemetry-kicker">ADR / Damage</span>
          <span class="telemetry-val ${adrCls}">${num(p.adr).toFixed(1)}</span>
          <span class="telemetry-sub">${intFmt.format(Math.round(num(p.damage)))} total dmg</span>
        </div>
        <div class="telemetry-cell">
          <span class="telemetry-kicker">KAST / HS%</span>
          <span class="telemetry-val ${kastCls}">${num(p.kastPercent).toFixed(1)}%</span>
          <span class="telemetry-sub">${num(p.headshots)} HS (${Math.round(num(p.hsPercent))}%)</span>
        </div>
        <div class="telemetry-cell">
          <span class="telemetry-kicker">Utility Damage</span>
          <span class="telemetry-val">${Math.round(num(p.utilityDamage))}</span>
          <span class="telemetry-sub">HE &amp; Molotov dmg</span>
        </div>
        <div class="telemetry-cell">
          <span class="telemetry-kicker">Flash Impact</span>
          <span class="telemetry-val">${num(p.enemiesFlashed)}</span>
          <span class="telemetry-sub">${num(p.flashAssists)} flash assists</span>
        </div>
        <div class="telemetry-cell">
          <span class="telemetry-kicker">Opening Duels</span>
          <span class="telemetry-val ${openCls}">${num(p.openingKills)} : ${num(p.openingDeaths)}</span>
          <span class="telemetry-sub">${openingTotal > 0 ? `${openingWinPct}% success` : 'No opening duels'}</span>
        </div>
        <div class="telemetry-cell">
          <span class="telemetry-kicker">Trade Kills</span>
          <span class="telemetry-val">${num(p.tradeKills)}</span>
          <span class="telemetry-sub">${num(p.tradedDeaths)} traded deaths</span>
        </div>
        <div class="telemetry-cell">
          <span class="telemetry-kicker">Multi-Kills</span>
          <span class="telemetry-val">${totalMultiKills(p)}</span>
          <span class="telemetry-sub">2K+ rounds</span>
        </div>
        <div class="telemetry-cell">
          <span class="telemetry-kicker">Clutches Won</span>
          <span class="telemetry-val">${num(p.clutchWins)}</span>
          <span class="telemetry-sub">${num(cl.attempts)} attempts</span>
        </div>
      </div>

      <div class="breakdown-strip" aria-label="Multi-kill breakdown">
        <span class="mini-stat-chip">2K <strong>${num(mk.k2)}</strong></span>
        <span class="mini-stat-chip">3K <strong>${num(mk.k3)}</strong></span>
        <span class="mini-stat-chip">4K <strong>${num(mk.k4)}</strong></span>
        <span class="mini-stat-chip">5K <strong>${num(mk.k5)}</strong></span>
      </div>
      <div class="breakdown-strip" aria-label="Clutch breakdown">
        <span class="mini-stat-chip">1v1 <strong>${num(cl.v1)}</strong></span>
        <span class="mini-stat-chip">1v2 <strong>${num(cl.v2)}</strong></span>
        <span class="mini-stat-chip">1v3 <strong>${num(cl.v3)}</strong></span>
        <span class="mini-stat-chip">1v4 <strong>${num(cl.v4)}</strong></span>
        <span class="mini-stat-chip">1v5 <strong>${num(cl.v5)}</strong></span>
      </div>
    </section>
  `;
}

function buildPlayerRoundSwingSvg(roundSwings) {
  if (!roundSwings.length) {
    return '<div class="empty-table-msg">No per-round swing history available.</div>';
  }

  const width = 500;
  const height = 164;
  const pad = { top: 14, right: 12, bottom: 26, left: 38 };
  const plotW = width - pad.left - pad.right;
  const plotH = height - pad.top - pad.bottom;
  const zeroY = pad.top + plotH / 2;

  const maxSwing = Math.max(25, ...roundSwings.map((r) => Math.abs(num(r.swingPercent, 0))));
  const scaleLimit = Math.ceil(maxSwing / 10) * 10;

  const count = roundSwings.length;
  const slotW = plotW / count;
  const barW = Math.max(4, Math.min(16, slotW * 0.68));

  let halftimeX = null;
  const bars = roundSwings
    .map((rs, i) => {
      const swing = num(rs.swingPercent, 0);
      const cx = pad.left + slotW * (i + 0.5);
      if (num(rs.round) === 13) {
        halftimeX = pad.left + slotW * i;
      }

      const barH = Math.max(1.5, (Math.abs(swing) / scaleLimit) * (plotH / 2));
      const y = swing >= 0 ? zeroY - barH : zeroY;
      const fill = swing > 0.05 ? 'var(--pos)' : swing < -0.05 ? 'var(--neg)' : 'var(--border-strong)';
      const side = normSide(rs.side) || 'CT';
      const sideFill = side === 'CT' ? 'var(--ct)' : 'var(--t)';

      const showTick = count <= 16 || rs.round === 1 || rs.round % 4 === 0 || rs.round === count;

      return `
        <g class="player-swing-bar-group" data-idx="${i}" style="cursor:pointer">
          <rect x="${(cx - slotW / 2).toFixed(1)}" y="${pad.top}" width="${slotW.toFixed(1)}" height="${plotH + 14}" fill="transparent"></rect>
          <rect
            class="player-swing-bar"
            x="${(cx - barW / 2).toFixed(1)}"
            y="${y.toFixed(1)}"
            width="${barW.toFixed(1)}"
            height="${barH.toFixed(1)}"
            rx="2"
            fill="${fill}"
          ></rect>
          <rect
            x="${(cx - barW / 2).toFixed(1)}"
            y="${(pad.top + plotH + 4).toFixed(1)}"
            width="${barW.toFixed(1)}"
            height="2.5"
            rx="1"
            fill="${sideFill}"
            opacity="0.75"
          ></rect>
          ${showTick ? `<text x="${cx.toFixed(1)}" y="${height - 4}" text-anchor="middle" class="chart-axis-text">${num(rs.round)}</text>` : ''}
        </g>
      `;
    })
    .join('');

  return `
    <svg class="player-swing-svg" viewBox="0 0 ${width} ${height}" role="img" aria-label="Per-round swing diverging bar chart">
      <line x1="${pad.left}" y1="${pad.top}" x2="${width - pad.right}" y2="${pad.top}" stroke="var(--border-subtle)" stroke-width="1"></line>
      <line x1="${pad.left}" y1="${pad.top + plotH}" x2="${width - pad.right}" y2="${pad.top + plotH}" stroke="var(--border-subtle)" stroke-width="1"></line>
      <line x1="${pad.left}" y1="${zeroY.toFixed(1)}" x2="${width - pad.right}" y2="${zeroY.toFixed(1)}" stroke="var(--border-strong)" stroke-width="1"></line>

      <text x="${pad.left - 6}" y="${pad.top + 4}" text-anchor="end" class="chart-axis-text">+${scaleLimit}%</text>
      <text x="${pad.left - 6}" y="${(zeroY + 3.5).toFixed(1)}" text-anchor="end" class="chart-axis-text">0%</text>
      <text x="${pad.left - 6}" y="${pad.top + plotH + 3}" text-anchor="end" class="chart-axis-text">-${scaleLimit}%</text>

      ${halftimeX !== null ? `<line x1="${halftimeX.toFixed(1)}" y1="${pad.top}" x2="${halftimeX.toFixed(1)}" y2="${pad.top + plotH}" stroke="var(--border-strong)" stroke-width="1" stroke-dasharray="3 3"></line>` : ''}

      ${bars}
    </svg>
  `;
}

// ============================================================================
// 15. Delegated Event Listeners (Bound Once at Startup)
// ============================================================================

function bindDelegatedTableTooltip(container) {
  container.addEventListener('mouseover', (evt) => {
    const trigger = evt.target.closest('[data-tip-body]');
    if (!trigger) return;
    showTooltip(
      `
        <div class="tt-head"><span>${esc(trigger.dataset.tipTitle || '')}</span></div>
        <div class="tt-body">${esc(trigger.dataset.tipBody || '')}</div>
      `,
      evt.clientX,
      evt.clientY
    );
  });

  container.addEventListener('mousemove', (evt) => {
    const trigger = evt.target.closest('[data-tip-body]');
    if (trigger) {
      moveTooltip(evt.clientX, evt.clientY);
    } else {
      hideTooltip();
    }
  });

  container.addEventListener('mouseleave', hideTooltip);

  container.addEventListener('focusin', (evt) => {
    const trigger = evt.target.closest('[data-tip-body]');
    if (!trigger) return;
    const rect = trigger.getBoundingClientRect();
    showTooltip(
      `
        <div class="tt-head"><span>${esc(trigger.dataset.tipTitle || '')}</span></div>
        <div class="tt-body">${esc(trigger.dataset.tipBody || '')}</div>
      `,
      rect.left + rect.width / 2,
      rect.top
    );
  });

  container.addEventListener('focusout', hideTooltip);
}

function bindEvents() {
  // Theme toggle
  dom['theme-toggle-btn'].addEventListener('click', () => {
    const current = document.documentElement.getAttribute('data-theme');
    applyTheme(current === 'dark' ? 'light' : 'dark');
  });

  // Upload triggers
  const triggerFilePicker = () => dom['demo-file-input'].click();
  dom['upload-demo-btn'].addEventListener('click', triggerFilePicker);
  dom['sample-upload-cta'].addEventListener('click', triggerFilePicker);

  dom['demo-file-input'].addEventListener('change', (evt) => {
    const file = evt.target.files?.[0];
    if (file) analyzeDemoFile(file);
  });

  // Sample match buttons
  dom['load-sample-btn'].addEventListener('click', fetchSampleMatch);
  dom['matches-sample-btn'].addEventListener('click', fetchSampleMatch);

  // Dismiss error
  dom['error-dismiss-btn'].addEventListener('click', hideError);

  // Matches dropdown switcher
  dom['matches-menu-btn'].addEventListener('click', () => toggleMatchesMenu());
  dom['matches-refresh-btn'].addEventListener('click', fetchSavedMatches);

  dom['matches-list'].addEventListener('click', (evt) => {
    const deleteBtn = evt.target.closest('button[data-delete-match-id]');
    if (deleteBtn?.dataset.deleteMatchId) {
      evt.stopPropagation();
      deleteSavedMatchById(deleteBtn.dataset.deleteMatchId);
      return;
    }
    const openBtn = evt.target.closest('button[data-match-id]');
    if (openBtn?.dataset.matchId) {
      loadSavedMatchById(openBtn.dataset.matchId);
    }
  });

  // Close Matches menu when clicking outside
  document.addEventListener('click', (evt) => {
    if (state.matchesMenuOpen && !dom['matches-menu-wrap'].contains(evt.target)) {
      closeMatchesMenu();
    }
  });

  // Auto-Upload setup modal
  dom['auto-upload-btn'].addEventListener('click', openAutoUploadModal);
  dom['sample-autoupload-cta'].addEventListener('click', openAutoUploadModal);
  dom['auto-upload-close-btn'].addEventListener('click', closeAutoUploadModal);
  dom['auto-upload-backdrop'].addEventListener('click', closeAutoUploadModal);

  dom['auto-upload-modal'].addEventListener('click', (evt) => {
    const copyBtn = evt.target.closest('button[data-copy-target]');
    if (copyBtn?.dataset.copyTarget) {
      copyCommandText(copyBtn.dataset.copyTarget, copyBtn);
    }
  });

  // Live SSE Toast controls
  dom['live-toast-view-btn'].addEventListener('click', () => {
    const id = state.toastMatchId;
    hideLiveToast();
    if (id) loadSavedMatchById(id);
  });
  dom['live-toast-dismiss-btn'].addEventListener('click', hideLiveToast);

  // Primary view tabs
  dom['primary-tabs'].addEventListener('click', (evt) => {
    const tab = evt.target.closest('button[data-tab]');
    if (tab?.dataset.tab) {
      setActiveTab(tab.dataset.tab);
    }
  });

  // Window-wide drag and drop for .dem files
  window.addEventListener('dragenter', (evt) => {
    if (!evt.dataTransfer?.types?.includes('Files')) return;
    evt.preventDefault();
    state.dragDepth += 1;
    dom['drop-overlay'].classList.add('active');
    dom['drop-overlay'].setAttribute('aria-hidden', 'false');
  });

  window.addEventListener('dragover', (evt) => {
    if (!evt.dataTransfer?.types?.includes('Files')) return;
    evt.preventDefault();
    evt.dataTransfer.dropEffect = 'copy';
  });

  window.addEventListener('dragleave', (evt) => {
    if (!evt.dataTransfer?.types?.includes('Files')) return;
    state.dragDepth = Math.max(0, state.dragDepth - 1);
    if (state.dragDepth === 0) {
      dom['drop-overlay'].classList.remove('active');
      dom['drop-overlay'].setAttribute('aria-hidden', 'true');
    }
  });

  window.addEventListener('drop', (evt) => {
    evt.preventDefault();
    state.dragDepth = 0;
    dom['drop-overlay'].classList.remove('active');
    dom['drop-overlay'].setAttribute('aria-hidden', 'true');
    const file = evt.dataTransfer?.files?.[0];
    if (file) analyzeDemoFile(file);
  });

  // --- Scoreboard Controls ---
  dom['side-filter-group'].addEventListener('click', (evt) => {
    const btn = evt.target.closest('button[data-side]');
    if (!btn) return;
    state.sideFilter = btn.dataset.side;
    dom['side-filter-group'].querySelectorAll('.seg-btn').forEach((el) => {
      const active = el.dataset.side === state.sideFilter;
      el.classList.toggle('active', active);
      el.classList.toggle('ct-active', active && state.sideFilter === 'CT');
      el.classList.toggle('t-active', active && state.sideFilter === 'T');
      el.setAttribute('aria-selected', active ? 'true' : 'false');
    });
    renderScoreboard();
  });

  dom['player-search-input'].addEventListener('input', (evt) => {
    state.searchQuery = evt.target.value;
    renderScoreboard();
  });

  dom['scoreboard-thead'].addEventListener('click', (evt) => {
    const btn = evt.target.closest('button[data-sort]');
    if (!btn) return;
    const key = btn.dataset.sort;
    const colSpec = SCOREBOARD_COLUMNS.find((c) => c.key === key);
    if (state.sortKey === key) {
      state.sortDir = state.sortDir === 'desc' ? 'asc' : 'desc';
    } else {
      state.sortKey = key;
      state.sortDir = colSpec?.defaultDir || 'desc';
    }
    renderScoreboard();
  });

  bindDelegatedTableTooltip(dom['scoreboard-thead']);

  const bindPlayerRowOpen = (tbody) => {
    tbody.addEventListener('click', (evt) => {
      const row = evt.target.closest('tr.player-row');
      if (row?.dataset.steamId) openPlayerDrawer(row.dataset.steamId);
    });
    tbody.addEventListener('keydown', (evt) => {
      if (evt.key !== 'Enter' && evt.key !== ' ') return;
      const row = evt.target.closest('tr.player-row');
      if (row?.dataset.steamId) {
        evt.preventDefault();
        openPlayerDrawer(row.dataset.steamId);
      }
    });
  };

  bindPlayerRowOpen(dom['scoreboard-tbody']);

  // --- Aim Stats Controls ---
  dom['aim-search-input'].addEventListener('input', (evt) => {
    state.aimSearchQuery = evt.target.value;
    renderAimStats();
  });

  dom['aim-thead'].addEventListener('click', (evt) => {
    const btn = evt.target.closest('button[data-sort]');
    if (!btn) return;
    const key = btn.dataset.sort;
    const colSpec = AIM_COLUMNS.find((c) => c.key === key);
    if (state.aimSortKey === key) {
      state.aimSortDir = state.aimSortDir === 'desc' ? 'asc' : 'desc';
    } else {
      state.aimSortKey = key;
      state.aimSortDir = colSpec?.defaultDir || 'desc';
    }
    renderAimStats();
  });

  bindDelegatedTableTooltip(dom['aim-thead']);
  bindPlayerRowOpen(dom['aim-tbody']);

  const bindHitgroupHover = (container) => {
    container.addEventListener('mouseover', (evt) => {
      const bar = evt.target.closest('[data-hg-steam-id]');
      if (!bar) return;
      const entry = state.aimById.get(bar.dataset.hgSteamId);
      if (!entry) return;
      showTooltip(buildHitgroupTooltipHtml(entry), evt.clientX, evt.clientY);
    });
    container.addEventListener('mousemove', (evt) => {
      const bar = evt.target.closest('[data-hg-steam-id]');
      if (bar) {
        moveTooltip(evt.clientX, evt.clientY);
      } else if (!evt.target.closest('.player-swing-bar-group')) {
        hideTooltip();
      }
    });
    container.addEventListener('mouseleave', hideTooltip);
  };

  bindHitgroupHover(dom['aim-tbody']);

  // --- Rounds Tab Controls ---
  dom['round-strip'].addEventListener('click', (evt) => {
    const cell = evt.target.closest('button.round-cell');
    if (cell?.dataset.round) {
      selectRound(Number(cell.dataset.round), false);
    }
  });

  dom['round-strip'].addEventListener('mouseover', (evt) => {
    const cell = evt.target.closest('button.round-cell');
    if (!cell || !state.analysis) return;
    const r = state.roundsByNum.get(Number(cell.dataset.round));
    if (!r) return;

    const side = normSide(r.winnerSide) || 'CT';
    const reason = normEndReason(r.endReason);
    const sideTextCls = side === 'T' ? 'text-t' : 'text-ct';
    const mvpPart = r.mvpName
      ? `MVP: ${esc(r.mvpName)} (<span class="mono ${sideTextCls}">${fmtSigned(r.mvpSwingPercent, 1, '%')}</span>)`
      : esc(teamDisplayName(r.winner));

    showTooltip(
      `
        <div class="tt-head">
          <span>Round ${r.roundNumber} · ${num(r.scoreA)}–${num(r.scoreB)}</span>
          <span class="side-tag ${side.toLowerCase()}">${side}</span>
        </div>
        <div class="tt-body">${esc(reason.label)} · ${mvpPart}</div>
      `,
      evt.clientX,
      evt.clientY
    );
  });

  dom['round-strip'].addEventListener('mousemove', (evt) => {
    if (evt.target.closest('button.round-cell')) {
      moveTooltip(evt.clientX, evt.clientY);
    } else {
      hideTooltip();
    }
  });

  dom['round-strip'].addEventListener('mouseleave', hideTooltip);

  dom['prev-round-btn'].addEventListener('click', () => {
    const rounds = state.analysis?.rounds || [];
    const idx = rounds.findIndex((r) => r.roundNumber === state.selectedRound);
    if (idx > 0) selectRound(rounds[idx - 1].roundNumber, false);
  });

  dom['next-round-btn'].addEventListener('click', () => {
    const rounds = state.analysis?.rounds || [];
    const idx = rounds.findIndex((r) => r.roundNumber === state.selectedRound);
    if (idx >= 0 && idx < rounds.length - 1) selectRound(rounds[idx + 1].roundNumber, false);
  });

  dom['round-summary-bar'].addEventListener('click', (evt) => {
    const btn = evt.target.closest('button[data-steam-id]');
    if (btn?.dataset.steamId) openPlayerDrawer(btn.dataset.steamId);
  });

  // Delegated Win Prob SVG Chart interactions
  let activeChartNode = null;

  const activateChartNode = (group, clientX, clientY) => {
    if (activeChartNode && activeChartNode !== group) {
      const prevDot = activeChartNode.querySelector('.chart-dot');
      if (prevDot) {
        prevDot.classList.remove('active');
        prevDot.setAttribute('r', prevDot.dataset.baseR || '4.2');
      }
    }
    activeChartNode = group;

    const pt = state.currentTimelineCoords[Number(group.dataset.ptIndex)];
    if (!pt) return;
    const dot = group.querySelector('.chart-dot');
    if (dot) {
      dot.classList.add('active');
      dot.setAttribute('r', '6');
    }
    highlightLedgerByTime(pt.t);
    const ctPct = Math.round(pt.prob * 100);
    const tPct = 100 - ctPct;
    const plantTime = state.currentChartMetrics?.plantTime ?? null;
    showTooltip(
      `
        <div class="tt-head">
          <span>${esc(pt.label)}</span>
          <span class="mono text-muted">${esc(fmtChartClock(pt.t, plantTime))}</span>
        </div>
        <div class="tt-body mono">
          <span style="color:var(--ct)">CT ${ctPct}%</span> · <span style="color:var(--t)">T ${tPct}%</span>
        </div>
      `,
      clientX,
      clientY
    );
  };

  const deactivateChartNode = () => {
    if (activeChartNode) {
      const dot = activeChartNode.querySelector('.chart-dot');
      if (dot) {
        dot.classList.remove('active');
        dot.setAttribute('r', dot.dataset.baseR || '4.2');
      }
      activeChartNode = null;
    }
    clearLedgerHighlight();
    hideTooltip();
  };

  dom['win-prob-chart'].addEventListener('mouseover', (evt) => {
    const group = evt.target.closest('.chart-node-group');
    if (!group) return;
    activateChartNode(group, evt.clientX, evt.clientY);
  });

  dom['win-prob-chart'].addEventListener('mousemove', (evt) => {
    const group = evt.target.closest('.chart-node-group');
    if (group) {
      moveTooltip(evt.clientX, evt.clientY);
    } else if (activeChartNode) {
      deactivateChartNode();
    }
  });

  dom['win-prob-chart'].addEventListener('mouseleave', deactivateChartNode);

  dom['win-prob-chart'].addEventListener('focusin', (evt) => {
    const group = evt.target.closest('.chart-node-group');
    if (!group) return;
    const rect = group.getBoundingClientRect();
    activateChartNode(group, rect.left + rect.width / 2, rect.top);
  });

  dom['win-prob-chart'].addEventListener('focusout', deactivateChartNode);

  dom['win-prob-chart'].addEventListener('click', (evt) => {
    const group = evt.target.closest('.chart-node-group');
    if (!group || !replayViewer?.hasReplay()) return;
    const tSec = Number(group.dataset.ptTime);
    if (Number.isFinite(tSec)) {
      replayViewer.seek(tSec);
    }
  });

  dom['win-prob-chart'].addEventListener('keydown', (evt) => {
    if (evt.key !== 'Enter' && evt.key !== ' ') return;
    const group = evt.target.closest('.chart-node-group');
    if (!group || !replayViewer?.hasReplay()) return;
    const tSec = Number(group.dataset.ptTime);
    if (Number.isFinite(tSec)) {
      evt.preventDefault();
      replayViewer.seek(tSec);
    }
  });

  // Delegated Event Ledger click & cross-highlight
  dom['event-ledger'].addEventListener('click', (evt) => {
    const btn = evt.target.closest('button[data-steam-id]');
    if (btn?.dataset.steamId) {
      openPlayerDrawer(btn.dataset.steamId);
      return;
    }
    const row = evt.target.closest('.ledger-row');
    if (row && replayViewer?.hasReplay()) {
      const tSec = Number(row.dataset.eventTime);
      if (Number.isFinite(tSec)) {
        replayViewer.seek(tSec);
      }
    }
  });

  dom['event-ledger'].addEventListener('mouseover', (evt) => {
    const row = evt.target.closest('.ledger-row');
    if (row) highlightChartDotByTime(Number(row.dataset.eventTime));
  });

  dom['event-ledger'].addEventListener('mouseleave', clearChartDotHighlight);

  // --- Player Deep-Dive Drawer Delegated Interactions ---
  dom['drawer-close-btn'].addEventListener('click', closePlayerDrawer);
  dom['drawer-backdrop'].addEventListener('click', closePlayerDrawer);

  bindHitgroupHover(dom['drawer-body']);

  dom['drawer-body'].addEventListener('mouseover', (evt) => {
    const group = evt.target.closest('.player-swing-bar-group');
    if (!group) return;
    const rs = state.currentDrawerSwings[Number(group.dataset.idx)];
    if (!rs) return;

    const side = normSide(rs.side) || 'CT';
    const swing = num(rs.swingPercent, 0);
    const cls = swingClass(swing);
    showTooltip(
      `
        <div class="tt-head">
          <span>Round ${num(rs.round)} (${side})</span>
          <span class="mono ${cls === 'pos' ? 'text-pos' : cls === 'neg' ? 'text-neg' : 'text-muted'}">${fmtSigned(swing, 1, '%')}</span>
        </div>
        <div class="tt-body mono">
          ${num(rs.kills)}K · ${Math.round(num(rs.damage))} DMG · ${rs.died ? 'Eliminated' : 'Survived'}
        </div>
      `,
      evt.clientX,
      evt.clientY
    );
  });

  dom['drawer-body'].addEventListener('mousemove', (evt) => {
    if (evt.target.closest('.player-swing-bar-group')) {
      moveTooltip(evt.clientX, evt.clientY);
    }
  });

  dom['drawer-body'].addEventListener('click', (evt) => {
    const group = evt.target.closest('.player-swing-bar-group');
    if (!group) return;
    const rs = state.currentDrawerSwings[Number(group.dataset.idx)];
    if (!rs) return;
    const targetRound = num(rs.round);
    closePlayerDrawer();
    selectRound(targetRound, true);
  });

  // Global keyboard shortcuts: Escape closes active overlay; Space toggles 2D replay on Rounds tab
  document.addEventListener('keydown', (evt) => {
    if (evt.key === 'Escape') {
      if (state.autoUploadOpen) {
        closeAutoUploadModal();
      } else if (state.activePlayerId !== null) {
        closePlayerDrawer();
      } else if (state.matchesMenuOpen) {
        closeMatchesMenu();
      }
      return;
    }

    if (
      (evt.code === 'Space' || evt.key === ' ') &&
      state.activeTab === 'rounds' &&
      !state.autoUploadOpen &&
      state.activePlayerId === null &&
      !state.matchesMenuOpen &&
      replayViewer?.hasReplay()
    ) {
      const el = document.activeElement;
      const tag = el?.tagName?.toUpperCase() || '';
      const isTextInput =
        tag === 'TEXTAREA' ||
        tag === 'SELECT' ||
        (tag === 'INPUT' && el.type !== 'range') ||
        Boolean(el?.isContentEditable);
      const isInteractive = tag === 'BUTTON' || tag === 'A' || el?.getAttribute?.('role') === 'button';
      if (!isTextInput && !isInteractive) {
        evt.preventDefault();
        replayViewer.togglePlay();
      }
    }
  });

  window.addEventListener('beforeunload', () => {
    replayViewer?.pause();
    if (state.eventSource) {
      state.eventSource.close();
      state.eventSource = null;
    }
  });
}

// ============================================================================
// 16. Bootstrap
// ============================================================================

document.addEventListener('DOMContentLoaded', () => {
  cacheDom();
  initTheme();
  if (window.DesertReplay) {
    replayViewer = window.DesertReplay.create({
      onTimeUpdate: (t) => updateWinProbPlayhead(t),
      isVisible: () => state.activeTab === 'rounds',
    });
  }
  bindEvents();
  renderWatchStatus();
  fetchSampleMatch();
  fetchSavedMatches();
  fetchServerHealth();
  connectLiveEvents();
});
