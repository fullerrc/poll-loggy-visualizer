// Invents readings in the two shapes poll-loggy stores them:
// - envDataRecord: 40 days of one sensor every minute, including the imperfections the dashboard
//   has to cope with, an outage and a few zero-filled records;
// - envDataRecordV2: 12 days of four newer sensors every five minutes, without a barometer.
//   Two are in a crawlspace, where a leak started recently.
const MINUTE = 60_000;
const DAY = 1440;
const COUNT = 40 * DAY;
const OUTAGE = { from: 5 * DAY, to: 5 * DAY + 7 * 60 }; // in minutes before now
const now = Date.now();

const noise = (size) => (Math.random() - 0.5) * size;
const wave = (minute, period, shift = 0) => Math.sin((2 * Math.PI * (minute - shift)) / period);

function reading(minutesAgo, index) {
  const at = new Date(now - minutesAgo * MINUTE);
  const minuteOfDay = at.getUTCHours() * 60 + at.getUTCMinutes();
  const isWeekend = [0, 6].includes(at.getUTCDay());
  const temp_c =
    21 + 1.8 * wave(minuteOfDay, DAY, 15 * 60) + (isWeekend ? 0.7 : 0) + 0.9 * wave(minutesAgo, 11 * DAY) + noise(0.2);
  const isGlitch = index % 20_011 === 20_010;
  return {
    _id: idAt(at, index),
    temp_c: isGlitch ? 0 : temp_c,
    temp_f: isGlitch ? 32 : temp_c * 1.8 + 32,
    humidity: isGlitch ? 0 : 38 - 5 * wave(minuteOfDay, DAY, 15 * 60) + 9 * wave(minutesAgo, 8 * DAY) + noise(0.6),
    pressure: isGlitch ? 0 : 1014 + 8 * wave(minutesAgo, 6.5 * DAY) + 3 * wave(minutesAgo, 2.3 * DAY) + noise(0.2),
    createdAt: at,
    updatedAt: at,
    _class: "dev.robertfuller.pollloggy.models.EnvDataRecord",
  };
}

const NEW_SENSORS = [
  { sensorIdentifier: "D0:00:00:00:00:00:00:01", base: 20.5, swing: 1.1, humidity: 44 },
  { sensorIdentifier: "D0:00:00:00:00:00:00:02", base: 18.4, swing: 0.6, humidity: 50 },
  { sensorIdentifier: "D0:00:00:00:00:00:00:03", base: 16.2, swing: 1.2, humidity: 52 },
  { sensorIdentifier: "D0:00:00:00:00:00:00:04", base: 15.6, swing: 1.1, humidity: 50, hasLeak: true },
];
const LEAK = { minutes: 20 * 60, humidity: 20 };
const NEW_SENSOR_COUNT = 12 * (DAY / 5);

function newReading({ sensorIdentifier, base, swing, humidity, hasLeak }, minutesAgo) {
  const at = new Date(now - minutesAgo * MINUTE);
  const minuteOfDay = at.getUTCHours() * 60 + at.getUTCMinutes();
  const temp_c = base + swing * wave(minuteOfDay, DAY, 15 * 60) + 0.5 * wave(minutesAgo, 4 * DAY) + noise(0.2);
  const leaked = hasLeak ? LEAK.humidity * Math.max(0, 1 - minutesAgo / LEAK.minutes) : 0;
  return {
    sensorIdentifier,
    temp_c,
    temp_f: temp_c * 1.8 + 32,
    humidity: humidity + leaked - 3 * wave(minuteOfDay, DAY, 15 * 60) + 4 * wave(minutesAgo, 5 * DAY) + noise(0.6),
    pressure: 0,
    createdAt: at,
    updatedAt: at,
    _class: "dev.robertfuller.pollloggy.v2.models.EnvDataRecordV2",
  };
}

const idAt = (at, serial) => new ObjectId(Math.floor(at / 1000).toString(16).padStart(8, "0") + serial.toString(16).padStart(16, "0"));

function seed(collection, documents) {
  // Compose runs this again on every `up`.
  collection.drop();
  for (let start = 0; start < documents.length; start += 5000) {
    collection.insertMany(documents.slice(start, start + 5000), { ordered: false });
  }
  print(`Seeded ${collection.countDocuments()} readings into ${collection.getName()}`);
}

const isOutage = (minutesAgo) => minutesAgo >= OUTAGE.from && minutesAgo < OUTAGE.to;
const original = Array.from({ length: COUNT }, (_, index) => ({ index, minutesAgo: COUNT - 1 - index }))
  .filter(({ minutesAgo }) => !isOutage(minutesAgo))
  .map(({ index, minutesAgo }) => reading(minutesAgo, index));
const newer = Array.from({ length: NEW_SENSOR_COUNT }, (_, index) => (NEW_SENSOR_COUNT - 1 - index) * 5)
  .flatMap((minutesAgo) => NEW_SENSORS.map((sensor) => newReading(sensor, minutesAgo)))
  .map((document, serial) => ({ _id: idAt(document.createdAt, serial), ...document }));

seed(db.envDataRecord, original);
seed(db.envDataRecordV2, newer);
db.envDataRecordV2.createIndex({ sensorIdentifier: 1 }, { name: "sensorIdentifier" });
