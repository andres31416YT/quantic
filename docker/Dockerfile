# Imagen reproducible del nodo
FROM rust:1.97-bookworm AS build
RUN apt-get update && apt-get install -y clang libclang-dev && rm -rf /var/lib/apt/lists/*
WORKDIR /src
COPY . .
RUN cargo build --release --locked -p quantic-node -p quantic-cli --features quantic-node/production

FROM debian:bookworm-slim
RUN useradd -m -u 10001 quantic
# El volumen hereda dueño y permisos de esta carpeta: sin ella sería de root.
RUN mkdir -p /home/quantic/.quantic && chown quantic:quantic /home/quantic/.quantic && chmod 700 /home/quantic/.quantic
COPY --from=build /src/target/release/quanticd /src/target/release/quantic-cli /usr/local/bin/
USER quantic
EXPOSE 9733
VOLUME ["/home/quantic/.quantic"]
ENTRYPOINT ["quanticd"]
