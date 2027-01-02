# Poll-Loggy Visualizer

A dashboard for the environmental readings that [poll-loggy](https://github.com/fullerrc/poll-loggy) stores in
MongoDB. It is one Rust binary that serves a JSON API and a small web page. It only ever reads from the database.

```
sensors ──▶ poll-loggy ──▶ MongoDB ◀── visualizer ◀── Cloudflare Tunnel or Caddy ◀── browser
```

## What it shows

**A card per sensor** shows its current temperature, humidity and comfort, or damp and frost for a
sensor in a crawlspace, and says so when readings stop. Select a
card to open that sensor, or **All sensors** to compare them.

Comparing all sensors:

- **What stands out:** which is warmest, coolest, most humid and least comfortable, and warnings about the
  crawlspace. Averages cover only the hours that
  every sensor recorded, so a new sensor is compared fairly with an old one.
- **Over time:** one line per sensor for temperature and humidity, and for pressure where it is measured.
- **By sensor:** averages, extremes, conditions and how many of the expected readings arrived.

For one sensor:

- **Now:** also the dew point, and pressure with its three-hour trend if the sensor has a barometer.
- **What stands out:** how the period compares with the one before, the usual daily rhythm, comfort, and outages.
- **Over time:** with low-to-high bands. Lines break where readings are missing.
- **Temperature by hour of the week**, in your time zone.
- **Comfort:** the share of time that was comfortable, too cold, too warm, too dry or too humid. The default limits
  assume an indoor sensor.

For sensors listed in `CRAWLSPACE_SENSORS`, comfort is replaced by what can harm the house:

- **Damp:** humidity above 60%, where mold can grow.
- **Freeze risk:** below 3 °C (37.4 °F). Pipes can be colder than the air around the sensor.
- **Possible leak:** one spot gains moisture while the other crawlspace sensors don't. This compares the dew point of
  the last 24 hours with up to 7 days before (in the 24-hour view, the last 6 hours with the 18 before), because
  relative humidity also rises when a spot just gets colder. It needs at least two crawlspace sensors.

These appear on the page only. Nothing sends alerts.

Periods run from 24 hours to 1 year, in °F or °C. The address bar keeps the selection, so views can be bookmarked.

## Try it with invented data

```bash
docker compose -f compose.yaml -f compose.demo.yaml up --build
```

Then open <http://localhost:8080>.

## Deploy

On a Docker host that can reach poll-loggy's MongoDB:

```bash
cp .env.example .env    # set MONGODB_URI and DISPLAY_TIMEZONE
docker compose up -d --build
```

To run a published image instead of building, set `VISUALIZER_IMAGE` and `VISUALIZER_TAG` in `.env`, then:

```bash
docker compose pull visualizer && docker compose up -d --no-build
```

### Deploy to a remote Docker host

Compose can drive another machine over SSH. Build locally, copy the image over, and start it there:

```bash
docker compose build
docker save poll-loggy-visualizer:latest | gzip | docker -H ssh://HOST load
docker -H ssh://HOST compose up -d --no-build --wait
```

`.env` is read from this machine, not from the remote one. Add the same `--profile` option as below for public access.

### Make it public

Choose one:

| Option | Needs | Command |
|---|---|---|
| Cloudflare Tunnel: outbound only, no open ports | `TUNNEL_TOKEN`; in Cloudflare, route the hostname to `http://visualizer:8080` | `docker compose --profile tunnel up -d` |
| Caddy with automatic HTTPS | `SITE_ADDRESS`, DNS pointing at you, ports 80 and 443 forwarded | `docker compose --profile https up -d` |

**There is no login yet.** Anyone with the address can see the readings, and indoor temperature patterns can reveal
when a home is empty. [docs/AUTH.md](docs/AUTH.md) explains how to add a login. Until then, Cloudflare Access can
put one in front of the tunnel without code changes.

### Use a read-only database user

```js
use pollloggy
db.createUser({ user: "visualizer", pwd: passwordPrompt(), roles: [{ role: "read", db: "pollloggy" }] })
```

This user lives in `pollloggy`, so the connection string doesn't need `authSource`.

## Configuration

| Variable | Default | Meaning |
|---|---|---|
| `MONGODB_URI` | required | Same database as poll-loggy's `SPRING_MONGODB_URI` |
| `MONGODB_COLLECTION` | `envDataRecordV2` | Collection with readings from any number of sensors |
| `MONGODB_ORIGINAL_COLLECTION` | `envDataRecord` | Older collection that holds only the original sensor |
| `SENSOR_NAMES` | none | `IDENTIFIER=Name, IDENTIFIER=Name`; also sets the order. Others show as, for example, `Sensor 4B:06` |
| `CRAWLSPACE_SENSORS` | none | `IDENTIFIER, IDENTIFIER`: sensors judged by damp and frost instead of comfort |
| `ORIGINAL_SENSOR_ID` | `Office 01` | Identifier of the sensor in the older collection |
| `DISPLAY_TIMEZONE` | `UTC` | IANA name, such as `America/Chicago` |
| `POLL_INTERVAL_MS` | `60000` | How often the original sensor is read; match poll-loggy's `CONFIG_SENSOR_POLLINTERVALMS` |
| `GOVEE_POLL_INTERVAL_MS` | `300000` | How often all others are read; match `CONFIG_GOVEE_SENSORS_POLLINTERVALMS` |
| `COMFORT_MIN_TEMP_C`, `COMFORT_MAX_TEMP_C` | `20`, `25.5` | Comfortable temperatures |
| `COMFORT_MIN_HUMIDITY`, `COMFORT_MAX_HUMIDITY` | `30`, `60` | Comfortable relative humidity |
| `CRAWLSPACE_MAX_HUMIDITY` | `60` | Above this, a crawlspace is damp |
| `CRAWLSPACE_MIN_TEMP_C` | `3` | Below this, pipes in a crawlspace are at risk |
| `BIND_ADDRESS` | `0.0.0.0:8080` | Listening address |
| `AUTH_MODE` | `none` | Any other value stops startup |
| `RUST_LOG` | `info` | Log filter |

## API

| Path | Returns |
|---|---|
| `GET /api/v1/sensors` | Every sensor with its latest reading, dew point, condition, staleness and pressure trend |
| `GET /api/v1/comparison?range=7d&units=metric` | Insights across sensors, and the overview of each |
| `GET /api/v1/overview?sensor=Office+01&range=7d&units=metric` | One sensor's series, summary, insights, conditions, weekly pattern and data quality |
| `GET /healthz` | 200 while the process runs |
| `GET /readyz` | 200 while MongoDB answers |

`range` is `24h`, `7d`, `30d`, `90d` or `1y`. Values are always °C, % and hPa; `units` only changes the wording of
the insights.

## How it reads poll-loggy's data

- poll-loggy saves one document per reading with `temp_c`, `temp_f`, `humidity`, `pressure` and `createdAt`. In
  `envDataRecordV2` a `sensorIdentifier` says which sensor it came from. New sensors appear on their own.
- `envDataRecord` has no identifier. Its readings count as `ORIGINAL_SENSOR_ID`, which is the identifier poll-loggy
  has reserved for that sensor. Once poll-loggy stores it in `envDataRecordV2`, both parts form one history. Where they
  overlap, the fuller one is used for each slice of time, so nothing is counted twice.
- A `pressure` of 0 means the sensor has no barometer.
- Coverage, outages and chart resolution follow each sensor's own interval, so a slower sensor isn't reported as failing.
- `createdAt` has no index. Queries narrow by `_id` first, because an ObjectId contains its creation time. Documents
  imported with new `_id` values would therefore be missed.
- Readings outside a sensor's physical limits (for example 0% humidity) are counted but left out.
- Overviews are cached for 1 to 30 minutes depending on the period, and concurrent visitors share one query.

## Development

```bash
cargo test                                  # unit, HTTP and MongoDB tests (needs Docker)
node --test tests/frontend/*.test.mjs       # front-end helpers
cargo clippy --all-targets -- -D warnings
```

With Colima, first run `export DOCKER_HOST="unix://$HOME/.colima/default/docker.sock"`.

| Path | Contents |
|---|---|
| `src/domain/` | Sensors, climate formulas, analysis and insights; no I/O |
| `src/mongo.rs` | The only code that knows poll-loggy's document format |
| `src/dashboard.rs` | Use cases and caching |
| `src/web/` | Routes, access policy and embedded assets |
| `static/` | The web page: plain JavaScript and SVG, no build step |
| `deploy/` | Demo data and smoke test |

## Continuous integration

`build-and-publish.yml` runs on pull requests and on pushes to `master`. It tests, audits dependencies, smoke-tests
the compose stack, then builds and pushes the image. On `master` it also tags the version. Most jobs come from
[shared-workflows](https://github.com/fullerrc/shared-workflows).

It needs the `REGISTRY_REF`, `REGISTRY_USER` and `REGISTRY_PASSWORD` secrets. Unlike in poll-loggy, `REGISTRY_REF`
must end with a slash, because the shared Docker workflow appends the image name directly. Nothing deploys
automatically: the home network isn't reachable from GitHub.
