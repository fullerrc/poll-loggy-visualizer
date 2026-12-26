// Invents 40 days of one-minute readings in the shape poll-loggy stores them, including the
// imperfections the dashboard has to cope with: an outage and a few zero-filled records.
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
  const id = Math.floor(at / 1000).toString(16).padStart(8, "0") + index.toString(16).padStart(16, "0");
  return {
    _id: new ObjectId(id),
    temp_c: isGlitch ? 0 : temp_c,
    temp_f: isGlitch ? 32 : temp_c * 1.8 + 32,
    humidity: isGlitch ? 0 : 38 - 5 * wave(minuteOfDay, DAY, 15 * 60) + 9 * wave(minutesAgo, 8 * DAY) + noise(0.6),
    pressure: isGlitch ? 0 : 1014 + 8 * wave(minutesAgo, 6.5 * DAY) + 3 * wave(minutesAgo, 2.3 * DAY) + noise(0.2),
    createdAt: at,
    updatedAt: at,
    _class: "dev.robertfuller.pollloggy.models.EnvDataRecord",
  };
}

// Compose runs this again on every `up`.
db.envDataRecord.drop();

let batch = [];
for (let index = 0; index < COUNT; index++) {
  const minutesAgo = COUNT - 1 - index;
  if (minutesAgo >= OUTAGE.from && minutesAgo < OUTAGE.to) continue;
  batch.push(reading(minutesAgo, index));
  if (batch.length === 5000) {
    db.envDataRecord.insertMany(batch, { ordered: false });
    batch = [];
  }
}
if (batch.length) db.envDataRecord.insertMany(batch);
print(`Seeded ${db.envDataRecord.countDocuments()} readings`);
