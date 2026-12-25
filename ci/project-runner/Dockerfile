# Only this file, verify-tools.sh and the checked archives belong in the context.
# The pinned assurance bundle requires glibc >= 2.39. Project source stays outside.
FROM rust:1.99.0-trixie@sha256:d3ba1ad5d5b5a180ca8428b4fab8543a1b3933b32a8a7ad90a7ebbaf5497203a AS base
FROM base AS tools
COPY *.tar.xz /archives/
RUN --network=none set -eu; cd /archives; \
    printf '%s\n' \
    'a5d8ead95d3960f35d9b6a84057e7ea057ed47c91e805211bb1db90f7fa48199  gitfab-assurance-linux-x86_64.tar.xz' \
    '7e29ce07d7c6e92d1826870575ba27d57fff6cb3e754aa57d99099cb88fab35d  cargo-1.100.0-x86_64-unknown-linux-gnu.tar.xz' \
    '4591b6486594ded52ecd6135db95bf9355bbd3ca7a380888b141528bbcf9a5d4  rust-std-1.100.0-x86_64-unknown-linux-gnu.tar.xz' \
    'f1d0b1dec81dab6f523cd098507763487b0d4bd7fd2c87582f154128719be03b  rustc-1.100.0-x86_64-unknown-linux-gnu.tar.xz' | sha256sum -c -; \
    mkdir /opt/tools; \
    tar -xJf gitfab-assurance-linux-x86_64.tar.xz --no-same-owner -C /opt/tools; \
    (cd /opt/tools && sha256sum -c build.sha256); \
    for part in cargo rust-std rustc; do \
       file="$part-1.100.0-x86_64-unknown-linux-gnu"; \
       tar -xf "$file.tar.xz" && "./$file/install.sh" --prefix=/opt/rust --disable-ldconfig; \
    done; \
    chmod -R a+rX /opt/tools /opt/rust

FROM base
COPY --from=tools /opt/tools /opt/tools
COPY --from=tools /opt/rust /opt/rust
COPY --chmod=0555 verify-tools.sh /usr/local/bin/gitfab-check-tools
ENV PATH="/opt/tools/bin:/opt/rust/bin:/usr/bin:/bin" \
    HOME=/tmp/home CARGO_HOME=/tmp/cargo CARGO_NET_OFFLINE=true \
    CARGO_TARGET_DIR=/tmp/build CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0 \
    CARGO_BUILD_JOBS=2 CARGO_TERM_COLOR=never
RUN --network=none mkdir -p /src/.agent-spec /.cargo && \
    printf '%s\n' '[source.crates-io]' 'replace-with = "offline"' '[source.offline]' \
    'directory = "/opt/tools/vendor"' > /.cargo/config.toml
WORKDIR /src
USER 65534:65534
RUN --network=none /usr/local/bin/gitfab-check-tools
ENTRYPOINT ["/bin/bash","-euo","pipefail","-c"]
