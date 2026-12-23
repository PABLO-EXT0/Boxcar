# Releasing

**Boxcar cannot release anything yet.** There is no release workflow, the app has
no updater and there is no update feed. The only builds are the test downloads
from **Boxcar CI**, which signs with no release key and publishes nothing.

This page describes the GitHub settings to put in place first, so that when the
release workflow is written, nothing can reach the update feed until the owner
approves it under **Review deployments**. None of it happens by itself.

## GitHub settings

The plan: the update feed is a file on a branch called `feed`. A ruleset lets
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

Every secret a release needs goes into this environment, **never** into the
repository's own secrets. The signing secrets are added when the release
workflow is written.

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
- **Installed copies.** Nothing in the app reads a feed yet. The feed protects
  nobody until an updater reads it and checks each download's signature.
