// ============================================================================
// Desert — CS2 Demo Analyzer Frontend (ES2022 Vanilla JS)
// Zero build step, matches exact camelCase MatchAnalysis API contract.
// ============================================================================

const THEME_STORAGE_KEY = 'desert-theme';

const state = {
  analysis: null,
  sideFilter: 'ALL', // 'ALL' | 'CT' | 'T'
  groupMode: 'teams', // 'teams' | 'combined'
  searchQuery: '',
  sortKey: 'rating',
  sortDir: 'desc',
  selectedRound: 1,
  activePlayerId: null,
  isLoading: false,
  dragDepth: 0,
};

// Cached DOM references
const dom = {};

function cacheDom() {
  const ids = [
    'parse-status-badge',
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
    'match-title',
    'team-score-row',
    'match-meta-row',
    'highlights-strip',
    'scoreboard-context',
    'side-filter-group',
    'group-mode-toggle',
    'player-search-input',
    'scoreboard-thead',
    'scoreboard-tbody',
    'prev-round-btn',
    'next-round-btn',
    'round-strip',
    'round-summary-bar',
    'win-prob-chart',
    'ledger-count',
    'event-ledger',
    'round-inspector-section',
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
    'floating-tooltip',
  ];
  for (const id of ids) {
    dom[id] = document.getElementById(id);
  }
}

// ============================================================================
// Formatting & Defensive Normalization Helpers
// ============================================================================

function esc(value) {
  return String(value ?? '')
    .replace(/&/g, '&amp;')
    .replace(/</g, '&lt;')
    .replace(/>/g, '&gt;')
    .replace(/"/g, '&quot;')
    .replace(/'/g, '&#39;');
}

function num(value, fallback = 0) {
  const n = Number(value);
  return Number.isFinite(n) ? n : fallback;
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
  return `$${Math.round(num(val, 0)).toLocaleString('en-US')}`;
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

function getPlayerMetricBySide(player) {
  if (state.sideFilter === 'CT') {
    return {
      rating: num(player.ctRating, player.rating),
      swing: num(player.ctRoundSwingPercent, player.roundSwingPercent),
    };
  }
  if (state.sideFilter === 'T') {
    return {
      rating: num(player.tRating, player.rating),
      swing: num(player.tRoundSwingPercent, player.roundSwingPercent),
    };
  }
  return {
    rating: num(player.rating, 1.0),
    swing: num(player.roundSwingPercent, 0),
  };
}

function totalMultiKills(player) {
  const mk = player.multiKills || {};
  return num(mk.k2) + num(mk.k3) + num(mk.k4) + num(mk.k5);
}

// ============================================================================
// Minimal Crisp Inline Icons (Outcome markers for Round Strip)
// ============================================================================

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
// Theme Management
// ============================================================================

function applyTheme(theme) {
  const mode = theme === 'light' ? 'light' : 'dark';
  document.documentElement.setAttribute('data-theme', mode);
  try {
    localStorage.setItem(THEME_STORAGE_KEY, mode);
  } catch {
    // Ignore storage errors in restricted environments
  }
  const isLight = mode === 'light';
  dom['theme-icon-sun'].classList.toggle('hidden', !isLight);
  dom['theme-icon-moon'].classList.toggle('hidden', isLight);
  dom['theme-toggle-btn'].setAttribute(
    'aria-label',
    isLight ? 'Switch to dark mode' : 'Switch to light mode'
  );
  dom['theme-toggle-btn'].setAttribute(
    'title',
    isLight ? 'Switch to Dark Mode' : 'Switch to Light Mode'
  );
}

function initTheme() {
  let saved = 'dark';
  try {
    const stored = localStorage.getItem(THEME_STORAGE_KEY);
    if (stored === 'light' || stored === 'dark') saved = stored;
  } catch {
    // Default to dark
  }
  applyTheme(saved);
}

// ============================================================================
// Loading & Error Feedback
// ============================================================================

function setLoading(active, label = 'Parsing demo…') {
  state.isLoading = active;
  dom['loading-label'].textContent = label;
  dom['loading-bar'].classList.toggle('hidden', !active);
  dom['upload-demo-btn'].disabled = active;
  dom['load-sample-btn'].disabled = active;
}

function showError(message) {
  dom['error-message'].textContent = message || 'An unexpected error occurred.';
  dom['error-banner'].classList.remove('hidden');
}

function hideError() {
  dom['error-banner'].classList.add('hidden');
}

// ============================================================================
// Shared Floating Tooltip
// ============================================================================

function showTooltip(html, clientX, clientY) {
  const tip = dom['floating-tooltip'];
  tip.innerHTML = html;
  tip.classList.add('visible');
  tip.setAttribute('aria-hidden', 'false');

  const pad = 14;
  const rect = tip.getBoundingClientRect();
  let left = clientX + pad;
  let top = clientY - rect.height - 10;

  if (left + rect.width > window.innerWidth - 10) {
    left = clientX - rect.width - pad;
  }
  if (left < 10) left = 10;
  if (top < 10) {
    top = clientY + 16;
  }

  tip.style.left = `${left}px`;
  tip.style.top = `${top}px`;
}

function hideTooltip() {
  const tip = dom['floating-tooltip'];
  tip.classList.remove('visible');
  tip.setAttribute('aria-hidden', 'true');
}

// ============================================================================
// API Communication
// ============================================================================

async function fetchSampleMatch() {
  hideError();
  setLoading(true, 'Loading sample match…');
  try {
    const res = await fetch('/api/sample', {
      headers: { Accept: 'application/json' },
    });
    const payload = await res.json().catch(() => ({}));
    if (!res.ok) {
      throw new Error(payload.error || `Failed to load sample match (HTTP ${res.status})`);
    }
    loadMatchAnalysis(payload);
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
    loadMatchAnalysis(payload);
  } catch (err) {
    showError(err instanceof Error ? err.message : 'Failed to parse demo file.');
  } finally {
    setLoading(false);
    dom['demo-file-input'].value = '';
  }
}

function loadMatchAnalysis(data) {
  if (!data || !data.matchInfo || !Array.isArray(data.players) || !Array.isArray(data.rounds)) {
    showError('Received malformed MatchAnalysis response from server.');
    return;
  }

  state.analysis = data;
  state.selectedRound = data.rounds.length > 0 ? data.rounds[0].roundNumber : 1;
  closePlayerDrawer();

  // Default highlight round if available, or round 1
  renderAll();
}

// ============================================================================
// Top-level Render Orchestrator
// ============================================================================

function renderAll() {
  if (!state.analysis) return;
  renderStatusBadge();
  renderMatchBanner();
  renderHighlights();
  renderScoreboard();
  renderRoundStrip();
  renderSelectedRound();
}

function renderStatusBadge() {
  const info = state.analysis.matchInfo;
  if (info.isSample) {
    dom['parse-status-badge'].textContent = 'Sample Match';
    dom['parse-status-badge'].title = 'Built-in sample MR12 competitive match';
  } else {
    const sizeStr = fmtBytes(info.fileSizeBytes);
    const ms = Math.round(num(info.parseTimeMs, 0));
    dom['parse-status-badge'].textContent = `Parsed ${sizeStr} in ${ms} ms`;
    dom['parse-status-badge'].title = `${info.filename || 'demo.dem'} — ${sizeStr} parsed in ${ms} ms`;
  }
}

// ============================================================================
// 1. Match Banner & 4-Item Inline Highlights Strip
// ============================================================================

function renderMatchBanner() {
  const info = state.analysis.matchInfo;
  const teamA = info.teamA || { name: 'Team A', score: 0, firstHalfScore: 0, secondHalfScore: 0, startingSide: 'CT' };
  const teamB = info.teamB || { name: 'Team B', score: 0, firstHalfScore: 0, secondHalfScore: 0, startingSide: 'T' };

  const mapName = info.mapName || 'unknown_map';
  document.title = `${mapName} (${teamA.score}–${teamB.score}) · Desert`;

  dom['match-title'].innerHTML = `
    <span class="map-name">${esc(mapName)}</span>
    <span class="title-sep" aria-hidden="true">·</span>
    <span class="score-display">${num(teamA.score)} — ${num(teamB.score)}</span>
  `;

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

  dom['match-meta-row'].innerHTML = `
    <span class="meta-item"><span class="meta-key">Rounds</span> <span class="meta-val">${num(info.totalRounds)}</span></span>
    <span class="meta-item"><span class="meta-key">Duration</span> <span class="meta-val">${fmtDuration(info.durationSeconds)}</span></span>
    <span class="meta-item"><span class="meta-key">Tickrate</span> <span class="meta-val">${Math.round(num(info.tickrate, 64))} Hz</span></span>
    ${info.filename ? `<span class="meta-item"><span class="meta-key">File</span> <span class="meta-val">${esc(info.filename)}</span></span>` : ''}
  `;
}

function renderHighlights() {
  const h = state.analysis.highlights || {};
  const mvp = h.matchMvp;
  const topSwing = h.highestSwingPlayer;
  const topAdr = h.highestAdrPlayer;
  const bigRound = h.biggestSwingRound;

  const cards = [];

  if (mvp) {
    cards.push(`
      <button id="highlight-mvp-btn" class="highlight-cell" type="button" data-action="player" data-steam-id="${esc(mvp.steamId)}">
        <div class="highlight-top">
          <span class="highlight-kicker">Match MVP</span>
          <span class="highlight-metric text-pos">${num(mvp.rating).toFixed(2)} Rating</span>
        </div>
        <div class="highlight-main">${esc(mvp.name)}</div>
        <div class="highlight-sub mono">${esc(teamDisplayName(mvp.team))} · ${fmtSigned(mvp.roundSwingPercent, 2, '%')} Swing · ${num(mvp.adr).toFixed(1)} ADR</div>
      </button>
    `);
  }

  if (topSwing) {
    const cls = swingClass(topSwing.roundSwingPercent);
    cards.push(`
      <button id="highlight-swing-btn" class="highlight-cell" type="button" data-action="player" data-steam-id="${esc(topSwing.steamId)}">
        <div class="highlight-top">
          <span class="highlight-kicker">Top Round Swing</span>
          <span class="highlight-metric ${cls === 'pos' ? 'text-pos' : cls === 'neg' ? 'text-neg' : 'text-muted'}">${fmtSigned(topSwing.roundSwingPercent, 2, '%')}</span>
        </div>
        <div class="highlight-main">${esc(topSwing.name)}</div>
        <div class="highlight-sub mono">${esc(teamDisplayName(topSwing.team))} · ${num(topSwing.rating).toFixed(2)} Rating · ${num(topSwing.adr).toFixed(1)} ADR</div>
      </button>
    `);
  }

  if (topAdr) {
    cards.push(`
      <button id="highlight-adr-btn" class="highlight-cell" type="button" data-action="player" data-steam-id="${esc(topAdr.steamId)}">
        <div class="highlight-top">
          <span class="highlight-kicker">Highest ADR</span>
          <span class="highlight-metric">${num(topAdr.adr).toFixed(1)} DMG/R</span>
        </div>
        <div class="highlight-main">${esc(topAdr.name)}</div>
        <div class="highlight-sub mono">${esc(teamDisplayName(topAdr.team))} · ${num(topAdr.rating).toFixed(2)} Rating · ${fmtSigned(topAdr.roundSwingPercent, 2, '%')}</div>
      </button>
    `);
  }

  if (bigRound) {
    const cls = swingClass(bigRound.swingPercent);
    cards.push(`
      <button id="highlight-round-btn" class="highlight-cell" type="button" data-action="round" data-round="${num(bigRound.roundNumber)}">
        <div class="highlight-top">
          <span class="highlight-kicker">Biggest Swing Round</span>
          <span class="highlight-metric ${cls === 'pos' ? 'text-pos' : cls === 'neg' ? 'text-neg' : 'text-muted'}">${fmtSigned(bigRound.swingPercent, 1, '%')}</span>
        </div>
        <div class="highlight-main">Round ${num(bigRound.roundNumber)} · ${esc(bigRound.playerName)}</div>
        <div class="highlight-sub">${esc(bigRound.summary || 'Decisive round impact')}</div>
      </button>
    `);
  } else {
    cards.push(`
      <div class="highlight-cell">
        <div class="highlight-top"><span class="highlight-kicker">Biggest Swing Round</span></div>
        <div class="highlight-main text-muted">—</div>
        <div class="highlight-sub">No round swing recorded</div>
      </div>
    `);
  }

  dom['highlights-strip'].innerHTML = cards.join('');
}

// ============================================================================
// 2. Interactive Scoreboard
// ============================================================================

const SCOREBOARD_COLUMNS = [
  { key: 'name', label: 'Player', align: 'left' },
  { key: 'rating', label: 'Rating' },
  { key: 'swing', label: 'Round Swing' },
  { key: 'kills', label: 'K–D' },
  { key: 'kdDiff', label: '+/-' },
  { key: 'adr', label: 'ADR' },
  { key: 'kastPercent', label: 'KAST' },
  { key: 'hsPercent', label: 'HS%' },
  { key: 'openingDiff', label: 'FK:FD' },
  { key: 'multiKills', label: '2K+' },
  { key: 'clutchWins', label: 'Clutches' },
];

function getSortValue(player, key) {
  const { rating, swing } = getPlayerMetricBySide(player);
  switch (key) {
    case 'name':
      return String(player.name || '').toLowerCase();
    case 'rating':
      return rating;
    case 'swing':
      return swing;
    case 'kills':
      return num(player.kills) * 1000 - num(player.deaths);
    case 'kdDiff':
      return num(player.kdDiff);
    case 'adr':
      return num(player.adr);
    case 'kastPercent':
      return num(player.kastPercent);
    case 'hsPercent':
      return num(player.hsPercent);
    case 'openingDiff':
      return num(player.openingKills) - num(player.openingDeaths) + num(player.openingKills) * 0.01;
    case 'multiKills':
      return totalMultiKills(player);
    case 'clutchWins':
      return num(player.clutchWins);
    default:
      return rating;
  }
}

function sortPlayers(list) {
  const mult = state.sortDir === 'asc' ? 1 : -1;
  return [...list].sort((a, b) => {
    const va = getSortValue(a, state.sortKey);
    const vb = getSortValue(b, state.sortKey);
    if (typeof va === 'string' && typeof vb === 'string') {
      return va.localeCompare(vb) * mult;
    }
    if (va !== vb) return (va - vb) * mult;
    return num(b.rating) - num(a.rating);
  });
}

function renderScoreboard() {
  const players = state.analysis?.players || [];
  const sideLabel =
    state.sideFilter === 'CT' ? 'CT' : state.sideFilter === 'T' ? 'T' : '';

  dom['scoreboard-context'].textContent =
    state.sideFilter === 'ALL'
      ? 'Click any player for 6-factor Rating breakdown & per-round swings'
      : `Showing ${sideLabel}-side Rating & Round Swing splits (full-match combat columns)`;

  // Render sortable table header
  dom['scoreboard-thead'].innerHTML = `
    <tr>
      ${SCOREBOARD_COLUMNS.map((col) => {
        const isSorted = state.sortKey === col.key;
        const arrow = isSorted ? (state.sortDir === 'desc' ? '▼' : '▲') : '';
        const ariaSort = isSorted ? (state.sortDir === 'desc' ? 'descending' : 'ascending') : 'none';
        let label = col.label;
        if (sideLabel && (col.key === 'rating' || col.key === 'swing')) {
          label = `${sideLabel} ${col.label}`;
        }
        return `
          <th scope="col" aria-sort="${ariaSort}">
            <button id="sort-col-${col.key}" class="sort-btn ${isSorted ? 'sorted' : ''}" type="button" data-sort="${col.key}">
              <span>${esc(label)}</span>
              ${arrow ? `<span class="sort-arrow" aria-hidden="true">${arrow}</span>` : ''}
            </button>
          </th>
        `;
      }).join('')}
    </tr>
  `;

  // Filter by search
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

  // Max absolute swing for balanced diverging bar scale (floor at 6% so tiny differences stay proportional)
  const maxAbsSwing = Math.max(
    6,
    ...players.map((p) => Math.abs(getPlayerMetricBySide(p).swing))
  );

  const renderRow = (p, showTeamTag) => {
    const { rating, swing } = getPlayerMetricBySide(p);
    const tier = ratingTier(rating);
    const sCls = swingClass(swing);
    const barPct = Math.min(50, (Math.abs(swing) / maxAbsSwing) * 50);
    const kdDiff = Math.round(num(p.kdDiff));
    const kdDiffCls = kdDiff > 0 ? 'text-pos' : kdDiff < 0 ? 'text-neg' : 'text-muted';

    const mk = p.multiKills || {};
    const mkTotal = totalMultiKills(p);
    const mkTitle = `2K: ${num(mk.k2)} · 3K: ${num(mk.k3)} · 4K: ${num(mk.k4)} · 5K: ${num(mk.k5)}`;

    const cl = p.clutches || {};
    const clWins = num(p.clutchWins);
    const clTitle = `1v1: ${num(cl.v1)} · 1v2: ${num(cl.v2)} · 1v3: ${num(cl.v3)} · 1v4: ${num(cl.v4)} · 1v5: ${num(cl.v5)} (${num(cl.attempts)} attempts)`;

    return `
      <tr class="player-row" tabindex="0" data-steam-id="${esc(p.steamId)}" aria-label="Inspect ${esc(p.name)}">
        <td>
          <div class="player-cell">
            <span class="player-name">${esc(p.name)}</span>
            ${showTeamTag ? `<span class="player-team-pill">${esc(teamDisplayName(p.team))}</span>` : ''}
          </div>
        </td>
        <td>
          <span class="rating-pill ${tier}">${rating.toFixed(2)}</span>
        </td>
        <td>
          <div class="swing-cell">
            <span class="swing-val ${sCls}">${fmtSigned(swing, 2, '%')}</span>
            <span class="diverge-track" aria-hidden="true">
              <span class="diverge-center"></span>
              ${barPct > 0.4 ? `<span class="diverge-fill ${sCls === 'neg' ? 'neg' : 'pos'}" style="width:${barPct.toFixed(1)}%"></span>` : ''}
            </span>
          </div>
        </td>
        <td class="val-strong">${num(p.kills)}–${num(p.deaths)}</td>
        <td class="${kdDiffCls}">${fmtSignedInt(kdDiff)}</td>
        <td class="val-strong">${num(p.adr).toFixed(1)}</td>
        <td>${num(p.kastPercent).toFixed(1)}%</td>
        <td>${Math.round(num(p.hsPercent))}%</td>
        <td>${num(p.openingKills)}:${num(p.openingDeaths)}</td>
        <td title="${esc(mkTitle)}">${mkTotal > 0 ? mkTotal : '—'}</td>
        <td title="${esc(clTitle)}">${clWins > 0 ? clWins : '—'}</td>
      </tr>
    `;
  };

  if (state.groupMode === 'teams') {
    const info = state.analysis.matchInfo;
    const groups = [
      { code: 'A', summary: info.teamA, players: sortPlayers(filtered.filter((p) => p.team === 'A')) },
      { code: 'B', summary: info.teamB, players: sortPlayers(filtered.filter((p) => p.team === 'B')) },
    ].filter((g) => g.players.length > 0);

    dom['scoreboard-tbody'].innerHTML = groups
      .map((g) => {
        const startSide = normSide(g.summary?.startingSide) || (g.code === 'A' ? 'CT' : 'T');
        const teamName = g.summary?.name || `Team ${g.code}`;
        const score = num(g.summary?.score);
        const halfA = num(g.summary?.firstHalfScore);
        const halfB = num(g.summary?.secondHalfScore);
        return `
          <tr class="team-group-row">
            <td colspan="${SCOREBOARD_COLUMNS.length}">
              <div class="team-group-inner">
                <span class="team-group-left">
                  <span class="side-tag ${startSide.toLowerCase()}">Start ${startSide}</span>
                  <span>${esc(teamName)}</span>
                </span>
                <span class="team-group-score">${score} <span class="team-halves">(${halfA}–${halfB})</span></span>
              </div>
            </td>
          </tr>
          ${g.players.map((p) => renderRow(p, false)).join('')}
        `;
      })
      .join('');
  } else {
    const sorted = sortPlayers(filtered);
    dom['scoreboard-tbody'].innerHTML = sorted.map((p) => renderRow(p, true)).join('');
  }
}

// ============================================================================
// 3. Round Strip, SVG Win Probability Chart & Event Ledger
// ============================================================================

function getSelectedRoundObj() {
  const rounds = state.analysis?.rounds || [];
  return rounds.find((r) => r.roundNumber === state.selectedRound) || rounds[0] || null;
}

function renderRoundStrip() {
  const rounds = state.analysis?.rounds || [];
  if (rounds.length === 0) {
    dom['round-strip'].innerHTML = '<span class="panel-hint">No competitive rounds found.</span>';
    return;
  }

  const parts = [];
  for (let i = 0; i < rounds.length; i++) {
    const r = rounds[i];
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

function selectRound(roundNumber, scrollIntoView = false) {
  const rounds = state.analysis?.rounds || [];
  const exists = rounds.some((r) => r.roundNumber === roundNumber);
  if (!exists) return;

  state.selectedRound = roundNumber;
  renderRoundStrip();
  renderSelectedRound();

  if (scrollIntoView) {
    dom['round-inspector-section'].scrollIntoView({ behavior: 'smooth', block: 'start' });
  }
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

      ${r.mvpName ? `
        <button id="round-mvp-inspect-btn" class="round-mvp-btn" type="button" data-steam-id="${esc(r.mvpSteamId || '')}" title="Inspect Round MVP">
          <span class="section-label">MVP</span>
          <strong>${esc(r.mvpName)}</strong>
          <span class="mono ${mvpCls === 'pos' ? 'text-pos' : mvpCls === 'neg' ? 'text-neg' : 'text-muted'}">${fmtSigned(mvpSwing, 1, '%')}</span>
        </button>
      ` : ''}
    </div>
  `;

  renderWinProbChart(r);
  renderEventLedger(r);
}

function renderWinProbChart(round) {
  const timeline = Array.isArray(round.winProbTimeline) ? round.winProbTimeline : [];
  if (timeline.length === 0) {
    dom['win-prob-chart'].innerHTML = '<div class="empty-table-msg">No win-probability timeline points recorded for this round.</div>';
    return;
  }

  // Normalize & ensure chronological ordering
  const points = timeline.map((pt, index) => ({
    index,
    t: Math.max(0, num(pt.timeSeconds, 0)),
    prob: normProb(pt.ctWinProb),
    label: pt.label || 'State update',
  }));

  const maxTime = Math.max(20, ...points.map((p) => p.t));
  const width = 620;
  const height = 248;
  const pad = { top: 18, right: 20, bottom: 30, left: 46 };
  const plotW = width - pad.left - pad.right;
  const plotH = height - pad.top - pad.bottom;

  const xOf = (t) => pad.left + (t / maxTime) * plotW;
  const yOf = (p) => pad.top + (1 - p) * plotH;
  const midY = yOf(0.5);

  // Build crisp step-after polyline path (win prob holds until event, then steps)
  const coords = points.map((p) => ({ ...p, x: xOf(p.t), y: yOf(p.prob) }));

  let lineD = `M ${coords[0].x.toFixed(1)} ${coords[0].y.toFixed(1)}`;
  for (let i = 1; i < coords.length; i++) {
    lineD += ` H ${coords[i].x.toFixed(1)} V ${coords[i].y.toFixed(1)}`;
  }

  // Area polygon closed to the 50% midline so CT clip fills above 50% and T clip fills below 50%
  const lastX = coords[coords.length - 1].x.toFixed(1);
  const firstX = coords[0].x.toFixed(1);
  const areaD = `${lineD} L ${lastX} ${midY.toFixed(1)} L ${firstX} ${midY.toFixed(1)} Z`;

  // X-axis ticks (5 clean evenly spaced ticks)
  const xTickCount = 5;
  const xTicks = [];
  for (let i = 0; i <= xTickCount; i++) {
    const tVal = (maxTime * i) / xTickCount;
    xTicks.push({ x: xOf(tVal), label: fmtClock(tVal) });
  }

  // Unique clip IDs per round to prevent stale SVG refs
  const clipCtId = `clip-ct-r${round.roundNumber}`;
  const clipTId = `clip-t-r${round.roundNumber}`;

  const yTicks = [
    { p: 1.0, label: '100%', cls: 'chart-axis-ct' },
    { p: 0.75, label: '75%', cls: '' },
    { p: 0.5, label: '50%', cls: '' },
    { p: 0.25, label: '25%', cls: '' },
    { p: 0.0, label: '0%', cls: 'chart-axis-t' },
  ];

  const svgHtml = `
    <svg class="win-prob-svg" viewBox="0 0 ${width} ${height}" role="img" aria-label="CT and T win probability chart for round ${round.roundNumber}">
      <defs>
        <clipPath id="${clipCtId}">
          <rect x="${pad.left}" y="${pad.top}" width="${plotW}" height="${(midY - pad.top).toFixed(1)}"></rect>
        </clipPath>
        <clipPath id="${clipTId}">
          <rect x="${pad.left}" y="${midY.toFixed(1)}" width="${plotW}" height="${(pad.top + plotH - midY).toFixed(1)}"></rect>
        </clipPath>
      </defs>

      <!-- Subtle horizontal reference hairlines -->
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

      <!-- Side labels on right edge -->
      <text x="${pad.left + 6}" y="${pad.top + 11}" class="chart-axis-text chart-axis-ct">CT</text>
      <text x="${pad.left + 6}" y="${pad.top + plotH - 5}" class="chart-axis-text chart-axis-t">T</text>

      <!-- Split CT (above 50%) and T (below 50%) area fills -->
      <path d="${areaD}" fill="var(--ct-bar)" clip-path="url(#${clipCtId})"></path>
      <path d="${areaD}" fill="var(--t-bar)" clip-path="url(#${clipTId})"></path>

      <!-- Main step polyline -->
      <path d="${lineD}" fill="none" stroke="var(--text-primary)" stroke-width="2" stroke-linejoin="round" stroke-linecap="round"></path>

      <!-- X-axis baseline & time ticks -->
      <line x1="${pad.left}" y1="${pad.top + plotH}" x2="${width - pad.right}" y2="${pad.top + plotH}" stroke="var(--border)" stroke-width="1"></line>
      ${xTicks
        .map(
          (tk) => `
            <line x1="${tk.x.toFixed(1)}" y1="${pad.top + plotH}" x2="${tk.x.toFixed(1)}" y2="${pad.top + plotH + 4}" stroke="var(--border-strong)" stroke-width="1"></line>
            <text x="${tk.x.toFixed(1)}" y="${height - 8}" text-anchor="middle" class="chart-axis-text">${tk.label}</text>
          `
        )
        .join('')}

      <!-- Interactive Event Nodes -->
      ${coords
        .map((pt, i) => {
          const isCtFav = pt.prob >= 0.5;
          const fill = isCtFav ? 'var(--ct)' : 'var(--t)';
          const isBomb = /plant|defus|explod/i.test(pt.label);
          const radius = isBomb ? 5.2 : 4.1;
          return `
            <g class="chart-node-group" data-pt-index="${i}" data-pt-time="${pt.t.toFixed(2)}">
              <circle cx="${pt.x.toFixed(1)}" cy="${pt.y.toFixed(1)}" r="11" fill="transparent" class="chart-hit"></circle>
              <circle
                cx="${pt.x.toFixed(1)}"
                cy="${pt.y.toFixed(1)}"
                r="${radius}"
                data-base-r="${radius}"
                fill="${fill}"
                stroke="var(--bg-surface)"
                stroke-width="1.8"
                class="chart-dot"
                tabindex="0"
                role="button"
                aria-label="${esc(fmtClock(pt.t))}: ${esc(pt.label)}, CT ${Math.round(pt.prob * 100)}%"
              ></circle>
            </g>
          `;
        })
        .join('')}
    </svg>
  `;

  dom['win-prob-chart'].innerHTML = svgHtml;

  // Bind interactive hover & focus tooltips on SVG nodes
  const groups = dom['win-prob-chart'].querySelectorAll('.chart-node-group');
  groups.forEach((g) => {
    const idx = Number(g.dataset.ptIndex);
    const pt = coords[idx];
    const dot = g.querySelector('.chart-dot');

    const handleEnter = (evt) => {
      dot.classList.add('active');
      dot.setAttribute('r', '6');
      highlightLedgerByTime(pt.t);
      const ctPct = Math.round(pt.prob * 100);
      const tPct = 100 - ctPct;
      const clientX = evt.clientX ?? g.getBoundingClientRect().left;
      const clientY = evt.clientY ?? g.getBoundingClientRect().top;
      showTooltip(
        `
          <div class="tt-head">
            <span>${esc(pt.label)}</span>
            <span class="mono text-muted">${fmtClock(pt.t)}</span>
          </div>
          <div class="tt-body mono">
            <span style="color:var(--ct)">CT ${ctPct}%</span> · <span style="color:var(--t)">T ${tPct}%</span>
          </div>
        `,
        clientX,
        clientY
      );
    };

    const handleMove = (evt) => {
      if (evt.clientX != null && evt.clientY != null) {
        const tip = dom['floating-tooltip'];
        if (tip.classList.contains('visible')) {
          showTooltip(tip.innerHTML, evt.clientX, evt.clientY);
        }
      }
    };

    const handleLeave = () => {
      dot.classList.remove('active');
      dot.setAttribute('r', dot.dataset.baseR || '4.1');
      clearLedgerHighlight();
      hideTooltip();
    };

    g.addEventListener('mouseenter', handleEnter);
    g.addEventListener('mousemove', handleMove);
    g.addEventListener('mouseleave', handleLeave);
    dot.addEventListener('focus', handleEnter);
    dot.addEventListener('blur', handleLeave);
  });
}

function renderEventLedger(round) {
  const events = Array.isArray(round.events) ? round.events : [];
  dom['ledger-count'].textContent = `${events.length} event${events.length === 1 ? '' : 's'}`;

  if (events.length === 0) {
    dom['event-ledger'].innerHTML = '<li class="empty-table-msg">No impact events logged in this round.</li>';
    return;
  }

  dom['event-ledger'].innerHTML = events
    .map((ev, idx) => {
      const eType = normEventType(ev.eventType);
      const actorSide = normSide(ev.actorSide) || 'CT';
      const targetSide = normSide(ev.targetSide) || (actorSide === 'CT' ? 'T' : 'CT');
      const probBefore = Math.round(normProb(ev.ctWinProbBefore) * 100);
      const probAfter = Math.round(normProb(ev.ctWinProbAfter) * 100);
      const actorSwing = num(ev.actorSwingPercent, 0);
      const targetSwing = num(ev.targetSwingPercent, 0);
      const sCls = swingClass(actorSwing);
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
          <span class="ledger-weapon">${weapon ? `[${esc(weapon)}]` : 'killed'}</span>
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
      const swingTitle = ev.targetName
        ? `${ev.actorName || 'Actor'}: ${fmtSigned(actorSwing, 1, '%')} · ${ev.targetName}: ${fmtSigned(targetSwing, 1, '%')}`
        : `Actor Round Swing: ${fmtSigned(actorSwing, 1, '%')}`;

      return `
        <li class="ledger-row" data-event-index="${idx}" data-event-time="${tSec.toFixed(2)}">
          <span class="ledger-time">${fmtClock(tSec)}</span>
          <span class="ledger-alive" title="CT vs T alive before event">${aliveText}</span>
          <div class="ledger-desc">${actionHtml}</div>
          <span class="ledger-prob" title="CT Win Probability shift">${probBefore}% → ${probAfter}%</span>
          <span class="ledger-swing ${sCls === 'pos' ? 'text-pos' : sCls === 'neg' ? 'text-neg' : 'text-muted'}" title="${esc(swingTitle)}">${fmtSigned(actorSwing, 1, '%')}</span>
        </li>
      `;
    })
    .join('');

  // Cross-highlight chart dot when hovering a ledger row
  dom['event-ledger'].querySelectorAll('.ledger-row').forEach((row) => {
    const tVal = Number(row.dataset.eventTime);
    row.addEventListener('mouseenter', () => highlightChartDotByTime(tVal));
    row.addEventListener('mouseleave', () => clearChartDotHighlight());
  });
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
  const dots = dom['win-prob-chart'].querySelectorAll('.chart-dot.active');
  dots.forEach((dot) => {
    dot.classList.remove('active');
    dot.setAttribute('r', dot.dataset.baseR || '4.1');
  });
}

// ============================================================================
// 4. Player Deep-Dive Slide-Over Drawer
// ============================================================================

function openPlayerDrawer(steamId) {
  if (!state.analysis || !steamId) return;
  const player = state.analysis.players.find((p) => String(p.steamId) === String(steamId));
  if (!player) return;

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

  const ctSwingCls = swingClass(p.ctRoundSwingPercent);
  const tSwingCls = swingClass(p.tRoundSwingPercent);

  dom['drawer-splits'].innerHTML = `
    <span class="split-chip">
      <span class="side-tag ct">CT</span>
      <span>${num(p.ctRating, overallRating).toFixed(2)}</span>
      <span class="${ctSwingCls === 'pos' ? 'text-pos' : ctSwingCls === 'neg' ? 'text-neg' : 'text-muted'}">${fmtSigned(p.ctRoundSwingPercent, 2, '%')}</span>
    </span>
    <span class="split-chip">
      <span class="side-tag t">T</span>
      <span>${num(p.tRating, overallRating).toFixed(2)}</span>
      <span class="${tSwingCls === 'pos' ? 'text-pos' : tSwingCls === 'neg' ? 'text-neg' : 'text-muted'}">${fmtSigned(p.tRoundSwingPercent, 2, '%')}</span>
    </span>
  `;

  // 1) 6-Factor Rating Breakdown
  const rb = p.ratingBreakdown || {};
  const breakdownItems = [
    { label: 'Kills', val: num(rb.killsRating, 1.0) },
    { label: 'Damage', val: num(rb.damageRating, 1.0) },
    { label: 'Survival', val: num(rb.survivalRating, 1.0) },
    { label: 'KAST', val: num(rb.kastRating, 1.0) },
    { label: 'Multi-Kill', val: num(rb.multiKillRating, 1.0) },
    { label: 'Round Swing', val: num(rb.roundSwingRating, 1.0) },
  ];

  const ratingBarsHtml = breakdownItems
    .map((item) => {
      // Scale 0.00..2.00 so 1.00 sits precisely at 50% baseline marker
      const widthPct = Math.max(2, Math.min(100, (item.val / 2.0) * 100));
      const tier = ratingTier(item.val);
      return `
        <div class="rating-bar-row">
          <span class="rating-bar-label">${esc(item.label)}</span>
          <div class="rating-bar-track" title="${item.label}: ${item.val.toFixed(2)} (1.00 baseline)">
            <div class="rating-bar-baseline" aria-hidden="true"></div>
            <div class="rating-bar-fill ${tier}" style="width:${widthPct.toFixed(1)}%"></div>
          </div>
          <span class="rating-bar-val ${tier === 'high' ? 'text-pos' : tier === 'low' ? 'text-neg' : ''}">${item.val.toFixed(2)}</span>
        </div>
      `;
    })
    .join('');

  // 2) Per-Round Swing SVG Diverging Bar Chart
  const roundSwings = Array.isArray(p.roundSwings) ? p.roundSwings : [];
  const swingChartHtml = buildPlayerRoundSwingSvg(roundSwings);

  // 3) Combat & Utility Telemetry Grid
  const openingTotal = num(p.openingKills) + num(p.openingDeaths);
  const openingWinPct = openingTotal > 0 ? Math.round((num(p.openingKills) / openingTotal) * 100) : 0;
  const mk = p.multiKills || {};
  const cl = p.clutches || {};

  dom['drawer-body'].innerHTML = `
    <section class="drawer-section">
      <div class="drawer-section-head">
        <h3 class="drawer-section-title">Rating Breakdown</h3>
        <span class="drawer-section-note mono">1.00 baseline</span>
      </div>
      <div class="rating-bars">${ratingBarsHtml}</div>
    </section>

    <section class="drawer-section">
      <div class="drawer-section-head">
        <h3 class="drawer-section-title">Per-Round Swing</h3>
        <span class="drawer-section-note">Click any bar to inspect round</span>
      </div>
      <div id="drawer-swing-chart-wrap" class="svg-chart-wrap">${swingChartHtml}</div>
    </section>

    <section class="drawer-section">
      <div class="drawer-section-head">
        <h3 class="drawer-section-title">Combat &amp; Utility Telemetry</h3>
        <span class="drawer-section-note mono">${num(p.kills)}K / ${num(p.deaths)}D / ${num(p.assists)}A</span>
      </div>
      <div class="telemetry-grid">
        <div class="telemetry-cell">
          <span class="telemetry-kicker">K/D Ratio</span>
          <span class="telemetry-val">${num(p.kdRatio).toFixed(2)}</span>
          <span class="telemetry-sub">KPR ${num(p.kpr).toFixed(2)} · DPR ${num(p.dpr).toFixed(2)}</span>
        </div>
        <div class="telemetry-cell">
          <span class="telemetry-kicker">ADR / Damage</span>
          <span class="telemetry-val">${num(p.adr).toFixed(1)}</span>
          <span class="telemetry-sub">${Math.round(num(p.damage)).toLocaleString('en-US')} total dmg</span>
        </div>
        <div class="telemetry-cell">
          <span class="telemetry-kicker">KAST / HS%</span>
          <span class="telemetry-val">${num(p.kastPercent).toFixed(1)}%</span>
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
          <span class="telemetry-val">${num(p.openingKills)} : ${num(p.openingDeaths)}</span>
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

  // Bind interactive hover & click-to-jump on player per-round SVG bars
  const wrap = document.getElementById('drawer-swing-chart-wrap');
  if (wrap && roundSwings.length > 0) {
    wrap.querySelectorAll('.player-swing-bar-group').forEach((g) => {
      const idx = Number(g.dataset.idx);
      const rs = roundSwings[idx];
      if (!rs) return;

      const showBarTip = (evt) => {
        const side = normSide(rs.side) || 'CT';
        const swing = num(rs.swingPercent, 0);
        const cls = swingClass(swing);
        const clientX = evt.clientX ?? g.getBoundingClientRect().left;
        const clientY = evt.clientY ?? g.getBoundingClientRect().top;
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
          clientX,
          clientY
        );
      };

      g.addEventListener('mouseenter', showBarTip);
      g.addEventListener('mousemove', showBarTip);
      g.addEventListener('mouseleave', hideTooltip);
      g.addEventListener('click', () => {
        const targetRound = num(rs.round);
        closePlayerDrawer();
        selectRound(targetRound, true);
      });
    });
  }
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
            rx="1.5"
            fill="${fill}"
          ></rect>
          <rect
            x="${(cx - barW / 2).toFixed(1)}"
            y="${(pad.top + plotH + 4).toFixed(1)}"
            width="${barW.toFixed(1)}"
            height="2.5"
            rx="1"
            fill="${sideFill}"
            opacity="0.7"
          ></rect>
          ${showTick ? `<text x="${cx.toFixed(1)}" y="${height - 4}" text-anchor="middle" class="chart-axis-text">${num(rs.round)}</text>` : ''}
        </g>
      `;
    })
    .join('');

  return `
    <svg class="player-swing-svg" viewBox="0 0 ${width} ${height}" role="img" aria-label="Per-round swing diverging bar chart">
      <!-- Top & bottom reference bounds -->
      <line x1="${pad.left}" y1="${pad.top}" x2="${width - pad.right}" y2="${pad.top}" stroke="var(--border-subtle)" stroke-width="1"></line>
      <line x1="${pad.left}" y1="${pad.top + plotH}" x2="${width - pad.right}" y2="${pad.top + plotH}" stroke="var(--border-subtle)" stroke-width="1"></line>
      <!-- Zero baseline -->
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
// Event Listeners & Global Interactions
// ============================================================================

function bindEvents() {
  // Theme toggle
  dom['theme-toggle-btn'].addEventListener('click', () => {
    const current = document.documentElement.getAttribute('data-theme');
    applyTheme(current === 'light' ? 'dark' : 'light');
  });

  // Upload .dem trigger & file input
  dom['upload-demo-btn'].addEventListener('click', () => {
    dom['demo-file-input'].click();
  });

  dom['demo-file-input'].addEventListener('change', (evt) => {
    const file = evt.target.files?.[0];
    if (file) analyzeDemoFile(file);
  });

  // Sample match button
  dom['load-sample-btn'].addEventListener('click', () => {
    fetchSampleMatch();
  });

  // Dismiss error
  dom['error-dismiss-btn'].addEventListener('click', hideError);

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

  // Highlights click delegation
  dom['highlights-strip'].addEventListener('click', (evt) => {
    const btn = evt.target.closest('button[data-action]');
    if (!btn) return;
    if (btn.dataset.action === 'player' && btn.dataset.steamId) {
      openPlayerDrawer(btn.dataset.steamId);
    } else if (btn.dataset.action === 'round' && btn.dataset.round) {
      selectRound(Number(btn.dataset.round), true);
    }
  });

  // Scoreboard side filter tabs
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

  // Scoreboard grouping mode
  dom['group-mode-toggle'].addEventListener('click', (evt) => {
    const btn = evt.target.closest('button[data-group]');
    if (!btn) return;
    state.groupMode = btn.dataset.group;
    dom['group-mode-toggle'].querySelectorAll('.seg-btn').forEach((el) => {
      el.classList.toggle('active', el.dataset.group === state.groupMode);
    });
    renderScoreboard();
  });

  // Live player search
  dom['player-search-input'].addEventListener('input', (evt) => {
    state.searchQuery = evt.target.value;
    renderScoreboard();
  });

  // Scoreboard column sorting
  dom['scoreboard-thead'].addEventListener('click', (evt) => {
    const btn = evt.target.closest('button[data-sort]');
    if (!btn) return;
    const key = btn.dataset.sort;
    if (state.sortKey === key) {
      state.sortDir = state.sortDir === 'desc' ? 'asc' : 'desc';
    } else {
      state.sortKey = key;
      state.sortDir = key === 'name' ? 'asc' : 'desc';
    }
    renderScoreboard();
  });

  // Scoreboard row click & keyboard open drawer
  dom['scoreboard-tbody'].addEventListener('click', (evt) => {
    const row = evt.target.closest('tr.player-row');
    if (row?.dataset.steamId) {
      openPlayerDrawer(row.dataset.steamId);
    }
  });

  dom['scoreboard-tbody'].addEventListener('keydown', (evt) => {
    if (evt.key !== 'Enter' && evt.key !== ' ') return;
    const row = evt.target.closest('tr.player-row');
    if (row?.dataset.steamId) {
      evt.preventDefault();
      openPlayerDrawer(row.dataset.steamId);
    }
  });

  // Round strip click & hover tooltip
  dom['round-strip'].addEventListener('click', (evt) => {
    const cell = evt.target.closest('button.round-cell');
    if (cell?.dataset.round) {
      selectRound(Number(cell.dataset.round), false);
    }
  });

  dom['round-strip'].addEventListener('mouseover', (evt) => {
    const cell = evt.target.closest('button.round-cell');
    if (!cell || !state.analysis) return;
    const rNum = Number(cell.dataset.round);
    const r = state.analysis.rounds.find((item) => item.roundNumber === rNum);
    if (!r) return;

    const side = normSide(r.winnerSide) || 'CT';
    const reason = normEndReason(r.endReason);
    const mvpPart = r.mvpName
      ? `MVP: ${esc(r.mvpName)} (${fmtSigned(r.mvpSwingPercent, 1, '%')})`
      : `${esc(teamDisplayName(r.winner))}`;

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
    const cell = evt.target.closest('button.round-cell');
    if (!cell) {
      hideTooltip();
      return;
    }
    const tip = dom['floating-tooltip'];
    if (tip.classList.contains('visible')) {
      showTooltip(tip.innerHTML, evt.clientX, evt.clientY);
    }
  });

  dom['round-strip'].addEventListener('mouseleave', hideTooltip);

  // Prev / Next round buttons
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

  // Round MVP button & event ledger player links
  dom['round-summary-bar'].addEventListener('click', (evt) => {
    const btn = evt.target.closest('button[data-steam-id]');
    if (btn?.dataset.steamId) openPlayerDrawer(btn.dataset.steamId);
  });

  dom['event-ledger'].addEventListener('click', (evt) => {
    const btn = evt.target.closest('button[data-steam-id]');
    if (btn?.dataset.steamId) openPlayerDrawer(btn.dataset.steamId);
  });

  // Drawer close controls & Escape key
  dom['drawer-close-btn'].addEventListener('click', closePlayerDrawer);
  dom['drawer-backdrop'].addEventListener('click', closePlayerDrawer);

  document.addEventListener('keydown', (evt) => {
    if (evt.key === 'Escape' && state.activePlayerId !== null) {
      closePlayerDrawer();
    }
  });
}

// ============================================================================
// Bootstrap
// ============================================================================

document.addEventListener('DOMContentLoaded', () => {
  cacheDom();
  initTheme();
  bindEvents();
  fetchSampleMatch();
});
