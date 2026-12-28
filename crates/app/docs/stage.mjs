/* Makes channels and recordings that nobody streamed, for pictures of the app: node stage.mjs FOLDER
   FOLDER/live is for `--stage`, and FOLDER/recordings is a library. */

import { execFile } from "node:child_process";
import { mkdirSync, readFileSync, readdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { promisify } from "node:util";

const run = promisify(execFile);
const [folder] = process.argv.slice(2);
if (!folder) throw new Error("usage: node stage.mjs FOLDER");
const channels = JSON.parse(readFileSync(new URL("channels.json", import.meta.url)));
const SECONDS = 100;
const FULL = "scale=1920:1080:flags=bicubic,fps=60";
const VIDEO = {
  nightferry: "mandelbrot=s=1280x720:r=20:start_scale=0.03:end_scale=0.0008:end_pts=2000:maxiter=500:start_x=-0.743643887:start_y=-0.131825904,"
    + `format=gray,curves=all='0/0 0.35/0.15 1/1',format=yuv444p,pseudocolor=preset=magma,${FULL}`,
  foggygecko: "life=s=240x135:r=15:mold=12:ratio=0.18:seed=7:life_color=#9ece6a:death_color=#2b4b6f:mold_color=#16202b,"
    + "scale=1920:1080:flags=neighbor,fps=60",
  papertiger: `gradients=s=960x540:r=60:n=5:speed=0.012:seed=11:c0=#0f4c5c:c1=#e36414:c2=#fb8b24:c3=#5f0f40:c4=#2a9d8f,${FULL}`,
  midnight_comet: "sierpinski=s=960x540:r=60:type=carpet:seed=3:jump=60,format=gray,boxblur=4:2,format=yuv444p,"
    + `pseudocolor=preset=plasma,${FULL}`,
};

async function film(name) {
  const place = join(folder, "live", name);
  mkdirSync(place, { recursive: true });
  await run("nice", ["-n", "19", "ffmpeg", "-v", "error", "-y", "-filter_threads", "2", "-f", "lavfi", "-i", VIDEO[name], "-f", "lavfi", "-i", "anullsrc=r=48000",
    "-t", SECONDS, "-c:v", "libx264", "-threads", "2", "-preset", "veryfast", "-crf", "30", "-bf", "0", "-g", "120", "-keyint_min", "120",
    "-sc_threshold", "0", "-pix_fmt", "yuv420p", "-c:a", "aac", "-f", "segment", "-segment_time", "2",
    "-segment_format", "mpegts", join(place, "%03d.ts")]);
  await run("ffmpeg", ["-v", "error", "-y", "-i", join(place, "010.ts"), "-frames:v", "1", "-vf", "crop=ih/2:ih/2,scale=140:140",
    join(place, "face.png")]);
}

/* A recording: its day, its channel, its length in segments, and its title and category. */
const SAVED = [
  ["2026-12-27T20:04:00Z", "nightferry", 50, "Seahorse valley, the long way", "Science & Technology"],
  ["2026-12-26T18:30:00Z", "papertiger", 41, "Yesterday's palette, today's mistakes", "Art"],
  ["2026-12-24T21:15:00Z", "foggygecko", 46, "One hundred gliders for the holidays", "Software and Game Development"],
  ["2026-12-21T19:00:00Z", "nightferry", 33, "Zooming until the numbers run out", "Science & Technology"],
  ["2026-12-18T17:45:00Z", "midnight_comet", 24, "Squares, but sideways", "Science & Technology"],
];

function save([day, name, count, title, category]) {
  const start = Date.parse(day) * 1000;
  const place = join(folder, "recordings", `${String(start).padStart(17, "0")} ${name}`);
  mkdirSync(join(place, "notes"), { recursive: true });
  const live = join(folder, "live", name);
  const pieces = readdirSync(live).filter(file => file.endsWith(".ts")).sort().slice(-count).map(file => readFileSync(join(live, file)));
  let offset = 0;
  const index = pieces.map((piece, place) => {
    const row = [start + place * 2e6, 2, "00000.ts", offset, piece.length].join("\t");
    offset += piece.length;
    return `${row}\n`;
  });
  writeFileSync(join(place, "00000.ts"), Buffer.concat(pieces));
  writeFileSync(join(place, "index.tsv"), index.join(""));
  writeFileSync(join(place, ".recording"), "");
  writeFileSync(join(place, "notes", "about.jsonl"), `${JSON.stringify({ title, category })}\n`);
  const lines = channels[name].chat.map(([writer, color, text], number) => JSON.stringify({
    id: `${number}`, login: writer.toLowerCase(), name: writer, color: `${color}ff`, text, sent: start / 1000 + number * 3000,
    pieces: text.split(" ").map(word => ({ Word: word })),
  }));
  writeFileSync(join(place, "notes", "chat.jsonl"), `${lines.join("\n")}\n`);
}

await Promise.all(Object.keys(channels).map(film));
writeFileSync(join(folder, "live", "channels.json"), JSON.stringify(channels));
SAVED.forEach(save);
