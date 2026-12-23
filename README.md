# Desert

A fast, lightweight Counter-Strike 2 demo (`.dem`) analyzer built in Rust.

Drop in a CS2 match demo to get scoreboards, **Rating**, **Round Swing**, and interactive round-by-round win-probability charts — no database, build step, or external tools required.

## Quickstart

Requires Rust 1.88+.

```bash
git clone https://github.com/BerntrandQ/desert.git
cd desert
cargo run --release -p cs2-server
```

Open `http://127.0.0.1:3000` in your browser. Desert loads a built-in 24-round sample match on startup, and you can drag-and-drop any CS2 `.dem` file anywhere on the page.

## Highlights

- **Fast Rust parser** — parses Source 2 `.dem` files directly in memory (`awpy`), skipping warmup/knife rounds and handling halftime & overtime side swaps automatically.
- **Round Swing & Win Probability** — tracks how each kill, plant, and defuse shifts win probability across every round.
- **Composite Rating** — transparent HLTV-style rating centered on `1.00`, with overall, CT, and T splits.
- **Full CS2 stats** — KAST%, ADR, HS%, opening duels, trades, multi-kills (2K–5K), clutches (1v1–1v5), utility damage, enemies flashed, and buy types.
- **Clean, instant UI** — vanilla HTML/CSS/JS with dark & light modes, sortable scoreboards, SVG win-probability curves, and a player breakdown drawer.

## How Rating & Round Swing Work

### Round Swing
At every key moment in a round (kills, bomb plant, defuse), Desert estimates each team's win probability from alive counts, bomb state, and team economy. The change in win probability (`after − before`) is credited to the players involved — positive for winning plays, negative for deaths (assisted kills split credit 80/20). A player's **Round Swing %** is their average net swing per round.

### Composite Rating
Six sub-ratings normalized to `1.00` combine into the final Rating (and CT/T splits):

| Component | Weight | Based On |
| --- | ---: | --- |
| Round Swing | 26% | Average win-probability swing per round |
| Kills | 22% | Kills per round (KPR) |
| Damage | 20% | Average damage per round (ADR) |
| KAST | 14% | Rounds with a Kill, Assist, Survival, or Trade |
| Survival | 10% | Survival rate (`1 − DPR`) |
| Multi-Kills | 8% | 2K–5K rounds |

## Project Layout

| Path | Role |
| --- | --- |
| `crates/core` | Shared data types & JSON API schema |
| `crates/parser` | CS2 `.dem` parsing & round normalization |
| `crates/analytics` | Win probability, Round Swing, Rating & sample match |
| `crates/server` | Axum HTTP API & static asset server |
| `web/` | Frontend (`index.html`, `styles.css`, `app.js`) |

## API

| Endpoint | Description |
| --- | --- |
| `GET /api/health` | Health check (`{"status":"ok","version":"..."}`) |
| `GET /api/sample` | Cached JSON analysis for the built-in sample match |
| `POST /api/analyze` | Analyze a `.dem` file (up to 512 MiB) via multipart `demo` field or raw body |

Example:

```bash
curl -X POST http://127.0.0.1:3000/api/analyze -F "demo=@match.dem"
```

## Configuration

| Variable | Default | Description |
| --- | --- | --- |
| `HOST` | `0.0.0.0` | Bind address |
| `PORT` | `3000` | Listen port |
| `WEB_DIR` | `./web` | Custom frontend directory (falls back to embedded assets) |

## Development

```bash
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
```

## License

MIT — see [LICENSE](LICENSE).
