# Build from the root of a trusted checkout. The build context uses an allowlist.
FROM rust:1.94-slim-bookworm AS native
WORKDIR /src
COPY core/Cargo.toml core/Cargo.lock ./
COPY core/src/*.rs ./src/
COPY core/src/processor/*.rs core/src/processor/*.h core/src/processor/*.rs.in ./src/processor/
COPY core/examples/processors/*.json ./examples/processors/
COPY LICENSE-MIT LICENSE-APACHE /licenses/
COPY core/src/batch/*.rs ./src/batch/
COPY core/src/session/*.rs ./src/session/
COPY airlathe/project.schema.json airlathe/capabilities.json /airlathe/
RUN cargo build --release --locked --no-default-features --lib --bins

FROM python:3.12-slim-bookworm
RUN python -m pip install --no-cache-dir --only-binary=:all: numpy==2.3.5
COPY --from=native /src/target/release/airlathe-audio /opt/airlathe/core/target/release/airlathe-audio
COPY --from=native /src/target/release/airlathe /opt/airlathe/core/target/release/airlathe
COPY --from=native /src/target/release/libairlathe_core.so /opt/airlathe/core/target/release/libairlathe_core.so
COPY airlathe/*.py airlathe/project.schema.json airlathe/capabilities.json /opt/airlathe/airlathe/
ENV OPENBLAS_NUM_THREADS=1 OMP_NUM_THREADS=1 MKL_NUM_THREADS=1 AIRLATHE_MIX=rust
USER 65534:65534
WORKDIR /tmp
