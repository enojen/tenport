FROM rust:1.99.1-alpine3.22@sha256:9a744dc47d1ac2a7d17fc3cedfc8b4928b1696dfcba3274ab25bfb40988a9ff0 AS chef
RUN cargo install cargo-chef --locked --version 0.1.78
WORKDIR /src

FROM chef AS plan
COPY Cargo.toml Cargo.lock ./
COPY crates crates
RUN cargo chef prepare --recipe-path recipe.json

FROM chef AS build
COPY LICENSE ./
COPY --from=plan /src/recipe.json recipe.json
RUN cargo chef cook --profile try --locked -p tenport-server --recipe-path recipe.json
ENV SQLX_OFFLINE=true
COPY Cargo.toml Cargo.lock ./
COPY .sqlx .sqlx
COPY crates crates
RUN cargo build --profile try --locked -p tenport-server

FROM rust:1.99.1-alpine3.22@sha256:9a744dc47d1ac2a7d17fc3cedfc8b4928b1696dfcba3274ab25bfb40988a9ff0 AS try-files
RUN apk add --no-cache openssl
WORKDIR /out
RUN mkdir -p etc/tenport/try data \
 && openssl genrsa -traditional -out etc/tenport/try/github-app-key.pem 2048 \
 && echo try-run-credential-key > etc/tenport/try/run-credential-key \
 && echo try-injector-token > etc/tenport/try/injector-token \
 && echo try-webhook-secret > etc/tenport/try/github-webhook-secret \
 && echo try-bucket-key > etc/tenport/try/bucket-key \
 && echo try-bucket-secret > etc/tenport/try/bucket-secret \
 && chmod 444 etc/tenport/try/*

FROM scratch
COPY --from=build /src/target/try/tenport /tenport
COPY --from=try-files /out/etc/tenport/try /etc/tenport/try
COPY crates/tenport-server/tests/run-template /etc/tenport/run-template
COPY crates/tenport-server/tests/run-services /etc/tenport/run-services
COPY --from=try-files --chown=65534:65534 /out/data /data
USER 65534:65534
ENV TENPORT_LISTEN=0.0.0.0:8080
EXPOSE 8080
ENTRYPOINT ["/tenport"]
