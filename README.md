# Desert

A fast, lightweight Counter-Strike 2 demo (`.dem`) analyzer built in Rust.

Drop in a CS2 match demo — or point Desert at your CS2 replays folder — for scoreboards, **Rating**, **Round Swing**, **Aim Stats**, and round-by-round win-probability charts.

## Quickstart

Requires Rust 1.88+.

```bash
git clone https://github.com/BerntrandQ/desert.git
cd desert
cargo run --release -p cs2-server
```

Open `http://127.0.0.1:3000`. Desert opens with a built-in 24-round sample match, and you can drag-and-drop any `.dem` file anywhere on the page.

## Features

- **Fast Rust parser** — decodes Source 2 `.dem` files directly in memory (`awpy`), skipping warmup/knife rounds and tracking halftime & overtime swaps automatically.
- **Scoreboard & Rating** — transparent HLTV-style Rating (`1.00` average) with CT/T splits, KAST%, ADR, HS%, opening duels, trades, multi-kills, and clutches.
- **Aim Stats** — Time to Damage (ms), Time to Kill (ms), Head Accuracy %, Shot Accuracy %, Counter-Strafe %, First-Bullet Accuracy %, and a 5-zone Hitgroup Breakdown.
- **Round Swing & Win Probability** — interactive per-round win-probability curves and play-by-play swing ledgers.
- **Approachable UI** — warm light mode by default (with dark mode toggle), match history switcher, and zero build step.

## Auto-Upload CS2 Demos

Automatically analyze new demos as soon as CS2 finishes writing them:

- **Same PC** (built into the server):
  ```bash
  cargo run --release -p cs2-server -- --auto-watch
  # or specify a folder explicitly:
  cargo run --release -p cs2-server -- --watch "/path/to/csgo/replays"
  ```
- **Standalone uploader** (local or remote server):
  ```bash
  cargo run --release --bin desert-watch -- --server http://127.0.0.1:3000
  ```

New matches are deduplicated by SHA-256 and pushed live to open browser tabs over Server-Sent Events.

## How Rating & Round Swing Work

- **Round Swing**: At each kill, bomb plant, defuse, or round resolution, Desert estimates win probability from alive counts, bomb state, and economy. Changes are strictly zero-sum across teams (assisted kills split 75/25).
- **Composite Rating**: Six sub-ratings normalized to `1.00` against CS2 MR12 baselines and calibrated on 90 PGL Major Singapore 2026 HLTV lines — Damage (`32%`), Round Swing (`24%`), Kills (`18%`), KAST (`10%`), Survival (`8%`), and Multi-Kills (`8%`).

## Project Layout

| Path | Role |
| --- | --- |
| `crates/core` | Shared data types & JSON API schema |
| `crates/parser` | CS2 `.dem` parsing, aim telemetry & normalization |
| `crates/analytics` | Win probability, Round Swing, Rating, Aim Stats & sample match |
| `crates/server` | Axum HTTP/SSE API, match store & `desert-watch` CLI |
| `web/` | Frontend (`index.html`, `styles.css`, `app.js`) |

## API

| Endpoint | Description |
| --- | --- |
| `GET /api/health` | Server status and active `watchDirs` |
| `GET /api/sample` | Cached JSON analysis for the built-in sample match |
| `POST /api/analyze` | Analyze a `.dem` file (up to 512 MiB) via multipart `demo` or raw body |
| `GET /api/matches` | List stored matches (`GET`/`DELETE /api/matches/{id}`, `GET /api/matches/exists/{sha256}`) |
| `GET /api/events` | Server-Sent Events stream emitting `new_match` notifications |

## Configuration

| Variable | Default | Description |
| --- | --- | --- |
| `HOST` | `0.0.0.0` | Bind address |
| `PORT` | `3000` | Listen port |
| `WEB_DIR` | `./web` | Custom frontend directory (falls back to embedded assets) |
| `DATA_DIR` | `./.desert-data` | Directory for persisted match library |
| `AUTO_WATCH` | unset | Set to `1` to auto-detect and watch CS2 `replays/` folders |
| `WATCH_DIR` | unset | Comma-separated demo folder paths to watch automatically |

## Development

```bash
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
```

## License

MIT — see [LICENSE](LICENSE).
