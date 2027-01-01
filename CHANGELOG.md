# Changelog

Each section is the text of that version's GitHub Release. Earlier versions are on the
[releases page](https://github.com/scarab-ci/image/releases).

## Unreleased

### Changed

- The push Step runs a signed build of `ghcr.io/scarab-ci/image-push`, with a build provenance and an SBOM for each
  platform. "Verify a release" in the README has the commands. What the Step does has not changed.

## 0.4.0

Install `github.com/scarab-ci/image//build.yaml` at `v0.4.0`. It needs Scarab 0.26.0 on every
server of the install; an older server refuses to install it. Installs pinned to `v0.3.1` keep
working. The review page marks which of the permissions below are new or changed, and asks for a tick for
each of those you give.

### Changed

- The file lists the permissions it asks for (`permissions:`), and installing it gives them: the
  build sandbox, which every Run needs, and to push, the registry credential, the forge credentials
  and a cloud identity named `registry`. The last three are optional: leave out what you do not use.
- The push Step runs `ghcr.io/scarab-ci/image-push`: the crane image it ran before, with Amazon's
  ECR credential helper added. The image is built from `push/` in this repository.
- `requires:` is now Scarab 0.26.0 or later.

### Added

- A push to a private Amazon ECR registry can use a cloud identity, with no placement profile and no
  ServiceAccount. Install Scarab's [AWS plugin](https://github.com/scarab-ci/plugin-aws), create a
  cloud identity with a push role, and choose it for `registry` on the library's page. When Scarab
  gives the push Step that identity, it is the only login the Step uses for ECR: a `REGISTRY_AUTH`
  secret is not read. Every other registry uses the login it used before.
  - The Step asks ECR for a login before its first registry write. When it gets none, it fails and
    prints what AWS answered.
  - A Step with a cloud identity may not name a placement profile that sets a ServiceAccount: Scarab
    refuses the Run. If you push to ECR through such a profile, choose **None** for `registry`, or
    move one Project at a time as
    [Scarab's docs](https://thulasi-ram.github.io/scarab-ci/usage/pushing-to-ecr/#a-cloud-identity-instead-of-the-profile)
    describe.
  - Not tried against Amazon ECR yet. The tests run the Step's script against a stand-in for the
    helper.
- A note at `--import-cache` for copies of the file: a copy that passes secrets to the Dockerfile
  must not import the layer cache in a fork pull request's build.
