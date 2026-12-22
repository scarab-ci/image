# syntax=docker/dockerfile:1@sha256:572cebbc2b15e6f84c077742952674889cb63cd5e9b80abdffcbe587b6f19183
#
# The image build.yaml's push Step runs: crane and a busybox shell, as
# go-containerregistry publishes them, and Amazon's ECR credential helper,
# which gets an ECR login with the cloud identity the Step was given. The Step
# holds the registry credential, so every image and the helper's source are
# pinned: the images by digest, the source by commit.
#
# The Step's script is /busybox/sh, and crane finds the helper on PATH by its
# name, docker-credential-ecr-login. The image's user is root, as crane's is;
# the Step runs as uid 1000 (`run_as_user`).
#
# .github/workflows/image.yml publishes it as ghcr.io/scarab-ci/image-push,
# and build.yaml pins that by digest (scripts/pin-push-image.sh).
#
#   docker build -t image-push push

FROM golang:1.26.12-bookworm@sha256:d82c8c8dab5c865232fec0667bc1d1e7796800739ec1cac0c9ba88dd744adeb0 AS helper
# v0.13.0. The repository vendors its dependencies, so the build fetches none.
ADD https://github.com/awslabs/amazon-ecr-credential-helper.git#9740915f670dbec943182038382331c2a3164e89 /src
WORKDIR /src/ecr-login
RUN GOTOOLCHAIN=local CGO_ENABLED=0 go build -mod=vendor -trimpath \
        -ldflags "-s -buildid= \
          -X github.com/awslabs/amazon-ecr-credential-helper/ecr-login/version.Version=0.13.0 \
          -X github.com/awslabs/amazon-ecr-credential-helper/ecr-login/version.GitCommitSHA=9740915f670dbec943182038382331c2a3164e89" \
        -o /docker-credential-ecr-login ./cli/docker-credential-ecr-login

FROM gcr.io/go-containerregistry/crane:debug@sha256:e78770b31258a3846f878036d9c1f63fbe4c871f9f56990bf77fd95c013e3c1b
COPY --from=helper --chmod=0755 /docker-credential-ecr-login /busybox/docker-credential-ecr-login
COPY --from=helper /src/LICENSE /src/NOTICE /src/THIRD-PARTY-LICENSES /usr/share/doc/amazon-ecr-credential-helper/
# The build fails when crane or the helper is not on PATH, or does not start.
RUN ["/busybox/sh", "-ec", "crane version; docker-credential-ecr-login -v"]
