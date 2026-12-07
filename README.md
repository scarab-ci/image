# image

Libraries for [Scarab](https://github.com/thulasi-ram/scarab-ci) that build
container images.

| Library | Invoke | What it does |
|---|---|---|
| [`build.yaml`](build.yaml) | `lib:scarab-ci::image::build` | builds an image from the Run's workspace with rootless BuildKit, for the node's own platform or for each platform listed, and pushes it when asked; one Step holds the registry credential and makes every registry write |

Usage: [Libraries](https://thulasi-ram.github.io/scarab-ci/usage/libraries/)
and [Pushing images to Amazon ECR](https://thulasi-ram.github.io/scarab-ci/usage/pushing-to-ecr/).
The comment at the top of `build.yaml` lists its inputs and Steps.

## Install

An org admin installs a library from its git source at a full commit, such as
`github.com/scarab-ci/image//build.yaml@<commit>`, and trusts that source for
the build sandbox, and with the registry credential before a Run may push.
Library trust is per source.

## Develop

```sh
cargo test
cargo clippy --all-targets -- -D warnings
scripts/check-requires.sh
```

The tests compile `build.yaml` with Scarab's compiler (`scarab-pipeline`)
and run its Steps' scripts with the host's `sh` against stubs of `buildctl`,
`uname` and `crane`. They need no container and make no network calls.
Scarab's own repository runs the library against a live BuildKit in its
cluster tests.

`build.yaml` names the Scarab versions it works with in `requires.scarab`.
Cargo.toml pins `scarab-pipeline` at the lowest of them, and CI runs the
tests against that version and against Scarab's `main`.
`scripts/check-requires.sh` fails when the lower bound of `requires`, the
lowest version in CI's matrix and Cargo.toml's pin differ. To raise the
lower bound, change all three and run `cargo update -p scarab-pipeline`.
