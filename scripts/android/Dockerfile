# Build image for qbl-seed on aarch64-linux-android (Termux).
# Used by scripts/build-android-seed.sh; the repository is mounted at /src.
FROM debian:bookworm-slim

ARG NDK_VERSION=r27c
ARG RUST_VERSION=1.100.1

RUN apt-get update && apt-get install -y --no-install-recommends \
        ca-certificates curl unzip build-essential cmake ninja-build clang perl pkg-config git \
    && rm -rf /var/lib/apt/lists/*

RUN curl -fsSL -o /tmp/ndk.zip https://dl.google.com/android/repository/android-ndk-${NDK_VERSION}-linux.zip \
    && unzip -q /tmp/ndk.zip -d /opt && rm /tmp/ndk.zip \
    && mv /opt/android-ndk-${NDK_VERSION} /opt/ndk
ENV ANDROID_NDK_HOME=/opt/ndk ANDROID_NDK_ROOT=/opt/ndk

ENV RUSTUP_HOME=/opt/rustup PATH=/opt/cargo-bin:/usr/local/cargo/bin:$PATH
RUN curl -fsSL https://sh.rustup.rs | CARGO_HOME=/usr/local/cargo sh -s -- -y --profile minimal \
        --default-toolchain ${RUST_VERSION} --target aarch64-linux-android \
    && CARGO_HOME=/usr/local/cargo cargo install cargo-ndk --locked --root /opt/cargo-bin-root \
    && mkdir -p /opt/cargo-bin && ln -s /opt/cargo-bin-root/bin/cargo-ndk /opt/cargo-bin/cargo-ndk

# Registry and git caches live in a named volume (CARGO_HOME), the toolchain stays in the image.
ENV CARGO_HOME=/cargo AWS_LC_SYS_CMAKE_GENERATOR=Ninja
WORKDIR /src
