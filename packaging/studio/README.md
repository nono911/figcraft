# FigCraft Studio updates for Apple Silicon

Studio bundles built with `FIGCRAFT_STUDIO_VERSION` check the public
[nono911/figcraft releases](https://github.com/nono911/figcraft/releases).
The original editor and Launcher-managed nightly builds keep their own update policies.
Studio uses the existing `local.figcraft.studio` bundle identity, the per-user
`~/Library/Application Support/FigCraft Studio` profile and the existing
`FIGCRAFT_CONFIG_DIR` override for both desktop and CLI.

## Install from a disk image

Download the [Apple Silicon DMG](https://github.com/nono911/figcraft/releases/latest/download/FigCraft-Studio-macos-arm64.dmg) and its [SHA-256 file](https://github.com/nono911/figcraft/releases/latest/download/FigCraft-Studio-macos-arm64.dmg.sha256) to the same folder. To check the download, run these commands in Terminal.

```sh
cd ~/Downloads
shasum -a 256 -c FigCraft-Studio-macos-arm64.dmg.sha256
```

Continue only if the result is **OK**. Open the DMG, drag **FigCraft Studio** to **Applications**, wait for the copy to finish and eject the disk. Open the copy in Applications. You can also copy the app in Finder, open the Applications shortcut and paste it there.

The app is ad-hoc signed without Apple notarization. If macOS cannot verify the developer, follow [Apple’s instructions](https://support.apple.com/en-us/102445) only if you trust the source. Updates use the ZIP on the same release.

## First upgrade from Goal 14.1

Goal 14.1 predates the Studio feed. Its built-in updater still looks for the upstream product.
Quit that copy cleanly, keep the previous release and use a trusted copy of the new helper.
For an already published stable release the one-time command is

```sh
"/path/to/new/FigCraft Studio.app/Contents/MacOS/studio-update" upgrade "/path/to/installed/FigCraft Studio.app"
```

For an offline first upgrade, substitute the actual release version and the SHA-256
obtained from the trusted delivery channel. Use the real bundle path, outside any
read-only image or translocated location.

```sh
"/path/to/new/FigCraft Studio.app/Contents/MacOS/studio-update" install-local "/path/to/installed/FigCraft Studio.app" "/path/to/FigCraft-Studio-macos-arm64.zip" "$EXPECTED_SHA256" "$VERSION"
```

The helper rejects an active bundle, a destination symlink, an unexpected identifier,
an invalid signature or an equal or older version. It exchanges directories atomically
on a writable volume with macOS RENAME_SWAP support. It never requests elevation.
Installing at the same path preserves CLI registrations. A running MCP client may
still need to reconnect after an app restart. The helper never edits agent configuration.

## Normal use

Open **? → Check for updates…**. Stable is the default. Beta includes newer stable
releases too. Automatic checking and background download at startup can be disabled.
The first 100 GitHub releases are considered. A verified download offers restart or
installation on normal quit. Restart waits for saved documents and an idle agent.
The app only starts the installer from the regular shutdown hook. An explicit restart
is monitored for an immediate launch failure or a nonzero exit within 12 seconds.
In that case the helper tries to restore and reopen the previous app. A deferred
install leaves the app closed. Recovery after a later launch is manual.

**Restore previous…** exchanges the app with its verified sibling ending in
`.app.previous`. If the app cannot open, run the trusted helper with
`rollback "/path/to/installed/FigCraft Studio.app"` while Studio is stopped.
Keep projects outside the application bundle. Settings, documents and
agent workspaces remain outside both bundles. The previous app is retained for one
generation. Downloads, settings and the last install result live under
`StudioUpdates` inside the profile.

## Publishing

The active workflow is `.github/workflows/studio-release.yml`. Only a newly created
version tag such as `v0.28.0` or `v0.28.1-beta.1` triggers an automatic build.
Ordinary branch pushes, pull requests, schedules and moved or deleted tags do
not build Studio. The workflow is restricted to the public nono911/figcraft fork.

Build runs on the standard Apple Silicon `macos-15` image. For a hosted
capacity failure before checkout, a manual retry can select `macos-latest`
instead. Both choices require an ARM64 runner. Cargo compiles all four
executables in one invocation, retaining release optimization with 16 codegen
units and no cross-crate LTO. Other release builds keep the workspace profile.
The macOS job builds the Finder disk image from the ZIP, verifies its checksum,
mounts it read-only and compares the signed app with the original. The job
retains Cargo timings, both packages and their SHA-256 files for one day.
Cargo dependencies and build outputs are cached by toolchain, Xcode, profile
revision and dependency inputs. Bump the cache revision when changing the profile.
Node caches npm downloads. Tag caches are isolated. A manual build on main
seeds a default-branch cache that later version tags can restore.

Publish runs on standard Ubuntu. It verifies the tag commit, bundle metadata and
checksums. A new beta tag gets a prerelease. An existing release retains its ID,
notes and assets. The publisher checks both packages and their
checksums against the GitHub digests. A new build may differ after signing.
An intact published pair wins. Missing checksums are derived from the published
package. A missing package must match any existing checksum. To add a DMG
to a ZIP-only release, package the original published ZIP. A different rebuild
cannot supply the missing installer.
Conflicts, drafts or changed tags require investigation before proceeding.

### Retrying a release

If only Publish failed, use **Re-run failed jobs** on a run of this workflow
while the original build artifact is available. For an older workflow that
failed to publish, supply the original tag push run ID on main to run only
Publish on Ubuntu. This requires a successful build at the current tag commit
and an unexpired artifact from that build. The runner selection is ignored.

```sh
gh workflow run studio-release.yml --ref main -f tag=v0.28.0 -f build_run=51291062490
```

To rebuild an existing tag
with the current workflow, use **Actions → FigCraft Studio release → Run workflow**
on **main** and enter the exact tag, or run

```sh
gh workflow run studio-release.yml --ref main -f tag=v0.28.0
```

This checks out the tagged source for Build and the workflow revision for Publish.
Inspect the Build summary for cache reuse and Cargo time. Inspect the Publish
summary for the published digest and any additions. No tag recreation is needed.

GitHub over HTTPS and the digest from its release API are the distribution trust
boundary. Ad-hoc macOS signing checks bundle integrity. It supplies no Developer ID
publisher identity or Apple notarization. Gatekeeper can block a first installation
downloaded outside the app. Keep write access to tags, workflows and releases restricted.

## Build the installer locally

Use a Mac with Xcode command line tools and Python 3.13. Place the release ZIP and its checksum in an empty directory. Run these commands from the repository root, replacing the final directory with that directory.

```sh
env_dir="$(mktemp -d)"
python3.13 -m venv "$env_dir"
"$env_dir/bin/python" -m pip install --only-binary=:all: --require-hashes -r packaging/studio/dmg-requirements.txt
"$env_dir/bin/python" packaging/studio/package-dmg.py /path/to/release-directory
```

The script produces `FigCraft-Studio-macos-arm64.dmg` and its `.sha256` file alongside the ZIP. No Finder session is required.

## Local verification

Build the GUI, CLI and updater with the same exported Studio version and toolchain
as the workflow. Use `cargo test --locked -p studio-update` for the signed temporary
bundle tests. Run the following command against an older Studio bundle and the output
directory of `package-macos.sh` to test a real migration, a bad checksum, rollback
and recovery from an early launch failure. The test operates on temporary copies.

```sh
python3 packaging/studio/test-upgrade.py "/path/to/older/FigCraft Studio.app" "/path/to/release-directory"
```

Only a debug build with the explicit `studio-update/test-feed` Cargo feature
accepts the loopback fixture `FIGCRAFT_STUDIO_TEST_FEED=http://127.0.0.1:PORT`.
Release builds always use the GitHub feed.

## Studio Pro visual studies in Structured mode

In a packaged Studio build, choose Studio Pro in the Agent panel. Production keeps the document type and spacing checks. Creative allows more variation in those checks, while preserving the action and token passes. The agent chooses the approach, category and visual direction from the brief. An optional template pins both the category and the direction. The picker previews category examples before sending. The three prompt-specific studies are rendered during the run.

The application saves the three rendered compositions, the director's selection and the shared contract in the run directory. The independent canvas and web reviews compare real renders to the selected study and an original category reference. The two generators share guidance and assets. Their layers, DOM, and state are authored separately. Review the screens and test their actions before handoff.

Bundled photos retain their own terms. Preserve the credits in `studio16/media/CREDITS.md` when sharing a board or project. The React export includes the credits in `public/studio`. ESO/M.Zamani should appear alongside the seminar image. Files in the study library are app resources. Do not modify an installed signed bundle.

For a separate human preference check, compare two completed Studio Pro run directories with identical requests. Use a new output path.

```sh
python3 packaging/studio/blind-review.py ./first-run ./second-run ./review.html
```

Open the local HTML page. The four pairs cover the selected desktop and mobile rounds of both Native and React. The page randomizes placement on load. Select A, B or Tie for all four pairs to reveal the mapping. Votes stay in that tab until reload. The exported page contains the original prompt and images. Treat it as a copy of the source designs.

### Conversational briefs

Choose Studio Pro with a configured local kit and the supported Codex model. Use Canvas + React to create a pair, or choose an individual output. A system kit supplies tokens and component patterns. A template is a separate, optional visual constraint. When no template is selected, the agent can infer the direction, including whether to use the expressive Creative treatment. The category and direction fields of earlier configurations are no longer manual controls.

Studio interprets the brief before opening a canvas editing session. For a material ambiguity it asks one question in the existing chat. Answer there or delegate the decision. The original question, brief and references live with the conversation, and clearing it also clears any pending answer. An explicit template or follow-up skips the question stage. Generated studies and drafts, including reference material, live in the configured output folder. Treat these files as private.

Studio can use local images and editable vectors. When you send a request, the configured provider receives the brief and relevant design references. Review the selected files before sharing a run.

## Optional offline button artwork

Set `FIGCRAFT_ICON_ARCHIVES` to a local directory containing `phosphor.tgz`,
`bootstrap.tgz` and `hugeicons.tgz` before running `package-macos.sh`.
Use the npm archive URLs pinned in `crates/engine/src/icons.rs`. The packer
checks the length and SHA-256 of each archive, includes its licence and builds
the regular SVG catalog without executing package scripts. A bad pin fails the build.
Native installation still uses the Icons panel consent and verifies the archives
again. Builds without the archive directory retain the network installer.

For Native, `icons.insert` with `library: "auto"` checks installed libraries in
the order above. For paired React designs use a literal like
`<StudioIcon name="edit" size={20} />` or `name="bootstrap/pencil-square"`.
The project gets inline SVG geometry and attribution in `ICONS.md`.
Check synonyms using `icons.search` before supplying original SVG for an
unrepresented action. Keep the accessible name on the enclosing button.

## Studio visual references

Studio considers user assets, the active design kit and the chosen template when preparing visual references. Use a template to set a direction or leave it open for Studio to choose.

In Structured mode, Studio can render alternative compositions with different desktop and mobile arrangements. It checks for repeated layouts, overflowing Thai text and controls without accessible labels. For paired outputs, open `Compare.html` in the run folder to inspect the selected screens. The control inventory in `controls.json` and `pair.json` helps guide interaction testing.

### Freeform in Studio Pro

In Agent settings, choose Studio Pro and open Design approach. A new profile
or an older profile without `studio.designers` uses Freeform with one designer
(`1`). Choose five designers (`5`) to explore independent implementations.
Choose Structured (`0`) to keep the earlier study and component voting flow.
The number counts product authors. Intake, visual critique, peer review,
retries and native construction can each require additional model calls.
The five-designer option can use considerably more tokens and time.

Both Freeform paths use gpt-6.2-sol. Each author receives the brief, product
references, retrieved material, design tokens and a design lens. They produce
a complete TSX and CSS project without a block schema. Only the bundled
scaffold, compiler and render harness are invoked. The preview runs in
sandboxed Chromium with network requests blocked. Generated code is untrusted.
Review it before deploying or connecting it to data.

Studio renders at 1440 and 390 pixels and measures the visible layout. A
visual critique can propose one additive CSS correction per candidate. Studio
renders the correction and keeps the higher-ranked version, preferring a
usable render over one with blockers. Repetition and density signals inform
critique without imposing design quotas. A solo run keeps that design. In a
five-designer run, each lens reviews four anonymous peer renders. First-choice
votes decide, followed by summed overall scores, summed detail scores and
source order. Studio promotes the winning code directly without recombination.

The run folder holds `DesignerN/Preview.png`, review passes, `freeform.json`
with one-based winner and peer choices, and `WebN.composition.json` with a
bounded sample of measured layout. The order arrays in `panel19.json` are
zero-based. For Canvas output, the native builder receives the chosen render,
measured layout and brief through the existing scoped FigCraft tools. This
reconstructs editable layers and prototype states. It does not embed a browser
or execute JSX in the presenter. Check the exported canvas against the web
project, especially dynamic controls, type metrics, clipping and SVG artwork.
In Canvas-only runs the working source stays under `Prototype`. With both
outputs enabled, inspect `Compare.html` and `controls.json` in the run folder.

### Structured Studio Pro peer review

A free brief uses five separate Codex drafts with a fixed model, gpt-6.2-sol.
Two drafts at most run at a time per window in each design or ballot phase.
The five perspectives cover task usability, minimalism, visual finish,
originality and art direction. A user-selected template retains its established
path.

The authoring step produces five responsive composition studies. The final
Canvas and React implementations share one approved composition. Each review
is a new context with a design brief, a single lens and four anonymous images
in shuffled order. No author identifiers or previous conversations are
provided. Rendering and vote mapping stay local. As with any visual jury,
stylistic clues may still make a design recognizable.

For each alternative, the four eligible reviewers score the overall design,
layout, typography, palette and primary action out of ten. Each reviewer votes
for their unique top overall score. Vote ties use average overall score, then
the sum of component scores, then stable source order. Winning layout,
typography and palette are chosen independently from the four peer ratings.
Preserve navigation from the overall winner where available. For an eligible
secondary action module, keep the layout slot, mobile order and accent budget.
If the treatments coincide, use a distinct peer treatment when available.
Reject malformed ballots and missing or duplicate alternatives. The independent
director reviews the blended render before both authors start. The final
output critics use that blend as their visual reference.

For diagnostics inspect panel19.json, Proposal0–4.json, Study1–5.png,
Ballot0–4.json, blend.json, Blend.png, BlendReview.md and selection.json.
Peer and donor indices in the panel and blend records start at zero. Study
filenames and the legacy selection choice start at one. Ballot order belongs
only to its own juror. These private files can contain the brief, design
references and user content. Keep them out of releases.
