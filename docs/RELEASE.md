# Releasing

## The first release, and every one after

1. Everything to be released is merged into `main`, and **Boxcar CI** is green
   there. The release workflow only shows up in Actions once it is on `main`.
2. **Actions, Boxcar release, Run workflow**, branch `main`, tick **Publish to
   the update feed**. Ordinary pushes and tags never start it.
3. Wait for the three builds. The `publish` job then stops at **Review
   deployments**. Read what is being released (below), then approve or reject.

Approving signs the packages, creates the release `boxcar-v<version>` and then
commits `latest.json` to the `feed` branch, which is the update feed (the first
release creates the branch). The app reads
`https://raw.githubusercontent.com/PABLO-EXT0/Boxcar/refs/heads/feed/latest.json`,
which GitHub caches for about 5 minutes. The first release takes the version in
`src-tauri/tauri.conf.json`; later ones add one to the last patch number. To
start a new minor or major version, raise the number in `tauri.conf.json`.

Without the tick, the run only builds unsigned packages.

### Before you approve

- **Check the commit.** Whoever can write to `main` can change the workflow, and
  the approved job runs what the commit says, with the signing secrets. Read what
  changed since the last release, `.github/` above all.
- The job refuses to publish if `main` has moved on since the run started, or if
  the environment or the `feed` ruleset is not set up as below.
- **Keep a copy of the signing key and the Android keystore** somewhere safe.
  Without them installed copies cannot be updated.

### Moving from a test build

The test APK from **Boxcar CI** is a debug build, signed with a different key.
Anyone who has it on a phone must **uninstall it once** before installing the
signed APK; Android will not install one over the other. Updates from then on
install over the top. Files already received stay in Download/Boxcar.

The APK signing certificate is pinned. `sign-release.sh` refuses to sign, and so
nothing is published, unless the certificate's SHA-256 is:

    56f725b5cc8966385fcaab6a627a7941656c42a3d57c03b292e4d2eff4866e7c

That is the certificate of `boxcar-v0.1.0`. A refusal means the keystore secrets
hold another key. Restore the original keystore: installed copies cannot update
to an APK signed with a different one. The publish job prints the certificate in
its log and summary.

## Updates in the app

- The app looks for an update at start (can be switched off) or when asked. That
  check is its only unasked use of the internet. Nothing installs until
  **Install** is pressed, and only a newer version.
- No update traffic while the Boxcar link is up: check and download stop.
- **Windows and the Linux AppImage** install through the Tauri updater.
  **Android** downloads the APK, checks its hash and signature against the key
  built into the app, and hands it to Android's installer. The first time,
  Android asks to allow installs from Boxcar.
- **A `.deb` install** is told to download the new package by hand.

## GitHub settings

The update feed is a file on a branch called `feed`. A ruleset lets
only a deploy key write that branch, and the deploy key is stored only as a
secret of the `release` environment, which waits for approval.

### 1. Environment `release`

**Settings, Environments, New environment**, name it `release`, then:

- **Required reviewers:** the repository owner.
- **Prevent self-review:** off, if the person who starts a release is the only
  reviewer.
- **Allow administrators to bypass configured protection rules:** off.
- **Deployment branches and tags:** "Selected branches and tags", with one
  branch rule named `main`.

The environment (**never** the repository) holds these secrets:
`TAURI_SIGNING_PRIVATE_KEY`, `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`,
`ANDROID_KEYSTORE_BASE64`, `ANDROID_KEYSTORE_PASSWORD`, `ANDROID_KEY_ALIAS`,
`ANDROID_KEY_PASSWORD`, `FEED_DEPLOY_KEY`. The updater key must match
`plugins.updater.pubkey` in `src-tauri/tauri.conf.json`; the release stops if it
does not.

### 2. The `feed` branch, once

Do this after the environment exists. Run it yourself in a bash terminal (on
Windows, Git Bash) with `gh` signed in as the repository owner, in this order.

**Check that nobody has made the branch already.** This must print nothing:

```sh
git ls-remote https://github.com/PABLO-EXT0/Boxcar.git refs/heads/feed
```

If it prints a line, see what is on the branch, then delete it:
`gh api -X DELETE repos/PABLO-EXT0/Boxcar/git/refs/heads/feed`.

**Lock the branch.** Only a deploy key gets through:

```sh
gh api --method POST repos/PABLO-EXT0/Boxcar/rulesets --input - <<'JSON'
{
  "name": "update feed",
  "target": "branch",
  "enforcement": "active",
  "bypass_actors": [{ "actor_type": "DeployKey", "actor_id": null, "bypass_mode": "always" }],
  "conditions": { "ref_name": { "include": ["refs/heads/feed"], "exclude": [] } },
  "rules": [
    { "type": "creation" },
    { "type": "update", "parameters": { "update_allows_fetch_and_merge": false } },
    { "type": "deletion" },
    { "type": "non_fast_forward" }
  ]
}
JSON
```

On the web instead: **Settings, Rules, Rulesets, New ruleset, New branch
ruleset**. Name it `update feed`, set **Enforcement status** to **Active**,
under **Bypass list** choose **Add bypass, Deploy keys**, under **Target
branches** choose **Add target, Include by pattern** and type `feed`, tick
**Restrict creations**, **Restrict updates**, **Restrict deletions** and **Block
force pushes**, then **Create**.

**Make the key, hand it to GitHub, delete the files:**

```sh
cd "$(mktemp -d)"
ssh-keygen -t ed25519 -N "" -C boxcar-feed -f feed_key
gh repo deploy-key add feed_key.pub --repo PABLO-EXT0/Boxcar --title "update feed" --allow-write
gh secret set FEED_DEPLOY_KEY --repo PABLO-EXT0/Boxcar --env release < feed_key
rm feed_key feed_key.pub
```

On the web instead of the two `gh` lines: **Settings, Deploy keys, Add deploy
key**, paste `feed_key.pub` and tick **Allow write access**; then **Settings,
Environments, release, Environment secrets, Add environment secret**, name it
`FEED_DEPLOY_KEY` and paste the whole of `feed_key`. Then run the `rm` line.

**Check.** The first command lists `creation`, `update`, `deletion` and
`non_fast_forward`. The second must show one key only, with `read-write`: the
ruleset lets **every** write deploy key through, so never add another one. The
third must not list `FEED_DEPLOY_KEY`.

```sh
gh api repos/PABLO-EXT0/Boxcar/rules/branches/feed --jq '.[].type'
gh repo deploy-key list --repo PABLO-EXT0/Boxcar
gh secret list --repo PABLO-EXT0/Boxcar
```

## Rules for agents

Any token or GitHub sign-in of the owner can technically approve a `release`
deployment through the API. No agent may ever approve one. Only the owner does,
through **Review deployments**.

## What this will not cover

- **Repository admins.** An admin, or anything holding an admin's token (a `gh`
  login on the owner's computer, for one), can change the ruleset, add a deploy
  key or change the environment, and then change the feed without any review.
- **Downloads.** The approval guards the `feed` branch and the environment's
  secrets. It does not stop someone with write access replacing files on the
  releases page, or publishing a release of their own.
- **Installed copies** check the signature and the signed version of what they
  download, so a swapped file is refused. Anything downloaded by hand (every
  first install, and the `.deb`) is not checked for you.
