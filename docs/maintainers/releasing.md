# Releasing

This is the maintainer release procedure for the public Felan packages. The
repository root is a private workspace; packages publish independently.

Public packages version and release independently. The private workspace root
has no release version. Bump packages whose published contents or dependency
manifests changed and leave unchanged packages at their published versions.

Extensions declare `@felan-ai/agent-core` as a compatible-minor peer dependency
and use `workspace:*` only as a development dependency. Agent Core patch
releases within that peer range do not require extension releases. Publish a
new extension version when its implementation, published manifest, or Agent
Core peer range changes.

Packages publish automatically from `main` with npm trusted publishing and
provenance. `.github/workflows/release.yml` runs after the CI workflow
succeeds for a `main` push, reusing CI as its verification gate; it only
builds, packs and publishes the CI-verified commit. It receives an OIDC identity token,
packs workspace dependencies with pnpm, and publishes with npm 11.19.0. The
workflow stores no npm credential.

## Standard release

1. Update each changed public package's version. Update application versions
   when their published contents or exact workspace dependency versions change.
2. Add new public packages to `scripts/package-paths.mjs`, their consuming
   workspace manifests, the lockfile, packed-runtime coverage, license checks,
   and relevant notices.
3. Run the release gates on Node.js 22.23.4 and pnpm 9.15.5:

   ```sh
   pnpm check:licenses
   pnpm check:proposed-version
   scripts/test-isolated.sh pnpm verify
   ```

   `check:proposed-version` reports intended unpublished versions as available
   and skips unchanged versions already on npm. It fails when a published
   version's `workspace:` dependency pins no longer match the local versions,
   for example after a dependency release; bump that package so it republishes
   with current pins. CI runs it on every pull request and main push. Run `verify` through
   `scripts/test-isolated.sh` to isolate HOME, agent directories and TMPDIR.
   It checks for unused exports, builds, type-checks,
   tests, packs, clean-installs, imports every public package, checks exact
   workspace dependency versions, constructs a runtime, and runs the `felan`
   binary without credentials.

   `pack:all` also generates `npm-shrinkwrap.json` inside the `@felan-ai/felan`
   artifact. npm ignores the workspace's pnpm overrides and lockfile, so without
   it a global install resolves transitive dependencies such as
   `@earendil-works/pi-codemode` to whatever is newest in range at install time.
   The shrinkwrap pins every third-party package to the version pnpm resolved,
   and `test:packed-bin` fails if it names a version the workspace did not
   resolve. The generated file is not committed.

   Run `node scripts/audit-packed.mjs` separately for a read-only registry audit
   of that shrinkwrap, read from the packed `@felan-ai/felan` artifact. It needs
   only `pack:all`, and neither runs application code nor installs packages.
   Pass `--artifacts <directory>` to inspect copied artifacts from an isolated
   verification run.
4. Confirm that every package already present on npm trusts this repository's
   `release.yml` workflow and the `npm` GitHub environment.
5. Commit the release-facing changes and push or merge them to `main`.
6. Monitor the release workflow through verification and publication:

   ```sh
   gh run list --workflow release.yml --branch main
   gh run watch <run-id> --exit-status
   ```

The workflow selects exact manifest versions absent from npm and publishes in
the dependency order defined by `scripts/package-paths.mjs`. Stable versions use
the `latest` tag and prereleases use `next`. Reruns skip versions already
published by a partially successful attempt. Releases require no Git tag.

## Workspace views release prerequisites

This release does not add an npm package and needs no bootstrap. Confirm the
existing trusted publishers before merging. The [changelog](../../CHANGELOG.md)
lists the versions to publish together. All changes are compatible with the
existing operations, and the session wire version stays at 1. Clients negotiate
workspace support separately and can still use a host that does not offer it.

Publish in the order in `scripts/package-paths.mjs`. The protocol patch changes
exact packed pins in session-client, Agent Core, the daemon, voice-app,
ext-ask-user, ext-fusion, ext-prompt-history, ext-background-bash and Felan.
Agent Core remains in the same peer range, so unchanged extensions that only
peer-depend on Agent Core do not need a release. Felan also changes its exact
pins for the daemon and voice-app. Rerun `pnpm check:proposed-version` after
publication to confirm the published pins.

Update platform pins only after the release publishes. In particular, the
desktop app installs `@felan-ai/felan@0.47.23`. See the
[workspace protocol reference](../reference/workspace-protocol.md) and
[access settings](../user-guide/local-cli.md#workspace-access-from-other-devices).

## Session client release prerequisites

Complete the [new-package bootstrap](#bootstrap-a-new-npm-package) before CI
publishes the shared session client:

| Package | Path | `package_slug` | `release_version` |
| --- | --- | --- | --- |
| `@felan-ai/session-client` | `packages/session-client` | `session-client` | `0.1.0` |

Manually publish only `0.0.0` with the `bootstrap` tag, then configure npm to
trust `felan-ai/felan`'s `release.yml` workflow and `npm` environment. CI publishes
`0.1.0` after session-protocol and before Felan. Both dependencies pack as exact
versions, so a session-protocol version change also requires a session-client
release, and a session-client version change requires a Felan release.

## Voice client release prerequisites

The voice client split adds two public packages. Complete the
[new-package bootstrap](#bootstrap-a-new-npm-package) separately for each one
before CI publishes its intended version:

| Package | Path | `package_slug` | `release_version` |
| --- | --- | --- | --- |
| `@felan-ai/voice-protocol` | `packages/voice-protocol` | `voice-protocol` | `0.1.0` |
| `@felan-ai/voice-app` | `apps/voice` | `voice-app` | `0.1.0` |

Manually publish only `0.0.0` with the `bootstrap` tag, then configure npm to
trust `felan-ai/felan`'s `release.yml` workflow and `npm` environment. CI publishes
`0.1.0`; local verification does not create either package on npm.

This migration releases `@felan-ai/session-protocol` 0.6.0,
`@felan-ai/daemon` 0.11.0 and `@felan-ai/felan` 0.45.0. It also requires patch
releases of `@felan-ai/agent-core`, `@felan-ai/ext-ask-user`,
`@felan-ai/ext-fusion`, `@felan-ai/ext-prompt-history` and
`@felan-ai/ext-background-bash` for their changed exact dependency pins.
Session-protocol removes the `voice` config key, `VoiceConfigSchema`,
`VoiceConfig`, `VOICE_LANGUAGES` and `VoiceLanguage`. Voice languages now belong
to voice-protocol. `host.voice.connect` replaces its typed call fields with one
`session` JSON object, bounded to 64 KiB encoded. The session wire version stays
at 1. See [ADR 0054](../decisions/0054-run-felan-voice-as-its-own-background-client.md)
and [ADR 0055](../decisions/0055-version-the-voice-protocol-separately.md).

Publish in the dependency order in `scripts/package-paths.mjs`. It places
voice-protocol before the native `@felan-ai/voice` helper, then the daemon,
voice-app and Felan. Felan pins voice-app exactly with `workspace:0.1.0`, which
packs as `0.1.0`, just as it pins the daemon. A voice-app version change requires
a Felan release. A session-protocol version change also requires a voice-app
release because its `workspace:*` dependency packs as an exact version.

## Story 1 release prerequisites

The services migration targets
`@felan-ai/session-protocol` 0.1.0 (its first release), `@felan-ai/daemon` 0.1.0, `@felan-ai/agent-core` 0.13.0 and
`@felan-ai/felan` 0.30.0. These are incompatible `0.x` minor transitions, not
patches to the prior profile/presenter APIs. Programmatic callers must review
the configured-service and generic-UI contracts rather than carry forward old
application host factories.

If the daemon or protocol package has not yet been bootstrapped on npm, it
still requires the new-package procedure below before CI publication. An
intended version in a manifest is neither evidence of publication nor
evidence that trusted publishing has been configured. No publication is
performed by local release checks. Do not release this migration until its
complete isolated workflow, package-boundary and packed-install gates
have all passed and the independent review has closed.

Keep the full Pi runtime family pinned in Agent Core's published dependencies.
Workspace-only overrides do not constrain npm consumers; inspect the actual
packed lock for mixed Pi versions before release.

Agent Core 0.18 adopts Pi 1.8's session storage behavior. Callers that use
`SessionManager.open(path)` and want subsequent sessions in the opened file's
directory must pass that directory explicitly as `sessionDir`. Felan's daemon
already passes its own session directory.

Agent Core 0.19 adopts Pi 1.10's extension API and Code mode behavior. Extensions
use the Core 0.19 compatible-minor peer range. See the [Code mode migration
guidance](../user-guide/configuration.md#code-mode) for late tool registration.

## Bootstrap a new npm package

Before a new package's first CI release, a maintainer must complete the manual
`0.0.0` bootstrap and trusted-publisher setup below. Local build, test, pack,
and smoke verification do not publish it or establish that trust relationship.

npm requires a package to exist before it can receive a trusted-publisher
configuration. Establish a new package with a manually published `0.0.0`
bootstrap, then publish its intended initial version through GitHub Actions.
The committed package manifest always retains the intended release version,
such as `0.1.0`.

### 1. Build and verify the intended release

Complete the standard release preparation through `scripts/test-isolated.sh pnpm verify`. Confirm that
`.artifacts` contains the intended package tarball and inspect its manifest:

```sh
package_slug=ext-example
package_name="@felan-ai/$package_slug"
release_version=0.1.0
release_artifact=".artifacts/felan-ai-${package_slug}-${release_version}.tgz"

tar -xOf "$release_artifact" package/package.json
```

Use the package name after `@felan-ai/` as `package_slug`. Keep these variables
in the shell used for the remaining bootstrap steps.

### 2. Authenticate an npm owner

Use browser authentication so credentials and one-time codes stay outside the
terminal history:

```sh
npm whoami || true
npm login --auth-type=web --registry=https://registry.npmjs.org/
npm whoami
```

The authenticated account needs write access to the npm scope and write-level
2FA.

### 3. Derive and publish the bootstrap artifact

Create `0.0.0` from the already verified release tarball in a temporary
directory. This keeps the workspace manifest and Git history at the intended
release version.

```sh
bootstrap_dir="$(mktemp -d)"
bootstrap_artifact="$bootstrap_dir/felan-ai-${package_slug}-0.0.0.tgz"

tar -xzf "$release_artifact" -C "$bootstrap_dir"
(
  cd "$bootstrap_dir/package"
  npm pkg set version=0.0.0
  npm pack --ignore-scripts --pack-destination "$bootstrap_dir"
)

npm publish "$bootstrap_artifact" \
  --access public \
  --tag bootstrap \
  --provenance=false
```

Approve npm's browser-based write authorization when prompted. Verify the
package boundary even while public registry metadata is still propagating:

```sh
npm access get status "$package_name"
npm dist-tag ls "$package_name"
```

The bootstrap release intentionally has no provenance. npm may temporarily
point `latest` at `0.0.0`; the trusted release replaces it with the intended
version.

### 4. Configure GitHub trusted publishing

`npm trust` requires npm 11.15.0 or newer. Use the workflow's npm version
without changing the repository toolchain:

```sh
npm exec --yes --package=npm@11.19.0 -- npm trust github "$package_name" \
  --file release.yml \
  --repo felan-ai/felan \
  --env npm \
  --allow-publish \
  --yes

npm exec --yes --package=npm@11.19.0 -- \
  npm trust list "$package_name" --json
```

Approve npm's write authorization if prompted.

The resulting relationship must name:

- type `github`
- repository `felan-ai/felan`
- workflow file `release.yml`
- environment `npm`
- publish permission

### 5. Publish the intended version through CI

Confirm that the intended version remains available, then push or merge the
release commit to `main` and monitor the new workflow run:

```sh
pnpm check:proposed-version
gh run list --workflow release.yml --branch main
gh run watch <run-id> --exit-status
```

If the release commit triggered before bootstrap and stopped at `ENEEDAUTH`,
rerun it after confirming the trust relationship:

```sh
gh run rerun <failed-run-id>
gh run watch <failed-run-id> --exit-status
```

Investigate verification failures before rerunning. A failed publish step is
safe to rerun after correcting authentication because version selection skips
packages that a partial attempt already published.

### 6. Verify publication and clean up

Confirm versions, tags, exact workspace dependencies, and provenance:

```sh
npm view "$package_name@$release_version" \
  version dist-tags dist.attestations --json
felan_version=0.5.0
npm view "@felan-ai/felan@$felan_version" \
  version dist-tags dist.attestations dependencies --json
```

The intended stable versions must be `latest`, the application must reference
the intended package version, and CI-published versions must contain a
provenance attestation. Remove the temporary bootstrap directory. Log out when
the bootstrap procedure created the local npm session; preserve a maintainer
session that existed beforehand.

```sh
rm -r -- "$bootstrap_dir"
npm logout --registry=https://registry.npmjs.org/ # for a bootstrap-only login
```

## Packed audit

The release workflow records the packed dependency audit for stable versions:

```sh
node scripts/audit-packed.mjs
```

The audit reads the `npm-shrinkwrap.json` inside the packed `@felan-ai/felan`
artifact, which is the dependency tree npm installs for a user. A published
package outside the app's dependency tree is not covered. The audit does not
execute application code or install packages. Use
`--artifacts <directory>` for a custom artifact directory. Record the audit
output with release evidence; it is advisory and does not gate publication. After publication, record the package
versions, integrities, provenance, and source commit before updating cloud
dependencies.
