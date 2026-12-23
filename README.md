# Desert

**Desert** is a fast, clean Counter-Strike 2 (`.dem`) demo analyzer written in Rust with a zero-build-step web UI. Drop in any CS2 Source 2 demo file to inspect match scoreboards, HLTV Rating 3.0–inspired ratings, per-round win-probability timelines, and Round Swing impact telemetry.

## Features

- **Pure-Rust CS2 Demo Parser (`awpy` 3.7.0)**: Parses Source 2 (`PBDEMS2`) `.dem` files directly in memory without `protoc` or external tooling. Reconstructs rounds from `CCSGameRules`, filters warmup and knife rounds, tracks stable team identity across MR12 halftime and overtime side swaps, caps lethal damage overkill to remaining HP, and samples freeze-end economy.
- **Win Probability & Round Swing Engine**: Evaluates an empirically calibrated pre-plant and post-plant CT win-probability model (`0..=5 × 0..=5` alive states with economy adjustment) across every kill, bomb plant, defuse, and explosion to quantify each player's win-probability swing (`Round Swing %`).
- **6-Factor Composite Rating**: Transparent HLTV Rating 3.0–inspired rating normalized around `1.00` with overall, CT, and T splits (`Kills`, `Damage`, `Survival`, `KAST`, `Multi-Kill`, and `Round Swing`).
- **Full Match Telemetry**: KAST% (5.0s trade window), opening duels (`FK:FD`), trade kills/deaths, 2K–5K multi-kills, 1v1–1v5 clutches, utility damage, enemies flashed, and buy-type classification (`pistol` / `eco` / `force` / `full`).
- **Zero-Build-Step Web UI**: Instant-loading HTML5, CSS, and ES2022 JS frontend with Dark/Light mode, drag-and-drop `.dem` upload, sortable scoreboard, interactive SVG win-probability charts, round swing event ledger, and player deep-dive drawer.

## Architecture

```text
desert/
├── Cargo.toml              # Rust workspace manifest
├── crates/
│   ├── core/               # `cs2-core` — normalized parser IR & camelCase API schema
│   ├── parser/             # `cs2-parser` — Source 2 `.dem` parser & match normalization
│   ├── analytics/          # `cs2-analytics` — win probability, Round Swing, Rating & sample match
│   └── server/             # `cs2-server` — Axum HTTP server, compression & static asset serving
└── web/                    # Zero-build-step frontend (`index.html`, `styles.css`, `app.js`)
```

## Rating & Round Swing Methodology

### Win Probability & Round Swing
- Each round starts at `0.0s` (freeze-time end) with an empirically calibrated CT win probability based on alive counts (`5v5` pre-plant `51.5%`, `5v4` `73.0%`, `4v5` `29.0%`, `1v1` `50.0%`; post-plant `5v5` `34.0%`, `1v1` `40.0%`), smoothly adjusted in log-odds space by team equipment ratio (capped within `±11.8%` and tapering as players die).
- Every state-changing event (kill, bomb plant, bomb defuse, round end) computes `ΔP = P_after - P_before` in percentage points.
  - Solo kills award `100%` of the positive team swing to the killer and the negative swing to the victim; assisted kills split positive swing `80%` killer / `20%` assister. Teamkills and suicides incur negative swing.
  - Bomb plants and defuses attribute the probability shift directly to the planter or defuser.
- A player's **Round Swing %** is their average net win-probability swing per round played (with overall, CT, and T splits).

### Composite Rating
Six sub-ratings normalized to a `1.00` baseline are combined into the overall, CT, and T ratings:

| Component | Weight | Baseline / Mapping |
| --- | ---: | --- |
| Round Swing Rating | 26% | `1.00 + 0.09 × round_swing_percent` |
| Kills Rating | 22% | `KPR / 0.68` |
| Damage Rating | 20% | `ADR / 74.0` |
| KAST Rating | 14% | `KAST% / 70.0` |
| Survival Rating | 10% | `(1 - DPR) / 0.32` |
| Multi-Kill Rating | 8% | Weighted 2K–5K per round vs. baseline |

## Quickstart

Requires Rust `1.88+` (standard `cargo` toolchain, no external build dependencies).

```bash
cargo run --release -p cs2-server
```

Open `http://127.0.0.1:3000` in your browser. Desert automatically loads a built-in 24-round MR12 sample match (`de_mirage`) on startup and lets you drag-and-drop any CS2 `.dem` file onto the page.

### Configuration

| Environment Variable | Default | Description |
| --- | --- | --- |
| `HOST` | `0.0.0.0` | Bind host address |
| `PORT` | `3000` | HTTP listen port |
| `WEB_DIR` | Auto-detected (`./web`) | Directory containing static frontend assets (falls back to embedded assets) |

## API Endpoints

All JSON payloads use `camelCase` keys and support `gzip` / `br` compression.

- **`GET /api/health`** — Health check (`200 OK`):
  ```bash
  curl http://127.0.0.1:3000/api/health
  # {"status":"ok","version":"0.1.0"}
  ```
- **`GET /api/sample`** — Returns the cached `MatchAnalysis` JSON for the built-in 24-round sample match:
  ```bash
  curl http://127.0.0.1:3000/api/sample
  ```
- **`POST /api/analyze`** — Parses and analyzes an uploaded CS2 `.dem` file (up to 512 MiB). Accepts either `multipart/form-data` (field `demo`) or raw `application/octet-stream` (with optional `X-Filename` header):
  ```bash
  # Multipart upload
  curl -X POST http://127.0.0.1:3000/api/analyze \
    -F "demo=@match.dem"

  # Raw binary upload
  curl -X POST http://127.0.0.1:3000/api/analyze \
    -H "Content-Type: application/octet-stream" \
    -H "X-Filename: match.dem" \
    --data-binary @match.dem
  ```
  Returns `200 OK` with `MatchAnalysis` JSON, or structured `{ "error": "..." }` (`400`, `413`, `422`, `500`).

## Testing & Verification

```bash
# Lint all crates
cargo clippy --workspace --all-targets -- -D warnings

# Run all unit & integration tests across cs2-core, cs2-parser, cs2-analytics, cs2-server
cargo test --workspace

# Verify frontend JavaScript syntax
node --check web/app.js

# Build release binary
cargo build --release
```

## License

MIT — see [LICENSE](LICENSE).
