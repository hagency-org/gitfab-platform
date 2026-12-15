FROM rust:1.99.0-bookworm@sha256:114c7a4425406451c2866b6aafe69fe29b1b298832db1277d411ac73c82d04d6 AS catalog
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
RUN mkdir -p src && touch src/main.rs && cargo metadata --locked --filter-platform "$(rustc -vV | sed -n 's/^host: //p')" --format-version 1 > /cargo.json && rm src/main.rs
FROM catalog AS build
# Keep task-specific documentation out of the compiler layer.
COPY src ./src
# Static binary so the runtime image needs no libc.
RUN --network=none host="$(rustc -vV | sed -n 's/^host: //p')" && \
    RUSTFLAGS="-C target-feature=+crt-static" cargo build --release --locked --offline --target "$host" && \
    cp "target/$host/release/relnotes" /usr/local/bin/relnotes

FROM busybox:1.36@sha256:73aaf090f3d85aa34ee199857f03fa3a95c8ede2ffd4cc2cdb5b94e566b11662
ARG GITFAB_RELEASE=v0.0.0
ARG GITFAB_COMMIT=0000000000000000000000000000000000000000
ENV DEMO_RELEASE_VERSION=$GITFAB_RELEASE \
    DEMO_GIT_SHA=$GITFAB_COMMIT \
    PORT=8080
COPY --from=build /usr/local/bin/relnotes /usr/local/bin/relnotes
USER 65534:65534
EXPOSE 8080
HEALTHCHECK --interval=5s --timeout=3s --start-period=5s --retries=3 \
    CMD wget -q -O /dev/null "http://127.0.0.1:${PORT}/health" || exit 1
ENTRYPOINT ["/usr/local/bin/relnotes", "serve"]
