// ============================================================================
// Desert — 2D Tactical Round Replay Viewer (Zero-Dependency HiDPI Canvas)
// Exposes `window.DesertReplay` for integration with `web/app.js`.
// ============================================================================

(function attachDesertReplay(global) {
  'use strict';

  // Bitmask flags matching `crates/core/src/lib.rs` (`REPLAY_FLAG_*`)
  const FLAG_ALIVE = 1 << 0;
  const FLAG_HAS_BOMB = 1 << 1;
  const FLAG_DEFUSING = 1 << 2;
  const FLAG_SCOPED = 1 << 3;
  const FLAG_FLASHED = 1 << 4;

  const MAP_SIZE = 1024;
  const ROUND_DURATION_SECONDS = 115.0;
  const C4_TIMER_SECONDS = 40.0;
  const KILL_TRAIL_DURATION = 1.9;
  const KILL_IMPACT_DURATION = 0.65;
  const KILL_FEED_DURATION = 5.5;

  // ==========================================================================
  // 1. Official CS2 1024x1024 Radar Overview Coordinate Transforms
  //    (Matched directly against Valve resource/overviews/<map>.txt)
  //    px = (x - pos_x) / scale
  //    py = (pos_y - y) / scale
  // ==========================================================================

  const MAP_TRANSFORMS = {
    de_mirage: {
      posX: -3230, posY: 1713, scale: 5.0, label: 'Mirage',
      bombA: [0.54, 0.76], bombB: [0.23, 0.28],
    },
    de_dust2: {
      posX: -2476, posY: 3239, scale: 4.4, label: 'Dust II',
      bombA: [0.80, 0.16], bombB: [0.21, 0.12],
    },
    de_inferno: {
      posX: -2087, posY: 3870, scale: 4.9, label: 'Inferno',
      bombA: [0.81, 0.69], bombB: [0.49, 0.22],
    },
    de_nuke: {
      posX: -3453, posY: 2887, scale: 7.0, label: 'Nuke',
      lowerZ: -495, hasLower: true,
      bombA: [0.58, 0.48], bombB: [0.58, 0.58],
    },
    de_ancient: {
      posX: -2953, posY: 2164, scale: 5.0, label: 'Ancient',
      bombA: [0.31, 0.25], bombB: [0.80, 0.40],
    },
    de_anubis: {
      posX: -2796, posY: 3328, scale: 5.22, label: 'Anubis',
      bombA: [0.76, 0.43], bombB: [0.34, 0.56],
    },
    de_overpass: {
      posX: -4831, posY: 1781, scale: 5.2, label: 'Overpass',
      bombA: [0.55, 0.23], bombB: [0.70, 0.31],
    },
    de_vertigo: {
      posX: -3168, posY: 1762, scale: 4.0, label: 'Vertigo',
      lowerZ: 11700, hasLower: true,
      bombA: [0.705, 0.585], bombB: [0.222, 0.223],
    },
    de_train: {
      posX: -2308, posY: 2078, scale: 4.082077, label: 'Train',
      lowerZ: -50, hasLower: true,
      bombA: [0.63, 0.49], bombB: [0.52, 0.76],
    },
    de_cache: {
      posX: -2000, posY: 3250, scale: 5.5, label: 'Cache',
      bombA: [0.325, 0.26], bombB: [0.345, 0.79],
    },
    cs_office: {
      posX: -1838, posY: 1858, scale: 4.1, label: 'Office',
    },
  };

  // In-memory cache of official CS2 WebP radar backgrounds (`/maps/<key>.webp`).
  const RADAR_IMAGE_CACHE = new Map();

  function requestRadarImage(assetKey, onReady) {
    if (!assetKey) return null;
    const existing = RADAR_IMAGE_CACHE.get(assetKey);
    if (existing) {
      if (existing.status === 'loaded') return existing.img;
      if (existing.status === 'loading' && onReady) existing.listeners.add(onReady);
      return null;
    }

    const entry = {
      img: new Image(),
      status: 'loading',
      listeners: new Set(onReady ? [onReady] : []),
    };
    RADAR_IMAGE_CACHE.set(assetKey, entry);

    entry.img.decoding = 'async';
    entry.img.onload = () => {
      entry.status = 'loaded';
      for (const fn of entry.listeners) fn();
      entry.listeners.clear();
    };
    entry.img.onerror = () => {
      entry.status = 'error';
      entry.listeners.clear();
    };
    entry.img.src = `/maps/${assetKey}.webp`;
    return null;
  }

  // ==========================================================================
  // 2. Crisp Vector Tactical Map Layouts (1024x1024 Overview Space)
  //    Each layout has:
  //    - floors: array of [x, y, w, h] rects or polygon arrays [[x,y], ...]
  //    - obstacles: subtle cover structures / boxes / trains [x, y, w, h]
  //    - sites: [{ name: 'A'|'B', x, y, w, h }]
  //    - spawns: [{ side: 'CT'|'T', x, y, r }]
  //    - labels: [{ text, x, y }]
  // ==========================================================================

  const MAP_LAYOUTS = {
    de_mirage: {
      floors: [
        // T Spawn & T Alley
        [815, 275, 145, 190],
        [720, 260, 115, 115],
        // Top Mid & Mid
        [435, 390, 395, 110],
        // Mid Window & Sniper Nest
        [370, 440, 80, 90],
        // Connector
        [485, 485, 65, 145],
        // Short / Catwalk
        [315, 325, 275, 78],
        // B Apartments (Long horizontal hall + balcony)
        [305, 178, 455, 76],
        [695, 225, 70, 80],
        // Underpass connector
        [495, 345, 75, 65],
        // B Site
        [155, 175, 175, 175],
        // Market / Kitchen & B Short connector
        [185, 345, 155, 225],
        [325, 455, 75, 80],
        // CT Spawn & Ticket
        [240, 560, 225, 220],
        // Jungle & Stairs
        [420, 595, 95, 110],
        // A Ramp & Tetris
        [530, 560, 145, 95],
        [655, 455, 110, 155],
        // A Site Courtyard
        [460, 625, 165, 195],
        // Palace
        [580, 725, 195, 85],
        [715, 585, 75, 165],
      ],
      obstacles: [
        // A Site: Triple, Firebox, Default, Ticket
        [528, 705, 26, 22],
        [570, 752, 22, 20],
        [498, 758, 20, 20],
        [430, 735, 26, 36],
        // Mid boxes
        [575, 442, 24, 24],
        [670, 412, 22, 18],
        // B Site: Bench, Pillar, Van
        [218, 246, 26, 24],
        [292, 220, 28, 18],
        [176, 206, 22, 16],
        // Market counter
        [235, 435, 24, 48],
      ],
      sites: [
        { name: 'A', x: 500, y: 690, w: 96, h: 98 },
        { name: 'B', x: 180, y: 205, w: 105, h: 105 },
      ],
      spawns: [
        { side: 'CT', x: 310, y: 707, r: 34 },
        { side: 'T', x: 890, y: 371, r: 38 },
      ],
      labels: [
        { text: 'A SITE', x: 548, y: 742 },
        { text: 'B SITE', x: 232, y: 258 },
        { text: 'MID', x: 640, y: 446 },
        { text: 'WINDOW', x: 408, y: 486 },
        { text: 'CONN', x: 518, y: 552 },
        { text: 'JUNGLE', x: 454, y: 654 },
        { text: 'A RAMP', x: 586, y: 604 },
        { text: 'PALACE', x: 668, y: 770 },
        { text: 'SHORT', x: 462, y: 365 },
        { text: 'APPS', x: 495, y: 218 },
        { text: 'MARKET', x: 248, y: 465 },
        { text: 'CT', x: 310, y: 707 },
        { text: 'T', x: 890, y: 371 },
      ],
    },

    de_dust2: {
      floors: [
        // T Spawn & Outside
        [310, 830, 255, 115],
        [175, 730, 610, 105],
        // B Tunnels (Upper & Lower)
        [145, 345, 130, 405],
        [265, 435, 135, 95],
        // B Site
        [135, 110, 190, 235],
        // Mid & Suicide
        [385, 275, 145, 475],
        // CT Spawn & CT Mid
        [325, 220, 420, 105],
        // Short / Catwalk
        [520, 355, 210, 125],
        [680, 235, 90, 145],
        // A Site
        [715, 115, 185, 175],
        // A Long & Pit & Long Doors
        [755, 270, 170, 475],
        [665, 650, 115, 105],
      ],
      obstacles: [
        // A Site boxes / ramp
        [780, 182, 28, 22],
        [835, 200, 24, 34],
        // Mid Xbox
        [458, 432, 26, 26],
        // B Site boxes & Car
        [195, 178, 28, 24],
        [258, 246, 22, 32],
        // Long Blue / Pit cover
        [840, 475, 28, 24],
      ],
      sites: [
        { name: 'A', x: 752, y: 135, w: 112, h: 102 },
        { name: 'B', x: 155, y: 130, w: 118, h: 115 },
      ],
      spawns: [
        { side: 'CT', x: 615, y: 262, r: 34 },
        { side: 'T', x: 430, y: 892, r: 38 },
      ],
      labels: [
        { text: 'A SITE', x: 808, y: 184 },
        { text: 'B SITE', x: 214, y: 184 },
        { text: 'LONG', x: 842, y: 505 },
        { text: 'SHORT', x: 625, y: 416 },
        { text: 'MID', x: 458, y: 505 },
        { text: 'TUNNELS', x: 208, y: 550 },
        { text: 'CT', x: 615, y: 262 },
        { text: 'T', x: 430, y: 892 },
      ],
    },

    de_inferno: {
      floors: [
        // T Spawn
        [75, 635, 150, 145],
        // T Ramp & Second Mid
        [215, 650, 355, 110],
        [330, 745, 255, 140],
        // Banana
        [385, 365, 155, 295],
        // B Site
        [430, 135, 215, 235],
        // CT Spawn / Construction / Arch
        [635, 245, 305, 165],
        [670, 395, 135, 215],
        // Mid & Boiler
        [490, 610, 265, 120],
        // Apartments
        [545, 785, 315, 115],
        // A Site / Pit / Library
        [745, 550, 200, 330],
        [830, 400, 105, 165],
      ],
      obstacles: [
        // B Site fountain / coffins / newbox
        [516, 222, 30, 30],
        [462, 162, 26, 22],
        // A Site boxes / default / pit
        [818, 695, 28, 22],
        [882, 795, 34, 30],
        // Banana car / half-wall
        [452, 465, 26, 22],
      ],
      sites: [
        { name: 'A', x: 775, y: 635, w: 112, h: 120 },
        { name: 'B', x: 465, y: 165, w: 128, h: 132 },
      ],
      spawns: [
        { side: 'CT', x: 885, y: 365, r: 34 },
        { side: 'T', x: 140, y: 705, r: 36 },
      ],
      labels: [
        { text: 'A SITE', x: 830, y: 696 },
        { text: 'B SITE', x: 528, y: 228 },
        { text: 'BANANA', x: 462, y: 502 },
        { text: 'MID', x: 590, y: 675 },
        { text: 'APPS', x: 695, y: 842 },
        { text: 'PIT', x: 902, y: 835 },
        { text: 'ARCH', x: 735, y: 485 },
        { text: 'CT', x: 885, y: 365 },
        { text: 'T', x: 140, y: 705 },
      ],
    },

    de_nuke: {
      floors: [
        // T Spawn & Roof/Outside entry
        [135, 475, 175, 175],
        [295, 520, 95, 195],
        // Lobby / Radio / Hut
        [375, 465, 155, 160],
        // A Site (and B directly underneath)
        [515, 455, 170, 175],
        // Ramp / Trophy
        [470, 355, 210, 115],
        // Outside / Yard / Secret
        [365, 625, 415, 165],
        // Garage & Heaven & CT Spawn
        [680, 415, 225, 240],
      ],
      obstacles: [
        // Silos on A
        [558, 522, 26, 26],
        [608, 522, 26, 26],
        // Red box outside
        [540, 680, 44, 24],
        // Garage box
        [720, 628, 34, 22],
      ],
      sites: [
        { name: 'A', x: 535, y: 492, w: 112, h: 105 },
        { name: 'B', x: 548, y: 506, w: 86, h: 78 },
      ],
      spawns: [
        { side: 'CT', x: 835, y: 485, r: 34 },
        { side: 'T', x: 222, y: 555, r: 36 },
      ],
      labels: [
        { text: 'A / B SITE', x: 590, y: 545 },
        { text: 'LOBBY', x: 452, y: 545 },
        { text: 'RAMP', x: 580, y: 412 },
        { text: 'OUTSIDE', x: 560, y: 720 },
        { text: 'GARAGE', x: 745, y: 605 },
        { text: 'CT', x: 835, y: 485 },
        { text: 'T', x: 222, y: 555 },
      ],
    },

    de_ancient: {
      floors: [
        // T Spawn & Courtyard
        [395, 785, 235, 135],
        // Mid
        [435, 385, 160, 405],
        // A Main / Hall
        [215, 440, 175, 350],
        // A Site
        [170, 210, 210, 235],
        // Donut
        [340, 355, 115, 125],
        // CT Spawn / Temple
        [345, 75, 355, 175],
        [635, 185, 125, 215],
        // B Lane / Ramp
        [620, 585, 265, 225],
        // Cave / House
        [585, 455, 165, 145],
        // B Site
        [720, 370, 185, 225],
      ],
      obstacles: [
        // A Site pillar / temple box
        [255, 295, 28, 28],
        // B Site pillar
        [800, 475, 30, 30],
        // Mid ruins
        [502, 520, 24, 24],
      ],
      sites: [
        { name: 'A', x: 200, y: 240, w: 135, h: 125 },
        { name: 'B', x: 750, y: 425, w: 122, h: 130 },
      ],
      spawns: [
        { side: 'CT', x: 530, y: 118, r: 34 },
        { side: 'T', x: 512, y: 862, r: 36 },
      ],
      labels: [
        { text: 'A SITE', x: 266, y: 302 },
        { text: 'B SITE', x: 810, y: 492 },
        { text: 'MID', x: 514, y: 535 },
        { text: 'DONUT', x: 392, y: 420 },
        { text: 'CAVE', x: 672, y: 532 },
        { text: 'A MAIN', x: 298, y: 605 },
        { text: 'B RAMP', x: 775, y: 715 },
        { text: 'CT', x: 530, y: 118 },
        { text: 'T', x: 512, y: 862 },
      ],
    },

    de_anubis: {
      floors: [
        // T Spawn
        [350, 835, 225, 125],
        // Ruins & Mid
        [415, 420, 165, 425],
        // Canal / Water
        [340, 585, 145, 185],
        // Connector (E-Box)
        [315, 525, 130, 110],
        // B Main
        [190, 590, 165, 230],
        // B Site
        [170, 385, 200, 210],
        // CT Spawn / Temple / Street
        [275, 165, 405, 195],
        [250, 295, 120, 110],
        // A Main & Boat
        [625, 460, 205, 255],
        // A Site
        [645, 260, 215, 210],
      ],
      obstacles: [
        // A Site pillars
        [735, 345, 26, 26],
        [775, 380, 22, 22],
        // B Site pillar
        [255, 475, 28, 28],
        // Mid bridge walls
        [488, 560, 22, 34],
      ],
      sites: [
        { name: 'A', x: 682, y: 292, w: 135, h: 130 },
        { name: 'B', x: 202, y: 420, w: 128, h: 128 },
      ],
      spawns: [
        { side: 'CT', x: 445, y: 210, r: 34 },
        { side: 'T', x: 460, y: 912, r: 36 },
      ],
      labels: [
        { text: 'A SITE', x: 748, y: 355 },
        { text: 'B SITE', x: 265, y: 484 },
        { text: 'MID', x: 495, y: 530 },
        { text: 'CANAL', x: 410, y: 682 },
        { text: 'CONN', x: 378, y: 584 },
        { text: 'A MAIN', x: 730, y: 592 },
        { text: 'B MAIN', x: 262, y: 715 },
        { text: 'CT', x: 445, y: 210 },
        { text: 'T', x: 460, y: 912 },
      ],
    },

    de_overpass: {
      floors: [
        // T Spawn
        [540, 835, 190, 125],
        // Fountain / Playground / Party
        [410, 540, 215, 305],
        // Connector
        [505, 465, 130, 155],
        // Bathrooms / Toilets
        [335, 290, 190, 190],
        // A Long
        [150, 210, 200, 365],
        // A Site / Bank
        [345, 105, 225, 185],
        // CT Spawn / Stairs
        [435, 210, 155, 115],
        // Monster / Water / Short
        [620, 405, 210, 250],
        [585, 645, 130, 200],
        // B Site / Heaven
        [610, 225, 205, 190],
      ],
      obstacles: [
        // A Site truck & dice
        [445, 165, 32, 22],
        [385, 195, 22, 22],
        // B Site pillar & barrels
        [698, 300, 28, 28],
        // Fountain
        [495, 650, 30, 30],
      ],
      sites: [
        { name: 'A', x: 392, y: 122, w: 132, h: 108 },
        { name: 'B', x: 642, y: 252, w: 132, h: 118 },
      ],
      spawns: [
        { side: 'CT', x: 498, y: 232, r: 32 },
        { side: 'T', x: 632, y: 915, r: 36 },
      ],
      labels: [
        { text: 'A SITE', x: 458, y: 172 },
        { text: 'B SITE', x: 708, y: 310 },
        { text: 'LONG', x: 235, y: 415 },
        { text: 'TOILETS', x: 430, y: 382 },
        { text: 'CONN', x: 565, y: 545 },
        { text: 'MONSTER', x: 725, y: 520 },
        { text: 'FOUNTAIN', x: 510, y: 660 },
        { text: 'CT', x: 498, y: 232 },
        { text: 'T', x: 632, y: 915 },
      ],
    },

    de_vertigo: {
      floors: [
        // T Spawn
        [225, 715, 220, 150],
        // A Ramp & Sidewalk
        [435, 625, 215, 200],
        // A Site & Short
        [560, 355, 225, 285],
        // Mid & Elevator
        [410, 260, 175, 295],
        // B Stairs
        [185, 445, 165, 280],
        // B Site
        [180, 195, 215, 235],
        // CT Spawn
        [395, 125, 220, 155],
      ],
      obstacles: [
        // A Site crane / sandbags / default
        [650, 465, 30, 24],
        [705, 515, 24, 28],
        // B Site generator / default
        [262, 282, 30, 24],
        [225, 335, 24, 22],
      ],
      sites: [
        { name: 'A', x: 598, y: 405, w: 140, h: 135 },
        { name: 'B', x: 210, y: 225, w: 135, h: 135 },
      ],
      spawns: [
        { side: 'CT', x: 495, y: 185, r: 34 },
        { side: 'T', x: 332, y: 790, r: 36 },
      ],
      labels: [
        { text: 'A SITE', x: 668, y: 472 },
        { text: 'B SITE', x: 278, y: 292 },
        { text: 'A RAMP', x: 538, y: 738 },
        { text: 'MID', x: 495, y: 412 },
        { text: 'B STAIRS', x: 258, y: 572 },
        { text: 'CT', x: 495, y: 185 },
        { text: 'T', x: 332, y: 790 },
      ],
    },

    de_train: {
      floors: [
        // T Spawn
        [100, 180, 165, 190],
        // Ivy
        [255, 140, 490, 130],
        // T Main / Popdog / Ladder
        [255, 295, 305, 275],
        // A Site Yard
        [520, 265, 275, 295],
        // Connector / Z
        [550, 545, 175, 175],
        // B Halls / Upper / Lower
        [265, 595, 255, 295],
        // B Site
        [440, 710, 305, 215],
        // CT Spawn
        [765, 585, 195, 220],
      ],
      obstacles: [
        // A Site trains (Olof, Red, Green, Electric)
        [585, 340, 82, 24],
        [605, 415, 86, 24],
        [585, 488, 82, 24],
        // B Site trains (Upper & Lower)
        [505, 765, 110, 24],
        [515, 845, 110, 24],
      ],
      sites: [
        { name: 'A', x: 572, y: 350, w: 162, h: 162 },
        { name: 'B', x: 488, y: 758, w: 175, h: 130 },
      ],
      spawns: [
        { side: 'CT', x: 895, y: 695, r: 34 },
        { side: 'T', x: 168, y: 268, r: 36 },
      ],
      labels: [
        { text: 'A SITE', x: 652, y: 434 },
        { text: 'B SITE', x: 575, y: 824 },
        { text: 'IVY', x: 560, y: 198 },
        { text: 'MAIN', x: 435, y: 410 },
        { text: 'Z CONN', x: 635, y: 632 },
        { text: 'B HALLS', x: 375, y: 745 },
        { text: 'CT', x: 895, y: 695 },
        { text: 'T', x: 168, y: 268 },
      ],
    },
  };

  // ==========================================================================
  // 3. Utility & Formatting Helpers
  // ==========================================================================

  function clamp(val, min, max) {
    return val < min ? min : val > max ? max : val;
  }

  function lerp(a, b, t) {
    return a + (b - a) * t;
  }

  function lerpAngleDeg(a, b, t) {
    const diff = (((b - a) % 360) + 540) % 360 - 180;
    return a + diff * t;
  }

  function fmtClock(seconds) {
    const s = Math.max(0, Math.floor(Number.isFinite(seconds) ? seconds : 0));
    const m = Math.floor(s / 60);
    const r = s % 60;
    return `${m}:${String(r).padStart(2, '0')}`;
  }

  function fmtRoundCountdown(elapsedSeconds) {
    const elapsed = Number.isFinite(elapsedSeconds) ? Math.max(0, elapsedSeconds) : 0;
    return fmtClock(Math.max(0, Math.ceil(ROUND_DURATION_SECONDS - elapsed - 1e-6)));
  }

  function fmtBombCountdownClock(remainingSeconds) {
    const rem = Number.isFinite(remainingSeconds) ? Math.max(0, remainingSeconds) : 0;
    return fmtClock(Math.max(0, Math.ceil(rem - 1e-6)));
  }

  function fmtBombLiveTimer(remainingSeconds) {
    const rem = Number.isFinite(remainingSeconds) ? Math.max(0, remainingSeconds) : 0;
    return `${rem.toFixed(1)}s`;
  }

  const WEAPON_DISPLAY_NAMES = {
    ak47: 'AK-47',
    m4a1_silencer: 'M4A1-S',
    m4a1: 'M4A4',
    awp: 'AWP',
    usp_silencer: 'USP-S',
    hkp2000: 'P2000',
    glock: 'Glock-18',
    deagle: 'Deagle',
    revolver: 'R8',
    p250: 'P250',
    tec9: 'Tec-9',
    fiveseven: 'Five-SeveN',
    cz75a: 'CZ75',
    elite: 'Dualies',
    galilar: 'Galil',
    famas: 'FAMAS',
    sg556: 'SG 553',
    aug: 'AUG',
    ssg08: 'SSG 08',
    g3sg1: 'G3SG1',
    scar20: 'SCAR-20',
    mp9: 'MP9',
    mac10: 'MAC-10',
    mp7: 'MP7',
    mp5sd: 'MP5-SD',
    ump45: 'UMP-45',
    p90: 'P90',
    bizon: 'PP-Bizon',
    xm1014: 'XM1014',
    mag7: 'MAG-7',
    nova: 'Nova',
    sawedoff: 'Sawed-Off',
    m249: 'M249',
    negev: 'Negev',
    hegrenade: 'HE',
    molotov: 'Molotov',
    incgrenade: 'Incendiary',
    inferno: 'Fire',
    flashbang: 'Flash',
    smokegrenade: 'Smoke',
    decoy: 'Decoy',
    taser: 'Zeus',
    planted_c4: 'C4',
    c4: 'C4',
  };

  function fmtWeaponShort(weapon) {
    if (!weapon) return '';
    const key = String(weapon)
      .trim()
      .toLowerCase()
      .replace(/^weapon_/, '');
    if (WEAPON_DISPLAY_NAMES[key]) return WEAPON_DISPLAY_NAMES[key];
    if (key.includes('knife') || key.includes('bayonet')) return 'Knife';
    return key.replace(/_/g, ' ').toUpperCase();
  }

  function escapeHtml(str) {
    return String(str ?? '')
      .replace(/&/g, '&amp;')
      .replace(/</g, '&lt;')
      .replace(/>/g, '&gt;')
      .replace(/"/g, '&quot;');
  }

  function truncateName(name, maxLen) {
    const str = String(name || 'Player');
    if (str.length <= maxLen) return str;
    return `${str.slice(0, maxLen - 1)}…`;
  }

  function normMapKey(rawMap) {
    return String(rawMap || '').trim().toLowerCase();
  }

  function readThemePalette() {
    const isDark = document.documentElement.getAttribute('data-theme') === 'dark';
    if (isDark) {
      return {
        isDark: true,
        canvasBg: '#0f1319',
        viewportBg: '#131820',
        viewportBorder: '#262e3a',
        gridLine: 'rgba(237, 241, 247, 0.04)',
        floorFill: '#1c2430',
        floorStroke: '#364356',
        obstacleFill: '#283344',
        obstacleStroke: '#43536a',
        siteFill: 'rgba(245, 158, 11, 0.10)',
        siteStroke: 'rgba(245, 158, 11, 0.52)',
        siteText: 'rgba(245, 158, 11, 0.85)',
        calloutText: 'rgba(152, 164, 181, 0.52)',
        ct: '#60a5fa',
        ctSoft: 'rgba(96, 165, 250, 0.16)',
        ctCone: 'rgba(96, 165, 250, 0.24)',
        ctStroke: '#0f1319',
        t: '#f59e0b',
        tSoft: 'rgba(245, 158, 11, 0.16)',
        tCone: 'rgba(245, 158, 11, 0.24)',
        tStroke: '#0f1319',
        defuseCyan: '#22d3ee',
        bombRed: '#ef4444',
        bombGreen: '#34d399',
        hsAccent: '#f87171',
        namePillBg: 'rgba(15, 19, 25, 0.86)',
        namePillBorder: 'rgba(237, 241, 247, 0.14)',
        nameText: '#edf1f7',
        hudBg: 'rgba(18, 23, 31, 0.88)',
        hudBorder: 'rgba(237, 241, 247, 0.12)',
        hudText: '#edf1f7',
        hudMuted: '#98a4b5',
        smokeCore: 'rgba(180, 192, 208, 0.42)',
        smokeRim: 'rgba(216, 224, 236, 0.55)',
      };
    }

    return {
      isDark: false,
      canvasBg: '#f3f5f8',
      viewportBg: '#eef1f6',
      viewportBorder: '#d7dfe9',
      gridLine: 'rgba(22, 29, 38, 0.048)',
      floorFill: '#dfe6ef',
      floorStroke: '#b2c0d2',
      obstacleFill: '#cbd5e2',
      obstacleStroke: '#9aaac0',
      siteFill: 'rgba(217, 119, 6, 0.10)',
      siteStroke: 'rgba(217, 119, 6, 0.55)',
      siteText: 'rgba(180, 83, 9, 0.85)',
      calloutText: 'rgba(51, 65, 85, 0.58)',
      ct: '#2563eb',
      ctSoft: 'rgba(37, 99, 235, 0.13)',
      ctCone: 'rgba(37, 99, 235, 0.20)',
      ctStroke: '#ffffff',
      t: '#d97706',
      tSoft: 'rgba(217, 119, 6, 0.14)',
      tCone: 'rgba(217, 119, 6, 0.22)',
      tStroke: '#ffffff',
      defuseCyan: '#0891b2',
      bombRed: '#dc2626',
      bombGreen: '#16a34a',
      hsAccent: '#dc2626',
      namePillBg: 'rgba(255, 255, 255, 0.90)',
      namePillBorder: 'rgba(22, 29, 38, 0.14)',
      nameText: '#161d26',
      hudBg: 'rgba(255, 255, 255, 0.92)',
      hudBorder: 'rgba(22, 29, 38, 0.12)',
      hudText: '#161d26',
      hudMuted: '#5a6675',
      smokeCore: 'rgba(130, 144, 162, 0.40)',
      smokeRim: 'rgba(92, 106, 124, 0.48)',
    };
  }

  function drawRoundedRect(ctx, x, y, w, h, r) {
    const radius = Math.min(r, w / 2, h / 2);
    ctx.beginPath();
    ctx.moveTo(x + radius, y);
    ctx.arcTo(x + w, y, x + w, y + h, radius);
    ctx.arcTo(x + w, y + h, x, y + h, radius);
    ctx.arcTo(x, y + h, x, y, radius);
    ctx.arcTo(x, y, x + w, y, radius);
    ctx.closePath();
  }

  // ==========================================================================
  // 4. Coordinate Projector (Official CS2 Map + Auto Bounding-Box Fallback)
  // ==========================================================================

  function buildProjector(mapName, replay) {
    const key = normMapKey(mapName);
    const official = MAP_TRANSFORMS[key] || null;
    const layout = MAP_LAYOUTS[key] || null;

    if (official) {
      // Sanity check that the replay points actually fit this official transform.
      let totalPts = 0;
      let inBounds = 0;
      const sampleFrames = replay.frames || [];
      const stride = Math.max(1, Math.floor(sampleFrames.length / 12));
      for (let i = 0; i < sampleFrames.length; i += stride) {
        const plist = sampleFrames[i].p || [];
        for (let j = 0; j < plist.length; j += 1) {
          const entry = plist[j];
          if ((entry[6] & FLAG_ALIVE) === 0) continue;
          const px = (entry[1] - official.posX) / official.scale;
          const py = (official.posY - entry[2]) / official.scale;
          totalPts += 1;
          if (px >= -120 && px <= MAP_SIZE + 120 && py >= -120 && py <= MAP_SIZE + 120) {
            inBounds += 1;
          }
        }
      }

      if (totalPts === 0 || inBounds / totalPts >= 0.5) {
        return {
          mode: 'official',
          mapKey: key,
          label: official.label,
          lowerZ: typeof official.lowerZ === 'number' ? official.lowerZ : null,
          hasLower: Boolean(official.hasLower),
          bombA: official.bombA || null,
          bombB: official.bombB || null,
          layout,
          toMap(x, y) {
            return {
              x: (x - official.posX) / official.scale,
              y: (official.posY - y) / official.scale,
            };
          },
        };
      }
    }

    // Automatic bounding-box fallback for custom / unknown maps
    let minX = Infinity;
    let maxX = -Infinity;
    let minY = Infinity;
    let maxY = -Infinity;

    const absorb = (x, y) => {
      if (!Number.isFinite(x) || !Number.isFinite(y)) return;
      if (x < minX) minX = x;
      if (x > maxX) maxX = x;
      if (y < minY) minY = y;
      if (y > maxY) maxY = y;
    };

    for (const f of replay.frames || []) {
      for (const p of f.p || []) {
        absorb(p[1], p[2]);
      }
    }
    for (const u of replay.utilities || []) absorb(u.x, u.y);
    for (const b of replay.bombEvents || []) {
      if (typeof b.x === 'number' && typeof b.y === 'number') absorb(b.x, b.y);
    }
    for (const k of replay.kills || []) {
      absorb(k.vx, k.vy);
      if (typeof k.ax === 'number' && typeof k.ay === 'number') absorb(k.ax, k.ay);
    }

    if (!Number.isFinite(minX)) {
      minX = -2000;
      maxX = 2000;
      minY = -2000;
      maxY = 2000;
    }

    const spanX = Math.max(600, maxX - minX);
    const spanY = Math.max(600, maxY - minY);
    const span = Math.max(spanX, spanY);
    const padSpan = span * 1.24;
    const cx = (minX + maxX) * 0.5;
    const cy = (minY + maxY) * 0.5;
    const scale = padSpan / MAP_SIZE;
    const originX = cx - padSpan * 0.5;
    const originY = cy + padSpan * 0.5;

    return {
      mode: 'autofit',
      mapKey: key || 'custom',
      label: mapName || 'Custom Map',
      lowerZ: null,
      hasLower: false,
      bombA: null,
      bombB: null,
      layout: null,
      toMap(x, y) {
        return {
          x: (x - originX) / scale,
          y: (originY - y) / scale,
        };
      },
    };
  }

  // ==========================================================================
  // 5. Replay Controller
  // ==========================================================================

  function createReplayViewer(options = {}) {
    const onTimeUpdate = typeof options.onTimeUpdate === 'function' ? options.onTimeUpdate : () => {};
    const isVisible = typeof options.isVisible === 'function' ? options.isVisible : () => true;

    const els = {
      section: document.getElementById('round-replay-section'),
      mapBadge: document.getElementById('replay-map-badge'),
      phaseBadge: document.getElementById('replay-phase-badge'),
      toggles: document.getElementById('replay-overlay-toggles'),
      emptyState: document.getElementById('replay-empty-state'),
      body: document.getElementById('replay-body'),
      canvasWrap: document.getElementById('replay-canvas-wrap'),
      canvas: document.getElementById('replay-canvas'),
      killfeed: document.getElementById('replay-killfeed'),
      levelToggle: document.getElementById('replay-level-toggle'),
      spotlightBar: document.getElementById('replay-spotlight-bar'),
      spotlightLabel: document.getElementById('replay-spotlight-label'),
      spotlightClear: document.getElementById('replay-spotlight-clear'),
      playBtn: document.getElementById('replay-play-btn'),
      iconPlay: document.getElementById('replay-icon-play'),
      iconPause: document.getElementById('replay-icon-pause'),
      restartBtn: document.getElementById('replay-restart-btn'),
      clock: document.getElementById('replay-clock'),
      eventTicks: document.getElementById('replay-event-ticks'),
      scrubber: document.getElementById('replay-scrubber'),
      speedGroup: document.getElementById('replay-speed-group'),
      ctTeamName: document.getElementById('replay-ct-team-name'),
      tTeamName: document.getElementById('replay-t-team-name'),
      ctAlive: document.getElementById('replay-ct-alive'),
      tAlive: document.getElementById('replay-t-alive'),
      rosterCt: document.getElementById('replay-roster-ct'),
      rosterT: document.getElementById('replay-roster-t'),
      controlMeter: document.getElementById('replay-control-meter'),
      mcCtPct: document.getElementById('replay-mc-ct-pct'),
      mcContestedPct: document.getElementById('replay-mc-contested-pct'),
      mcTPct: document.getElementById('replay-mc-t-pct'),
      mcBarCt: document.getElementById('replay-mc-bar-ct'),
      mcBarContested: document.getElementById('replay-mc-bar-contested'),
      mcBarNeutral: document.getElementById('replay-mc-bar-neutral'),
      mcBarT: document.getElementById('replay-mc-bar-t'),
    };

    if (!els.canvas) {
      return null;
    }

    const ctx = els.canvas.getContext('2d');
    const bgCacheCanvas = document.createElement('canvas');
    const bgCacheCtx = bgCacheCanvas.getContext('2d');

    // Offscreen 96x96 grid for fast, wall-clipped Map Control territory rendering
    const MC_GRID = 96;
    const mcCanvas = document.createElement('canvas');
    mcCanvas.width = MC_GRID;
    mcCanvas.height = MC_GRID;
    const mcCtx = mcCanvas.getContext('2d');
    const mcImageData = mcCtx.createImageData(MC_GRID, MC_GRID);

    const mcMaskCanvas = document.createElement('canvas');
    mcMaskCanvas.width = MC_GRID;
    mcMaskCanvas.height = MC_GRID;
    const mcMaskCtx = mcMaskCanvas.getContext('2d', { willReadFrequently: true });
    const mcMaskCache = new Map();

    let palette = readThemePalette();

    const viewer = {
      mapName: '',
      roundNumber: 1,
      replay: null,
      duration: 0,
      projector: null,
      mapLevel: 'upper', // 'upper' | 'lower' for Nuke / Vertigo / Train
      frames: [],
      frameMaps: [], // array of Map<playerIdx, tuple> for O(1) lookup per frame
      players: [],
      bombEvents: [],
      plantTime: null,
      plantSite: null,
      defuseTime: null,
      explodeTime: null,
      utilities: [],
      kills: [],
      deathTimeByPlayer: new Map(),

      currentTime: 0,
      playing: false,
      speed: 1,
      rafId: null,
      lastRafMs: 0,
      lastBracketIdx: 0,

      layers: {
        control: true,
        names: true,
        cones: true,
        utility: true,
        trails: true,
      },

      spotlightIdx: null,
      lastRenderedTokens: [], // for click-to-spotlight hit-testing on canvas
      rosterRows: new Map(), // playerIdx -> { row, hpEl, barEl, badgesEl, lastKey }
      lastAliveKey: '',
      lastPhaseKey: '',
      lastClockText: '',
      lastKillfeedKey: '',
      lastMcKey: '',
      lastMcTime: -999,
      mcDirty: true,
      mcStats: { ct: 0, t: 0, contested: 0, neutral: 100 },
      bgCacheKey: '',

      canvasCssW: 0,
      canvasCssH: 0,
      dpr: window.devicePixelRatio || 1,
    };

    // ------------------------------------------------------------------------
    // Sizing & HiDPI management (never called inside 60fps rAF to avoid reflow)
    // ------------------------------------------------------------------------

    function syncCanvasSize() {
      if (!els.canvasWrap || !els.canvas) return false;
      const rect = els.canvasWrap.getBoundingClientRect();
      const w = Math.round(rect.width);
      const h = Math.round(rect.height);
      if (w <= 0 || h <= 0) return false;

      const dpr = Math.min(2.5, window.devicePixelRatio || 1);
      if (w !== viewer.canvasCssW || h !== viewer.canvasCssH || dpr !== viewer.dpr) {
        viewer.canvasCssW = w;
        viewer.canvasCssH = h;
        viewer.dpr = dpr;
        const pw = Math.round(w * dpr);
        const ph = Math.round(h * dpr);
        els.canvas.width = pw;
        els.canvas.height = ph;
        bgCacheCanvas.width = pw;
        bgCacheCanvas.height = ph;
        viewer.bgCacheKey = '';
        return true;
      }
      return false;
    }

    if (typeof ResizeObserver !== 'undefined' && els.canvasWrap) {
      const ro = new ResizeObserver(() => {
        if (syncCanvasSize()) {
          renderFrame();
        }
      });
      ro.observe(els.canvasWrap);
    }

    // ------------------------------------------------------------------------
    // Frame Interpolation & State Sampling (O(1) sequential fast-path)
    // ------------------------------------------------------------------------

    function findFrameBracket(t) {
      const frames = viewer.frames;
      const n = frames.length;
      if (n === 0) return null;
      if (n === 1 || t <= frames[0].t) {
        viewer.lastBracketIdx = 0;
        return { i0: 0, i1: 0, alpha: 0 };
      }
      if (t >= frames[n - 1].t) {
        viewer.lastBracketIdx = n - 1;
        return { i0: n - 1, i1: n - 1, alpha: 0 };
      }

      // Fast-path: advance sequentially from last bracket during normal playback.
      let lo = clamp(viewer.lastBracketIdx, 0, n - 2);
      if (frames[lo].t <= t && t <= frames[lo + 1].t) {
        const span = frames[lo + 1].t - frames[lo].t;
        return { i0: lo, i1: lo + 1, alpha: span > 1e-6 ? clamp((t - frames[lo].t) / span, 0, 1) : 0 };
      }
      if (lo + 2 < n && frames[lo + 1].t <= t && t <= frames[lo + 2].t) {
        lo += 1;
        viewer.lastBracketIdx = lo;
        const span = frames[lo + 1].t - frames[lo].t;
        return { i0: lo, i1: lo + 1, alpha: span > 1e-6 ? clamp((t - frames[lo].t) / span, 0, 1) : 0 };
      }

      // Fallback binary search on scrub/seek
      lo = 0;
      let hi = n - 1;
      while (lo + 1 < hi) {
        const mid = (lo + hi) >> 1;
        if (frames[mid].t <= t) {
          lo = mid;
        } else {
          hi = mid;
        }
      }
      viewer.lastBracketIdx = lo;
      const f0 = frames[lo];
      const f1 = frames[hi];
      const span = f1.t - f0.t;
      const alpha = span > 1e-6 ? clamp((t - f0.t) / span, 0, 1) : 0;
      return { i0: lo, i1: hi, alpha };
    }

    function samplePlayersAt(t) {
      const bracket = findFrameBracket(t);
      const result = [];
      if (!bracket) return result;

      const map0 = viewer.frameMaps[bracket.i0];
      const map1 = viewer.frameMaps[bracket.i1];
      const alpha = bracket.alpha;

      for (let idx = 0; idx < viewer.players.length; idx += 1) {
        const meta = viewer.players[idx];
        const p0 = map0.get(idx);
        const p1 = map1.get(idx);
        const base = p0 || p1;

        if (!base) {
          result.push({
            idx,
            name: meta.name,
            side: meta.side,
            x: 0,
            y: 0,
            z: 0,
            yawDeg: 0,
            hp: 0,
            flags: 0,
            alive: false,
            hasBomb: false,
            defusing: false,
            scoped: false,
            flashed: false,
          });
          continue;
        }

        const deathT = viewer.deathTimeByPlayer.get(idx);
        const killedByNow = deathT !== undefined && t >= deathT;

        let x = base[1];
        let y = base[2];
        let z = base[3];
        let yawDeg = base[4];
        let hp = base[5];
        let flags = base[6];

        if (p0 && p1 && alpha > 0) {
          const alive0 = (p0[6] & FLAG_ALIVE) !== 0;
          const alive1 = (p1[6] & FLAG_ALIVE) !== 0;
          if (alive0 && alive1) {
            x = lerp(p0[1], p1[1], alpha);
            y = lerp(p0[2], p1[2], alpha);
            z = lerp(p0[3], p1[3], alpha);
            yawDeg = lerpAngleDeg(p0[4], p1[4], alpha);
          } else if (alive0 && !alive1 && !killedByNow) {
            // Smoothly approach death position up to exact kill timestamp
            x = lerp(p0[1], p1[1], alpha);
            y = lerp(p0[2], p1[2], alpha);
            z = lerp(p0[3], p1[3], alpha);
            yawDeg = lerpAngleDeg(p0[4], p1[4], alpha);
          }
        }

        const alive = !killedByNow && (flags & FLAG_ALIVE) !== 0 && hp > 0;
        if (!alive) {
          hp = 0;
          flags = 0;
        }

        result.push({
          idx,
          name: meta.name,
          side: meta.side,
          x,
          y,
          z,
          yawDeg,
          hp: clamp(Math.round(hp), 0, 100),
          flags,
          alive,
          hasBomb: alive && (flags & FLAG_HAS_BOMB) !== 0,
          defusing: alive && (flags & FLAG_DEFUSING) !== 0,
          scoped: alive && (flags & FLAG_SCOPED) !== 0,
          flashed: alive && (flags & FLAG_FLASHED) !== 0,
        });
      }

      return result;
    }

    function sampleBombStateAt(t, sampledPlayers) {
      let state = { status: 'carried', x: null, y: null, site: null, plantT: null, eventT: null };
      let lastPos = null;
      let plantEvent = null;

      for (const ev of viewer.bombEvents) {
        if (ev.t > t) break;
        const kind = String(ev.kind || '').toLowerCase();
        if (typeof ev.x === 'number' && typeof ev.y === 'number') {
          lastPos = { x: ev.x, y: ev.y };
        }
        if (kind === 'plant') {
          plantEvent = ev;
          state = {
            status: 'planted',
            x: typeof ev.x === 'number' ? ev.x : lastPos?.x ?? null,
            y: typeof ev.y === 'number' ? ev.y : lastPos?.y ?? null,
            site: ev.site || null,
            plantT: ev.t,
            eventT: ev.t,
          };
        } else if (kind === 'defuse') {
          state = {
            status: 'defused',
            x: typeof ev.x === 'number' ? ev.x : state.x ?? lastPos?.x ?? null,
            y: typeof ev.y === 'number' ? ev.y : state.y ?? lastPos?.y ?? null,
            site: ev.site || state.site,
            plantT: plantEvent ? plantEvent.t : null,
            eventT: ev.t,
          };
        } else if (kind === 'explode') {
          state = {
            status: 'exploded',
            x: typeof ev.x === 'number' ? ev.x : state.x ?? lastPos?.x ?? null,
            y: typeof ev.y === 'number' ? ev.y : state.y ?? lastPos?.y ?? null,
            site: ev.site || state.site,
            plantT: plantEvent ? plantEvent.t : null,
            eventT: ev.t,
          };
        } else if (kind === 'drop') {
          state = {
            status: 'dropped',
            x: typeof ev.x === 'number' ? ev.x : lastPos?.x ?? null,
            y: typeof ev.y === 'number' ? ev.y : lastPos?.y ?? null,
            site: null,
            plantT: null,
            eventT: ev.t,
          };
        } else if (kind === 'pickup') {
          state = { status: 'carried', x: null, y: null, site: null, plantT: null, eventT: ev.t };
        }
      }

      // If marked dropped, verify nobody currently carries it via player flag
      if (state.status === 'dropped') {
        const carrier = sampledPlayers.find((p) => p.alive && p.hasBomb);
        if (carrier) {
          state.status = 'carried';
        }
      }

      return state;
    }

    // ------------------------------------------------------------------------
    // Canvas Rendering Pipeline
    // ------------------------------------------------------------------------

    function getViewport() {
      const w = viewer.canvasCssW;
      const h = viewer.canvasCssH;
      const pad = 14;
      const size = Math.max(120, Math.min(w - pad * 2, h - pad * 2));
      const ox = (w - size) * 0.5;
      const oy = (h - size) * 0.5;
      return { w, h, size, ox, oy, scale: size / MAP_SIZE };
    }

    function getRadarAssetKey() {
      const proj = viewer.projector;
      if (!proj || proj.mode !== 'official' || !proj.mapKey) return null;
      if (proj.hasLower && viewer.mapLevel === 'lower') {
        return `${proj.mapKey}_lower`;
      }
      return proj.mapKey;
    }

    function ensureBackgroundCache(vp) {
      const assetKey = getRadarAssetKey();
      const radarImg = assetKey
        ? requestRadarImage(assetKey, () => {
            viewer.bgCacheKey = '';
            viewer.mcDirty = true;
            renderFrame();
          })
        : null;
      const imgReady = radarImg ? 'img' : 'vec';
      const cacheKey = `${assetKey || 'custom'}|${imgReady}|${palette.isDark ? 1 : 0}|${vp.w}|${vp.h}|${viewer.dpr}`;
      if (viewer.bgCacheKey === cacheKey) return;
      viewer.bgCacheKey = cacheKey;

      const bctx = bgCacheCtx;
      bctx.save();
      bctx.setTransform(viewer.dpr, 0, 0, viewer.dpr, 0, 0);

      // Full canvas background
      bctx.fillStyle = palette.canvasBg;
      bctx.fillRect(0, 0, vp.w, vp.h);

      // Subtle framed radar viewport
      bctx.save();
      drawRoundedRect(bctx, vp.ox, vp.oy, vp.size, vp.size, 10);
      bctx.fillStyle = palette.viewportBg;
      bctx.fill();
      bctx.strokeStyle = palette.viewportBorder;
      bctx.lineWidth = 1;
      bctx.stroke();
      bctx.clip();

      // Subtle tactical grid behind the radar
      const gridCells = 8;
      const step = vp.size / gridCells;
      bctx.beginPath();
      for (let i = 1; i < gridCells; i += 1) {
        const gx = vp.ox + i * step;
        const gy = vp.oy + i * step;
        bctx.moveTo(gx, vp.oy);
        bctx.lineTo(gx, vp.oy + vp.size);
        bctx.moveTo(vp.ox, gy);
        bctx.lineTo(vp.ox + vp.size, gy);
      }
      bctx.strokeStyle = palette.gridLine;
      bctx.lineWidth = 1;
      bctx.stroke();

      const proj = viewer.projector;
      if (radarImg) {
        // Draw official pixel-accurate CS2 radar overview (transparent background blends cleanly)
        bctx.save();
        bctx.imageSmoothingEnabled = true;
        bctx.imageSmoothingQuality = 'high';
        if (palette.isDark) {
          bctx.filter = 'brightness(0.94) contrast(1.08) saturate(0.92)';
        } else {
          bctx.filter = 'brightness(1.04) contrast(1.06) saturate(0.95)';
        }
        bctx.drawImage(radarImg, vp.ox, vp.oy, vp.size, vp.size);
        bctx.filter = 'none';

        // Crisp subtle A / B bombsite badges at exact official overview coordinates
        const drawSiteBadge = (coords, letter) => {
          if (!coords) return;
          const sx = vp.ox + coords[0] * vp.size;
          const sy = vp.oy + coords[1] * vp.size;
          bctx.save();
          bctx.beginPath();
          bctx.arc(sx, sy, 12, 0, Math.PI * 2);
          bctx.fillStyle = palette.isDark ? 'rgba(15, 20, 28, 0.72)' : 'rgba(255, 255, 255, 0.82)';
          bctx.fill();
          bctx.strokeStyle = palette.siteStroke;
          bctx.lineWidth = 1.5;
          bctx.stroke();
          bctx.font = '800 11px "Plus Jakarta Sans", sans-serif';
          bctx.fillStyle = palette.siteText;
          bctx.textAlign = 'center';
          bctx.textBaseline = 'middle';
          bctx.fillText(letter, sx, sy + 0.5);
          bctx.restore();
        };
        drawSiteBadge(proj?.bombA, 'A');
        drawSiteBadge(proj?.bombB, 'B');
        bctx.restore();
      } else if (proj?.layout) {
        const layout = proj.layout;
        bctx.save();
        bctx.translate(vp.ox, vp.oy);
        bctx.scale(vp.scale, vp.scale);

        bctx.fillStyle = palette.floorStroke;
        for (const f of layout.floors) {
          drawRoundedRect(bctx, f[0] - 4, f[1] - 4, f[2] + 8, f[3] + 8, 12);
          bctx.fill();
        }
        bctx.fillStyle = palette.floorFill;
        for (const f of layout.floors) {
          drawRoundedRect(bctx, f[0], f[1], f[2], f[3], 9);
          bctx.fill();
        }

        if (layout.obstacles) {
          bctx.fillStyle = palette.obstacleFill;
          bctx.strokeStyle = palette.obstacleStroke;
          bctx.lineWidth = 2;
          for (const ob of layout.obstacles) {
            drawRoundedRect(bctx, ob[0], ob[1], ob[2], ob[3], 4);
            bctx.fill();
            bctx.stroke();
          }
        }

        if (layout.sites) {
          for (const site of layout.sites) {
            drawRoundedRect(bctx, site.x, site.y, site.w, site.h, 8);
            bctx.fillStyle = palette.siteFill;
            bctx.fill();
            bctx.setLineDash([8, 6]);
            bctx.strokeStyle = palette.siteStroke;
            bctx.lineWidth = 2.6;
            bctx.stroke();
            bctx.setLineDash([]);
            bctx.font = '800 22px "Plus Jakarta Sans", sans-serif';
            bctx.fillStyle = palette.siteText;
            bctx.textAlign = 'left';
            bctx.textBaseline = 'top';
            bctx.fillText(site.name, site.x + 8, site.y + 6);
          }
        }

        if (layout.labels) {
          bctx.font = '700 17px "JetBrains Mono", monospace';
          bctx.fillStyle = palette.calloutText;
          bctx.textAlign = 'center';
          bctx.textBaseline = 'middle';
          for (const lbl of layout.labels) {
            bctx.fillText(lbl.text, lbl.x, lbl.y);
          }
        }

        bctx.restore();
      } else {
        bctx.save();
        bctx.strokeStyle = palette.floorStroke;
        bctx.setLineDash([6, 6]);
        bctx.lineWidth = 1.2;
        const inset = vp.size * 0.1;
        drawRoundedRect(bctx, vp.ox + inset, vp.oy + inset, vp.size - inset * 2, vp.size - inset * 2, 10);
        bctx.stroke();
        bctx.setLineDash([]);
        bctx.font = '600 11px "JetBrains Mono", monospace';
        bctx.fillStyle = palette.calloutText;
        bctx.textAlign = 'center';
        bctx.fillText('AUTO-FIT TACTICAL RADAR', vp.ox + vp.size * 0.5, vp.oy + vp.size - 16);
        bctx.restore();
      }

      bctx.restore();
      bctx.restore();
    }

    function drawMapBackground(vp) {
      ensureBackgroundCache(vp);
      ctx.drawImage(bgCacheCanvas, 0, 0, vp.w, vp.h);
    }

    // ------------------------------------------------------------------------
    // Map Control Visualization (Playable-Mask Clipped & Wall-Aware Territory)
    // ------------------------------------------------------------------------

    function getPlayableMask() {
      const assetKey = getRadarAssetKey();
      const radarImg = assetKey ? RADAR_IMAGE_CACHE.get(assetKey) : null;
      const loadedImg = radarImg && radarImg.status === 'loaded' ? radarImg.img : null;
      const proj = viewer.projector;
      const modeTag = loadedImg ? `img:${assetKey}` : proj?.layout ? `vec:${proj.mapKey}` : 'auto';

      const cached = mcMaskCache.get(modeTag);
      if (cached) return cached;

      mcMaskCtx.clearRect(0, 0, MC_GRID, MC_GRID);
      if (loadedImg) {
        mcMaskCtx.drawImage(loadedImg, 0, 0, MC_GRID, MC_GRID);
      } else if (proj?.layout?.floors) {
        mcMaskCtx.save();
        mcMaskCtx.scale(MC_GRID / MAP_SIZE, MC_GRID / MAP_SIZE);
        mcMaskCtx.fillStyle = '#ffffff';
        for (const f of proj.layout.floors) {
          drawRoundedRect(mcMaskCtx, f[0], f[1], f[2], f[3], 9);
          mcMaskCtx.fill();
        }
        mcMaskCtx.restore();
      } else {
        mcMaskCtx.fillStyle = '#ffffff';
        const pad = Math.round(MC_GRID * 0.1);
        mcMaskCtx.fillRect(pad, pad, MC_GRID - pad * 2, MC_GRID - pad * 2);
      }

      const imgData = mcMaskCtx.getImageData(0, 0, MC_GRID, MC_GRID).data;
      const grid = new Uint8Array(MC_GRID * MC_GRID);
      const cellBuf = [];
      const cellSize = MAP_SIZE / MC_GRID;

      for (let gy = 0; gy < MC_GRID; gy += 1) {
        const my = Math.round((gy + 0.5) * cellSize);
        for (let gx = 0; gx < MC_GRID; gx += 1) {
          const idx = gy * MC_GRID + gx;
          if (imgData[idx * 4 + 3] >= 32) {
            grid[idx] = 1;
            cellBuf.push(gx, gy, Math.round((gx + 0.5) * cellSize), my);
          }
        }
      }

      const entry = {
        key: modeTag,
        grid,
        cells: Int16Array.from(cellBuf),
        count: cellBuf.length / 4,
      };
      mcMaskCache.set(modeTag, entry);
      return entry;
    }

    function computeMapControl(t, sampledPlayers) {
      const mask = getPlayableMask();
      const data = mcImageData.data;
      data.fill(0);

      if (mask.count === 0) {
        viewer.mcStats = { ct: 0, t: 0, contested: 0, neutral: 100 };
        mcCtx.putImageData(mcImageData, 0, 0);
        return;
      }

      const proj = viewer.projector;
      const lowerZ = proj?.lowerZ ?? null;
      const viewingLower = proj?.hasLower && viewer.mapLevel === 'lower';
      const invCell = MC_GRID / MAP_SIZE;

      // Project alive players into 1024x1024 map space once
      const actors = [];
      for (const p of sampledPlayers) {
        if (!p.alive) continue;
        const m = proj.toMap(p.x, p.y);
        const rad = (-p.yawDeg * Math.PI) / 180;
        let floorWeight = 1.0;
        if (lowerZ !== null && proj.hasLower) {
          const isPlayerLower = p.z < lowerZ;
          if (isPlayerLower !== viewingLower) {
            floorWeight = 0.25;
          }
        }
        actors.push({
          mx: m.x,
          my: m.y,
          gx: clamp(Math.floor(m.x * invCell), 0, MC_GRID - 1),
          gy: clamp(Math.floor(m.y * invCell), 0, MC_GRID - 1),
          dirX: Math.cos(rad),
          dirY: Math.sin(rad),
          isCt: p.side === 'CT',
          scoped: p.scoped,
          weight: floorWeight,
        });
      }

      // Collect active utility denials (molotov/fire denies space; smoke dampens vision control)
      const utilMods = [];
      if (viewer.utilities.length > 0) {
        for (const u of viewer.utilities) {
          const kind = String(u.kind || '').toLowerCase();
          if (kind !== 'smoke' && kind !== 'molotov' && kind !== 'incendiary' && kind !== 'fire') {
            continue;
          }
          const startT = Number(u.startT) || 0;
          const endT = Number(u.endT) || startT;
          if (t < startT || t > endT) continue;
          const m = proj.toMap(u.x, u.y);
          const isFire = kind !== 'smoke';
          utilMods.push({
            mx: m.x,
            my: m.y,
            r2: isFire ? 42 * 42 : 46 * 46,
            mult: isFire ? 0.28 : 0.62,
          });
        }
      }

      const R_MAX = 240;
      const R_MAX_SQ = R_MAX * R_MAX;
      const INV_2_SIGMA_SQ = 1 / (2 * 108 * 108);
      const grid = mask.grid;
      const cells = mask.cells;
      const cellCount = mask.count;
      const nActors = actors.length;
      const nUtils = utilMods.length;

      const isDark = palette.isDark;
      const ctR = isDark ? 59 : 37;
      const ctG = isDark ? 130 : 99;
      const ctB = isDark ? 246 : 235;
      const tR = isDark ? 245 : 217;
      const tG = isDark ? 158 : 119;
      const tB = isDark ? 11 : 6;
      const cR = 168;
      const cG = 85;
      const cB = 247;
      const maxAlpha = isDark ? 106 : 88;

      let ctCells = 0;
      let tCells = 0;
      let contestedCells = 0;

      for (let i = 0; i < cellCount; i += 1) {
        const base = i * 4;
        const gx = cells[base];
        const gy = cells[base + 1];
        const mx = cells[base + 2];
        const my = cells[base + 3];

        let ctScore = 0;
        let tScore = 0;

        for (let a = 0; a < nActors; a += 1) {
          const ac = actors[a];
          const dx = mx - ac.mx;
          const dy = my - ac.my;
          const d2 = dx * dx + dy * dy;
          if (d2 > R_MAX_SQ) continue;

          // 3-sample midpoint wall check against playable mask so control stays inside corridors
          let blocked = 0;
          if (d2 > 500) {
            const x1 = (ac.gx + ((gx - ac.gx) >> 2));
            const y1 = (ac.gy + ((gy - ac.gy) >> 2));
            const x2 = (ac.gx + gx) >> 1;
            const y2 = (ac.gy + gy) >> 1;
            const x3 = (gx - ((gx - ac.gx) >> 2));
            const y3 = (gy - ((gy - ac.gy) >> 2));
            if (grid[y1 * MC_GRID + x1] === 0) blocked += 1;
            if (grid[y2 * MC_GRID + x2] === 0) blocked += 1;
            if (grid[y3 * MC_GRID + x3] === 0) blocked += 1;
          }
          const wallMult = blocked === 0 ? 1.0 : blocked === 1 ? 0.42 : 0.09;

          const spatial = Math.exp(-d2 * INV_2_SIGMA_SQ);
          let dirMult = 1.0;
          if (d2 > 16) {
            const invD = 1 / Math.sqrt(d2);
            const dot = (dx * ac.dirX + dy * ac.dirY) * invD;
            const fwd = dot > 0 ? dot : 0;
            dirMult = ac.scoped ? 0.72 + 0.90 * fwd * fwd : 0.78 + 0.52 * fwd;
          }

          const inf = spatial * dirMult * wallMult * ac.weight;
          if (ac.isCt) {
            ctScore += inf;
          } else {
            tScore += inf;
          }
        }

        if (nUtils > 0 && (ctScore > 0 || tScore > 0)) {
          let uMult = 1.0;
          for (let u = 0; u < nUtils; u += 1) {
            const um = utilMods[u];
            const ux = mx - um.mx;
            const uy = my - um.my;
            if (ux * ux + uy * uy <= um.r2 && um.mult < uMult) {
              uMult = um.mult;
            }
          }
          if (uMult < 1.0) {
            ctScore *= uMult;
            tScore *= uMult;
          }
        }

        const total = ctScore + tScore;
        if (total < 0.14) continue;

        const diff = (ctScore - tScore) / total;
        const strength = clamp((total - 0.14) / 0.86, 0, 1);
        const pxOff = (gy * MC_GRID + gx) * 4;

        if (diff > 0.18) {
          ctCells += 1;
          const alpha = Math.round(strength * (0.28 + 0.72 * diff) * maxAlpha);
          data[pxOff] = ctR;
          data[pxOff + 1] = ctG;
          data[pxOff + 2] = ctB;
          data[pxOff + 3] = alpha;
        } else if (diff < -0.18) {
          tCells += 1;
          const alpha = Math.round(strength * (0.28 + 0.72 * -diff) * maxAlpha);
          data[pxOff] = tR;
          data[pxOff + 1] = tG;
          data[pxOff + 2] = tB;
          data[pxOff + 3] = alpha;
        } else if (total >= 0.28) {
          contestedCells += 1;
          const clash = 1 - Math.abs(diff) / 0.18;
          const alpha = Math.round(strength * (0.45 + 0.55 * clash) * maxAlpha * 0.92);
          data[pxOff] = cR;
          data[pxOff + 1] = cG;
          data[pxOff + 2] = cB;
          data[pxOff + 3] = alpha;
        }
      }

      mcCtx.putImageData(mcImageData, 0, 0);

      const ctPct = Math.round((ctCells / cellCount) * 100);
      const tPct = Math.round((tCells / cellCount) * 100);
      const contestedPct = Math.round((contestedCells / cellCount) * 100);
      const neutralPct = Math.max(0, 100 - ctPct - tPct - contestedPct);
      viewer.mcStats = { ct: ctPct, t: tPct, contested: contestedPct, neutral: neutralPct };
    }

    function drawMapControl(vp, t, sampledPlayers) {
      if (!viewer.layers.control) return;
      if (viewer.mcDirty || Math.abs(t - viewer.lastMcTime) >= 0.05) {
        computeMapControl(t, sampledPlayers);
        viewer.lastMcTime = t;
        viewer.mcDirty = false;
      }

      ctx.save();
      drawRoundedRect(ctx, vp.ox, vp.oy, vp.size, vp.size, 10);
      ctx.clip();
      ctx.imageSmoothingEnabled = true;
      ctx.imageSmoothingQuality = 'high';
      ctx.drawImage(mcCanvas, vp.ox, vp.oy, vp.size, vp.size);
      ctx.restore();
    }

    function updateMapControlHud() {
      if (!els.controlMeter) return;
      const active = Boolean(viewer.layers.control && viewer.replay);
      els.controlMeter.classList.toggle('hidden', !active);
      if (!active) return;

      const s = viewer.mcStats;
      const key = `${s.ct}|${s.contested}|${s.t}`;
      if (viewer.lastMcKey === key) return;
      viewer.lastMcKey = key;

      if (els.mcCtPct) els.mcCtPct.textContent = `${s.ct}%`;
      if (els.mcTPct) els.mcTPct.textContent = `${s.t}%`;
      if (els.mcContestedPct) {
        if (s.contested >= 2) {
          els.mcContestedPct.textContent = `${s.contested}%`;
          els.mcContestedPct.classList.remove('hidden');
        } else {
          els.mcContestedPct.classList.add('hidden');
        }
      }
      if (els.mcBarCt) els.mcBarCt.style.width = `${s.ct}%`;
      if (els.mcBarContested) els.mcBarContested.style.width = `${s.contested}%`;
      if (els.mcBarNeutral) els.mcBarNeutral.style.width = `${s.neutral}%`;
      if (els.mcBarT) els.mcBarT.style.width = `${s.t}%`;
    }

    function mapToCanvas(vp, worldX, worldY) {
      const m = viewer.projector.toMap(worldX, worldY);
      return {
        x: vp.ox + m.x * vp.scale,
        y: vp.oy + m.y * vp.scale,
      };
    }

    function drawUtilities(vp, t) {
      if (!viewer.layers.utility || viewer.utilities.length === 0) return;

      for (const u of viewer.utilities) {
        const kind = String(u.kind || '').toLowerCase();
        const startT = Number(u.startT) || 0;
        let endT = Number(u.endT) || startT;
        if (kind === 'he') endT = Math.max(endT, startT + 1.0);
        if (kind === 'flash') endT = Math.max(endT, startT + 0.7);
        if (t < startT || t > endT) continue;

        const pt = mapToCanvas(vp, u.x, u.y);
        const age = t - startT;
        const remaining = endT - t;

        if (kind === 'smoke') {
          const fadeIn = clamp(age / 0.55, 0, 1);
          const fadeOut = clamp(remaining / 1.8, 0, 1);
          const alpha = fadeIn * fadeOut;
          const r = 30 * vp.scale * (0.72 + 0.28 * fadeIn);

          ctx.save();
          ctx.globalAlpha = alpha;

          // Soft volumetric cloud puffs
          const grad = ctx.createRadialGradient(pt.x, pt.y, r * 0.15, pt.x, pt.y, r);
          grad.addColorStop(0, palette.smokeCore);
          grad.addColorStop(0.75, palette.smokeCore);
          grad.addColorStop(1, 'rgba(150, 162, 178, 0)');
          ctx.fillStyle = grad;
          ctx.beginPath();
          ctx.arc(pt.x, pt.y, r, 0, Math.PI * 2);
          ctx.fill();

          // Subtle multi-puff outline
          ctx.beginPath();
          ctx.arc(pt.x, pt.y, r * 0.86, 0, Math.PI * 2);
          ctx.strokeStyle = palette.smokeRim;
          ctx.lineWidth = 1.4;
          ctx.setLineDash([4, 3]);
          ctx.stroke();
          ctx.setLineDash([]);
          ctx.restore();
        } else if (kind === 'molotov' || kind === 'incendiary' || kind === 'fire') {
          const fadeIn = clamp(age / 0.3, 0, 1);
          const fadeOut = clamp(remaining / 0.8, 0, 1);
          const alpha = fadeIn * fadeOut;
          const flicker = 1 + Math.sin(t * 14 + u.x) * 0.06;
          const r = 26 * vp.scale * (0.75 + 0.25 * fadeIn) * flicker;

          ctx.save();
          ctx.globalAlpha = alpha;
          const grad = ctx.createRadialGradient(pt.x, pt.y, r * 0.1, pt.x, pt.y, r);
          grad.addColorStop(0, 'rgba(251, 146, 60, 0.72)');
          grad.addColorStop(0.55, 'rgba(234, 88, 12, 0.44)');
          grad.addColorStop(1, 'rgba(220, 38, 38, 0)');
          ctx.fillStyle = grad;
          ctx.beginPath();
          ctx.arc(pt.x, pt.y, r, 0, Math.PI * 2);
          ctx.fill();

          ctx.beginPath();
          ctx.arc(pt.x, pt.y, r * 0.78, 0, Math.PI * 2);
          ctx.strokeStyle = 'rgba(249, 115, 22, 0.72)';
          ctx.lineWidth = 1.4;
          ctx.stroke();
          ctx.restore();
        } else if (kind === 'he') {
          const progress = clamp(age / Math.max(0.1, endT - startT), 0, 1);
          const alpha = 1 - progress;
          const r = (10 + 34 * progress) * vp.scale;

          ctx.save();
          ctx.globalAlpha = alpha;
          ctx.beginPath();
          ctx.arc(pt.x, pt.y, r * 0.65, 0, Math.PI * 2);
          ctx.fillStyle = 'rgba(239, 68, 68, 0.30)';
          ctx.fill();

          ctx.beginPath();
          ctx.arc(pt.x, pt.y, r, 0, Math.PI * 2);
          ctx.strokeStyle = 'rgba(249, 115, 22, 0.92)';
          ctx.lineWidth = 2.2 * (1 - progress * 0.5);
          ctx.stroke();
          ctx.restore();
        } else if (kind === 'flash') {
          const progress = clamp(age / Math.max(0.1, endT - startT), 0, 1);
          const alpha = 1 - progress;
          const r = (8 + 24 * progress) * vp.scale;

          ctx.save();
          ctx.globalAlpha = alpha;
          const grad = ctx.createRadialGradient(pt.x, pt.y, 0, pt.x, pt.y, r);
          grad.addColorStop(0, 'rgba(255, 255, 255, 0.96)');
          grad.addColorStop(0.5, 'rgba(224, 242, 254, 0.55)');
          grad.addColorStop(1, 'rgba(255, 255, 255, 0)');
          ctx.fillStyle = grad;
          ctx.beginPath();
          ctx.arc(pt.x, pt.y, r, 0, Math.PI * 2);
          ctx.fill();

          ctx.beginPath();
          ctx.arc(pt.x, pt.y, r * 0.85, 0, Math.PI * 2);
          ctx.strokeStyle = palette.isDark ? 'rgba(255, 255, 255, 0.85)' : 'rgba(56, 189, 248, 0.85)';
          ctx.lineWidth = 1.6;
          ctx.stroke();
          ctx.restore();
        }
      }
    }

    function drawKillsAndTrails(vp, t) {
      if (viewer.kills.length === 0) return;

      for (const k of viewer.kills) {
        if (k.t > t) continue;
        const age = t - k.t;
        const victim = viewer.players[k.victimIdx];
        const attacker = typeof k.attackerIdx === 'number' ? viewer.players[k.attackerIdx] : null;
        const vPt = mapToCanvas(vp, k.vx, k.vy);
        const vColor = victim?.side === 'CT' ? palette.ct : palette.t;
        const aColor = attacker?.side === 'CT' ? palette.ct : palette.t;

        // 1) High-contrast dark-outlined × death marker so eliminated spots stay legible over radar textures
        const xSize = Math.max(4.5, 6.8 * vp.scale);
        ctx.save();
        ctx.globalAlpha = age < 1.5 ? 0.94 : 0.62;
        ctx.lineCap = 'round';
        ctx.beginPath();
        ctx.moveTo(vPt.x - xSize, vPt.y - xSize);
        ctx.lineTo(vPt.x + xSize, vPt.y + xSize);
        ctx.moveTo(vPt.x + xSize, vPt.y - xSize);
        ctx.lineTo(vPt.x - xSize, vPt.y + xSize);
        ctx.strokeStyle = 'rgba(10, 14, 20, 0.85)';
        ctx.lineWidth = 4.2;
        ctx.stroke();
        ctx.strokeStyle = vColor;
        ctx.lineWidth = 2.1;
        ctx.stroke();
        ctx.restore();

        // 2) Instant expanding impact shockwave ring at victim position (0..0.65s)
        if (age <= KILL_IMPACT_DURATION) {
          const p = clamp(age / KILL_IMPACT_DURATION, 0, 1);
          const ringR = 7 + p * 22;
          ctx.save();
          ctx.globalAlpha = (1 - p) * 0.95;
          ctx.beginPath();
          ctx.arc(vPt.x, vPt.y, ringR, 0, Math.PI * 2);
          ctx.strokeStyle = k.headshot ? palette.hsAccent : aColor;
          ctx.lineWidth = k.headshot ? 2.8 : 2.2;
          ctx.stroke();
          if (k.headshot) {
            ctx.beginPath();
            ctx.arc(vPt.x, vPt.y, 4 + p * 12, 0, Math.PI * 2);
            ctx.strokeStyle = '#ffffff';
            ctx.lineWidth = 1.6;
            ctx.stroke();
          }
          ctx.restore();
        }

        // 3) High-contrast directional kill tracer line (recent 1.9s)
        if (
          viewer.layers.trails &&
          age <= KILL_TRAIL_DURATION &&
          typeof k.ax === 'number' &&
          typeof k.ay === 'number'
        ) {
          const aPt = mapToCanvas(vp, k.ax, k.ay);
          const fade = clamp(1 - age / KILL_TRAIL_DURATION, 0, 1);

          ctx.save();
          ctx.globalAlpha = fade * 0.94;
          ctx.lineCap = 'round';

          // Dark halo stroke underneath for effortless readability over real radar textures
          ctx.beginPath();
          ctx.moveTo(aPt.x, aPt.y);
          ctx.lineTo(vPt.x, vPt.y);
          ctx.strokeStyle = 'rgba(10, 14, 20, 0.72)';
          ctx.lineWidth = k.headshot ? 5.2 : 4.2;
          ctx.stroke();

          const grad = ctx.createLinearGradient(aPt.x, aPt.y, vPt.x, vPt.y);
          grad.addColorStop(0, 'rgba(255,255,255,0.22)');
          grad.addColorStop(0.2, aColor);
          grad.addColorStop(1, k.headshot ? palette.hsAccent : aColor);
          ctx.strokeStyle = grad;
          ctx.lineWidth = k.headshot ? 2.8 : 2.1;
          ctx.stroke();

          // Crisp arrowhead near victim
          const dx = vPt.x - aPt.x;
          const dy = vPt.y - aPt.y;
          const len = Math.hypot(dx, dy);
          if (len > 14) {
            const ang = Math.atan2(dy, dx);
            const tipX = vPt.x - Math.cos(ang) * 7.5;
            const tipY = vPt.y - Math.sin(ang) * 7.5;
            ctx.fillStyle = k.headshot ? palette.hsAccent : aColor;
            ctx.beginPath();
            ctx.moveTo(tipX, tipY);
            ctx.lineTo(tipX - Math.cos(ang - 0.45) * 7.5, tipY - Math.sin(ang - 0.45) * 7.5);
            ctx.lineTo(tipX - Math.cos(ang + 0.45) * 7.5, tipY - Math.sin(ang + 0.45) * 7.5);
            ctx.closePath();
            ctx.fill();
          }

          ctx.restore();
        }
      }
    }

    function drawBomb(vp, t, bomb) {
      if (!bomb || bomb.status === 'carried' || bomb.x === null || bomb.y === null) return;
      const pt = mapToCanvas(vp, bomb.x, bomb.y);

      if (bomb.status === 'dropped') {
        ctx.save();
        const bw = 13;
        const bh = 9;
        drawRoundedRect(ctx, pt.x - bw / 2, pt.y - bh / 2, bw, bh, 2.5);
        ctx.fillStyle = palette.t;
        ctx.fill();
        ctx.strokeStyle = palette.isDark ? '#11151b' : '#ffffff';
        ctx.lineWidth = 1.5;
        ctx.stroke();

        ctx.font = '800 7.5px "JetBrains Mono", monospace';
        ctx.fillStyle = '#ffffff';
        ctx.textAlign = 'center';
        ctx.textBaseline = 'middle';
        ctx.fillText('C4', pt.x, pt.y + 0.5);
        ctx.restore();
        return;
      }

      if (bomb.status === 'planted') {
        const elapsed = Math.max(0, t - (bomb.plantT ?? t));
        const remaining = Math.max(0, C4_TIMER_SECONDS - elapsed);
        const pulseHz = remaining < 10 ? 3.2 : remaining < 20 ? 1.8 : 1.1;
        const phase = (elapsed * pulseHz) % 1;

        ctx.save();
        // Expanding shockwave ring
        const waveR = 9 + phase * 26;
        ctx.beginPath();
        ctx.arc(pt.x, pt.y, waveR, 0, Math.PI * 2);
        ctx.strokeStyle = palette.bombRed;
        ctx.globalAlpha = (1 - phase) * 0.72;
        ctx.lineWidth = 2;
        ctx.stroke();

        // Pulsing core
        ctx.globalAlpha = 1;
        const coreR = 7.5 + (phase < 0.25 ? 1.5 : 0);
        ctx.beginPath();
        ctx.arc(pt.x, pt.y, coreR, 0, Math.PI * 2);
        ctx.fillStyle = palette.bombRed;
        ctx.fill();
        ctx.strokeStyle = '#ffffff';
        ctx.lineWidth = 1.6;
        ctx.stroke();

        ctx.font = '800 7.5px "JetBrains Mono", monospace';
        ctx.fillStyle = '#ffffff';
        ctx.textAlign = 'center';
        ctx.textBaseline = 'middle';
        ctx.fillText('C4', pt.x, pt.y + 0.5);

        // Live 40s countdown pill next to bomb
        const label = `${bomb.site ? `${bomb.site} · ` : ''}${remaining.toFixed(1)}s`;
        ctx.font = '700 10.5px "JetBrains Mono", monospace';
        const tw = ctx.measureText(label).width;
        const pillW = tw + 12;
        const pillH = 18;
        const pillX = clamp(pt.x - pillW / 2, vp.ox + 6, vp.ox + vp.size - pillW - 6);
        const pillY = Math.max(vp.oy + 6, pt.y - coreR - pillH - 6);

        drawRoundedRect(ctx, pillX, pillY, pillW, pillH, 5);
        ctx.fillStyle = remaining < 10 ? palette.bombRed : palette.hudBg;
        ctx.fill();
        ctx.strokeStyle = palette.bombRed;
        ctx.lineWidth = 1.2;
        ctx.stroke();

        ctx.fillStyle = remaining < 10 ? '#ffffff' : palette.bombRed;
        ctx.textAlign = 'center';
        ctx.textBaseline = 'middle';
        ctx.fillText(label, pillX + pillW / 2, pillY + pillH / 2 + 0.5);
        ctx.restore();
        return;
      }

      if (bomb.status === 'defused') {
        const age = Math.max(0, t - (bomb.eventT ?? t));
        const ringP = clamp(age / 1.2, 0, 1);

        ctx.save();
        if (ringP < 1) {
          ctx.beginPath();
          ctx.arc(pt.x, pt.y, 10 + ringP * 24, 0, Math.PI * 2);
          ctx.strokeStyle = palette.bombGreen;
          ctx.globalAlpha = (1 - ringP) * 0.75;
          ctx.lineWidth = 2.2;
          ctx.stroke();
        }
        ctx.globalAlpha = 1;
        ctx.beginPath();
        ctx.arc(pt.x, pt.y, 9, 0, Math.PI * 2);
        ctx.fillStyle = palette.bombGreen;
        ctx.fill();
        ctx.strokeStyle = '#ffffff';
        ctx.lineWidth = 1.6;
        ctx.stroke();

        // Crisp checkmark
        ctx.beginPath();
        ctx.moveTo(pt.x - 3.6, pt.y + 0.3);
        ctx.lineTo(pt.x - 1, pt.y + 3);
        ctx.lineTo(pt.x + 4, pt.y - 2.6);
        ctx.strokeStyle = '#ffffff';
        ctx.lineWidth = 2;
        ctx.lineCap = 'round';
        ctx.lineJoin = 'round';
        ctx.stroke();
        ctx.restore();
        return;
      }

      if (bomb.status === 'exploded') {
        const age = Math.max(0, t - (bomb.eventT ?? t));
        const blastP = clamp(age / 1.6, 0, 1);

        ctx.save();
        const blastR = 16 + blastP * 64;
        const grad = ctx.createRadialGradient(pt.x, pt.y, 2, pt.x, pt.y, blastR);
        grad.addColorStop(0, `rgba(254, 215, 170, ${(1 - blastP) * 0.9})`);
        grad.addColorStop(0.45, `rgba(239, 68, 68, ${(1 - blastP) * 0.65})`);
        grad.addColorStop(1, 'rgba(239, 68, 68, 0)');
        ctx.fillStyle = grad;
        ctx.beginPath();
        ctx.arc(pt.x, pt.y, blastR, 0, Math.PI * 2);
        ctx.fill();

        // Persistent detonation marker
        ctx.beginPath();
        ctx.arc(pt.x, pt.y, 9, 0, Math.PI * 2);
        ctx.fillStyle = palette.bombRed;
        ctx.fill();
        ctx.strokeStyle = '#ffffff';
        ctx.lineWidth = 1.6;
        ctx.stroke();
        ctx.font = '800 8px "JetBrains Mono", monospace';
        ctx.fillStyle = '#ffffff';
        ctx.textAlign = 'center';
        ctx.textBaseline = 'middle';
        ctx.fillText('!', pt.x, pt.y + 0.5);
        ctx.restore();
      }
    }

    function drawPlayers(vp, t, sampledPlayers) {
      viewer.lastRenderedTokens = [];
      const hasSpotlight = viewer.spotlightIdx !== null;
      const lowerZ = viewer.projector?.lowerZ ?? null;
      const baseR = clamp(7.2 * Math.sqrt(vp.scale * 2), 6.2, 9.2);

      // Draw non-spotlighted players first, spotlighted player on top
      const ordered = [...sampledPlayers].sort((a, b) => {
        const sa = a.idx === viewer.spotlightIdx ? 1 : 0;
        const sb = b.idx === viewer.spotlightIdx ? 1 : 0;
        return sa - sb;
      });

      for (const p of ordered) {
        if (!p.alive) continue;

        const pt = mapToCanvas(vp, p.x, p.y);
        const isSpotlight = p.idx === viewer.spotlightIdx;
        const isCt = p.side === 'CT';
        const teamColor = isCt ? palette.ct : palette.t;
        const coneColor = isCt ? palette.ctCone : palette.tCone;
        const strokeColor = isCt ? palette.ctStroke : palette.tStroke;
        const canvasRad = (-p.yawDeg * Math.PI) / 180;

        viewer.lastRenderedTokens.push({ idx: p.idx, x: pt.x, y: pt.y, r: baseR + 6 });

        ctx.save();
        if (hasSpotlight && !isSpotlight) {
          ctx.globalAlpha = 0.45;
        }

        // 1) Directional FOV View Cone (wider normal, narrow laser line when scoped)
        if (viewer.layers.cones) {
          if (p.scoped) {
            const laserLen = Math.max(54, 118 * vp.scale);
            const endX = pt.x + Math.cos(canvasRad) * laserLen;
            const endY = pt.y + Math.sin(canvasRad) * laserLen;
            const lGrad = ctx.createLinearGradient(pt.x, pt.y, endX, endY);
            lGrad.addColorStop(0, teamColor);
            lGrad.addColorStop(1, 'rgba(255,255,255,0)');

            ctx.save();
            ctx.strokeStyle = lGrad;
            ctx.lineWidth = 2.1;
            ctx.setLineDash([6, 3]);
            ctx.beginPath();
            ctx.moveTo(pt.x, pt.y);
            ctx.lineTo(endX, endY);
            ctx.stroke();
            ctx.setLineDash([]);
            ctx.restore();
          } else {
            const coneLen = Math.max(30, 68 * vp.scale);
            const halfAngle = (27 * Math.PI) / 180;
            const cGrad = ctx.createRadialGradient(pt.x, pt.y, baseR * 0.6, pt.x, pt.y, coneLen);
            cGrad.addColorStop(0, coneColor);
            cGrad.addColorStop(1, 'rgba(0,0,0,0)');

            ctx.beginPath();
            ctx.moveTo(pt.x, pt.y);
            ctx.arc(pt.x, pt.y, coneLen, canvasRad - halfAngle, canvasRad + halfAngle);
            ctx.closePath();
            ctx.fillStyle = cGrad;
            ctx.fill();
          }
        }

        // 2) Spotlight highlight halo
        if (isSpotlight) {
          const pulse = 1 + Math.sin(performance.now() * 0.006) * 0.08;
          ctx.beginPath();
          ctx.arc(pt.x, pt.y, (baseR + 7) * pulse, 0, Math.PI * 2);
          ctx.fillStyle = isCt ? palette.ctSoft : palette.tSoft;
          ctx.fill();
          ctx.strokeStyle = teamColor;
          ctx.lineWidth = 2;
          ctx.stroke();
        }

        // 3) Flashed halo (white glow when blinded)
        if (p.flashed) {
          ctx.beginPath();
          ctx.arc(pt.x, pt.y, baseR + 5.5, 0, Math.PI * 2);
          ctx.fillStyle = 'rgba(255, 255, 255, 0.45)';
          ctx.fill();
          ctx.strokeStyle = '#ffffff';
          ctx.lineWidth = 2;
          ctx.stroke();
        }

        // 4) Defusing pulsing cyan ring
        if (p.defusing) {
          const defPulse = (t * 2.2) % 1;
          ctx.beginPath();
          ctx.arc(pt.x, pt.y, baseR + 4 + defPulse * 11, 0, Math.PI * 2);
          ctx.strokeStyle = palette.defuseCyan;
          ctx.globalAlpha = (1 - defPulse) * 0.9;
          ctx.lineWidth = 2.2;
          ctx.stroke();
          ctx.globalAlpha = hasSpotlight && !isSpotlight ? 0.45 : 1;

          ctx.beginPath();
          ctx.arc(pt.x, pt.y, baseR + 4.2, 0, Math.PI * 2);
          ctx.strokeStyle = palette.defuseCyan;
          ctx.lineWidth = 2;
          ctx.stroke();
        }

        // 5) Radial HP Ring around player dot
        const hpRatio = clamp(p.hp / 100, 0, 1);
        const hpRingR = baseR + 2.6;
        // High-contrast dark backdrop halo so player tokens pop over detailed radar textures
        ctx.beginPath();
        ctx.arc(pt.x, pt.y, hpRingR + 1.5, 0, Math.PI * 2);
        ctx.fillStyle = 'rgba(10, 14, 20, 0.72)';
        ctx.fill();

        // Subtle HP ring track
        ctx.beginPath();
        ctx.arc(pt.x, pt.y, hpRingR, 0, Math.PI * 2);
        ctx.strokeStyle = 'rgba(255, 255, 255, 0.18)';
        ctx.lineWidth = 2.1;
        ctx.stroke();

        // Active HP arc
        if (hpRatio > 0) {
          const startAng = -Math.PI / 2;
          const endAng = startAng + Math.PI * 2 * hpRatio;
          ctx.beginPath();
          ctx.arc(pt.x, pt.y, hpRingR, startAng, endAng);
          ctx.strokeStyle =
            p.hp <= 25 ? palette.bombRed : p.hp <= 55 ? '#f59e0b' : teamColor;
          ctx.lineWidth = 2.3;
          ctx.lineCap = 'round';
          ctx.stroke();
        }

        // 6) Player filled dot
        ctx.beginPath();
        ctx.arc(pt.x, pt.y, baseR, 0, Math.PI * 2);
        ctx.fillStyle = teamColor;
        ctx.fill();
        ctx.strokeStyle = strokeColor;
        ctx.lineWidth = 1.6;
        ctx.stroke();

        // Crisp directional aiming triangle on front rim
        const tipDist = baseR + 3.4;
        const baseDist = baseR - 1.6;
        const spread = 0.38;
        ctx.beginPath();
        ctx.moveTo(pt.x + Math.cos(canvasRad) * tipDist, pt.y + Math.sin(canvasRad) * tipDist);
        ctx.lineTo(
          pt.x + Math.cos(canvasRad - spread) * baseDist,
          pt.y + Math.sin(canvasRad - spread) * baseDist
        );
        ctx.lineTo(
          pt.x + Math.cos(canvasRad + spread) * baseDist,
          pt.y + Math.sin(canvasRad + spread) * baseDist
        );
        ctx.closePath();
        ctx.fillStyle = '#ffffff';
        ctx.fill();

        // Lower-level indicator for vertical maps (Nuke / Vertigo)
        if (lowerZ !== null && p.z < lowerZ) {
          ctx.font = '800 7.5px "JetBrains Mono", monospace';
          ctx.fillStyle = '#ffffff';
          ctx.textAlign = 'center';
          ctx.textBaseline = 'middle';
          ctx.fillText('↓', pt.x, pt.y + 0.5);
        }

        // 7) Amber C4 badge on bomb carrier
        if (p.hasBomb) {
          const bx = pt.x + baseR + 1;
          const by = pt.y - baseR - 1;
          drawRoundedRect(ctx, bx - 7, by - 5, 14, 10, 3);
          ctx.fillStyle = '#ef4444';
          ctx.fill();
          ctx.strokeStyle = strokeColor;
          ctx.lineWidth = 1.2;
          ctx.stroke();
          ctx.font = '800 6.5px "JetBrains Mono", monospace';
          ctx.fillStyle = '#ffffff';
          ctx.textAlign = 'center';
          ctx.textBaseline = 'middle';
          ctx.fillText('C4', bx, by + 0.4);
        }

        // 8) Crisp name tag pill
        if (viewer.layers.names || isSpotlight) {
          const label = truncateName(p.name, 12);
          ctx.font = `${isSpotlight ? '700' : '600'} 10px "Plus Jakarta Sans", sans-serif`;
          const tw = ctx.measureText(label).width;
          const pillW = tw + 10;
          const pillH = 15;
          const pillX = clamp(pt.x - pillW / 2, 4, vp.w - pillW - 4);
          const pillY = clamp(pt.y + baseR + 5, 4, vp.h - pillH - 4);

          drawRoundedRect(ctx, pillX, pillY, pillW, pillH, 4);
          ctx.fillStyle = palette.namePillBg;
          ctx.fill();
          ctx.strokeStyle = isSpotlight ? teamColor : palette.namePillBorder;
          ctx.lineWidth = isSpotlight ? 1.4 : 1;
          ctx.stroke();

          ctx.fillStyle = palette.nameText;
          ctx.textAlign = 'center';
          ctx.textBaseline = 'middle';
          ctx.fillText(label, pillX + pillW / 2, pillY + pillH / 2 + 0.3);
        }

        ctx.restore();
      }
    }

    function drawInCanvasOverlays(vp, t, sampledPlayers, bomb) {
      // Top-left single HUD pill:
      // - Pre-plant: CS2 round countdown (1:55 -> 0:00) + CT/T alive count (XvX)
      // - Post-plant: round timer disappears and XvX transitions into live C4 timer/status
      ctx.save();
      const padX = 12;
      const topY = 12;
      const sh = 24;
      const midY = topY + sh / 2 + 0.5;

      ctx.font = '700 11.5px "JetBrains Mono", monospace';
      ctx.textAlign = 'left';
      ctx.textBaseline = 'middle';

      const isPostPlant = Boolean(
        bomb && (bomb.status === 'planted' || bomb.status === 'defused' || bomb.status === 'exploded')
      );

      if (!isPostPlant) {
        const ctAlive = sampledPlayers.filter((p) => p.side === 'CT' && p.alive).length;
        const tAlive = sampledPlayers.filter((p) => p.side === 'T' && p.alive).length;
        const roundRemaining = Math.max(0, ROUND_DURATION_SECONDS - Math.max(0, t));
        const isLowTime = roundRemaining < 10;
        const clockStr = fmtRoundCountdown(t);

        const clockW = ctx.measureText(clockStr).width;
        const sepGap = 7;
        const sepW = ctx.measureText('·').width;
        const ctStr = String(ctAlive);
        const tStr = String(tAlive);
        const ctW = ctx.measureText(ctStr).width;
        const vW = ctx.measureText('v').width;
        const tW = ctx.measureText(tStr).width;
        const sw = 10 + clockW + sepGap + sepW + sepGap + ctW + vW + tW + 10;

        drawRoundedRect(ctx, padX, topY, sw, sh, 6);
        ctx.fillStyle = palette.hudBg;
        ctx.fill();
        ctx.strokeStyle = isLowTime ? palette.bombRed : palette.hudBorder;
        ctx.lineWidth = isLowTime ? 1.2 : 1;
        ctx.stroke();

        let cursorX = padX + 10;
        ctx.fillStyle = isLowTime ? palette.bombRed : palette.hudText;
        ctx.fillText(clockStr, cursorX, midY);
        cursorX += clockW + sepGap;

        ctx.fillStyle = palette.hudMuted;
        ctx.fillText('·', cursorX, midY);
        cursorX += sepW + sepGap;

        ctx.fillStyle = palette.ct;
        ctx.fillText(ctStr, cursorX, midY);
        cursorX += ctW;

        ctx.fillStyle = palette.hudMuted;
        ctx.fillText('v', cursorX, midY);
        cursorX += vW;

        ctx.fillStyle = palette.t;
        ctx.fillText(tStr, cursorX, midY);
      } else {
        let bLabel = '';
        let bColor = palette.bombRed;
        let isUrgent = false;
        let pulse = 0;

        if (bomb.status === 'planted') {
          const elapsed = Math.max(0, t - (bomb.plantT ?? viewer.plantTime ?? t));
          const rem = Math.max(0, C4_TIMER_SECONDS - elapsed);
          isUrgent = rem < 10;
          const pulseHz = isUrgent ? 3.2 : rem < 20 ? 1.8 : 1.1;
          const phase = (elapsed * pulseHz) % 1;
          pulse = 0.5 + 0.5 * Math.cos(phase * Math.PI * 2);
          const site = bomb.site || viewer.plantSite;
          bLabel = site ? `C4 ${site} · ${fmtBombLiveTimer(rem)}` : `C4 · ${fmtBombLiveTimer(rem)}`;
          bColor = palette.bombRed;
        } else if (bomb.status === 'defused') {
          bLabel = 'C4 DEFUSED';
          bColor = palette.bombGreen;
        } else {
          bLabel = 'C4 EXPLODED';
          bColor = palette.bombRed;
        }

        const labelW = ctx.measureText(bLabel).width;
        const sw = 23 + labelW + 10;

        drawRoundedRect(ctx, padX, topY, sw, sh, 6);
        ctx.fillStyle = palette.hudBg;
        ctx.fill();
        if (bomb.status === 'planted' && isUrgent) {
          ctx.fillStyle = `rgba(239, 68, 68, ${(0.09 + 0.13 * pulse).toFixed(3)})`;
          ctx.fill();
        }
        ctx.strokeStyle = bColor;
        ctx.lineWidth = isUrgent ? 1.5 : 1.2;
        ctx.stroke();

        const dotX = padX + 13;
        const dotY = topY + sh / 2;
        if (bomb.status === 'planted') {
          ctx.save();
          ctx.beginPath();
          ctx.arc(dotX, dotY, 3.5 + pulse * (isUrgent ? 3.2 : 2.2), 0, Math.PI * 2);
          ctx.fillStyle = bColor;
          ctx.globalAlpha = 0.16 + 0.34 * pulse;
          ctx.fill();
          ctx.restore();
        }

        ctx.beginPath();
        ctx.arc(dotX, dotY, isUrgent ? 3.2 + 0.5 * pulse : 3.2, 0, Math.PI * 2);
        ctx.fillStyle = bColor;
        ctx.fill();

        ctx.fillStyle = bColor;
        ctx.fillText(bLabel, padX + 23, midY);
      }

      ctx.restore();
    }

    const HS_ICON_SVG =
      '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.4" stroke-linecap="round" aria-hidden="true"><circle cx="12" cy="12" r="7"></circle><circle cx="12" cy="12" r="2" fill="currentColor"></circle><line x1="12" y1="2" x2="12" y2="5"></line><line x1="12" y1="19" x2="12" y2="22"></line><line x1="2" y1="12" x2="5" y2="12"></line><line x1="19" y1="12" x2="22" y2="12"></line></svg>';

    function updateKillfeedHud(t) {
      if (!els.killfeed) return;
      const active = [];
      for (let i = 0; i < viewer.kills.length; i += 1) {
        const k = viewer.kills[i];
        if (k.t > t) break;
        const age = t - k.t;
        if (age <= KILL_FEED_DURATION) {
          active.push({ k, idx: i, age });
        }
      }

      if (active.length === 0) {
        if (viewer.lastKillfeedKey !== '') {
          viewer.lastKillfeedKey = '';
          els.killfeed.innerHTML = '';
        }
        return;
      }

      const visible = active.slice(-5);
      // Quantize freshness & fade bucket so DOM only updates on real visual changes
      const key = visible
        .map(({ idx, age }) => {
          const fresh = age < 0.55 ? 1 : 0;
          const fadeBucket =
            age > KILL_FEED_DURATION - 0.8
              ? Math.round(clamp((KILL_FEED_DURATION - age) / 0.8, 0, 1) * 10)
              : 10;
          return `${idx}:${fresh}:${fadeBucket}`;
        })
        .join('|');

      if (viewer.lastKillfeedKey === key) return;
      viewer.lastKillfeedKey = key;

      els.killfeed.innerHTML = visible
        .map(({ k, age }) => {
          const attacker = typeof k.attackerIdx === 'number' ? viewer.players[k.attackerIdx] : null;
          const victim = viewer.players[k.victimIdx];
          const aSide = attacker ? attacker.side.toLowerCase() : 'world';
          const vSide = victim?.side === 'CT' ? 'ct' : 't';
          const aName = escapeHtml(attacker ? truncateName(attacker.name, 14) : 'World');
          const vName = escapeHtml(victim ? truncateName(victim.name, 14) : 'Player');
          const wep = escapeHtml(fmtWeaponShort(k.weapon) || 'Kill');
          const freshCls = age < 0.55 ? ' fresh' : '';
          const hsCls = k.headshot ? ' hs' : '';
          const opacity =
            age > KILL_FEED_DURATION - 0.8
              ? clamp((KILL_FEED_DURATION - age) / 0.8, 0, 1).toFixed(2)
              : '1';
          const hsHtml = k.headshot
            ? `<span class="kf-hs" title="Headshot">${HS_ICON_SVG}HS</span>`
            : '';

          return `
            <div class="kf-row attacker-${aSide}${freshCls}${hsCls}" style="opacity:${opacity}">
              <span class="kf-name ${aSide}">${aName}</span>
              <span class="kf-weapon">${wep}</span>
              ${hsHtml}
              <span class="kf-name ${vSide}">${vName}</span>
            </div>
          `;
        })
        .join('');
    }

    // ------------------------------------------------------------------------
    // Roster HUD & Transport UI Updates (Diff-checked to avoid DOM thrash)
    // ------------------------------------------------------------------------

    function buildRosterHud() {
      viewer.rosterRows.clear();
      viewer.lastAliveKey = '';
      if (!els.rosterCt || !els.rosterT) return;

      els.rosterCt.innerHTML = '';
      els.rosterT.innerHTML = '';

      for (let idx = 0; idx < viewer.players.length; idx += 1) {
        const p = viewer.players[idx];
        const li = document.createElement('li');
        li.className = `replay-roster-item ${p.side === 'CT' ? 'ct' : 't'}`;
        li.dataset.playerIdx = String(idx);
        li.tabIndex = 0;
        li.setAttribute('role', 'button');
        li.setAttribute('aria-label', `Spotlight ${p.name}`);

        const topRow = document.createElement('div');
        topRow.className = 'replay-roster-top';

        const nameWrap = document.createElement('span');
        nameWrap.className = 'replay-roster-name';
        nameWrap.textContent = p.name;

        const rightWrap = document.createElement('span');
        rightWrap.className = 'replay-roster-right';

        const badgesEl = document.createElement('span');
        badgesEl.className = 'replay-roster-badges';

        const hpEl = document.createElement('span');
        hpEl.className = 'replay-roster-hp mono';
        hpEl.textContent = '100';

        rightWrap.appendChild(badgesEl);
        rightWrap.appendChild(hpEl);
        topRow.appendChild(nameWrap);
        topRow.appendChild(rightWrap);

        const track = document.createElement('div');
        track.className = 'replay-hp-track';
        const barEl = document.createElement('div');
        barEl.className = 'replay-hp-fill';
        barEl.style.width = '100%';
        track.appendChild(barEl);

        li.appendChild(topRow);
        li.appendChild(track);

        if (p.side === 'CT') {
          els.rosterCt.appendChild(li);
        } else {
          els.rosterT.appendChild(li);
        }

        viewer.rosterRows.set(idx, {
          row: li,
          hpEl,
          barEl,
          badgesEl,
          lastKey: '',
        });
      }
    }

    function updateRosterHud(sampledPlayers, bomb) {
      let ctAlive = 0;
      let ctTotal = 0;
      let tAlive = 0;
      let tTotal = 0;

      for (const p of sampledPlayers) {
        if (p.side === 'CT') {
          ctTotal += 1;
          if (p.alive) ctAlive += 1;
        } else {
          tTotal += 1;
          if (p.alive) tAlive += 1;
        }

        const refs = viewer.rosterRows.get(p.idx);
        if (!refs) continue;

        const isSpot = viewer.spotlightIdx === p.idx;
        const key = `${p.alive ? 1 : 0}|${p.hp}|${p.hasBomb ? 1 : 0}|${p.defusing ? 1 : 0}|${p.flashed ? 1 : 0}|${isSpot ? 1 : 0}`;
        if (refs.lastKey === key) continue;
        refs.lastKey = key;

        refs.row.classList.toggle('dead', !p.alive);
        refs.row.classList.toggle('spotlighted', isSpot);
        refs.hpEl.textContent = p.alive ? String(p.hp) : 'DEAD';
        refs.barEl.style.width = `${p.alive ? p.hp : 0}%`;
        refs.barEl.classList.toggle('low', p.alive && p.hp <= 30);

        const tags = [];
        if (p.hasBomb) tags.push('<span class="roster-tag bomb" title="Carrying C4">C4</span>');
        if (p.defusing) tags.push('<span class="roster-tag defuse" title="Defusing C4">DEF</span>');
        if (p.flashed) tags.push('<span class="roster-tag flash" title="Flashed">FL</span>');
        refs.badgesEl.innerHTML = tags.join('');
      }

      const aliveKey = `${ctAlive}/${ctTotal}|${tAlive}/${tTotal}`;
      if (viewer.lastAliveKey !== aliveKey) {
        viewer.lastAliveKey = aliveKey;
        if (els.ctAlive) els.ctAlive.textContent = `${ctAlive}/${ctTotal}`;
        if (els.tAlive) els.tAlive.textContent = `${tAlive}/${tTotal}`;
      }

      // Header phase badge (bomb planted/defused/exploded)
      let phaseText = '';
      let phaseCls = '';
      if (bomb?.status === 'planted') {
        const rem = Math.max(0, C4_TIMER_SECONDS - Math.max(0, viewer.currentTime - (bomb.plantT ?? viewer.currentTime)));
        phaseText = `C4 Planted${bomb.site ? ` (${bomb.site})` : ''} · ${rem.toFixed(1)}s`;
        phaseCls = 'planted';
      } else if (bomb?.status === 'defused') {
        phaseText = 'Bomb Defused';
        phaseCls = 'defused';
      } else if (bomb?.status === 'exploded') {
        phaseText = 'Bomb Exploded';
        phaseCls = 'exploded';
      }
      const phaseKey = `${phaseCls}|${phaseText}`;
      if (viewer.lastPhaseKey !== phaseKey && els.phaseBadge) {
        viewer.lastPhaseKey = phaseKey;
        if (!phaseText) {
          els.phaseBadge.classList.add('hidden');
        } else {
          els.phaseBadge.textContent = phaseText;
          els.phaseBadge.className = `replay-phase-pill mono ${phaseCls}`;
        }
      }
    }

    function updateSpotlightBar() {
      if (!els.spotlightBar || !els.spotlightLabel) return;
      if (viewer.spotlightIdx === null || !viewer.players[viewer.spotlightIdx]) {
        els.spotlightBar.classList.add('hidden');
        return;
      }
      const p = viewer.players[viewer.spotlightIdx];
      els.spotlightLabel.textContent = `Spotlight: ${p.name} (${p.side})`;
      els.spotlightBar.classList.remove('hidden');
    }

    function fmtEventTickClock(eventT, forcePostPlant = false) {
      if (viewer.plantTime !== null && (forcePostPlant || eventT >= viewer.plantTime)) {
        const rem = Math.max(0, C4_TIMER_SECONDS - Math.max(0, eventT - viewer.plantTime));
        return `C4 ${fmtBombCountdownClock(rem)}`;
      }
      return fmtRoundCountdown(eventT);
    }

    function updateScrubberAndClock(bomb) {
      const t = viewer.currentTime;
      const dur = Math.max(0.01, viewer.duration);
      if (els.scrubber) {
        els.scrubber.max = dur.toFixed(2);
        els.scrubber.value = t.toFixed(2);
        const pct = clamp((t / dur) * 100, 0, 100);
        els.scrubber.style.setProperty('--scrub-pct', `${pct.toFixed(2)}%`);
      }

      let status = bomb?.status || null;
      const plantT = bomb?.plantT ?? viewer.plantTime;
      if (!status && viewer.plantTime !== null && t >= viewer.plantTime) {
        if (viewer.defuseTime !== null && t >= viewer.defuseTime) {
          status = 'defused';
        } else if (viewer.explodeTime !== null && t >= viewer.explodeTime) {
          status = 'exploded';
        } else {
          status = 'planted';
        }
      }

      let clockText = '';
      let isBombActive = false;
      let isBombUrgent = false;
      let isBombDefused = false;

      if (status === 'planted') {
        const rem = Math.max(0, C4_TIMER_SECONDS - Math.max(0, t - (plantT ?? t)));
        clockText = `C4 ${fmtBombLiveTimer(rem)}`;
        isBombActive = true;
        isBombUrgent = rem < 10;
      } else if (status === 'defused') {
        clockText = 'DEFUSED';
        isBombDefused = true;
      } else if (status === 'exploded') {
        clockText = 'EXPLODED';
        isBombActive = true;
        isBombUrgent = true;
      } else {
        const roundRem = Math.max(0, ROUND_DURATION_SECONDS - Math.max(0, t));
        clockText = fmtRoundCountdown(t);
        isBombUrgent = roundRem < 10;
      }

      const clockKey = `${clockText}|${isBombActive ? 1 : 0}|${isBombUrgent ? 1 : 0}|${isBombDefused ? 1 : 0}`;
      if (els.clock && viewer.lastClockText !== clockKey) {
        viewer.lastClockText = clockKey;
        els.clock.textContent = clockText;
        els.clock.classList.toggle('bomb-active', isBombActive);
        els.clock.classList.toggle('bomb-urgent', isBombUrgent);
        els.clock.classList.toggle('bomb-defused', isBombDefused);
      }
    }

    function renderEventTicks() {
      if (!els.eventTicks) return;
      const dur = Math.max(0.01, viewer.duration);
      const parts = [];

      for (const k of viewer.kills) {
        const pct = clamp((k.t / dur) * 100, 0, 100);
        const attacker = typeof k.attackerIdx === 'number' ? viewer.players[k.attackerIdx] : null;
        const victim = viewer.players[k.victimIdx];
        const cls = attacker?.side === 'CT' ? 'ct' : 't';
        const tickClock = fmtEventTickClock(k.t);
        const title = `${tickClock} · ${attacker?.name || 'World'} eliminated ${victim?.name || 'Player'}`;
        parts.push(
          `<button class="replay-tick kill ${cls}" type="button" style="left:${pct.toFixed(2)}%" data-seek-t="${k.t.toFixed(2)}" title="${title.replace(/"/g, '&quot;')}" aria-label="Seek to ${tickClock}"></button>`
        );
      }

      for (const b of viewer.bombEvents) {
        const kind = String(b.kind || '').toLowerCase();
        if (kind !== 'plant' && kind !== 'defuse' && kind !== 'explode') continue;
        const pct = clamp((b.t / dur) * 100, 0, 100);
        const label = kind === 'plant' ? 'C4 Planted' : kind === 'defuse' ? 'C4 Defused' : 'C4 Exploded';
        const tickClock = fmtEventTickClock(b.t, true);
        parts.push(
          `<button class="replay-tick bomb ${kind}" type="button" style="left:${pct.toFixed(2)}%" data-seek-t="${b.t.toFixed(2)}" title="${tickClock} · ${label}" aria-label="Seek to ${label} at ${tickClock}"></button>`
        );
      }

      els.eventTicks.innerHTML = parts.join('');
    }

    // ------------------------------------------------------------------------
    // Core Render Loop
    // ------------------------------------------------------------------------

    function renderFrame() {
      if (!viewer.replay || !viewer.projector) return;
      if (viewer.canvasCssW <= 0 || viewer.canvasCssH <= 0) {
        if (!syncCanvasSize()) return;
      }

      const t = viewer.currentTime;
      const sampledPlayers = samplePlayersAt(t);
      const bomb = sampleBombStateAt(t, sampledPlayers);

      ctx.save();
      ctx.setTransform(viewer.dpr, 0, 0, viewer.dpr, 0, 0);
      const vp = getViewport();

      drawMapBackground(vp);
      drawMapControl(vp, t, sampledPlayers);
      drawUtilities(vp, t);
      drawKillsAndTrails(vp, t);
      drawBomb(vp, t, bomb);
      drawPlayers(vp, t, sampledPlayers);
      drawInCanvasOverlays(vp, t, sampledPlayers, bomb);

      ctx.restore();

      updateKillfeedHud(t);
      updateMapControlHud();
      updateRosterHud(sampledPlayers, bomb);
      updateScrubberAndClock(bomb);
      onTimeUpdate(t, viewer.duration);
    }

    function stepRaf(nowMs) {
      if (!viewer.playing) {
        viewer.rafId = null;
        return;
      }
      if (!isVisible()) {
        pause();
        return;
      }

      const dtSec = viewer.lastRafMs > 0 ? Math.min(0.1, (nowMs - viewer.lastRafMs) / 1000) : 0;
      viewer.lastRafMs = nowMs;

      viewer.currentTime += dtSec * viewer.speed;
      if (viewer.currentTime >= viewer.duration) {
        viewer.currentTime = viewer.duration;
        viewer.mcDirty = true;
        renderFrame();
        pause();
        return;
      }

      renderFrame();
      viewer.rafId = requestAnimationFrame(stepRaf);
    }

    function syncPlayButton() {
      if (!els.playBtn) return;
      els.iconPlay?.classList.toggle('hidden', viewer.playing);
      els.iconPause?.classList.toggle('hidden', !viewer.playing);
      els.playBtn.setAttribute('aria-label', viewer.playing ? 'Pause replay' : 'Play replay');
      els.playBtn.setAttribute('title', viewer.playing ? 'Pause (Space)' : 'Play (Space)');
    }

    function play() {
      if (!viewer.replay || viewer.frames.length === 0) return;
      if (viewer.currentTime >= viewer.duration - 0.05) {
        viewer.currentTime = 0;
        viewer.lastBracketIdx = 0;
        viewer.mcDirty = true;
      }
      if (viewer.playing) return;
      viewer.playing = true;
      viewer.lastRafMs = performance.now();
      syncPlayButton();
      viewer.rafId = requestAnimationFrame(stepRaf);
    }

    function pause() {
      if (!viewer.playing && !viewer.rafId) return;
      viewer.playing = false;
      if (viewer.rafId) {
        cancelAnimationFrame(viewer.rafId);
        viewer.rafId = null;
      }
      syncPlayButton();
    }

    function togglePlay() {
      if (viewer.playing) {
        pause();
      } else {
        play();
      }
    }

    function seek(timeSeconds) {
      if (!viewer.replay) return;
      viewer.currentTime = clamp(Number(timeSeconds) || 0, 0, viewer.duration);
      viewer.mcDirty = true;
      renderFrame();
    }

    function restart() {
      if (!viewer.replay) return;
      viewer.currentTime = 0;
      viewer.lastBracketIdx = 0;
      viewer.mcDirty = true;
      renderFrame();
      play();
    }

    function setSpeed(mult) {
      const s = Number(mult);
      if (!Number.isFinite(s) || s <= 0) return;
      viewer.speed = s;
      if (els.speedGroup) {
        els.speedGroup.querySelectorAll('.replay-speed-btn').forEach((btn) => {
          btn.classList.toggle('active', Number(btn.dataset.speed) === s);
        });
      }
    }

    function setMapLevel(level) {
      const next = level === 'lower' ? 'lower' : 'upper';
      if (viewer.mapLevel === next) return;
      viewer.mapLevel = next;
      viewer.bgCacheKey = '';
      viewer.mcDirty = true;
      viewer.lastMcKey = '';
      if (els.levelToggle) {
        els.levelToggle.querySelectorAll('.replay-level-btn').forEach((btn) => {
          btn.classList.toggle('active', btn.dataset.level === next);
        });
      }
      renderFrame();
    }

    function toggleSpotlight(playerIdx) {
      if (viewer.spotlightIdx === playerIdx) {
        viewer.spotlightIdx = null;
      } else {
        viewer.spotlightIdx = playerIdx;
      }
      updateSpotlightBar();
      renderFrame();
    }

    function refreshTheme() {
      palette = readThemePalette();
      viewer.bgCacheKey = '';
      viewer.mcDirty = true;
      if (viewer.replay) {
        renderFrame();
      }
    }

    function resizeAndRender() {
      if (!viewer.replay) return;
      syncCanvasSize();
      renderFrame();
    }

    // ------------------------------------------------------------------------
    // Load Round Payload
    // ------------------------------------------------------------------------

    function loadRound({ mapName, round, ctTeamName, tTeamName }) {
      pause();
      viewer.mapName = mapName || '';
      viewer.roundNumber = round?.roundNumber ?? 1;
      viewer.spotlightIdx = null;
      viewer.mapLevel = 'upper';
      viewer.lastBracketIdx = 0;
      viewer.lastAliveKey = '';
      viewer.lastPhaseKey = '';
      viewer.lastClockText = '';
      viewer.lastKillfeedKey = '';
      viewer.lastMcKey = '';
      viewer.lastMcTime = -999;
      viewer.mcDirty = true;
      viewer.bgCacheKey = '';
      viewer.plantTime = null;
      viewer.plantSite = null;
      viewer.defuseTime = null;
      viewer.explodeTime = null;
      if (els.killfeed) els.killfeed.innerHTML = '';
      updateSpotlightBar();

      const replay = round?.replay || null;
      const frames = Array.isArray(replay?.frames) ? replay.frames : [];
      const players = Array.isArray(replay?.players) ? replay.players : [];

      if (els.ctTeamName) els.ctTeamName.textContent = ctTeamName || 'Counter-Terrorists';
      if (els.tTeamName) els.tTeamName.textContent = tTeamName || 'Terrorists';

      if (!replay || frames.length === 0 || players.length === 0) {
        viewer.replay = null;
        viewer.frames = [];
        viewer.frameMaps = [];
        viewer.players = [];
        viewer.bombEvents = [];
        viewer.utilities = [];
        viewer.kills = [];
        viewer.duration = 0;
        viewer.currentTime = 0;
        viewer.projector = null;

        els.emptyState?.classList.remove('hidden');
        els.body?.classList.add('hidden');
        els.phaseBadge?.classList.add('hidden');
        els.levelToggle?.classList.add('hidden');
        els.controlMeter?.classList.add('hidden');
        if (els.clock) {
          els.clock.textContent = fmtRoundCountdown(0);
          els.clock.classList.remove('bomb-active', 'bomb-urgent', 'bomb-defused');
        }
        if (els.mapBadge) {
          els.mapBadge.textContent = mapName || '—';
        }
        onTimeUpdate(null, 0);
        return;
      }

      els.emptyState?.classList.add('hidden');
      els.body?.classList.remove('hidden');

      viewer.replay = replay;
      viewer.players = players.map((p) => ({
        steamId: String(p.steamId || ''),
        name: p.name || 'Player',
        side: String(p.side || '').toUpperCase() === 'CT' ? 'CT' : 'T',
      }));
      viewer.frames = [...frames].sort((a, b) => (a.t || 0) - (b.t || 0));
      viewer.frameMaps = viewer.frames.map((f) => {
        const m = new Map();
        for (const tuple of f.p || []) {
          m.set(tuple[0], tuple);
        }
        return m;
      });

      viewer.bombEvents = (Array.isArray(replay.bombEvents) ? [...replay.bombEvents] : []).sort(
        (a, b) => (a.t || 0) - (b.t || 0)
      );
      for (const ev of viewer.bombEvents) {
        const kind = String(ev.kind || '').toLowerCase();
        if (kind === 'plant' && viewer.plantTime === null) {
          viewer.plantTime = ev.t;
          viewer.plantSite = ev.site || null;
        } else if (kind === 'defuse' && viewer.defuseTime === null) {
          viewer.defuseTime = ev.t;
        } else if (kind === 'explode' && viewer.explodeTime === null) {
          viewer.explodeTime = ev.t;
        }
      }
      viewer.utilities = Array.isArray(replay.utilities) ? [...replay.utilities] : [];
      viewer.kills = (Array.isArray(replay.kills) ? [...replay.kills] : []).sort(
        (a, b) => (a.t || 0) - (b.t || 0)
      );

      viewer.deathTimeByPlayer = new Map();
      for (const k of viewer.kills) {
        if (typeof k.victimIdx === 'number' && !viewer.deathTimeByPlayer.has(k.victimIdx)) {
          viewer.deathTimeByPlayer.set(k.victimIdx, k.t);
        }
      }

      const lastFrameT = viewer.frames[viewer.frames.length - 1]?.t || 0;
      const lastKillT = viewer.kills[viewer.kills.length - 1]?.t || 0;
      const lastBombT = viewer.bombEvents[viewer.bombEvents.length - 1]?.t || 0;
      viewer.duration = Math.max(
        1,
        Number(replay.durationSeconds) || 0,
        lastFrameT,
        lastKillT,
        lastBombT
      );
      viewer.currentTime = 0;

      viewer.projector = buildProjector(mapName, replay);
      if (els.mapBadge) {
        const modeTag = viewer.projector.mode === 'autofit' ? ' · Auto-fit' : '';
        els.mapBadge.textContent = `${viewer.projector.label}${modeTag}`;
      }
      if (els.levelToggle) {
        els.levelToggle.classList.toggle('hidden', !viewer.projector.hasLower);
        els.levelToggle.querySelectorAll('.replay-level-btn').forEach((btn) => {
          btn.classList.toggle('active', btn.dataset.level === 'upper');
        });
      }

      buildRosterHud();
      renderEventTicks();
      palette = readThemePalette();
      syncCanvasSize();
      renderFrame();
    }

    // ------------------------------------------------------------------------
    // Interactive Event Bindings
    // ------------------------------------------------------------------------

    els.playBtn?.addEventListener('click', togglePlay);
    els.restartBtn?.addEventListener('click', restart);
    els.levelToggle?.addEventListener('click', (evt) => {
      const btn = evt.target.closest('button[data-level]');
      if (!btn) return;
      setMapLevel(btn.dataset.level);
    });

    els.scrubber?.addEventListener('input', (evt) => {
      pause();
      seek(Number(evt.target.value));
    });

    els.eventTicks?.addEventListener('click', (evt) => {
      const tick = evt.target.closest('button[data-seek-t]');
      if (!tick) return;
      pause();
      seek(Number(tick.dataset.seekT));
    });

    els.speedGroup?.addEventListener('click', (evt) => {
      const btn = evt.target.closest('button[data-speed]');
      if (!btn) return;
      setSpeed(Number(btn.dataset.speed));
    });

    els.toggles?.addEventListener('click', (evt) => {
      const btn = evt.target.closest('button[data-layer]');
      if (!btn) return;
      const layer = btn.dataset.layer;
      if (!(layer in viewer.layers)) return;
      viewer.layers[layer] = !viewer.layers[layer];
      btn.classList.toggle('active', viewer.layers[layer]);
      btn.setAttribute('aria-pressed', viewer.layers[layer] ? 'true' : 'false');
      if (layer === 'control') {
        viewer.mcDirty = true;
        viewer.lastMcKey = '';
      }
      renderFrame();
    });

    const bindRosterClick = (listEl) => {
      if (!listEl) return;
      listEl.addEventListener('click', (evt) => {
        const item = evt.target.closest('.replay-roster-item');
        if (!item) return;
        toggleSpotlight(Number(item.dataset.playerIdx));
      });
      listEl.addEventListener('keydown', (evt) => {
        if (evt.key !== 'Enter' && evt.key !== ' ') return;
        const item = evt.target.closest('.replay-roster-item');
        if (!item) return;
        evt.preventDefault();
        toggleSpotlight(Number(item.dataset.playerIdx));
      });
    };
    bindRosterClick(els.rosterCt);
    bindRosterClick(els.rosterT);

    els.spotlightClear?.addEventListener('click', () => {
      viewer.spotlightIdx = null;
      updateSpotlightBar();
      renderFrame();
    });

    // Click directly on a player dot in the radar canvas to spotlight them
    els.canvas.addEventListener('click', (evt) => {
      if (!viewer.replay || viewer.lastRenderedTokens.length === 0) return;
      const rect = els.canvas.getBoundingClientRect();
      const cx = evt.clientX - rect.left;
      const cy = evt.clientY - rect.top;

      let closest = null;
      let closestDist = Infinity;
      for (const tok of viewer.lastRenderedTokens) {
        const d = Math.hypot(cx - tok.x, cy - tok.y);
        if (d <= tok.r + 4 && d < closestDist) {
          closest = tok;
          closestDist = d;
        }
      }

      if (closest) {
        toggleSpotlight(closest.idx);
      } else if (viewer.spotlightIdx !== null) {
        viewer.spotlightIdx = null;
        updateSpotlightBar();
        renderFrame();
      }
    });

    return {
      loadRound,
      play,
      pause,
      togglePlay,
      seek,
      restart,
      setSpeed,
      refreshTheme,
      resizeAndRender,
      hasReplay: () => Boolean(viewer.replay),
      isPlaying: () => viewer.playing,
      getCurrentTime: () => viewer.currentTime,
    };
  }

  global.DesertReplay = {
    create: createReplayViewer,
    MAP_TRANSFORMS,
  };
})(window);
