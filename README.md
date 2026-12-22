# image

Libraries for [Scarab](https://github.com/thulasi-ram/scarab-ci) that build
container images.

| Library | Invoke | What it does |
|---|---|---|
| [`build.yaml`](build.yaml) | `lib:scarab-ci::image::build` | builds an image from the Run's workspace with rootless BuildKit, for the node's own platform or for each platform listed, and pushes it when asked; one Step holds the registry login and makes every registry write |

Usage: [Libraries](https://thulasi-ram.github.io/scarab-ci/usage/libraries/)
and [Pushing images to Amazon ECR](https://thulasi-ram.github.io/scarab-ci/usage/pushing-to-ecr/).
The comment at the top of `build.yaml` lists its inputs and Steps.

## Install

`build.yaml` needs Scarab 0.26.0 on every server of the install.

An org admin installs a library from its git source at a full commit, such as
`github.com/scarab-ci/image//build.yaml@<commit>`. The review page shows the
permissions the file asks for, and installing it gives them to that source:

| Permission | For | Needed |
|---|---|---|
| the build sandbox | BuildKit, in the build Steps | always |
| a cloud identity, for `registry` | a push to a private Amazon ECR registry | optional |
| the registry credential | a push with the `REGISTRY_AUTH` secret, with a placement profile's login or to the forge's own registry | optional |
| the forge credentials | a push to the forge's own registry with no `REGISTRY_AUTH` secret; give the registry credential too | optional |

An admin can change each of them later on the library's page.

## Push to Amazon ECR

Only the push Step needs an AWS role, so only it gets one:

1. Install Scarab's [AWS plugin](https://github.com/scarab-ci/plugin-aws) and
   create a cloud identity, `ecr-push` for example, whose role may push to your
   repositories. The IAM policy is in
   [Pushing images to Amazon ECR](https://thulasi-ram.github.io/scarab-ci/usage/pushing-to-ecr/#1-the-iam-role-and-the-serviceaccount).
2. On the library's page, choose `ecr-push` for `registry`.
3. Push. The Pipeline names no identity:

   ```yaml
   - id: app
     invoke: lib:scarab-ci::image::build
     needs: [checkout]
     with:
       image: 123456789012.dkr.ecr.eu-west-1.amazonaws.com/app:${{ event.sha }}
       push: true
   ```

The choice is a name, looked up for each Run. To let each repository push to its
own ECR repository only, define `ecr-push` in each Project, each with its own
role, and choose `ecr-push` once.

The name resolves to the most specific scope that defines it. An `ecr-push` at
Org scope is what every Project without its own gets, so define none there
unless its role may push for every Project.

- When the push Step has the identity, it is the only login it uses for a host
  `<account>.dkr.ecr.<region>.amazonaws.com`. FIPS hosts, `public.ecr.aws` and
  every other registry use the `REGISTRY_AUTH` secret or the forge's login.
- The Pipeline may not route a placement profile that sets a ServiceAccount to
  the push Step then: Scarab refuses the Run. To go on pushing through such a
  profile, choose **None** for `registry`.
- If the identity belongs to an Environment with approvals, the push waits for
  an approval. With `push: false` the Step asks for no identity.

## Copy the file

An org that needs something else copies `build.yaml` into a repository of its own
and installs that. A copy that adds `secrets:` to the build Step:

- lists each secret under `permissions: secrets:`, or Scarab refuses to install
  it;
- does not import the layer cache in a fork pull request's build. The comment at
  `--import-cache` says why. See
  [Secrets in a build step](https://thulasi-ram.github.io/scarab-ci/usage/libraries/#secrets-in-a-build-step).

## The push image

`push/` is the image `build.yaml`'s push Step runs: crane and a busybox shell
from [go-containerregistry](https://github.com/google/go-containerregistry), and
Amazon's
[ECR credential helper](https://github.com/awslabs/amazon-ecr-credential-helper),
built from a pinned commit. Each push to `main` publishes
`ghcr.io/scarab-ci/image-push` for linux/amd64 and linux/arm64, tagged
`sha-<commit>` and `edge`.

`build.yaml` pins the image by digest. A commit cannot pin the image built from
it, so a change to `push/` lands first, and then a second commit pins the
published build:

```sh
scripts/pin-push-image.sh sha-<commit>
```

## Develop

```sh
cargo test
cargo clippy --all-targets -- -D warnings
scripts/check-requires.sh
```

The tests compile `build.yaml` with Scarab's compiler (`scarab-pipeline`)
and run its Steps' scripts with the host's `sh` against stubs of `buildctl`,
`uname`, `crane` and the ECR helper. They need no container and make no network calls.
Scarab's own repository runs the library against a live BuildKit in its
cluster tests.

`build.yaml` names the Scarab versions it works with in `requires.scarab`.
Cargo.toml pins `scarab-pipeline` at the lowest of them, and CI runs the
tests against that version and against Scarab's `main`.
`scripts/check-requires.sh` fails when the lower bound of `requires`, the
lowest version in CI's matrix and Cargo.toml's pin differ. To raise the
lower bound, change all three and run `cargo update -p scarab-pipeline`.

### Release

1. If `push/` changed, pin its published build first ("The push image", above).
   The tests fail while `build.yaml` pins no published build.
2. Write the version's section in `CHANGELOG.md`.
3. When `main` is green, tag it `v<version>`, and make the section the text of a
   GitHub Release. An org installs the file at the tag or its commit.
4. In Scarab's repository, run
   `scripts/pin_libraries.sh <source commit> <image commit>` to move the copies
   its tests use.
