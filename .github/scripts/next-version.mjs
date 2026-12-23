// Prints the version the next release should carry.
// Usage: node scripts/next-version.mjs <first> <feed> <tag refs...>
//   first  version in tauri.conf.json, used when nothing was ever released
//   feed   version the update feed serves, or "" when there is no feed
//   refs   existing "refs/tags/boxcar-v*" names
// A released tag counts even if it never reached the feed, so a release that
// failed halfway is skipped over and does not block the next one.
const [first, feed, ...refs] = process.argv.slice(2);

const parse = (v) => {
  if (!/^\d+\.\d+\.\d+$/.test(v)) throw new Error(`Not a numeric triplet: '${v}'`);
  return v.split(".").map(Number);
};
const compare = (a, b) => a[0] - b[0] || a[1] - b[1] || a[2] - b[2];

const released = refs
  .map((ref) => /^refs\/tags\/boxcar-v(\d+\.\d+\.\d+)$/.exec(ref)?.[1])
  .filter(Boolean);
if (feed) released.push(feed);

if (released.length === 0) {
  console.log(parse(first).join("."));
} else {
  const [major, minor, patch] = released.map(parse).sort(compare).at(-1);
  const next = [major, minor, patch + 1];
  // A higher version in tauri.conf.json starts a new minor or major line.
  console.log((compare(parse(first), next) > 0 ? parse(first) : next).join("."));
}
