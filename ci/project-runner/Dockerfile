# Trusted toolchain only. The build context must contain just this file and
# the checked archives. Project source is mounted read-only at run time.
FROM rust:1.99.0-bookworm@sha256:114c7a4425406451c2866b6aafe69fe29b1b298832db1277d411ac73c82d04d6 AS tools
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

FROM rust:1.99.0-bookworm@sha256:114c7a4425406451c2866b6aafe69fe29b1b298832db1277d411ac73c82d04d6
COPY --from=tools /opt/tools /opt/tools
COPY --from=tools /opt/rust /opt/rust
ENV PATH="/opt/tools/bin:/opt/rust/bin:/usr/bin:/bin" \
    HOME=/tmp/home CARGO_HOME=/tmp/cargo CARGO_NET_OFFLINE=true \
    CARGO_TARGET_DIR=/tmp/build CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0 \
    CARGO_BUILD_JOBS=2 CARGO_TERM_COLOR=never
RUN --network=none mkdir -p /src/.agent-spec /.cargo && \
    printf '%s\n' '[source.crates-io]' 'replace-with = "offline"' '[source.offline]' \
    'directory = "/opt/tools/vendor"' > /.cargo/config.toml && \
    rustc --version | grep -F 'rustc 1.100.0 ' && \
    test "$(agent-spec --version)" = 'agent-spec 2.0.0'
WORKDIR /src
USER 65534:65534
ENTRYPOINT ["/bin/bash","-euo","pipefail","-c"]
