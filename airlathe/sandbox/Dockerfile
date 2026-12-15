# Build from the Roomful root. Only the context allowlist is visible here.
FROM rust:1.98-slim-bookworm AS native
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
# Cargo discovers targets for every workspace manifest, even with -p.
COPY src/lib.rs src/main.rs ./src/
COPY tests/providers.rs ./tests/
COPY endpin/core/Cargo.toml ./endpin/core/
COPY endpin/core/src/lib.rs ./endpin/core/src/
COPY airlathe/python-compiler/Cargo.toml ./airlathe/python-compiler/
COPY airlathe/python-compiler/src/main.rs ./airlathe/python-compiler/src/
COPY airlathe/core/Cargo.toml ./airlathe/core/
COPY airlathe/core/src/ ./airlathe/core/src/
COPY airlathe/core/examples/processors/reed.json ./airlathe/core/examples/processors/
COPY airlathe/airlathe/project.schema.json airlathe/airlathe/capabilities.json ./airlathe/airlathe/
COPY airlathe/examples/studio.rs ./airlathe/examples/
COPY airlathe/LICENSE-MIT airlathe/LICENSE-APACHE /licenses/
RUN cargo build -p airlathe-core --release --locked --no-default-features --lib --bins

FROM debian:bookworm-slim
COPY --from=native /src/target/release/airlathe-audio /src/target/release/airlathe /opt/airlathe/
COPY --from=native /licenses /licenses
USER 65534:65534
WORKDIR /tmp
